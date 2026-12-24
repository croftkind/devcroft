use std::{
    collections::{BTreeMap, HashMap, HashSet},
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use devcroft_next_agent_runtime::{
    AgentRoleBindingSpec, AgentRoleSpec, AntigravityAdapter, ApprovalPolicy, ClaudeAdapter,
    CodexAdapter, ConversationKindContext, DispatchTurnRequest, LaunchContextInput,
    LaunchContextMaterializer, NativeSessionRecord, ProfileAccountConfig, ProviderAdapter,
    ProviderDriver, ProviderEvent, ProviderRoutingSummary, ProviderTurnHandle, RoutingDefaults,
    RuntimeRequestKind as AgentRuntimeRequestKind, ScriptedProvider, is_process_group_alive,
    match_native_session, process_start_time_ms, terminate_process_group,
};
use devcroft_next_protocol::v1::{
    AnswerRequestRequest, AnswerRequestResponse, AttemptRecord, CancelAttemptRequest,
    CancelAttemptResponse, CancelQueuedWorkRequest, CancelQueuedWorkResponse, CreateSessionRequest,
    DelegateChildRequest, DelegateChildResponse, EnqueueWorkRequest, EnqueueWorkResponse,
    EventEnvelope, GetSessionRequest, Profile, ProviderInstance, ProviderKind,
    ResolveUncertainAttemptRequest, ResolveUncertainAttemptResponse, RetryAttemptRequest,
    RetryAttemptResponse, RuntimeRequestRecord, Session, StartReviewRequest, StartReviewResponse,
    TimelineItem, WorkRequestRecord,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use uuid::Uuid;

use crate::{
    checkouts::{
        BaselineCheckpoint, CheckoutIoLocks, FinalizedCheckpoint, ReviewSnapshotRepoSpec,
        capture_baseline_checkpoint, compute_repo_diff_commits, delete_checkpoint_ref,
        delete_review_ref, finalize_checkpoint_on_disk, materialize_review_snapshot,
        pin_idle_repo_for_review, reconcile_orphaned_review_snapshots_in_workspace,
        remove_review_snapshot_dir, resolve_effective_base_oid,
        resolve_effective_base_oid_for_target,
    },
    content::{
        MessageAnchor, SessionArtifactRelation, extract_prompt_attachments,
        link_session_artifact_in_tx, materialize_file_attachments, parse_message_anchors,
        prompt_with_artifact_anchors, validate_artifact_anchor, validate_provider_attachments,
    },
    db::{
        AttemptCheckpointRow, EventBus, HostDb, SessionRepoRow, WorkspaceDb, WorkspaceRegistry,
        append_stream_event, insert_receipt, lookup_receipt,
    },
    error::{HostError, hash_payload, now_ms, require_text},
    inbox::{COMPLETION_SOURCE, COMPLETION_TITLE, InboxManager},
    mcp::{DEFAULT_MCP_DRAIN_TIMEOUT, McpAttemptContext, McpServer},
    profiles::ProfileManager,
    threads::{
        append_system_timeline_item_in_tx, load_attempt_record, load_delegation_record,
        load_runtime_request_record, load_timeline_item_record, load_work_request_record,
        load_workspace_conversation_snapshot,
    },
    workspaces::WorkspaceManager,
};

const MAX_HANDOFF_ITEMS: usize = 20;
const MAX_HANDOFF_CHARS: usize = 8 * 1024;
const MAX_AUTO_WAKE_DEPTH: i32 = 3;
const WAKE_LIMIT_NOTICE: &str = "Children finished — automatic wake limit reached; review in Main";
const DEFAULT_REVIEW_PROMPT: &str =
    "Review the session's changes for correctness, regressions, edge cases, and test coverage.";
const DEFAULT_CODEX_CANCEL_GRACE_MS: u64 = 5_000;
const DEFAULT_ANTIGRAVITY_CANCEL_GRACE_MS: u64 = 10_000;
const DEFAULT_SCRIPTED_CANCEL_GRACE_MS: u64 = 350;
pub(crate) const FORCE_KILL_SETTLE_WAIT_MS: u64 = 1_500;

#[derive(Debug, Clone)]
pub struct DelegateChildInput {
    pub prompt: String,
    pub title: Option<String>,
    pub target_repos: Vec<String>,
    pub provider_instance_id: Option<String>,
    pub provider: Option<String>,
    pub role: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub options_json: Option<String>,
    pub batch_id: Option<String>,
    pub wake_parent: bool,
}

#[derive(Debug, Clone)]
pub struct StartReviewInput {
    pub prompt: Option<String>,
    pub title: Option<String>,
    pub target_repos: Vec<String>,
    pub provider_instance_id: Option<String>,
    pub provider: Option<String>,
    pub role: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub options_json: Option<String>,
}

/// Per-repository entry persisted in `conversations.pinned_refs_json` keyed by `workspace_repo_id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinnedReviewRepo {
    pub repo_name: String,
    pub canonical_rel_path: String,
    pub base_oid: String,
    pub pinned_oid: String,
    /// Canonical `attempt_checkpoints.after_oid` at the moment the review was pinned
    /// (empty string if no canonical agent checkpoint existed yet). Used by clients to
    /// distinguish genuine later canonical checkpoints from manual/dirty pins created after
    /// an earlier checkpoint.
    #[serde(default)]
    pub baseline_checkpoint_oid: String,
    pub modified: bool,
    #[serde(default)]
    pub targeted: bool,
    #[serde(default)]
    pub dirty: bool,
    #[serde(default)]
    pub locked_at_pin: bool,
    #[serde(default)]
    pub pin_source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_ref: Option<String>,
}

pub(crate) mod live;
pub(crate) mod trace;

pub(crate) struct ActiveAttemptRuntime {
    pub(crate) queued: tokio::sync::Notify,
    pub(crate) workspace_id: String,
    pub(crate) session_id: Option<String>,
    pub(crate) conversation_id: String,
    pub(crate) request_id: String,
    pub(crate) attempt_id: String,
    pub(crate) driver: ProviderDriver,
    pub(crate) cancel_grace_ms: u64,
    pub(crate) handle: Mutex<Option<Box<dyn ProviderTurnHandle>>>,
    pub(crate) process_pid: Mutex<Option<(u32, i64)>>,
    pub(crate) live_trace: Mutex<trace::TurnTrace>,
    pub(crate) cancel_requested: AtomicBool,
    pub(crate) force_kill_requested: AtomicBool,
    pub(crate) watchdog_started: AtomicBool,
    pub(crate) settled: AtomicBool,
    /// Transitions to `true` only once the in-process dispatcher / provider loop has either
    /// aborted before calling `dispatch_turn` or observed the provider's terminal stop / channel
    /// close. Until `true`, `runtime` remains in `Orchestrator::active_attempts` so
    /// `ResolveUncertainAttempt` refuses to release repository write locks prematurely.
    pub(crate) stopped_tx: watch::Sender<bool>,
}

impl ActiveAttemptRuntime {
    pub(crate) fn set_handle(&self, handle: Box<dyn ProviderTurnHandle>) {
        if let Some(pid) = handle.process_pid().filter(|&p| p > 0) {
            let start_ms = process_start_time_ms(pid).unwrap_or_else(now_ms);
            *self.process_pid.lock().expect("process_pid lock") = Some((pid, start_ms));
        }
        // Hold `handle` mutex while reading cancel/force_kill flags so concurrent
        // `request_cancel`/`request_force_kill` can never observe `None` and be missed.
        let mut guard = self.handle.lock().expect("turn handle lock");
        if self.force_kill_requested.load(Ordering::Acquire) {
            let _ = handle.force_kill();
        } else if self.cancel_requested.load(Ordering::Acquire) {
            let _ = handle.cancel();
        }
        *guard = Some(handle);
    }

    pub(crate) fn record_process(&self, pid: u32, start_ms: i64) {
        if pid > 0 {
            *self.process_pid.lock().expect("process_pid lock") = Some((pid, start_ms));
        }
    }

    pub(crate) fn process_info(&self) -> Option<(u32, i64)> {
        *self.process_pid.lock().expect("process_pid lock")
    }

    pub(crate) fn request_cancel(&self) {
        let guard = self.handle.lock().expect("turn handle lock");
        self.cancel_requested.store(true, Ordering::Release);
        if let Some(handle) = guard.as_ref() {
            let _ = handle.cancel();
        }
    }

    pub(crate) fn request_force_kill(&self) {
        let guard = self.handle.lock().expect("turn handle lock");
        self.force_kill_requested.store(true, Ordering::Release);
        self.cancel_requested.store(true, Ordering::Release);
        if let Some(handle) = guard.as_ref() {
            let _ = handle.force_kill();
        }
    }

    pub(crate) fn answer_request(
        &self,
        native_request_id: &str,
        decision: &str,
        answer_json: &str,
    ) -> Result<(), HostError> {
        let guard = self.handle.lock().expect("turn handle lock");
        let Some(handle) = guard.as_ref() else {
            return Err(HostError::FailedPrecondition(format!(
                "attempt '{}' is not yet ready to accept request answers",
                self.attempt_id
            )));
        };
        handle
            .answer_request(native_request_id, decision, answer_json)
            .map_err(|err| HostError::FailedPrecondition(format!("{err:#}")))
    }

    pub(crate) fn try_claim_settlement(&self) -> bool {
        !self.settled.swap(true, Ordering::AcqRel)
    }

    pub(crate) fn is_settled(&self) -> bool {
        self.settled.load(Ordering::Acquire)
    }

    pub(crate) fn mark_provider_stopped(&self) {
        let _ = self.stopped_tx.send(true);
    }

    pub(crate) async fn wait_provider_stopped(&self, timeout: Duration) -> bool {
        let mut rx = self.stopped_tx.subscribe();
        if *rx.borrow_and_update() {
            return true;
        }
        tokio::time::timeout(timeout, rx.wait_for(|&stopped| stopped))
            .await
            .is_ok_and(|res| res.is_ok())
    }

    pub(crate) fn live_trace_json(&self) -> String {
        self.live_trace
            .lock()
            .expect("live_trace lock")
            .snapshot_json()
    }

    pub(crate) fn finalize_trace(&self, final_text: &str, now: i64) -> Vec<trace::TurnStep> {
        self.live_trace
            .lock()
            .expect("live_trace lock")
            .finalize_for_settlement(final_text, now)
    }
}

#[derive(Debug, Clone)]
struct PreparedDispatch {
    workspace_id: String,
    session_id: Option<String>,
    pull_request_id: Option<String>,
    conversation_id: String,
    conversation_kind: String,
    request_id: String,
    attempt_id: String,
    provider_instance_id: String,
    driver: ProviderDriver,
    account: ProfileAccountConfig,
    profile_instructions_md: String,
    profile_skills_dir: Option<PathBuf>,
    profile_agent_roles: Vec<AgentRoleSpec>,
    profile_routing_rules_md: String,
    profile_providers: Vec<ProviderRoutingSummary>,
    profile_mcp_servers: Vec<devcroft_next_agent_runtime::McpServerSpec>,
    workspace_dir: PathBuf,
    routing_rules_json: String,
    repo_index_md: String,
    model: String,
    effort: String,
    options_json: String,
    prompt: String,
    attachments: Vec<devcroft_next_agent_runtime::PromptAttachment>,
    cwd: PathBuf,
    approval_policy: ApprovalPolicy,
    session_repos_root: Option<PathBuf>,
    locked_repos: Vec<String>,
    read_only_sibling_repos: Vec<String>,
    extra_instructions_md: Option<String>,
    linked_tasks_md: Option<String>,
    resume_session: Option<NativeSessionRecord>,
    conversation_handoff: Option<String>,
    cancel_grace_ms: u64,
    attempt_record: AttemptRecord,
}

#[derive(Debug, Clone)]
pub(crate) enum SettlementOutcome {
    Completed {
        final_text: String,
        progress: String,
        steps: Vec<trace::TurnStep>,
    },
    Failed {
        message: String,
        partial_text: String,
    },
    Cancelled {
        partial_text: String,
    },
    Interrupted {
        message: String,
    },
}

impl SettlementOutcome {
    pub(crate) fn completed(stream: &str, final_text: String) -> Self {
        Self::completed_with_steps(stream, final_text, Vec::new())
    }

    pub(crate) fn completed_with_steps(
        stream: &str,
        final_text: String,
        steps: Vec<trace::TurnStep>,
    ) -> Self {
        if final_text.trim().is_empty() {
            return Self::Completed {
                final_text: stream.to_owned(),
                progress: String::new(),
                steps,
            };
        }
        // Providers may stream the answer after the updates, or only send it at completion.
        let progress = stream
            .trim_end()
            .strip_suffix(final_text.trim())
            .filter(|prefix| {
                prefix.trim().is_empty() || prefix.trim_end_matches([' ', '\t']).ends_with("\n\n")
            })
            .unwrap_or(stream)
            .trim();
        Self::Completed {
            final_text,
            progress: progress.to_owned(),
            steps,
        }
    }

    pub(crate) fn progress(&self) -> &str {
        match self {
            Self::Completed { progress, .. } => progress,
            _ => "",
        }
    }

    pub(crate) fn steps(&self) -> &[trace::TurnStep] {
        match self {
            Self::Completed { steps, .. } => steps,
            _ => &[],
        }
    }

    pub(crate) fn status_str(&self) -> &'static str {
        match self {
            Self::Completed { .. } => "completed",
            Self::Failed { .. } => "failed",
            Self::Cancelled { .. } => "cancelled",
            Self::Interrupted { .. } => "interrupted",
        }
    }

    pub(crate) fn is_clean_completion(&self) -> bool {
        matches!(self, Self::Completed { .. })
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct AttemptRecoverySummary {
    pub interrupted: usize,
    pub cancelled: usize,
    pub uncertain: usize,
    pub materialized_pending_sessions: usize,
    pub cleaned_review_snapshots: usize,
    pub failed_workspaces: usize,
}

#[doc(hidden)]
#[derive(Default)]
pub struct OrchestratorTestHooks {
    pub proactive_admission: Option<(Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>,
    pub inside_admission_worker: Option<Arc<dyn Fn(&str) + Send + Sync>>,
    pub inside_start_review_worker: Option<Arc<dyn Fn(&str) + Send + Sync>>,
    pub before_cancel_tx: Option<Arc<dyn Fn(&str) + Send + Sync>>,
    pub before_runtime_registered: Option<Arc<dyn Fn(&str) + Send + Sync>>,
    pub after_runtime_registered: Option<Arc<dyn Fn(&str) + Send + Sync>>,
    pub before_provider_dispatch: Option<Arc<dyn Fn(&str) + Send + Sync>>,
    pub after_provider_dispatch_before_handle_install: Option<Arc<dyn Fn(&str) + Send + Sync>>,
    pub simulate_crash_before_pid_persist: Option<Arc<dyn Fn(&str) -> bool + Send + Sync>>,
}

pub struct Orchestrator {
    pub(crate) host_db: Arc<HostDb>,
    pub(crate) workspaces: Arc<WorkspaceRegistry>,
    pub(crate) profiles: Arc<ProfileManager>,
    workspace_manager: Arc<WorkspaceManager>,
    pub(crate) inbox: Arc<InboxManager>,
    pub(crate) events: Arc<EventBus>,
    checkout_io_locks: Arc<CheckoutIoLocks>,
    pub(crate) mcp: Arc<McpServer>,
    pub(crate) scripted: ScriptedProvider,
    pub(crate) codex: CodexAdapter,
    pub(crate) claude: ClaudeAdapter,
    pub(crate) antigravity: AntigravityAdapter,
    pub(crate) active_attempts: Mutex<HashMap<String, Arc<ActiveAttemptRuntime>>>,
    command_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    test_hooks: Mutex<Option<Arc<OrchestratorTestHooks>>>,
}

fn session_prompt_title(prompt: &str) -> String {
    let mut title = String::new();
    for word in prompt.split_whitespace() {
        if !title.is_empty() {
            title.push(' ');
        }
        title.push_str(word);
        if word
            .trim_end_matches(['"', '\'', '”', '’', ')', ']'])
            .ends_with(['.', '?', '!'])
            || title.chars().count() >= 80
        {
            break;
        }
    }
    title
        .chars()
        .take(80)
        .collect::<String>()
        .trim_end()
        .to_owned()
}

#[test]
fn prompt_titles_use_the_first_sentence_and_limit_unicode_characters() {
    assert_eq!(
        session_prompt_title("  Fix   main.rs. Then test."),
        "Fix main.rs."
    );
    assert_eq!(session_prompt_title("Why?\nMore detail"), "Why?");
    assert_eq!(session_prompt_title("Ship it! Now."), "Ship it!");
    assert_eq!(session_prompt_title(&"é".repeat(81)), "é".repeat(80));
}

impl Orchestrator {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        host_db: Arc<HostDb>,
        workspaces: Arc<WorkspaceRegistry>,
        profiles: Arc<ProfileManager>,
        workspace_manager: Arc<WorkspaceManager>,
        inbox: Arc<InboxManager>,
        events: Arc<EventBus>,
        checkout_io_locks: Arc<CheckoutIoLocks>,
        mcp: Arc<McpServer>,
    ) -> Arc<Self> {
        let antigravity = AntigravityAdapter::new(workspaces.data_root().to_path_buf());
        let orch = Arc::new(Self {
            host_db,
            workspaces,
            profiles,
            workspace_manager,
            inbox,
            events,
            checkout_io_locks,
            mcp: Arc::clone(&mcp),
            scripted: ScriptedProvider,
            codex: CodexAdapter::new(),
            claude: ClaudeAdapter::new(),
            antigravity,
            active_attempts: Mutex::new(HashMap::new()),
            command_locks: Mutex::new(HashMap::new()),
            test_hooks: Mutex::new(None),
        });
        mcp.attach_orchestrator(Arc::downgrade(&orch));
        orch
    }

    fn with_command_lock<R>(&self, key: &str, f: impl FnOnce() -> R) -> R {
        let lock = {
            let mut map = self
                .command_locks
                .lock()
                .expect("orchestrator command_locks");
            map.entry(key.to_owned())
                .or_insert_with(|| Arc::new(Mutex::new(())))
                .clone()
        };
        let _guard = lock.lock().expect("orchestrator command lock");
        let result = f();
        drop(_guard);
        let mut map = self
            .command_locks
            .lock()
            .expect("orchestrator command_locks");
        if map
            .get(key)
            .is_some_and(|existing| Arc::strong_count(existing) == 1)
        {
            map.remove(key);
        }
        result
    }

    pub fn mcp_server(&self) -> &Arc<McpServer> {
        &self.mcp
    }

    #[doc(hidden)]
    pub fn set_test_hooks(&self, hooks: Option<Arc<OrchestratorTestHooks>>) {
        *self.test_hooks.lock().expect("test_hooks lock") = hooks;
    }

    fn test_hooks(&self) -> Option<Arc<OrchestratorTestHooks>> {
        self.test_hooks.lock().expect("test_hooks lock").clone()
    }

    pub fn terminate_in_memory_handles(&self) {
        self.mcp.shutdown();
        let runtimes: Vec<Arc<ActiveAttemptRuntime>> = self
            .active_attempts
            .lock()
            .expect("active_attempts lock")
            .values()
            .cloned()
            .collect();
        for rt in runtimes {
            rt.request_force_kill();
        }
    }

    /// Resumes admission for any persisted `queued` work requests across all readable workspaces
    /// after host startup recovery completes. Uncertain attempts and their retained repo write
    /// locks naturally remain admission barriers inside `admit_conversation_locked`.
    pub async fn schedule_queued_work_after_startup(self: &Arc<Self>) -> usize {
        let scan = match self.workspaces.scan_workspaces() {
            Ok(scan) => scan,
            Err(error) => {
                eprintln!("Startup queue scheduling failed to scan workspaces: {error}");
                return 0;
            }
        };
        for (ws_id, error) in &scan.failed {
            eprintln!("Startup queue scheduling skipped unreadable workspace '{ws_id}': {error}");
        }

        let mut admitted = 0;
        for ws_db in scan.opened {
            let ws_id = ws_db.workspace_id().to_owned();
            let conv_ids: Vec<String> = ws_db
                .with_conn(|conn| {
                    let mut stmt = conn.prepare(
                        "SELECT wr.conversation_id
                         FROM work_requests wr
                         JOIN conversations c ON c.conversation_id = wr.conversation_id
                         LEFT JOIN sessions t ON t.session_id = c.session_id
                         WHERE wr.status = 'queued'
                           AND (c.session_id IS NULL OR t.cleanup_phase = 'active')
                         GROUP BY wr.conversation_id
                         ORDER BY MIN(wr.created_at_ms) ASC, MIN(wr.rowid) ASC",
                    )?;
                    let ids = stmt
                        .query_map([], |r| r.get(0))?
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(ids)
                })
                .unwrap_or_default();

            for conv_id in conv_ids {
                match self.try_admit_conversation(&ws_id, &conv_id).await {
                    Ok(Some(_)) => admitted += 1,
                    Ok(None) => {}
                    Err(err) => {
                        eprintln!(
                            "Startup queue scheduling failed for conversation '{conv_id}' in workspace '{ws_id}': {err}"
                        );
                    }
                }
            }
        }
        admitted += self.schedule_queued_general_work_after_startup().await;
        admitted
    }

    /// Startup crash recovery across all readable workspaces:
    /// - `dispatching` with `process_pid IS NULL` and `acknowledged_at_ms IS NULL` (proven
    ///   unspawned) -> `interrupted`, baselines cleaned, locks released.
    /// - `dispatching` / `running` / `waiting_for_input` with `process_pid` confirmed dead AND
    ///   checkpoint reconciled -> `interrupted`, locks released.
    /// - `cancelling` with `process_pid` confirmed dead AND checkpoint reconciled -> `cancelled`,
    ///   locks released.
    /// - Alive/unreaped process, unknown PID after spawn began, session stop required, or
    ///   checkpoint reconciliation failure -> `uncertain`, locks retained until
    ///   `ResolveUncertainAttempt`.
    pub fn recover_attempts_on_startup(&self) -> Result<AttemptRecoverySummary, HostError> {
        let scan = self.workspaces.scan_workspaces()?;
        let mut summary = AttemptRecoverySummary {
            failed_workspaces: scan.failed.len(),
            ..Default::default()
        };
        for (ws_id, error) in &scan.failed {
            eprintln!("Attempt recovery skipped unreadable workspace '{ws_id}': {error}");
        }

        for ws_db in scan.opened {
            let ws_id = ws_db.workspace_id().to_owned();
            let active_rows = ws_db.with_conn(query_in_flight_attempts)?;

            for row in active_rows {
                match self.recover_single_attempt(&ws_db, &ws_id, &row) {
                    Ok(RecoveredState::Interrupted) => summary.interrupted += 1,
                    Ok(RecoveredState::Cancelled) => summary.cancelled += 1,
                    Ok(RecoveredState::Uncertain) => summary.uncertain += 1,
                    Err(error) => {
                        eprintln!(
                            "Attempt recovery fallback to uncertain for attempt '{}' in workspace '{}': {error}",
                            row.attempt_id, ws_id
                        );
                        let _ = self.mark_attempt_uncertain_db(
                            &ws_db,
                            &ws_id,
                            row.session_id.as_deref(),
                            &row.conversation_id,
                            &row.request_id,
                            &row.attempt_id,
                            &row.provider_instance_id,
                            &row.cwd,
                            row.process_pid,
                            &format!("startup recovery failed: {error}"),
                        );
                        summary.uncertain += 1;
                    }
                }
            }

            // Reconcile orphaned disposable review snapshot directories (and interrupted
            // `.snapshot-*` staging dirs) while keeping any snapshot dir owned by a still-active
            // or `uncertain` review attempt intact and preserving `refs/devcroft/reviews/*`.
            let active_snapshot_rel_paths: HashSet<String> = ws_db
                .with_conn(|conn| {
                    let mut stmt = conn.prepare(
                        "SELECT DISTINCT c.snapshot_rel_path
                         FROM conversations c
                         JOIN work_requests wr ON wr.conversation_id = c.conversation_id
                         JOIN attempts a ON a.request_id = wr.request_id
                         WHERE c.snapshot_rel_path IS NOT NULL
                           AND c.snapshot_rel_path != ''
                           AND a.status IN ('dispatching', 'running', 'background_running', 'waiting_for_input', 'cancelling', 'uncertain')",
                    )?;
                    let rows = stmt
                        .query_map([], |r| r.get::<_, String>(0))?
                        .collect::<Result<HashSet<_>, _>>()?;
                    Ok(rows)
                })
                .unwrap_or_default();
            match reconcile_orphaned_review_snapshots_in_workspace(
                ws_db.workspace_dir(),
                &active_snapshot_rel_paths,
            ) {
                Ok(removed) => summary.cleaned_review_snapshots += removed,
                Err(error) => {
                    eprintln!(
                        "Orphaned review snapshot reconciliation failed in workspace '{ws_id}': {error:#}"
                    );
                }
            }
        }

        self.recover_general_attempts_on_startup(&mut summary)?;
        Ok(summary)
    }

    pub fn live_trace_json_for_conversation(&self, conversation_id: &str) -> String {
        let guard = self.active_attempts.lock().expect("active_attempts lock");
        guard
            .values()
            .find(|rt| rt.conversation_id == conversation_id && !rt.is_settled())
            .map(|rt| rt.live_trace_json())
            .unwrap_or_default()
    }

    pub async fn cancel_queued_work(
        &self,
        req: CancelQueuedWorkRequest,
    ) -> Result<CancelQueuedWorkResponse, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?;
        let request_id = require_text(&req.request_id, "request_id is required")?;
        let ws_id = req.workspace_id.trim();
        if ws_id.is_empty() {
            return self.cancel_queued_general_work(req).await;
        }
        let command_kind = "cancel_queued_work";
        let payload_hash = hash_payload(&json!({
            "workspace_id": ws_id,
            "request_id": request_id,
        }));
        let ws_db = self.workspaces.open(ws_id)?;
        let ((work_request, deduplicated), _) = ws_db.with_tx_post_commit(
            |tx| {
                if lookup_receipt(tx, command_id, command_kind, &payload_hash)?.is_some() {
                    let rec = load_work_request_record(tx, request_id)?;
                    return Ok(((rec, true), Vec::new()));
                }
                let row: Option<(String, String)> = tx
                    .query_row(
                        "SELECT conversation_id, status FROM work_requests WHERE request_id = ?1",
                        params![request_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((conversation_id, status)) = row else {
                    return Err(HostError::NotFound(format!(
                        "work request '{request_id}' was not found"
                    )));
                };
                if status != "queued" {
                    return Err(HostError::FailedPrecondition(format!(
                        "work request '{request_id}' is '{status}', not queued"
                    )));
                }
                let now = now_ms();
                tx.execute(
                    "UPDATE work_requests SET status = 'cancelled', updated_at_ms = ?1 WHERE request_id = ?2",
                    params![now, request_id],
                )?;
                tx.execute(
                    "DELETE FROM timeline_items
                     WHERE conversation_id = ?1
                       AND role = 'user'
                       AND json_extract(metadata_json, '$.request_id') = ?2",
                    params![conversation_id, request_id],
                )?;
                tx.execute(
                    "UPDATE conversations SET revision = revision + 1, updated_at_ms = ?1 WHERE conversation_id = ?2",
                    params![now, conversation_id],
                )?;
                let evt = append_stream_event(
                    tx,
                    &format!("conversation:{conversation_id}"),
                    "work_request_cancelled",
                    &json!({
                        "conversation_id": conversation_id,
                        "request_id": request_id,
                    }),
                )?;
                let rec = load_work_request_record(tx, request_id)?;
                insert_receipt(
                    tx,
                    command_id,
                    command_kind,
                    &payload_hash,
                    &json!({ "request_id": request_id }).to_string(),
                )?;
                Ok(((rec, false), vec![evt]))
            },
            |(_, evts)| {
                for evt in evts {
                    self.events.publish_workspace(ws_id, evt.clone());
                }
                Ok(())
            },
        )?;
        Ok(CancelQueuedWorkResponse {
            work_request: Some(work_request),
            deduplicated,
        })
    }

    pub async fn enqueue_work(
        self: &Arc<Self>,
        req: EnqueueWorkRequest,
    ) -> Result<EnqueueWorkResponse, HostError> {
        self.enqueue_workspace_work(req, None).await
    }

    pub async fn create_session(
        self: &Arc<Self>,
        req: CreateSessionRequest,
    ) -> Result<Session, HostError> {
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let command_id = require_text(&req.command_id, "command_id is required")?;
        let key = hash_payload(&json!([workspace_id, command_id]));
        let session_id = format!("ses-{}", &key[..24]);
        let conversation_id = format!("conv-{}", &key[..24]);
        let title = if req.title.trim().is_empty() {
            let prompt = require_text(&req.initial_prompt, "initial_prompt is required")?;
            session_prompt_title(prompt)
        } else {
            req.title.trim().to_owned()
        };
        self.enqueue_workspace_work(
            EnqueueWorkRequest {
                command_id: command_id.to_owned(),
                workspace_id: workspace_id.to_owned(),
                conversation_id,
                provider_instance_id: req.provider_instance_id,
                model: req.model,
                effort: req.effort,
                prompt: req.initial_prompt,
                options_json: req.options_json,
                anchors_json: req.anchors_json,
                ..Default::default()
            },
            Some((
                &session_id,
                &title,
                &req.task_ids,
                !req.title.trim().is_empty(),
            )),
        )
        .await?;
        self.workspace_manager.get_session(&GetSessionRequest {
            workspace_id: workspace_id.to_owned(),
            session_id,
        })
    }

    async fn enqueue_workspace_work(
        self: &Arc<Self>,
        req: EnqueueWorkRequest,
        new_session: Option<(&str, &str, &[String], bool)>,
    ) -> Result<EnqueueWorkResponse, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?.to_owned();
        let conversation_id =
            require_text(&req.conversation_id, "conversation_id is required")?.to_owned();
        let requested_prompt = require_text(&req.prompt, "prompt is required")?;
        let ws_id = req.workspace_id.trim().to_owned();
        if ws_id.is_empty() {
            return self.enqueue_general_work(req).await;
        }
        let command_kind = if new_session.is_some() {
            "create_session"
        } else {
            "enqueue_work"
        };

        let options_json = validate_json_object(&req.options_json, "options_json")?;
        let mut anchors = parse_message_anchors(&req.anchors_json)?;
        let raw_anchors_json = serde_json::to_string(&anchors)?;
        let requested_pi_id = req.provider_instance_id.trim().to_owned();
        let requested_model = req.model.trim().to_owned();
        let requested_effort = req.effort.trim().to_owned();

        let payload_hash = hash_payload(&json!({
            "workspace_id": ws_id,
            "new_session": new_session,
            "profile_id": req.profile_id.trim(),
            "conversation_id": conversation_id,
            "provider_instance_id": requested_pi_id,
            "model": requested_model,
            "effort": requested_effort,
            "options_json": options_json,
            "prompt": requested_prompt,
            "target_repos": req.target_repos,
            "anchors_json": raw_anchors_json,
            "expected_revision": req.expected_revision,
        }));

        let ws_db = self.workspaces.open(&ws_id)?;

        // Fast-path idempotent receipt check.
        if let Some(receipt_json) = ws_db
            .with_conn(|conn| lookup_receipt(conn, &command_id, command_kind, &payload_hash))?
        {
            return load_enqueue_receipt_response(&ws_db, &receipt_json);
        }

        // Copy attached local files/images into workspace-owned storage so queued/retried turns
        // remain self-contained even if the original file is moved or deleted. Dropped copies are
        // cleaned up automatically if validation or the transaction fails.
        let staged_attachments =
            materialize_file_attachments(&ws_db.workspace_dir().join("attachments"), &mut anchors)?;
        let anchors_json = serde_json::to_string(&anchors)?;

        // Load workspace profile & routing defaults before opening the workspace write tx
        // (respecting lock order: host.db before workspace.db).
        let (profile_id, routing_rules_json) = ws_db.with_conn(|conn| {
            conn.query_row(
                "SELECT profile_id, routing_rules_json FROM workspace_meta LIMIT 1",
                [],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?
            .ok_or_else(|| HostError::NotFound(format!("workspace '{ws_id}' metadata missing")))
        })?;
        let profile = self.profiles.get(&profile_id)?;
        let routing_defaults = RoutingDefaults::parse(&routing_rules_json).unwrap_or_default();

        let ((request_id, user_item_id, conversation_revision, deduplicated, session_id), _) =
            ws_db.with_tx_post_commit(
                |tx| {
                    if let Some(receipt_json) =
                        lookup_receipt(tx, &command_id, command_kind, &payload_hash)?
                    {
                        let parsed: Value = serde_json::from_str(&receipt_json)?;
                        let req_id = parsed
                            .get("request_id")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned();
                        let item_id = parsed
                            .get("user_item_id")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned();
                        let rev = parsed
                            .get("conversation_revision")
                            .and_then(Value::as_i64)
                            .unwrap_or(0);
                        return Ok(((req_id, item_id, rev, true, None), Vec::new()));
                    }

                    if let Some((session_id, title, task_ids, manual)) = new_session {
                        let now = now_ms();
                        let rel_path = format!("sessions/{session_id}");
                        tx.execute(
                            "INSERT INTO sessions (session_id, title, session_rel_path, created_at_ms, updated_at_ms, title_manually_set)
                             VALUES (?1, ?2, ?3, ?4, ?4, ?5)",
                            params![session_id, title, rel_path, now, manual],
                        )?;
                        tx.execute(
                            "INSERT INTO conversations (conversation_id, kind, session_id, title, created_at_ms, updated_at_ms)
                             VALUES (?1, 'session_main', ?2, ?3, ?4, ?4)",
                            params![conversation_id, session_id, title, now],
                        )?;
                        for task_id in task_ids {
                            crate::tasks::link_session_task_in_tx(tx, session_id, task_id, now)?;
                        }
                    }

                    let conv_row: Option<(String, Option<String>, String, i64, String, Option<String>)> = tx
                        .query_row(
                            "SELECT kind, session_id, provider_instance_id, revision,
                                    pinned_refs_json, snapshot_rel_path
                             FROM conversations
                             WHERE conversation_id = ?1",
                            params![conversation_id],
                            |row| {
                                Ok((
                                    row.get(0)?,
                                    row.get(1)?,
                                    row.get(2)?,
                                    row.get(3)?,
                                    row.get(4)?,
                                    row.get(5)?,
                                ))
                            },
                        )
                        .optional()?;
                    let Some((
                        conv_kind,
                        session_id,
                        pinned_pi_id,
                        current_revision,
                        pinned_refs_json,
                        snapshot_rel_path,
                    )) = conv_row
                    else {
                        return Err(HostError::NotFound(format!(
                            "conversation '{conversation_id}' was not found"
                        )));
                    };

                    if req.expected_revision > 0 && current_revision != req.expected_revision {
                        return Err(HostError::FailedPrecondition(format!(
                            "conversation revision mismatch: expected {}, actual {}",
                            req.expected_revision, current_revision
                        )));
                    }

                    match conv_kind.as_str() {
                        "session_main" | "session_child" | "session_review"
                        | "pr_review" => {}
                        other => {
                            return Err(HostError::InvalidArgument(format!(
                                "unsupported conversation kind '{other}'"
                            )));
                        }
                    }

                    // Validate session cleanup phase and normalize target_repos.
                    let normalized_target_repos = if let Some(tid) = session_id.as_deref() {
                        let cleanup_phase: Option<String> = tx
                            .query_row(
                                "SELECT cleanup_phase FROM sessions WHERE session_id = ?1",
                                params![tid],
                                |row| row.get(0),
                            )
                            .optional()?;
                        match cleanup_phase.as_deref() {
                            Some("active") => {}
                            Some(other) => {
                                return Err(HostError::FailedPrecondition(format!(
                                    "cannot enqueue work for session '{tid}' while cleanup_phase is '{other}'"
                                )));
                            }
                            None => {
                                return Err(HostError::NotFound(format!(
                                    "session '{tid}' was not found"
                                )));
                            }
                        }

                        if conv_kind == "session_review" {
                            if !req.target_repos.is_empty() {
                                return Err(HostError::InvalidArgument(
                                    "session_review conversations run in a pinned disposable snapshot and do not accept target_repos"
                                        .to_owned(),
                                ));
                            }
                            let manifest = parse_pinned_review_manifest(&pinned_refs_json)?;
                            if manifest.is_empty()
                                || snapshot_rel_path
                                    .as_deref()
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                    .is_none()
                            {
                                return Err(HostError::FailedPrecondition(
                                    "session_review conversation has no pinned snapshot manifest; start reviews via StartReview"
                                        .to_owned(),
                                ));
                            }
                            Vec::new()
                        } else {
                            let session_repos = load_session_repos_conn(tx, tid)?;
                            let normalized = resolve_target_repos(&session_repos, &req.target_repos)?;
                            let repos_to_check = session_repos
                                .iter()
                                .filter(|repo| normalized.contains(&repo.repo_name));
                            for repo in repos_to_check {
                                if repo.checkout_phase == "failed" {
                                    return Err(HostError::FailedPrecondition(format!(
                                        "session repository '{}' checkout failed; retry checkouts before running",
                                        repo.repo_name
                                    )));
                                }
                            }
                            normalized
                        }
                    } else {
                        if !req.target_repos.is_empty() {
                            return Err(HostError::InvalidArgument(
                                "target_repos is only valid for session conversations".to_owned(),
                            ));
                        }
                        Vec::new()
                    };

                    // Resolve the provider instance for this turn: an explicit request switches
                    // providers in-place (with context handoff on the new session); otherwise
                    // stay on the conversation's current provider.
                    let conv_kind_ctx = db_kind_to_context(&conv_kind);
                    let first_repo = normalized_target_repos.first().map(String::as_str);
                    let routing_ov = routing_defaults.resolve_for(conv_kind_ctx, first_repo);

                    let resolved_instance = resolve_conversation_provider_instance(
                        &profile,
                        &pinned_pi_id,
                        &requested_pi_id,
                        &routing_ov,
                    )?;
                    let driver = provider_kind_to_driver(resolved_instance.provider)?;
                    if !execution_supported(driver) {
                        return Err(HostError::Unimplemented(format!(
                            "provider '{}' execution is unavailable on this host",
                            driver.as_str()
                        )));
                    }
                    validate_provider_attachments(driver, requested_prompt, &anchors)?;

                    let resolved_model = if !requested_model.is_empty() {
                        requested_model.clone()
                    } else if let Some(m) = routing_ov
                        .model
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        m.to_owned()
                    } else if !resolved_instance.default_model.trim().is_empty() {
                        resolved_instance.default_model.trim().to_owned()
                    } else {
                        String::new()
                    };
                    let resolved_effort = if !requested_effort.is_empty() {
                        requested_effort.clone()
                    } else if let Some(e) = routing_ov
                        .effort
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        e.to_owned()
                    } else {
                        resolved_instance.default_effort.trim().to_owned()
                    };
                    self.profiles.validate_model_override(
                        resolved_instance,
                        &requested_model,
                        &resolved_model,
                        &requested_effort,
                    )?;

                    let now = now_ms();
                    let prompt = requested_prompt;
                    if let Some(session_id) = session_id.as_deref() {
                        tx.execute(
                            "UPDATE sessions SET updated_at_ms = ?1 WHERE session_id = ?2",
                            params![now, session_id],
                        )?;
                    }
                    let new_revision = current_revision + 1;
                    let request_id = format!("req-{}", Uuid::new_v4());
                    let user_item_id = format!("item-{}", Uuid::new_v4());
                    let target_repos_json = serde_json::to_string(&normalized_target_repos)?;

                    for anchor in &anchors {
                        validate_artifact_anchor(&ws_db, tx, anchor)?;
                        if let Some(session_id) = session_id.as_deref()
                            && let MessageAnchor::Artifact { artifact_id, .. } = anchor
                        {
                            link_session_artifact_in_tx(
                                tx,
                                session_id,
                                artifact_id,
                                SessionArtifactRelation::Consumed,
                                now,
                            )?;
                        }
                    }

                    tx.execute(
                        "UPDATE conversations
                         SET provider_instance_id = ?1, revision = ?2, updated_at_ms = ?3
                         WHERE conversation_id = ?4",
                        params![
                            resolved_instance.provider_instance_id,
                            new_revision,
                            now,
                            conversation_id
                        ],
                    )?;

                    tx.execute(
                        "INSERT INTO work_requests (
                             request_id, command_id, conversation_id, source_kind,
                             provider_instance_id, model, effort, options_json,
                             target_repos_json, anchors_json, prompt, wake_depth,
                             status, created_at_ms, updated_at_ms
                         ) VALUES (?1, ?2, ?3, 'user', ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0, 'queued', ?11, ?11)",
                        params![
                            request_id,
                            command_id,
                            conversation_id,
                            resolved_instance.provider_instance_id,
                            resolved_model,
                            resolved_effort,
                            options_json,
                            target_repos_json,
                            anchors_json,
                            prompt,
                            now
                        ],
                    )?;

                    let mut evts = Vec::new();
                    if let Some((session_id, title, _, _)) = new_session {
                        evts.push(append_stream_event(
                            tx,
                            &format!("workspace:{ws_id}"),
                            "session_created",
                            &json!({ "session_id": session_id, "title": title, "conversation_id": conversation_id }),
                        )?);
                    }
                    let previous_pi_id = pinned_pi_id.trim();
                    if !previous_pi_id.is_empty()
                        && previous_pi_id != resolved_instance.provider_instance_id
                    {
                        let old_label = profile
                            .provider_instances
                            .iter()
                            .find(|pi| pi.provider_instance_id == previous_pi_id)
                            .map(|pi| pi.display_name.as_str())
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or(previous_pi_id);
                        let new_label = if resolved_instance.display_name.trim().is_empty() {
                            resolved_instance.provider_instance_id.as_str()
                        } else {
                            resolved_instance.display_name.as_str()
                        };
                        let switch_item_id = format!("item-{}", Uuid::new_v4());
                        let switch_seq: i64 = tx.query_row(
                            "SELECT COALESCE(MAX(item_seq), 0) + 1
                             FROM timeline_items
                             WHERE conversation_id = ?1",
                            params![conversation_id],
                            |row| row.get(0),
                        )?;
                        tx.execute(
                            "INSERT INTO timeline_items (
                                 item_id, conversation_id, item_seq, role, kind, content,
                                 anchors_json, attempt_id, metadata_json, created_at_ms
                             ) VALUES (?1, ?2, ?3, 'system', 'provider_switched', ?4, '[]', NULL, ?5, ?6)",
                            params![
                                switch_item_id,
                                conversation_id,
                                switch_seq,
                                format!("Switched provider from {old_label} to {new_label}"),
                                json!({
                                    "from_provider_instance_id": previous_pi_id,
                                    "to_provider_instance_id": resolved_instance.provider_instance_id,
                                })
                                .to_string(),
                                now
                            ],
                        )?;
                        evts.push(append_stream_event(
                            tx,
                            &format!("conversation:{conversation_id}"),
                            "timeline_item_added",
                            &json!({
                                "conversation_id": conversation_id,
                                "item_id": switch_item_id,
                                "item_seq": switch_seq,
                                "role": "system",
                                "kind": "provider_switched",
                            }),
                        )?);
                    }

                    let next_item_seq: i64 = tx.query_row(
                        "SELECT COALESCE(MAX(item_seq), 0) + 1
                         FROM timeline_items
                         WHERE conversation_id = ?1",
                        params![conversation_id],
                        |row| row.get(0),
                    )?;

                    tx.execute(
                        "INSERT INTO timeline_items (
                             item_id, conversation_id, item_seq, role, kind, content,
                             anchors_json, attempt_id, metadata_json, created_at_ms
                         ) VALUES (?1, ?2, ?3, 'user', 'message', ?4, ?5, NULL, ?6, ?7)",
                        params![
                            user_item_id,
                            conversation_id,
                            next_item_seq,
                            prompt,
                            anchors_json,
                            json!({ "request_id": request_id }).to_string(),
                            now
                        ],
                    )?;

                    evts.push(append_stream_event(
                        tx,
                        &format!("conversation:{conversation_id}"),
                        "timeline_item_added",
                        &json!({
                            "conversation_id": conversation_id,
                            "item_id": user_item_id,
                            "item_seq": next_item_seq,
                            "role": "user",
                            "kind": "message",
                        }),
                    )?);
                    evts.push(append_stream_event(
                        tx,
                        &format!("conversation:{conversation_id}"),
                        "work_enqueued",
                        &json!({
                            "conversation_id": conversation_id,
                            "request_id": request_id,
                            "status": "queued",
                            "target_repos": normalized_target_repos,
                            "revision": new_revision,
                        }),
                    )?);

                    if let Some((session_id, _, _, _)) = new_session {
                        std::fs::create_dir_all(ws_db.workspace_dir().join("sessions").join(session_id).join("repos"))?;
                    }
                    insert_receipt(
                        tx,
                        &command_id,
                        command_kind,
                        &payload_hash,
                        &json!({
                            "request_id": request_id,
                            "user_item_id": user_item_id,
                            "conversation_revision": new_revision,
                        })
                        .to_string(),
                    )?;

                    Ok((
                        (request_id, user_item_id, new_revision, false, session_id),
                        evts,
                    ))
                },
                |(_, evts)| {
                    for evt in evts {
                        self.events.publish_workspace(&ws_id, evt.clone());
                    }
                    Ok(())
                },
            )?;

        if deduplicated {
            let receipt_json = json!({
                "request_id": request_id,
                "user_item_id": user_item_id,
                "conversation_revision": conversation_revision,
            })
            .to_string();
            return load_enqueue_receipt_response(&ws_db, &receipt_json);
        }
        staged_attachments.commit();

        for source_kind in ["wake_limit_reached", "child_blocker"] {
            let _ =
                self.inbox
                    .resolve_conversation_source_kind(&ws_id, &conversation_id, source_kind);
        }

        // Immediately attempt admission for this conversation (progressing older queued work if
        // present), returning the admitted attempt ONLY when it belongs to this `request_id`.
        let _ = session_id;
        self.notify_live(&conversation_id);
        let admitted_attempt = self
            .try_admit_conversation(&ws_id, &conversation_id)
            .await?
            .filter(|attempt| attempt.request_id == request_id);

        let (work_request, user_item) = ws_db.with_conn(|conn| {
            let wr = load_work_request_record(conn, &request_id)?;
            let item = load_timeline_item_record(conn, &user_item_id)?;
            Ok((wr, item))
        })?;

        Ok(EnqueueWorkResponse {
            work_request: Some(work_request),
            attempt: admitted_attempt,
            user_item: Some(user_item),
            conversation_revision,
            deduplicated: false,
        })
    }

    pub async fn cancel_attempt(
        self: &Arc<Self>,
        req: CancelAttemptRequest,
    ) -> Result<CancelAttemptResponse, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?.to_owned();
        let attempt_id = require_text(&req.attempt_id, "attempt_id is required")?.to_owned();
        let ws_id = req.workspace_id.trim().to_owned();
        if ws_id.is_empty() {
            return self.cancel_general_attempt(req).await;
        }

        let payload_hash = hash_payload(&json!({
            "workspace_id": ws_id,
            "profile_id": req.profile_id.trim(),
            "attempt_id": attempt_id,
        }));
        let ws_db = self.workspaces.open(&ws_id)?;

        if ws_db
            .with_conn(|conn| lookup_receipt(conn, &command_id, "cancel_attempt", &payload_hash))?
            .is_some()
        {
            let attempt = ws_db.with_conn(|conn| load_attempt_record(conn, &attempt_id))?;
            return Ok(CancelAttemptResponse {
                attempt: Some(attempt),
                deduplicated: true,
            });
        }

        let pre_tx_pid = self
            .active_attempts
            .lock()
            .expect("active_attempts lock")
            .get(&attempt_id)
            .and_then(|rt| rt.process_info());

        if let Some(hook) = self.test_hooks().and_then(|h| h.before_cancel_tx.clone()) {
            hook(&attempt_id);
        }

        let ((attempt, conversation_id_opt, should_signal, deduplicated), _) = ws_db
            .with_tx_post_commit(
                |tx| {
                    if lookup_receipt(tx, &command_id, "cancel_attempt", &payload_hash)?.is_some() {
                        let att = load_attempt_record(tx, &attempt_id)?;
                        return Ok(((att, None, false, true), None));
                    }

                    let row: Option<(String, String, Option<i64>, Option<i64>)> = tx
                        .query_row(
                            "SELECT a.status, wr.conversation_id, a.process_pid, a.process_start_ms
                             FROM attempts a
                             JOIN work_requests wr ON wr.request_id = a.request_id
                             WHERE a.attempt_id = ?1",
                            params![attempt_id],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                        )
                        .optional()?;
                    let Some((status, conversation_id, db_pid, db_start_ms)) = row else {
                        return Err(HostError::NotFound(format!(
                            "attempt '{attempt_id}' was not found"
                        )));
                    };

                    match status.as_str() {
                        "dispatching" | "running" | "background_running" | "waiting_for_input" => {
                            let pid = db_pid.or_else(|| pre_tx_pid.map(|(p, _)| p as i64));
                            let start_ms = db_start_ms.or_else(|| pre_tx_pid.map(|(_, s)| s));
                            tx.execute(
                                "UPDATE attempts
                                 SET status = 'cancelling',
                                     process_pid = COALESCE(process_pid, ?1),
                                     process_start_ms = COALESCE(process_start_ms, ?2)
                                 WHERE attempt_id = ?3",
                                params![pid, start_ms, attempt_id],
                            )?;
                            let evt = append_stream_event(
                                tx,
                                &format!("conversation:{conversation_id}"),
                                "attempt_cancelling",
                                &json!({
                                    "conversation_id": conversation_id,
                                    "attempt_id": attempt_id,
                                    "process_pid": pid.unwrap_or(0),
                                    "process_start_ms": start_ms.unwrap_or(0),
                                }),
                            )?;
                            insert_receipt(
                                tx,
                                &command_id,
                                "cancel_attempt",
                                &payload_hash,
                                &json!({ "attempt_id": attempt_id }).to_string(),
                            )?;
                            let att = load_attempt_record(tx, &attempt_id)?;
                            Ok(((att, Some(conversation_id), true, false), Some(evt)))
                        }
                        "cancelling" | "cancelled" => {
                            insert_receipt(
                                tx,
                                &command_id,
                                "cancel_attempt",
                                &payload_hash,
                                &json!({ "attempt_id": attempt_id }).to_string(),
                            )?;
                            let att = load_attempt_record(tx, &attempt_id)?;
                            Ok((
                                (att, Some(conversation_id), status == "cancelling", false),
                                None,
                            ))
                        }
                        other => Err(HostError::FailedPrecondition(format!(
                            "attempt '{attempt_id}' is already in terminal state '{other}'"
                        ))),
                    }
                },
                |(_, evt)| {
                    if let Some(evt) = evt {
                        self.events.publish_workspace(&ws_id, evt.clone());
                    }
                    Ok(())
                },
            )?;

        // Signal cancel and immediately fence MCP (recording the attempt ID in `fenced_attempts`
        // even if token registration has not happened yet) so a cancelling attempt can never mint
        // a fresh MCP token or start new host MCP mutations while shutting down.
        if should_signal {
            let live_runtime = self
                .active_attempts
                .lock()
                .expect("active_attempts lock")
                .get(&attempt_id)
                .cloned();
            if let Some(rt) = &live_runtime {
                rt.request_cancel();
            }
            if let Some(conv_id) = conversation_id_opt.as_deref() {
                self.mcp
                    .fence_attempt_immediate(conv_id, &attempt_id, false);
            }
            if let Some(rt) = live_runtime {
                self.ensure_cancel_watchdog(rt);
            }
        }

        Ok(CancelAttemptResponse {
            attempt: Some(attempt),
            deduplicated,
        })
    }

    pub async fn retry_attempt(
        self: &Arc<Self>,
        req: RetryAttemptRequest,
    ) -> Result<RetryAttemptResponse, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?.to_owned();
        let request_id = require_text(&req.request_id, "request_id is required")?.to_owned();
        let ws_id = req.workspace_id.trim().to_owned();
        if ws_id.is_empty() {
            return self.retry_general_attempt(req).await;
        }

        let payload_hash = hash_payload(&json!({
            "workspace_id": ws_id,
            "profile_id": req.profile_id.trim(),
            "request_id": request_id,
        }));
        let ws_db = self.workspaces.open(&ws_id)?;

        if let Some(receipt_json) = ws_db
            .with_conn(|conn| lookup_receipt(conn, &command_id, "retry_attempt", &payload_hash))?
        {
            return load_retry_receipt_response(&ws_db, &receipt_json);
        }

        let ((conversation_id, prior_max_attempt_no, retried_delegation_id, deduplicated), _) =
            ws_db.with_tx_post_commit(
                |tx| {
                    if let Some(receipt_json) =
                        lookup_receipt(tx, &command_id, "retry_attempt", &payload_hash)?
                    {
                        let parsed: Value = serde_json::from_str(&receipt_json)?;
                        let prior = parsed
                            .get("prior_max_attempt_no")
                            .and_then(Value::as_i64)
                            .unwrap_or(0);
                        return Ok(((String::new(), prior, None, true), Vec::new()));
                    }

                    let row: Option<(String, String, Option<String>)> = tx
                        .query_row(
                            "SELECT wr.conversation_id, wr.status, c.session_id
                             FROM work_requests wr
                             JOIN conversations c ON c.conversation_id = wr.conversation_id
                             WHERE wr.request_id = ?1",
                            params![request_id],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()?;
                    let Some((conversation_id, status, session_id)) = row else {
                        return Err(HostError::NotFound(format!(
                            "work request '{request_id}' was not found"
                        )));
                    };

                    match status.as_str() {
                        "failed" | "cancelled" | "interrupted" => {}
                        "completed" => {
                            // A delegated child that called `report_blocker` and then ended its
                            // turn normally leaves `work_requests.status = 'completed'` while
                            // `delegations.status = 'blocked'`. Allow retrying that exact request
                            // so the developer can reactivate the delegation and clear its blocker.
                            let has_blocked_delegation: Option<i64> = tx
                                .query_row(
                                    "SELECT 1 FROM delegations
                                     WHERE child_request_id = ?1 AND status = 'blocked'
                                     LIMIT 1",
                                    params![request_id],
                                    |r| r.get(0),
                                )
                                .optional()?;
                            if has_blocked_delegation.is_none() {
                                return Err(HostError::FailedPrecondition(format!(
                                    "work request '{request_id}' in status 'completed' cannot be retried"
                                )));
                            }
                        }
                        "uncertain" => {
                            return Err(HostError::FailedPrecondition(format!(
                                "work request '{request_id}' is uncertain; call ResolveUncertainAttempt before retrying"
                            )));
                        }
                        other => {
                            return Err(HostError::FailedPrecondition(format!(
                                "work request '{request_id}' in status '{other}' cannot be retried"
                            )));
                        }
                    }

                    if let Some(tid) = session_id.as_deref() {
                        let phase: Option<String> = tx
                            .query_row(
                                "SELECT cleanup_phase FROM sessions WHERE session_id = ?1",
                                params![tid],
                                |r| r.get(0),
                            )
                            .optional()?;
                        if phase.as_deref() != Some("active") {
                            return Err(HostError::FailedPrecondition(format!(
                                "cannot retry work request while session '{tid}' cleanup_phase is '{}'",
                                phase.as_deref().unwrap_or("missing")
                            )));
                        }
                    }

                    let active_attempt: Option<String> = tx
                        .query_row(
                            "SELECT attempt_id FROM attempts
                             WHERE request_id = ?1
                               AND status IN ('dispatching', 'running', 'background_running', 'waiting_for_input', 'cancelling', 'uncertain')
                             LIMIT 1",
                            params![request_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if let Some(att_id) = active_attempt {
                        return Err(HostError::FailedPrecondition(format!(
                            "work request '{request_id}' still has active or uncertain attempt '{att_id}'"
                        )));
                    }

                    let prior_max_attempt_no: i64 = tx.query_row(
                        "SELECT COALESCE(MAX(attempt_no), 0) FROM attempts WHERE request_id = ?1",
                        params![request_id],
                        |r| r.get(0),
                    )?;

                    let now = now_ms();
                    tx.execute(
                        "UPDATE work_requests
                         SET status = 'queued', updated_at_ms = ?1
                         WHERE request_id = ?2",
                        params![now, request_id],
                    )?;

                    // Look up any linked delegation before updating so manual retries suppress
                    // stale batch auto-wakes and resolve old
                    // blocker/failure Inbox notices.
                    let linked_del: Option<(String, String, String, String)> = tx
                        .query_row(
                            "SELECT delegation_id, session_id, parent_conversation_id, batch_id
                             FROM delegations
                             WHERE child_request_id = ?1
                               AND status IN ('failed', 'cancelled', 'blocked')
                             LIMIT 1",
                            params![request_id],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                        )
                        .optional()?;

                    let mut evts = Vec::new();
                    let retried_delegation_id = if let Some((del_id, del_session_id, parent_conv_id, batch_id)) = linked_del {
                        tx.execute(
                            "UPDATE delegations
                             SET status = 'active', settled_at_ms = NULL, wake_parent = 0
                             WHERE delegation_id = ?1",
                            params![del_id],
                        )?;
                        tx.execute(
                            "UPDATE delegations
                             SET wake_parent = 0
                             WHERE session_id = ?1 AND batch_id = ?2",
                            params![del_session_id, batch_id],
                        )?;
                        evts.push(append_stream_event(
                            tx,
                            &format!("conversation:{parent_conv_id}"),
                            "delegation_retried",
                            &json!({
                                "delegation_id": del_id,
                                "session_id": del_session_id,
                                "batch_id": batch_id,
                                "child_conversation_id": conversation_id,
                                "child_request_id": request_id,
                            }),
                        )?);
                        Some(del_id)
                    } else {
                        None
                    };

                    evts.push(append_stream_event(
                        tx,
                        &format!("conversation:{conversation_id}"),
                        "work_request_retried",
                        &json!({
                            "conversation_id": conversation_id,
                            "request_id": request_id,
                            "prior_max_attempt_no": prior_max_attempt_no,
                        }),
                    )?);
                    insert_receipt(
                        tx,
                        &command_id,
                        "retry_attempt",
                        &payload_hash,
                        &json!({
                            "request_id": request_id,
                            "prior_max_attempt_no": prior_max_attempt_no,
                        })
                        .to_string(),
                    )?;

                    Ok((
                        (
                            conversation_id,
                            prior_max_attempt_no,
                            retried_delegation_id,
                            false,
                        ),
                        evts,
                    ))
                },
                |(_, evts)| {
                    for evt in evts {
                        self.events.publish_workspace(&ws_id, evt.clone());
                    }
                    Ok(())
                },
            )?;

        if deduplicated {
            let receipt_json = json!({
                "request_id": request_id,
                "prior_max_attempt_no": prior_max_attempt_no,
            })
            .to_string();
            return load_retry_receipt_response(&ws_db, &receipt_json);
        }

        if let Some(del_id) = retried_delegation_id {
            let _ = self
                .inbox
                .resolve_live_source(&ws_id, "delegation_blocker", &del_id);
            let _ = self
                .inbox
                .resolve_live_source(&ws_id, "delegation_failed", &del_id);
        }

        let admitted = self
            .try_admit_conversation(&ws_id, &conversation_id)
            .await?;
        let work_request = ws_db.with_conn(|conn| load_work_request_record(conn, &request_id))?;
        let attempt = admitted.filter(|a| a.request_id == request_id);

        Ok(RetryAttemptResponse {
            work_request: Some(work_request),
            attempt,
            deduplicated: false,
        })
    }

    pub async fn resolve_uncertain_attempt(
        self: &Arc<Self>,
        req: ResolveUncertainAttemptRequest,
    ) -> Result<ResolveUncertainAttemptResponse, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?.to_owned();
        let attempt_id = require_text(&req.attempt_id, "attempt_id is required")?.to_owned();
        let ws_id = req.workspace_id.trim().to_owned();
        if ws_id.is_empty() {
            return self.resolve_uncertain_general_attempt(req).await;
        }
        let target_status = parse_uncertain_resolution(&req.resolution)?;
        let note = req.note.trim().to_owned();

        let payload_hash = hash_payload(&json!({
            "workspace_id": ws_id,
            "profile_id": req.profile_id.trim(),
            "attempt_id": attempt_id,
            "resolution": target_status,
            "note": note,
        }));
        let ws_db = self.workspaces.open(&ws_id)?;

        if let Some(receipt_json) = ws_db.with_conn(|conn| {
            lookup_receipt(
                conn,
                &command_id,
                "resolve_uncertain_attempt",
                &payload_hash,
            )
        })? {
            return load_resolve_receipt_response(&ws_db, &receipt_json);
        }

        let info = ws_db.with_conn(|conn| load_attempt_execution_meta(conn, &attempt_id))?;
        if info.status != "uncertain" {
            return Err(HostError::FailedPrecondition(format!(
                "attempt '{attempt_id}' is in status '{}', not 'uncertain'",
                info.status
            )));
        }

        // Gate live-host resolution on in-process dispatch/runtime ownership: if a runtime is
        // still registered in `active_attempts` (e.g., dispatch has started, handle installation
        // is still pending, or the provider has not yet emitted a terminal stop), signal
        // force_kill and require stop confirmation before releasing repository write locks.
        let live_rt = self
            .active_attempts
            .lock()
            .expect("active_attempts lock")
            .get(&attempt_id)
            .cloned();
        let mut live_pid_from_rt: Option<(u32, i64)> = None;
        if let Some(rt) = live_rt {
            rt.request_force_kill();
            let wait_ms = std::env::var("DEVCROFT_NEXT_RESOLVE_WAIT_MS")
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
                .filter(|&v| v > 0)
                .unwrap_or(500);
            if !rt
                .wait_provider_stopped(Duration::from_millis(wait_ms))
                .await
            {
                return Err(HostError::FailedPrecondition(format!(
                    "in-process provider for uncertain attempt '{attempt_id}' is still active or completing dispatch; wait for stop confirmation before releasing write locks"
                )));
            }
            live_pid_from_rt = rt.process_info();
        }

        // Re-check persisted PID if `info.process_pid` was empty (the live dispatcher may have
        // persisted it while stopping) and confirm any external OS process group is dead before
        // releasing repository write locks.
        let (effective_pid, effective_start_ms) = if info.process_pid.filter(|&p| p > 0).is_some() {
            (info.process_pid, info.process_start_ms)
        } else {
            let refreshed = ws_db.with_conn(|conn| {
                conn.query_row(
                    "SELECT process_pid, process_start_ms FROM attempts WHERE attempt_id = ?1",
                    params![attempt_id],
                    |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, Option<i64>>(1)?)),
                )
                .optional()
                .map_err(Into::into)
            })?;
            match refreshed {
                Some((Some(p), start_ms)) if p > 0 => (Some(p), start_ms),
                _ => match live_pid_from_rt {
                    Some((p, start_ms)) if p > 0 => (Some(p as i64), Some(start_ms)),
                    _ => (None, None),
                },
            }
        };

        if let Some(pid) = effective_pid.filter(|&p| p > 0) {
            let pid_u32 = pid as u32;
            let start_ms = effective_start_ms;
            let still_alive = tokio::task::spawn_blocking(move || {
                if !is_attempt_process_still_alive(pid_u32, start_ms) {
                    return false;
                }
                let _ = terminate_process_group(pid_u32, Duration::from_secs(2));
                is_attempt_process_still_alive(pid_u32, start_ms)
            })
            .await
            .map_err(|err| HostError::Internal(anyhow::anyhow!("process check worker: {err}")))?;
            if still_alive {
                return Err(HostError::FailedPrecondition(format!(
                    "process {pid} for uncertain attempt '{attempt_id}' is still alive; stop it before releasing write locks"
                )));
            }
        }

        let drain_timeout = mcp_drain_timeout();
        if !self
            .mcp
            .fence_and_drain_attempt(&info.conversation_id, &attempt_id, false, drain_timeout)
            .await
        {
            return Err(HostError::FailedPrecondition(format!(
                "in-flight MCP handler for uncertain attempt '{attempt_id}' is still running; wait for it to drain before releasing write locks"
            )));
        }

        let ws_dir = ws_db.workspace_dir().to_path_buf();
        let locked_repo_ids = ws_db.with_conn(|conn| {
            let mut ids: Vec<String> = Vec::new();
            let mut stmt = conn.prepare(
                "SELECT workspace_repo_id FROM session_repos WHERE write_lock_attempt_id = ?1
                 UNION
                 SELECT workspace_repo_id FROM attempt_checkpoints WHERE attempt_id = ?1",
            )?;
            let rows = stmt.query_map(params![attempt_id], |r| r.get::<_, String>(0))?;
            for row in rows {
                ids.push(row?);
            }
            Ok(ids)
        })?;

        let checkout_locks = Arc::clone(&self.checkout_io_locks);
        let ws_db_bg = Arc::clone(&ws_db);
        let events_bg = Arc::clone(&self.events);
        let ws_id_bg = ws_id.clone();
        let attempt_id_bg = attempt_id.clone();
        let command_id_bg = command_id.clone();
        let payload_hash_bg = payload_hash.clone();
        let note_bg = note.clone();
        let session_id_opt = info.session_id.clone();
        let conversation_id = info.conversation_id.clone();
        let request_id = info.request_id.clone();
        let provider_instance_id = info.provider_instance_id.clone();
        let cwd = info.cwd.clone();

        let orchestrator = Arc::clone(self);
        let ws_id_session = ws_id.clone();
        let attempt_id_session = attempt_id.clone();
        let session_id_post = info.session_id.clone();
        let conv_id_post = info.conversation_id.clone();

        // Execute the commit + post-commit cleanup/rescheduling inside a host-owned session so
        // dropping the caller's RPC future never strands scratch cleanup, Inbox resolution, or
        // queued follow-ups after locks are released.
        let handle = tokio::spawn(async move {
            let (attempt_record, released_repos, expired_rr_ids, deduplicated) =
                tokio::task::spawn_blocking(move || -> Result<_, HostError> {
                    let lock_session_id = session_id_opt.as_deref().unwrap_or("");
                    checkout_locks.with_repo_io_locks(&ws_id_bg, lock_session_id, &locked_repo_ids, || {
                        let baselines = ws_db_bg.list_attempt_checkpoints(&attempt_id_bg)?;
                        let mut checkpoint_results = Vec::with_capacity(baselines.len());
                        let mut checkpoint_notes = Vec::new();
                        for cp in &baselines {
                            let repo_path = ws_dir.join(&cp.canonical_rel_path);
                            match finalize_checkpoint_on_disk(
                                &repo_path,
                                &attempt_id_bg,
                                &cp.before_oid,
                                &cp.before_head_oid,
                            ) {
                                Ok(outcome) => {
                                    checkpoint_results.push((cp.clone(), Some(outcome)));
                                }
                                Err(err) => {
                                    checkpoint_notes.push(format!(
                                        "checkpoint reconcile skipped for '{}': {err:#}",
                                        cp.canonical_rel_path
                                    ));
                                    checkpoint_results.push((cp.clone(), None));
                                }
                            }
                        }

                        // For `session_review` uncertain attempts, delete the disposable snapshot
                        // directory BEFORE committing SQLite resolution so a subsequent review
                        // turn cannot race and have its freshly materialized snapshot deleted.
                        let review_snapshot_rel: Option<String> = ws_db_bg
                            .with_conn(|conn| {
                                conn.query_row(
                                    "SELECT snapshot_rel_path FROM conversations
                                     WHERE conversation_id = ?1 AND kind = 'session_review'",
                                    params![conversation_id],
                                    |r| r.get(0),
                                )
                                .optional()
                                .map(Option::flatten)
                                .map_err(HostError::from)
                            })?;
                        if let Some(rel) = review_snapshot_rel
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            remove_review_snapshot_dir(&ws_dir, rel)
                                .map_err(HostError::Internal)?;
                        }

                        let mut refs_to_delete: Vec<(PathBuf, String)> = Vec::new();
                        let ((attempt, released_repos, expired_rr_ids, deduplicated), _) =
                            ws_db_bg.with_tx_post_commit(
                                |tx| {
                                    if let Some(receipt_json) = lookup_receipt(
                                        tx,
                                        &command_id_bg,
                                        "resolve_uncertain_attempt",
                                        &payload_hash_bg,
                                    )? {
                                        let parsed: Value = serde_json::from_str(&receipt_json)?;
                                        let released: Vec<String> = parsed
                                            .get("released_repos")
                                            .and_then(|v| serde_json::from_value(v.clone()).ok())
                                            .unwrap_or_default();
                                        let att = load_attempt_record(tx, &attempt_id_bg)?;
                                        return Ok(((att, released, Vec::new(), true), Vec::new()));
                                    }

                                    let cur_status: Option<String> = tx
                                        .query_row(
                                            "SELECT status FROM attempts WHERE attempt_id = ?1",
                                            params![attempt_id_bg],
                                            |r| r.get(0),
                                        )
                                        .optional()?;
                                    if cur_status.as_deref() != Some("uncertain") {
                                        return Err(HostError::FailedPrecondition(format!(
                                            "attempt '{}' is in status '{}', not 'uncertain'",
                                            attempt_id_bg,
                                            cur_status.as_deref().unwrap_or("missing")
                                        )));
                                    }

                                    for (cp, outcome) in &checkpoint_results {
                                        match outcome {
                                            Some(FinalizedCheckpoint::Changed {
                                                after_ref,
                                                after_oid,
                                                head_oid,
                                            }) => {
                                                tx.execute(
                                                    "UPDATE attempt_checkpoints
                                                     SET after_ref = ?1, after_oid = ?2, head_oid = ?3
                                                     WHERE attempt_id = ?4 AND workspace_repo_id = ?5",
                                                    params![
                                                        after_ref,
                                                        after_oid,
                                                        head_oid,
                                                        attempt_id_bg,
                                                        cp.workspace_repo_id
                                                    ],
                                                )?;
                                            }
                                            Some(FinalizedCheckpoint::Unchanged) => {
                                                tx.execute(
                                                    "DELETE FROM attempt_checkpoints
                                                     WHERE attempt_id = ?1 AND workspace_repo_id = ?2",
                                                    params![attempt_id_bg, cp.workspace_repo_id],
                                                )?;
                                                refs_to_delete.push((
                                                    ws_dir.join(&cp.canonical_rel_path),
                                                    cp.before_ref.clone(),
                                                ));
                                            }
                                            None => {}
                                        }
                                    }

                                    let now = now_ms();
                                    let expired_rr_ids = expire_pending_runtime_requests_in_tx(
                                        tx,
                                        &attempt_id_bg,
                                        "expired",
                                        now,
                                    )?;

                                    let mut released_stmt = tx.prepare(
                                        "SELECT wr.repo_name
                                         FROM session_repos tr
                                         JOIN workspace_repos wr ON wr.workspace_repo_id = tr.workspace_repo_id
                                         WHERE tr.write_lock_attempt_id = ?1
                                         ORDER BY wr.repo_name ASC",
                                    )?;
                                    let released_repos: Vec<String> = released_stmt
                                        .query_map(params![attempt_id_bg], |r| r.get(0))?
                                        .collect::<Result<Vec<_>, _>>()?;
                                    drop(released_stmt);

                                    tx.execute(
                                        "UPDATE session_repos
                                         SET write_lock_attempt_id = NULL, updated_at_ms = ?1
                                         WHERE write_lock_attempt_id = ?2",
                                        params![now, attempt_id_bg],
                                    )?;

                                    let mut summary_parts = Vec::new();
                                    if !note_bg.is_empty() {
                                        summary_parts.push(note_bg.clone());
                                    }
                                    if !checkpoint_notes.is_empty() {
                                        summary_parts.push(checkpoint_notes.join("; "));
                                    }
                                    let summary = if summary_parts.is_empty() {
                                        format!("Resolved uncertain attempt as {target_status}")
                                    } else {
                                        summary_parts.join(" | ")
                                    };

                                    tx.execute(
                                        "UPDATE attempts
                                         SET status = ?1,
                                             summary = CASE WHEN summary = '' THEN ?2 ELSE summary || ' | ' || ?2 END,
                                             completed_at_ms = COALESCE(completed_at_ms, ?3)
                                         WHERE attempt_id = ?4",
                                        params![target_status, summary, now, attempt_id_bg],
                                    )?;
                                    tx.execute(
                                        "UPDATE work_requests
                                         SET status = ?1, updated_at_ms = ?2
                                         WHERE request_id = ?3 AND status != 'completed'",
                                        params![target_status, now, request_id],
                                    )?;

                                    clear_native_session_in_tx(
                                        tx,
                                        &conversation_id,
                                        &provider_instance_id,
                                        &cwd,
                                    )?;

                                    let mut evts = Vec::new();
                                    let resolved_outcome = match target_status {
                                        "completed" => SettlementOutcome::Completed {
                                            final_text: summary.clone(),
                                            progress: String::new(),
                                            steps: Vec::new(),
                                        },
                                        "cancelled" => SettlementOutcome::Cancelled {
                                            partial_text: String::new(),
                                        },
                                        "failed" => SettlementOutcome::Failed {
                                            message: summary.clone(),
                                            partial_text: String::new(),
                                        },
                                        _ => SettlementOutcome::Interrupted {
                                            message: summary.clone(),
                                        },
                                    };
                                    let resolved_checkpoints: Vec<CheckpointStatSummary> =
                                        checkpoint_results
                                            .iter()
                                            .filter_map(|(cp, outcome)| match outcome {
                                                Some(FinalizedCheckpoint::Changed {
                                                    after_oid,
                                                    head_oid,
                                                    ..
                                                }) => {
                                                    let repo_path =
                                                        ws_dir.join(&cp.canonical_rel_path);
                                                    let (added, deleted) =
                                                        compute_repo_diff_commits(
                                                            &repo_path,
                                                            &cp.before_oid,
                                                            after_oid,
                                                            Some(head_oid),
                                                        )
                                                        .map(|d| (d.lines_added, d.lines_deleted))
                                                        .unwrap_or((0, 0));
                                                    Some(CheckpointStatSummary {
                                                        workspace_repo_id: cp
                                                            .workspace_repo_id
                                                            .clone(),
                                                        before_oid: cp.before_oid.clone(),
                                                        after_oid: after_oid.clone(),
                                                        head_oid: head_oid.clone(),
                                                        lines_added: added,
                                                        lines_deleted: deleted,
                                                    })
                                                }
                                                _ => None,
                                            })
                                            .collect();
                                    let _ = settle_delegation_in_tx(
                                        tx,
                                        &ws_id_bg,
                                        session_id_opt.as_deref(),
                                        &conversation_id,
                                        &request_id,
                                        &attempt_id_bg,
                                        &resolved_outcome,
                                        &resolved_checkpoints,
                                        now,
                                        false,
                                        &mut evts,
                                    )?;
                                    evts.push(append_stream_event(
                                        tx,
                                        &format!("conversation:{conversation_id}"),
                                        "attempt_uncertain_resolved",
                                        &json!({
                                            "conversation_id": conversation_id,
                                            "request_id": request_id,
                                            "attempt_id": attempt_id_bg,
                                            "status": target_status,
                                            "released_repos": released_repos,
                                        }),
                                    )?);
                                    if !released_repos.is_empty() {
                                        evts.push(append_stream_event(
                                            tx,
                                            &format!("workspace:{ws_id_bg}"),
                                            "session_repo_locks_changed",
                                            &json!({
                                                "session_id": session_id_opt,
                                                "attempt_id": attempt_id_bg,
                                                "released_repos": released_repos,
                                            }),
                                        )?);
                                    }

                                    insert_receipt(
                                        tx,
                                        &command_id_bg,
                                        "resolve_uncertain_attempt",
                                        &payload_hash_bg,
                                        &json!({
                                            "attempt_id": attempt_id_bg,
                                            "released_repos": released_repos,
                                        })
                                        .to_string(),
                                    )?;

                                    let att = load_attempt_record(tx, &attempt_id_bg)?;
                                    Ok(((att, released_repos, expired_rr_ids, false), evts))
                                },
                                |(_, evts)| {
                                    for evt in evts {
                                        events_bg.publish_workspace(&ws_id_bg, evt.clone());
                                    }
                                    Ok(())
                                },
                            )?;

                        for (repo_path, before_ref) in refs_to_delete {
                            let _ = delete_checkpoint_ref(&repo_path, &before_ref);
                        }

                        Ok((attempt, released_repos, expired_rr_ids, deduplicated))
                    })
                })
                .await
                .map_err(|err| {
                    HostError::Internal(anyhow::anyhow!("resolve uncertain worker: {err}"))
                })??;

            if !deduplicated {
                let _ = orchestrator.inbox.resolve_live_source(
                    &ws_id_session,
                    "uncertain_attempt",
                    &attempt_id_session,
                );
                for rr_id in expired_rr_ids {
                    let _ = orchestrator.inbox.resolve_live_source(
                        &ws_id_session,
                        "runtime_request",
                        &rr_id,
                    );
                }
                if let Some(tid) = session_id_post.as_deref() {
                    orchestrator.schedule_session(&ws_id_session, tid).await;
                } else {
                    let _ = orchestrator
                        .try_admit_conversation(&ws_id_session, &conv_id_post)
                        .await;
                }
            }

            Ok::<_, HostError>(ResolveUncertainAttemptResponse {
                attempt: Some(attempt_record),
                released_repos,
                deduplicated,
            })
        });

        handle.await.map_err(|err| {
            HostError::Internal(anyhow::anyhow!("resolve uncertain session: {err}"))
        })?
    }

    pub async fn answer_request(
        self: &Arc<Self>,
        req: AnswerRequestRequest,
    ) -> Result<AnswerRequestResponse, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?.to_owned();
        let runtime_request_id =
            require_text(&req.runtime_request_id, "runtime_request_id is required")?.to_owned();
        let ws_id = req.workspace_id.trim().to_owned();
        if ws_id.is_empty() {
            return self.answer_general_request(req).await;
        }
        let decision = req.decision.trim().to_owned();
        let answer_json = validate_json_value_or_empty(&req.answer_json, "answer_json")?;
        if decision.is_empty() && answer_json == "{}" {
            return Err(HostError::InvalidArgument(
                "either decision or answer_json is required".to_owned(),
            ));
        }

        let payload_hash = hash_payload(&json!({
            "workspace_id": ws_id,
            "profile_id": req.profile_id.trim(),
            "runtime_request_id": runtime_request_id,
            "decision": decision,
            "answer_json": answer_json,
        }));
        let ws_db = self.workspaces.open(&ws_id)?;

        if ws_db
            .with_conn(|conn| lookup_receipt(conn, &command_id, "answer_request", &payload_hash))?
            .is_some()
        {
            let record =
                ws_db.with_conn(|conn| load_runtime_request_record(conn, &runtime_request_id))?;
            return Ok(AnswerRequestResponse {
                request: Some(record),
                deduplicated: true,
            });
        }

        let (attempt_id, native_request_id) = ws_db.with_conn(|conn| {
            conn.query_row(
                "SELECT attempt_id, native_request_id FROM runtime_requests WHERE runtime_request_id = ?1",
                params![runtime_request_id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?
            .ok_or_else(|| {
                HostError::NotFound(format!("runtime_request '{runtime_request_id}' was not found"))
            })
        })?;

        let runtime = self
            .active_attempts
            .lock()
            .expect("active_attempts lock")
            .get(&attempt_id)
            .cloned()
            .ok_or_else(|| {
                HostError::FailedPrecondition(format!(
                    "attempt '{attempt_id}' is no longer live; cannot deliver answer"
                ))
            })?;

        let ((record, deduplicated), _) = ws_db.with_tx_post_commit(
            |tx| {
                if lookup_receipt(tx, &command_id, "answer_request", &payload_hash)?.is_some() {
                    let rec = load_runtime_request_record(tx, &runtime_request_id)?;
                    return Ok(((rec, true), Vec::new()));
                }

                let row: Option<(String, String, String)> = tx
                    .query_row(
                        "SELECT rr.status, rr.conversation_id, a.status
                         FROM runtime_requests rr
                         JOIN attempts a ON a.attempt_id = rr.attempt_id
                         WHERE rr.runtime_request_id = ?1",
                        params![runtime_request_id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let Some((rr_status, conversation_id, att_status)) = row else {
                    return Err(HostError::NotFound(format!(
                        "runtime_request '{runtime_request_id}' was not found"
                    )));
                };
                if rr_status != "pending" {
                    return Err(HostError::FailedPrecondition(format!(
                        "runtime_request '{runtime_request_id}' is already '{rr_status}'"
                    )));
                }
                if !matches!(
                    att_status.as_str(),
                    "dispatching" | "running" | "waiting_for_input"
                ) {
                    return Err(HostError::FailedPrecondition(format!(
                        "attempt '{attempt_id}' in status '{att_status}' cannot accept answers"
                    )));
                }

                let now = now_ms();
                tx.execute(
                    "UPDATE runtime_requests
                     SET status = 'answered', decision = ?1, answer_json = ?2, resolved_at_ms = ?3
                     WHERE runtime_request_id = ?4",
                    params![decision, answer_json, now, runtime_request_id],
                )?;

                let remaining_pending: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM runtime_requests
                     WHERE attempt_id = ?1 AND status = 'pending'",
                    params![attempt_id],
                    |r| r.get(0),
                )?;
                if remaining_pending == 0 && att_status == "waiting_for_input" {
                    tx.execute(
                        "UPDATE attempts SET status = 'running' WHERE attempt_id = ?1",
                        params![attempt_id],
                    )?;
                }

                let mut evts = Vec::new();
                evts.push(append_stream_event(
                    tx,
                    &format!("conversation:{conversation_id}"),
                    "runtime_request_answered",
                    &json!({
                        "conversation_id": conversation_id,
                        "attempt_id": attempt_id,
                        "runtime_request_id": runtime_request_id,
                        "decision": decision,
                    }),
                )?);
                insert_receipt(
                    tx,
                    &command_id,
                    "answer_request",
                    &payload_hash,
                    &json!({ "runtime_request_id": runtime_request_id }).to_string(),
                )?;
                let rec = load_runtime_request_record(tx, &runtime_request_id)?;
                Ok(((rec, false), evts))
            },
            |(_, evts)| {
                for evt in evts {
                    self.events.publish_workspace(&ws_id, evt.clone());
                }
                Ok(())
            },
        )?;

        if !deduplicated {
            let _ = runtime.answer_request(&native_request_id, &decision, &answer_json);
            let _ = self
                .inbox
                .resolve_live_source(&ws_id, "runtime_request", &runtime_request_id);
        }

        Ok(AnswerRequestResponse {
            request: Some(record),
            deduplicated,
        })
    }

    /// Scans all conversations in `session_id` with queued work requests (oldest-first) and admits
    /// every eligible conversation whose required repos are unlocked.
    pub async fn schedule_session(self: &Arc<Self>, workspace_id: &str, session_id: &str) {
        let Ok(ws_db) = self.workspaces.open(workspace_id) else {
            return;
        };
        let conv_ids: Vec<String> = ws_db
            .with_conn(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT wr.conversation_id
                     FROM work_requests wr
                     JOIN conversations c ON c.conversation_id = wr.conversation_id
                     WHERE c.session_id = ?1 AND wr.status = 'queued'
                     GROUP BY wr.conversation_id
                     ORDER BY MIN(wr.created_at_ms) ASC, MIN(wr.rowid) ASC",
                )?;
                let ids = stmt
                    .query_map(params![session_id], |r| r.get(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(ids)
            })
            .unwrap_or_default();

        for conv_id in conv_ids {
            if let Err(err) = self.try_admit_conversation(workspace_id, &conv_id).await {
                eprintln!(
                    "Orchestrator failed to admit queued work for conversation '{conv_id}': {err}"
                );
            }
        }
    }

    /// Attempts to admit the oldest queued `work_request` for `conversation_id`.
    /// Runs admission through provider launch in a host-owned Tokio session so cancelling/dropping
    /// the caller's RPC future while checkpoint capture or DB admission is in flight can never
    /// orphan a committed `dispatching` attempt or its repository write locks.
    /// Returns `Ok(Some(attempt))` if an attempt was committed and dispatched, or `Ok(None)` if
    /// queued work is blocked by per-conversation serialization, repo write locks, or cleanup.
    pub async fn try_admit_conversation(
        self: &Arc<Self>,
        workspace_id: &str,
        conversation_id: &str,
    ) -> Result<Option<AttemptRecord>, HostError> {
        let orchestrator = Arc::clone(self);
        let ws_id = workspace_id.to_owned();
        let conv_id = conversation_id.to_owned();
        let handle = tokio::spawn(async move {
            let prepared = orchestrator
                .prepare_and_commit_admission(&ws_id, &conv_id)
                .await?;
            let Some(dispatch) = prepared else {
                return Ok(None);
            };
            let attempt_record = dispatch.attempt_record.clone();
            orchestrator.spawn_dispatched_attempt(dispatch).await;
            Ok(Some(attempt_record))
        });
        handle.await.map_err(|err| {
            HostError::Internal(anyhow::anyhow!("admission session panicked: {err}"))
        })?
    }

    async fn prepare_and_commit_admission(
        self: &Arc<Self>,
        workspace_id: &str,
        conversation_id: &str,
    ) -> Result<Option<PreparedDispatch>, HostError> {
        let ws_db = self.workspaces.open(workspace_id)?;

        // Load profile once (lock order: host.db before workspace.db / checkout locks).
        let (profile_id, routing_rules_json, repo_index_md) = ws_db.with_conn(|conn| {
            conn.query_row(
                "SELECT profile_id, routing_rules_json, repo_index_md FROM workspace_meta LIMIT 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?
            .ok_or_else(|| {
                HostError::NotFound(format!("workspace '{workspace_id}' metadata missing"))
            })
        })?;
        let profile = self.profiles.get(&profile_id)?;

        let session_id_opt: Option<String> = ws_db.with_conn(|conn| {
            conn.query_row(
                "SELECT session_id FROM conversations WHERE conversation_id = ?1",
                params![conversation_id],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| {
                HostError::NotFound(format!("conversation '{conversation_id}' was not found"))
            })
        })?;

        let ws_id_owned = workspace_id.to_owned();
        let conv_id_owned = conversation_id.to_owned();
        let data_root = self.workspaces.data_root().to_path_buf();
        let checkout_locks = Arc::clone(&self.checkout_io_locks);
        let events = Arc::clone(&self.events);
        let registry = self.workspaces.clone();
        let admission_hook = self
            .test_hooks()
            .and_then(|h| h.inside_admission_worker.clone());

        tokio::task::spawn_blocking(move || {
            if let Some(hook) = admission_hook {
                hook(&conv_id_owned);
            }
            let _admission = registry.admission.read().unwrap();
            registry.open(&ws_id_owned)?;
            let admit_fn = || {
                admit_conversation_locked(
                    &ws_id_owned,
                    &conv_id_owned,
                    &ws_db,
                    &data_root,
                    &profile,
                    &routing_rules_json,
                    &repo_index_md,
                    &checkout_locks,
                    &events,
                )
            };
            if let Some(tid) = session_id_opt.as_deref() {
                checkout_locks.with_session_layout_lock(&ws_id_owned, tid, admit_fn)
            } else {
                admit_fn()
            }
        })
        .await
        .map_err(|err| HostError::Internal(anyhow::anyhow!("admission worker: {err}")))?
    }

    fn spawn_dispatched_attempt<'a>(
        self: &'a Arc<Self>,
        dispatch: PreparedDispatch,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            let (stopped_tx, _) = watch::channel(false);
            let runtime = Arc::new(ActiveAttemptRuntime {
                queued: Default::default(),
                workspace_id: dispatch.workspace_id.clone(),
                session_id: dispatch.session_id.clone(),
                conversation_id: dispatch.conversation_id.clone(),
                request_id: dispatch.request_id.clone(),
                attempt_id: dispatch.attempt_id.clone(),
                driver: dispatch.driver,
                cancel_grace_ms: dispatch.cancel_grace_ms,
                handle: Mutex::new(None),
                process_pid: Mutex::new(None),
                live_trace: Mutex::new(trace::TurnTrace::new()),
                cancel_requested: AtomicBool::new(false),
                force_kill_requested: AtomicBool::new(false),
                watchdog_started: AtomicBool::new(false),
                settled: AtomicBool::new(false),
                stopped_tx,
            });

            let hooks = self.test_hooks();
            if let Some(hook) = hooks
                .as_ref()
                .and_then(|h| h.before_runtime_registered.clone())
            {
                hook(&dispatch.attempt_id);
            }

            self.active_attempts
                .lock()
                .expect("active_attempts lock")
                .insert(dispatch.attempt_id.clone(), Arc::clone(&runtime));

            if let Some(hook) = hooks
                .as_ref()
                .and_then(|h| h.after_runtime_registered.clone())
            {
                hook(&dispatch.attempt_id);
            }

            // Fast-path check before materializing launch context if CancelAttempt already won.
            let ws_db = match self.workspaces.open(&dispatch.workspace_id) {
                Ok(ws_db) => ws_db,
                Err(err) => {
                    runtime.mark_provider_stopped();
                    self.active_attempts
                        .lock()
                        .expect("active_attempts lock")
                        .remove(&dispatch.attempt_id);
                    if runtime.try_claim_settlement() {
                        eprintln!(
                            "Failed to reopen workspace '{}' for attempt '{}': {err}",
                            dispatch.workspace_id, dispatch.attempt_id
                        );
                    }
                    return;
                }
            };
            let already_cancelling = ws_db
                .with_conn(|conn| {
                    let st: Option<String> = conn
                        .query_row(
                            "SELECT status FROM attempts WHERE attempt_id = ?1",
                            params![dispatch.attempt_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    Ok(st.as_deref() == Some("cancelling"))
                })
                .unwrap_or(false);
            if already_cancelling {
                runtime.mark_provider_stopped();
                self.active_attempts
                    .lock()
                    .expect("active_attempts lock")
                    .remove(&dispatch.attempt_id);
                if runtime.try_claim_settlement() {
                    self.settle_confirmed_attempt(
                        &dispatch,
                        SettlementOutcome::Cancelled {
                            partial_text: String::new(),
                        },
                    )
                    .await;
                }
                return;
            }

            let persistent = live::enabled(dispatch.driver, &dispatch.options_json)
                && dispatch.conversation_kind != "session_review"
                && ws_db
                    .with_conn(|conn| {
                        Ok(conn.query_row(
                            "SELECT source_kind='user' FROM work_requests WHERE request_id=?1",
                            [&dispatch.request_id],
                            |r| r.get::<_, bool>(0),
                        )?)
                    })
                    .unwrap_or(false);
            let mut refresh = None;
            let input = LaunchContextInput {
                conversation_kind: db_kind_to_context(&dispatch.conversation_kind),
                profile_instructions_md: dispatch.profile_instructions_md.clone(),
                profile_skills_dir: dispatch.profile_skills_dir.clone(),
                workspace_dir: Some(dispatch.workspace_dir.clone()),
                workspace_routing_rules_json: dispatch.routing_rules_json.clone(),
                repo_index_md: dispatch.repo_index_md.clone(),
                workspace_repos_root: Some(dispatch.workspace_dir.join("repos")),
                session_repos_root: dispatch.session_repos_root.clone(),
                checked_out_repos: dispatch
                    .locked_repos
                    .iter()
                    .chain(&dispatch.read_only_sibling_repos)
                    .cloned()
                    .collect(),
                linked_tasks_md: dispatch.linked_tasks_md.clone(),
                locked_repos: dispatch.locked_repos.clone(),
                read_only_sibling_repos: dispatch.read_only_sibling_repos.clone(),
                conversation_handoff: dispatch.conversation_handoff.clone(),
                extra_instructions_md: dispatch.extra_instructions_md.clone(),
                current_provider_instance_id: Some(dispatch.provider_instance_id.clone()),
                current_model: non_empty(&dispatch.model).map(str::to_owned),
                current_effort: non_empty(&dispatch.effort).map(str::to_owned),
                profile_agent_roles: dispatch.profile_agent_roles.clone(),
                profile_routing_rules_md: dispatch.profile_routing_rules_md.clone(),
                profile_providers: dispatch.profile_providers.clone(),
            };
            let launch_context = match (if persistent {
                LaunchContextMaterializer::materialize_session(&input).map(|(context, scope)| {
                    refresh = Some(scope);
                    context
                })
            } else {
                LaunchContextMaterializer::materialize(&input)
            })
            .and_then(|mut context| {
                if let Some(home) = &dispatch.account.managed_home {
                    #[cfg(target_os = "macos")]
                    crate::profiles::configure_agent_gh(&dispatch.account, &mut context.env_vars)?;
                    let path = crate::profiles::inherit_git_defaults(home, &dispatch.cwd)?;
                    context.env_vars.insert(
                        "GIT_CONFIG_GLOBAL".into(),
                        path.to_string_lossy().into_owned(),
                    );
                }
                Ok(context)
            }) {
                Ok(ctx) => ctx,
                Err(err) => {
                    runtime.mark_provider_stopped();
                    self.active_attempts
                        .lock()
                        .expect("active_attempts lock")
                        .remove(&dispatch.attempt_id);
                    if runtime.try_claim_settlement() {
                        self.settle_confirmed_attempt(
                            &dispatch,
                            SettlementOutcome::Failed {
                                message: format!("failed to materialize launch context: {err:#}"),
                                partial_text: String::new(),
                            },
                        )
                        .await;
                    }
                    return;
                }
            };

            // Durable launch-start boundary: commit `launch_started_at_ms` BEFORE invoking the
            // provider adapter (and strictly while `status = 'dispatching'`).
            // - If CancelAttempt already committed `status = 'cancelling'`, 0 rows are updated so
            //   we settle cleanly as Cancelled without ever spawning a provider process.
            // - Once committed, any crash before `(process_pid, process_start_ms)` is persisted is
            //   recovered as `uncertain` (retaining write locks) rather than falsely unspawned.
            let launch_boundary = ws_db.with_tx(|tx| {
                let now = now_ms();
                let updated = tx.execute(
                    "UPDATE attempts
                     SET launch_started_at_ms = ?1, requires_session_close = ?3
                     WHERE attempt_id = ?2 AND status = 'dispatching'",
                    params![
                        now,
                        dispatch.attempt_id,
                        dispatch.driver == ProviderDriver::Antigravity
                    ],
                )?;
                Ok(updated > 0)
            });
            match launch_boundary {
                Ok(true) => {}
                Ok(false) => {
                    runtime.mark_provider_stopped();
                    self.active_attempts
                        .lock()
                        .expect("active_attempts lock")
                        .remove(&dispatch.attempt_id);
                    if runtime.try_claim_settlement() {
                        self.settle_confirmed_attempt(
                            &dispatch,
                            SettlementOutcome::Cancelled {
                                partial_text: String::new(),
                            },
                        )
                        .await;
                    }
                    return;
                }
                Err(err) => {
                    runtime.mark_provider_stopped();
                    self.active_attempts
                        .lock()
                        .expect("active_attempts lock")
                        .remove(&dispatch.attempt_id);
                    if runtime.try_claim_settlement() {
                        self.settle_confirmed_attempt(
                            &dispatch,
                            SettlementOutcome::Failed {
                                message: format!(
                                    "failed to record provider launch boundary: {err}"
                                ),
                                partial_text: String::new(),
                            },
                        )
                        .await;
                    }
                    return;
                }
            }

            if let Some(hook) = hooks
                .as_ref()
                .and_then(|h| h.before_provider_dispatch.clone())
            {
                hook(&dispatch.attempt_id);
            }

            // Never launch a provider after cancellation or watchdog settlement has already won.
            if runtime.is_settled() {
                runtime.mark_provider_stopped();
                self.active_attempts
                    .lock()
                    .expect("active_attempts lock")
                    .remove(&dispatch.attempt_id);
                return;
            }
            if runtime.cancel_requested.load(Ordering::Acquire) {
                runtime.mark_provider_stopped();
                self.active_attempts
                    .lock()
                    .expect("active_attempts lock")
                    .remove(&dispatch.attempt_id);
                if runtime.try_claim_settlement() {
                    self.settle_confirmed_attempt(
                        &dispatch,
                        SettlementOutcome::Cancelled {
                            partial_text: String::new(),
                        },
                    )
                    .await;
                }
                return;
            }

            if let Err(err) = self.mcp.ensure_started().await
                && dispatch.driver != ProviderDriver::Scripted
            {
                runtime.mark_provider_stopped();
                self.active_attempts
                    .lock()
                    .expect("active_attempts lock")
                    .remove(&dispatch.attempt_id);
                if runtime.try_claim_settlement() {
                    self.settle_confirmed_attempt(
                        &dispatch,
                        SettlementOutcome::Failed {
                            message: format!("failed to start embedded MCP server: {err:#}"),
                            partial_text: String::new(),
                        },
                    )
                    .await;
                }
                return;
            }

            let mcp_lease = match self.mcp.register_attempt(McpAttemptContext {
                provider: dispatch.driver.as_str().into(),
                workspace_id: dispatch.workspace_id.clone(),
                profile_id: None,
                pull_request_id: dispatch.pull_request_id.clone(),
                conversation_id: dispatch.conversation_id.clone(),
                conversation_kind: dispatch.conversation_kind.clone(),
                session_id: dispatch.session_id.clone(),
                attempt_id: dispatch.attempt_id.clone(),
            }) {
                Ok(lease) => lease,
                Err(err) => {
                    runtime.mark_provider_stopped();
                    self.active_attempts
                        .lock()
                        .expect("active_attempts lock")
                        .remove(&dispatch.attempt_id);
                    if runtime.try_claim_settlement() {
                        let outcome = if runtime.cancel_requested.load(Ordering::Acquire)
                            || self.mcp.is_attempt_fenced(&dispatch.attempt_id)
                        {
                            SettlementOutcome::Cancelled {
                                partial_text: String::new(),
                            }
                        } else {
                            SettlementOutcome::Failed {
                                message: format!("failed to register attempt MCP fence: {err}"),
                                partial_text: String::new(),
                            }
                        };
                        self.settle_confirmed_attempt(&dispatch, outcome).await;
                    }
                    return;
                }
            };
            // Re-check cancellation/settlement AFTER registering the MCP lease so a concurrent
            // `cancel_attempt` that flipped `cancel_requested` right before `fence_attempt_immediate`
            // never leaks a live token into `dispatch_turn`.
            if runtime.is_settled() {
                self.mcp.fence_attempt_immediate(
                    &dispatch.conversation_id,
                    &dispatch.attempt_id,
                    false,
                );
                runtime.mark_provider_stopped();
                self.active_attempts
                    .lock()
                    .expect("active_attempts lock")
                    .remove(&dispatch.attempt_id);
                return;
            }
            if runtime.cancel_requested.load(Ordering::Acquire) {
                self.mcp.fence_attempt_immediate(
                    &dispatch.conversation_id,
                    &dispatch.attempt_id,
                    false,
                );
                runtime.mark_provider_stopped();
                self.active_attempts
                    .lock()
                    .expect("active_attempts lock")
                    .remove(&dispatch.attempt_id);
                if runtime.try_claim_settlement() {
                    self.settle_confirmed_attempt(
                        &dispatch,
                        SettlementOutcome::Cancelled {
                            partial_text: String::new(),
                        },
                    )
                    .await;
                }
                return;
            }
            let mcp_servers = mcp_lease
                .server_spec
                .into_iter()
                .map(|spec| {
                    if dispatch.driver == ProviderDriver::Antigravity {
                        crate::mcp::stdio_bridge(
                            spec,
                            crate::mcp::allowed_tool_names(&dispatch.conversation_kind),
                        )
                    } else {
                        Ok(spec)
                    }
                })
                .collect::<anyhow::Result<Vec<_>>>()
                .map(|mut servers| {
                    for custom in &dispatch.profile_mcp_servers {
                        if dispatch.driver == ProviderDriver::Antigravity {
                            let is_abs_stdio = custom
                                .command
                                .as_deref()
                                .is_some_and(|c| Path::new(c).is_absolute());
                            if !is_abs_stdio {
                                eprintln!(
                                    "devcroft-next-host: skipping custom MCP server '{}' for Antigravity (requires a resolved stdio executable)",
                                    custom.name
                                );
                                continue;
                            }
                        }
                        servers.push(custom.clone());
                    }
                    servers
                });

            let turn_req = DispatchTurnRequest {
                attempt_id: dispatch.attempt_id.clone(),
                conversation_id: dispatch.conversation_id.clone(),
                provider_instance_id: dispatch.provider_instance_id.clone(),
                account: dispatch.account.clone(),
                cwd: dispatch.cwd.clone(),
                approval_policy: dispatch.approval_policy,
                model: non_empty(&dispatch.model).map(str::to_owned),
                effort: non_empty(&dispatch.effort).map(str::to_owned),
                prompt: dispatch.prompt.clone(),
                attachments: dispatch.attachments.clone(),
                launch_context,
                resume_session: dispatch.resume_session.clone(),
                mcp_servers: Vec::new(),
                options_json: dispatch.options_json.clone(),
                ephemeral: false,
            };

            let (event_tx, event_rx) = mpsc::unbounded_channel();
            let dispatch_res = mcp_servers.and_then(|mcp_servers| {
                let mut turn_req = DispatchTurnRequest {
                    mcp_servers,
                    ..turn_req
                };
                let account_lock = crate::profiles::lock_account_for_turn(&mut turn_req.account)?;
                let (handle, session) = if persistent {
                    self.launch_live(&runtime, turn_req, refresh, event_tx)?
                } else {
                    (
                        match dispatch.driver {
                            ProviderDriver::Scripted => {
                                self.scripted.dispatch_turn(turn_req, event_tx)
                            }
                            ProviderDriver::Codex => self.codex.dispatch_turn(turn_req, event_tx),
                            ProviderDriver::Claude => self.claude.dispatch_turn(turn_req, event_tx),
                            ProviderDriver::Antigravity => {
                                self.antigravity.dispatch_turn(turn_req, event_tx)
                            }
                        }?,
                        None,
                    )
                };
                Ok((handle, session, account_lock))
            });

            let (handle, session, account_lock) = match dispatch_res {
                Ok(dispatched) => dispatched,
                Err(err) => {
                    self.mcp.fence_attempt_immediate(
                        &dispatch.conversation_id,
                        &dispatch.attempt_id,
                        false,
                    );
                    runtime.mark_provider_stopped();
                    self.active_attempts
                        .lock()
                        .expect("active_attempts lock")
                        .remove(&dispatch.attempt_id);
                    if runtime.try_claim_settlement() {
                        self.settle_confirmed_attempt(
                            &dispatch,
                            SettlementOutcome::Failed {
                                message: format!("failed to dispatch provider turn: {err:#}"),
                                partial_text: String::new(),
                            },
                        )
                        .await;
                    }
                    return;
                }
            };

            if hooks
                .as_ref()
                .and_then(|h| h.simulate_crash_before_pid_persist.as_ref())
                .is_some_and(|hook| hook(&dispatch.attempt_id))
            {
                // Intentionally leave `workspace.db` with `launch_started_at_ms IS NOT NULL` and
                // `process_pid IS NULL` without driving events, simulating a host crash right
                // between provider spawn and PID persistence.
                self.mcp.fence_attempt_immediate(
                    &dispatch.conversation_id,
                    &dispatch.attempt_id,
                    false,
                );
                self.active_attempts
                    .lock()
                    .expect("active_attempts lock")
                    .remove(&dispatch.attempt_id);
                drop(handle);
                return;
            }

            if let Some(hook) = hooks
                .as_ref()
                .and_then(|h| h.after_provider_dispatch_before_handle_install.clone())
            {
                hook(&dispatch.attempt_id);
            }

            runtime.set_handle(handle);
            if let Some((pid, start_ms)) = runtime.process_info() {
                let _ = ws_db.with_tx(|tx| {
                    tx.execute(
                        "UPDATE attempts
                         SET process_pid = COALESCE(process_pid, ?1),
                             process_start_ms = COALESCE(process_start_ms, ?2)
                         WHERE attempt_id = ?3",
                        params![pid as i64, start_ms, dispatch.attempt_id],
                    )?;
                    Ok(())
                });
            }
            if runtime.cancel_requested.load(Ordering::Acquire) && !runtime.is_settled() {
                self.ensure_cancel_watchdog(Arc::clone(&runtime));
            }

            let orchestrator = Arc::clone(self);
            tokio::spawn(async move {
                orchestrator
                    .drive_attempt_events(dispatch, runtime, event_rx, session)
                    .await;
                drop(account_lock);
            });
        })
    }

    fn ensure_cancel_watchdog(self: &Arc<Self>, runtime: Arc<ActiveAttemptRuntime>) {
        if runtime.watchdog_started.swap(true, Ordering::AcqRel) {
            return;
        }
        let orchestrator = Arc::clone(self);
        tokio::spawn(async move {
            let grace = if matches!(
                runtime.driver,
                ProviderDriver::Codex | ProviderDriver::Claude | ProviderDriver::Antigravity
            ) {
                // Allow the provider's protocol cancellation and process shutdown path to
                // emit a clean terminal or StopUnconfirmed event before watchdog escalation.
                Duration::from_millis(runtime.cancel_grace_ms.saturating_add(2_500))
            } else {
                Duration::from_millis(runtime.cancel_grace_ms)
            };
            tokio::time::sleep(grace).await;
            if runtime.is_settled() {
                return;
            }
            runtime.request_force_kill();

            let kill_wait_ms = std::env::var("DEVCROFT_NEXT_FORCE_KILL_WAIT_MS")
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
                .filter(|&v| v > 0)
                .unwrap_or(FORCE_KILL_SETTLE_WAIT_MS);
            tokio::time::sleep(Duration::from_millis(kill_wait_ms)).await;
            if runtime.is_settled() {
                return;
            }

            if runtime.try_claim_settlement() {
                // Intentionally KEEP `runtime` registered in `active_attempts` until the
                // dispatcher / event driver confirms the provider actually stopped so
                // `ResolveUncertainAttempt` in the live host never releases locks while the
                // provider can still write.
                if let Ok(ws_db) = orchestrator.workspaces.open(&runtime.workspace_id) {
                    let pid = runtime.process_info().map(|(p, _)| p as i64);
                    let cwd = ws_db
                        .with_conn(|conn| {
                            conn.query_row(
                                "SELECT cwd FROM attempts WHERE attempt_id = ?1",
                                params![runtime.attempt_id],
                                |r| r.get::<_, String>(0),
                            )
                            .optional()
                            .map_err(Into::into)
                        })
                        .ok()
                        .flatten()
                        .unwrap_or_default();
                    let pi_id = ws_db
                        .with_conn(|conn| {
                            conn.query_row(
                                "SELECT provider_instance_id FROM work_requests WHERE request_id = ?1",
                                params![runtime.request_id],
                                |r| r.get::<_, String>(0),
                            )
                            .optional()
                            .map_err(Into::into)
                        })
                        .ok()
                        .flatten()
                        .unwrap_or_default();
                    let _ = orchestrator.mark_attempt_uncertain_db(
                        &ws_db,
                        &runtime.workspace_id,
                        runtime.session_id.as_deref(),
                        &runtime.conversation_id,
                        &runtime.request_id,
                        &runtime.attempt_id,
                        &pi_id,
                        &cwd,
                        pid,
                        "cancel timed out after force_kill; stop could not be confirmed",
                    );
                }
            }
        });
    }

    async fn drive_attempt_events(
        self: &Arc<Self>,
        mut dispatch: PreparedDispatch,
        runtime: Arc<ActiveAttemptRuntime>,
        mut rx: mpsc::UnboundedReceiver<ProviderEvent>,
        mut session: Option<live::LiveProviderSession>,
    ) {
        let mut streamed_text = String::new();
        let mut terminal: Option<Result<SettlementOutcome, (Option<i64>, String)>> = None;

        while let Some(event) = crate::orchestrator::live::next(
            self,
            &runtime,
            &mut session,
            &mut rx,
            &mut dispatch.request_id,
            &mut streamed_text,
        )
        .await
        {
            if runtime.is_settled() {
                // Attempt was already transitioned (e.g., watchdog marked `uncertain`), so keep
                // draining until the provider actually emits its terminal stop or closes the
                // channel—persisting any late `ProcessStarted` PID along the way.
                match event {
                    ProviderEvent::ProcessStarted {
                        process_pid,
                        process_start_ms,
                    } => {
                        runtime.record_process(process_pid, process_start_ms);
                        if process_pid > 0
                            && let Ok(ws_db) = self.workspaces.open(&dispatch.workspace_id)
                        {
                            let _ = ws_db.with_tx(|tx| {
                                tx.execute(
                                    "UPDATE attempts
                                     SET process_pid = COALESCE(process_pid, ?1),
                                         process_start_ms = COALESCE(process_start_ms, ?2)
                                     WHERE attempt_id = ?3",
                                    params![
                                        process_pid as i64,
                                        process_start_ms,
                                        dispatch.attempt_id
                                    ],
                                )?;
                                Ok(())
                            });
                        }
                    }
                    ProviderEvent::Completed { .. }
                    | ProviderEvent::Cancelled
                    | ProviderEvent::Failed { .. }
                    | ProviderEvent::StopUnconfirmed { .. } => {
                        break;
                    }
                    _ => {}
                }
                continue;
            }
            match event {
                ProviderEvent::ProcessStarted {
                    process_pid,
                    process_start_ms,
                } => {
                    runtime.record_process(process_pid, process_start_ms);
                    if process_pid > 0
                        && let Ok(ws_db) = self.workspaces.open(&dispatch.workspace_id)
                    {
                        let _ = ws_db.with_tx(|tx| {
                            tx.execute(
                                "UPDATE attempts
                                 SET process_pid = ?1, process_start_ms = ?2
                                 WHERE attempt_id = ?3",
                                params![process_pid as i64, process_start_ms, dispatch.attempt_id],
                            )?;
                            Ok(())
                        });
                    }
                }
                ProviderEvent::Acknowledged {
                    native_conversation_id,
                    native_turn_id,
                    cwd,
                } => {
                    if let Ok(ws_db) = self.workspaces.open(&dispatch.workspace_id) {
                        let cwd_str = cwd.to_string_lossy().into_owned();
                        let _ = ws_db.with_tx_post_commit(
                            |tx| {
                                let now = now_ms();
                                tx.execute(
                                    "UPDATE attempts
                                     SET status = CASE WHEN status = 'dispatching' THEN 'running' ELSE status END,
                                         native_conversation_id = ?1,
                                         native_turn_id = ?2,
                                         acknowledged_at_ms = COALESCE(acknowledged_at_ms, ?3)
                                     WHERE attempt_id = ?4",
                                    params![
                                        native_conversation_id,
                                        native_turn_id,
                                        now,
                                        dispatch.attempt_id
                                    ],
                                )?;
                                if !native_conversation_id.trim().is_empty() {
                                    upsert_native_session_in_tx(
                                        tx,
                                        &dispatch.conversation_id,
                                        &dispatch.provider_instance_id,
                                        &cwd_str,
                                        &native_conversation_id,
                                        now,
                                    )?;
                                }
                                append_stream_event(
                                    tx,
                                    &format!("conversation:{}", dispatch.conversation_id),
                                    "attempt_acknowledged",
                                    &json!({
                                        "conversation_id": dispatch.conversation_id,
                                        "attempt_id": dispatch.attempt_id,
                                        "native_conversation_id": native_conversation_id,
                                        "native_turn_id": native_turn_id,
                                    }),
                                )
                            },
                            |evt| {
                                self.events
                                    .publish_workspace(&dispatch.workspace_id, evt.clone());
                                Ok(())
                            },
                        );
                    }
                }
                ProviderEvent::ThoughtDelta { text } => {
                    if !text.is_empty() {
                        let now = now_ms();
                        runtime
                            .live_trace
                            .lock()
                            .expect("live_trace lock")
                            .push_thought(&text, now);
                        self.events.publish_workspace(
                            &dispatch.workspace_id,
                            EventEnvelope {
                                seq: 0,
                                scope: format!("conversation:{}", dispatch.conversation_id),
                                kind: "thought_delta".to_owned(),
                                payload_json: json!({
                                    "conversation_id": dispatch.conversation_id,
                                    "attempt_id": dispatch.attempt_id,
                                    "text": text,
                                    "timestamp_ms": now,
                                })
                                .to_string(),
                                resnapshot_required: false,
                            },
                        );
                    }
                }
                ProviderEvent::TextDelta { text } => {
                    let now = now_ms();
                    streamed_text.push_str(&text);
                    runtime
                        .live_trace
                        .lock()
                        .expect("live_trace lock")
                        .push_text(&text, now);
                    // Ephemeral delta (`seq = 0`) never hits SQLite.
                    self.events.publish_workspace(
                        &dispatch.workspace_id,
                        EventEnvelope {
                            seq: 0,
                            scope: format!("conversation:{}", dispatch.conversation_id),
                            kind: "text_delta".to_owned(),
                            payload_json: json!({
                                "conversation_id": dispatch.conversation_id,
                                "attempt_id": dispatch.attempt_id,
                                "text": text,
                                "timestamp_ms": now,
                            })
                            .to_string(),
                            resnapshot_required: false,
                        },
                    );
                }
                ProviderEvent::ToolCallStarted {
                    tool_call_id,
                    kind,
                    title,
                    target,
                } => {
                    let now = now_ms();
                    runtime
                        .live_trace
                        .lock()
                        .expect("live_trace lock")
                        .tool_started(
                            tool_call_id.clone(),
                            kind,
                            title.clone(),
                            target.clone(),
                            now,
                        );
                    self.events.publish_workspace(
                        &dispatch.workspace_id,
                        EventEnvelope {
                            seq: 0,
                            scope: format!("conversation:{}", dispatch.conversation_id),
                            kind: "tool_call".to_owned(),
                            payload_json: json!({
                                "conversation_id": dispatch.conversation_id,
                                "attempt_id": dispatch.attempt_id,
                                "phase": "started",
                                "tool_call_id": tool_call_id,
                                "kind": kind.as_str(),
                                "title": title,
                                "target": target,
                                "timestamp_ms": now,
                            })
                            .to_string(),
                            resnapshot_required: false,
                        },
                    );
                }
                ProviderEvent::ToolCallUpdated {
                    tool_call_id,
                    title,
                    target,
                    detail,
                } => {
                    let now = now_ms();
                    runtime
                        .live_trace
                        .lock()
                        .expect("live_trace lock")
                        .tool_updated(&tool_call_id, title.clone(), target.clone(), detail.clone());
                    self.events.publish_workspace(
                        &dispatch.workspace_id,
                        EventEnvelope {
                            seq: 0,
                            scope: format!("conversation:{}", dispatch.conversation_id),
                            kind: "tool_call".to_owned(),
                            payload_json: json!({
                                "conversation_id": dispatch.conversation_id,
                                "attempt_id": dispatch.attempt_id,
                                "phase": "updated",
                                "tool_call_id": tool_call_id,
                                "title": title,
                                "target": target,
                                "detail": detail,
                                "timestamp_ms": now,
                            })
                            .to_string(),
                            resnapshot_required: false,
                        },
                    );
                }
                ProviderEvent::ToolCallFinished {
                    tool_call_id,
                    status,
                    exit_code,
                    output,
                } => {
                    let now = now_ms();
                    runtime
                        .live_trace
                        .lock()
                        .expect("live_trace lock")
                        .tool_finished(&tool_call_id, status, exit_code, output.clone(), now);
                    self.events.publish_workspace(
                        &dispatch.workspace_id,
                        EventEnvelope {
                            seq: 0,
                            scope: format!("conversation:{}", dispatch.conversation_id),
                            kind: "tool_call".to_owned(),
                            payload_json: json!({
                                "conversation_id": dispatch.conversation_id,
                                "attempt_id": dispatch.attempt_id,
                                "phase": "finished",
                                "tool_call_id": tool_call_id,
                                "status": status.as_str(),
                                "exit_code": exit_code,
                                "output": output,
                                "timestamp_ms": now,
                            })
                            .to_string(),
                            resnapshot_required: false,
                        },
                    );
                }
                ProviderEvent::RuntimeRequest {
                    native_request_id,
                    kind,
                    title,
                    detail,
                    options,
                    metadata_json: _,
                } => {
                    self.handle_runtime_request(
                        &dispatch,
                        &native_request_id,
                        kind,
                        &title,
                        &detail,
                        &options,
                    );
                }
                ProviderEvent::TitleUpdated(title) => {
                    if dispatch.conversation_kind == "session_main"
                        && let Some(session_id) = &dispatch.session_id
                        && let Err(error) = self.workspace_manager.apply_provider_title(
                            &dispatch.workspace_id,
                            session_id,
                            &title,
                        )
                    {
                        eprintln!("Could not update session title: {error}");
                    }
                }
                ProviderEvent::UsageUpdated(usage) => {
                    if let Some(details) = usage.attempt_details() {
                        let stored =
                            self.workspaces
                                .open(&dispatch.workspace_id)
                                .and_then(|ws_db| {
                                    ws_db.with_tx(|tx| {
                                        tx.execute(
                                            "UPDATE attempts
                                     SET usage_json = json_patch(COALESCE(usage_json, '{}'), ?1)
                                     WHERE attempt_id = ?2",
                                            params![
                                                serde_json::to_string(&details)?,
                                                dispatch.attempt_id
                                            ],
                                        )?;
                                        Ok(())
                                    })
                                });
                        if let Err(error) = stored {
                            eprintln!("Could not store attempt usage: {error}");
                        } else if let Some(context) = &details.context {
                            self.events.publish_workspace(
                                &dispatch.workspace_id,
                                crate::threads::attempt_context_event(
                                    &dispatch.conversation_id,
                                    &dispatch.attempt_id,
                                    context,
                                ),
                            );
                        }
                    }
                    if let Err(error) = self.profiles.record_usage(
                        &dispatch.provider_instance_id,
                        dispatch.driver,
                        usage,
                    ) {
                        eprintln!("Could not store provider usage: {error}");
                    }
                }
                ProviderEvent::Completed { final_text } => {
                    let steps = runtime.finalize_trace(&final_text, now_ms());
                    terminal = Some(Ok(SettlementOutcome::completed_with_steps(
                        &streamed_text,
                        final_text,
                        steps,
                    )));
                    break;
                }
                ProviderEvent::Cancelled => {
                    terminal = Some(Ok(SettlementOutcome::Cancelled {
                        partial_text: streamed_text.clone(),
                    }));
                    break;
                }
                ProviderEvent::Failed { message } => {
                    terminal = Some(Ok(SettlementOutcome::Failed {
                        message,
                        partial_text: streamed_text.clone(),
                    }));
                    break;
                }
                ProviderEvent::BackgroundTaskStarted { .. }
                | ProviderEvent::BackgroundTaskUpdated { .. }
                | ProviderEvent::BackgroundTaskCompleted { .. }
                | ProviderEvent::ProactiveTurnPending { .. }
                | ProviderEvent::TurnCompleted { .. }
                | ProviderEvent::TurnFailed { .. }
                | ProviderEvent::TurnCancelled
                | ProviderEvent::SessionClosed => unreachable!("session event on one-shot adapter"),
                ProviderEvent::SessionStopUnconfirmed {
                    process_pid,
                    message,
                }
                | ProviderEvent::StopUnconfirmed {
                    process_pid,
                    message,
                } => {
                    let pid_opt = (process_pid > 0)
                        .then_some(process_pid as i64)
                        .or_else(|| runtime.process_info().map(|(p, _)| p as i64));
                    terminal = Some(Err((pid_opt, message)));
                    break;
                }
            }
        }

        // Provider has now emitted its terminal stop confirmation (or closed its event channel).
        // Release in-process ownership before settling or returning so `ResolveUncertainAttempt`
        // can observe confirmed stop.
        runtime.mark_provider_stopped();
        self.active_attempts
            .lock()
            .expect("active_attempts lock")
            .remove(&dispatch.attempt_id);

        if !runtime.try_claim_settlement() {
            return;
        }

        match terminal {
            Some(Ok(outcome)) => {
                self.settle_confirmed_attempt(&dispatch, outcome).await;
            }
            Some(Err((pid_opt, message))) => {
                if let Ok(ws_db) = self.workspaces.open(&dispatch.workspace_id) {
                    let _ = self.mark_attempt_uncertain_db(
                        &ws_db,
                        &dispatch.workspace_id,
                        dispatch.session_id.as_deref(),
                        &dispatch.conversation_id,
                        &dispatch.request_id,
                        &dispatch.attempt_id,
                        &dispatch.provider_instance_id,
                        &dispatch.cwd.to_string_lossy(),
                        pid_opt,
                        &message,
                    );
                }
            }
            None => {
                // Event channel closed without an explicit terminal event.
                let still_alive = runtime
                    .process_info()
                    .is_some_and(|(pid, start)| is_attempt_process_still_alive(pid, Some(start)));
                if dispatch.driver == ProviderDriver::Antigravity
                    || still_alive
                    || (dispatch.driver != ProviderDriver::Scripted
                        && runtime.process_info().is_none())
                {
                    if let Ok(ws_db) = self.workspaces.open(&dispatch.workspace_id) {
                        let _ = self.mark_attempt_uncertain_db(
                            &ws_db,
                            &dispatch.workspace_id,
                            dispatch.session_id.as_deref(),
                            &dispatch.conversation_id,
                            &dispatch.request_id,
                            &dispatch.attempt_id,
                            &dispatch.provider_instance_id,
                            &dispatch.cwd.to_string_lossy(),
                            runtime.process_info().map(|(p, _)| p as i64),
                            "provider event channel closed without confirming stop",
                        );
                    }
                } else {
                    self.settle_confirmed_attempt(
                        &dispatch,
                        SettlementOutcome::Interrupted {
                            message: "provider event channel closed unexpectedly".to_owned(),
                        },
                    )
                    .await;
                }
            }
        }
    }

    fn handle_runtime_request(
        &self,
        dispatch: &PreparedDispatch,
        native_request_id: &str,
        kind: AgentRuntimeRequestKind,
        title: &str,
        detail: &str,
        options: &[String],
    ) {
        let Ok(ws_db) = self.workspaces.open(&dispatch.workspace_id) else {
            return;
        };
        let options_json = serde_json::to_string(options).unwrap_or_else(|_| "[]".to_owned());
        let kind_str = kind.as_str();
        let inserted_id = ws_db
            .with_tx_post_commit(
                |tx| {
                    let existing: Option<String> = tx
                        .query_row(
                            "SELECT runtime_request_id FROM runtime_requests
                             WHERE attempt_id = ?1 AND native_request_id = ?2",
                            params![dispatch.attempt_id, native_request_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if existing.is_some() {
                        return Ok((None, Vec::new()));
                    }

                    let rr_id = format!("rr-{}", Uuid::new_v4());
                    let now = now_ms();
                    tx.execute(
                        "INSERT INTO runtime_requests (
                             runtime_request_id, attempt_id, conversation_id, native_request_id,
                             kind, status, title, detail, options_json, decision, answer_json,
                             created_at_ms, resolved_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, 'pending', ?6, ?7, ?8, '', '', ?9, NULL)",
                        params![
                            rr_id,
                            dispatch.attempt_id,
                            dispatch.conversation_id,
                            native_request_id,
                            kind_str,
                            title,
                            detail,
                            options_json,
                            now
                        ],
                    )?;
                    tx.execute(
                        "UPDATE attempts
                         SET status = CASE
                             WHEN status IN ('dispatching', 'running') THEN 'waiting_for_input'
                             ELSE status
                         END
                         WHERE attempt_id = ?1",
                        params![dispatch.attempt_id],
                    )?;

                    let mut evts = Vec::new();
                    evts.push(append_stream_event(
                        tx,
                        &format!("conversation:{}", dispatch.conversation_id),
                        "runtime_request_created",
                        &json!({
                            "conversation_id": dispatch.conversation_id,
                            "attempt_id": dispatch.attempt_id,
                            "runtime_request_id": rr_id,
                            "kind": kind_str,
                            "title": title,
                            "detail": detail,
                            "options": options,
                        }),
                    )?);

                    // If this is a delegated `session_child` request, surface the pending approval /
                    // question immediately in `session_main` (never auto-waking `session_main`).
                    let parent_del: Option<(String, String, String, String)> = tx
                        .query_row(
                            "SELECT d.delegation_id, d.batch_id, d.parent_conversation_id, c.title
                             FROM delegations d
                             JOIN conversations c ON c.conversation_id = d.child_conversation_id
                             WHERE d.child_request_id = ?1
                             LIMIT 1",
                            params![dispatch.request_id],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                        )
                        .optional()?;
                    if let Some((del_id, batch_id, parent_conv_id, child_title)) = parent_del {
                        let parent_label = if child_title.trim().is_empty() {
                            dispatch.conversation_id.as_str()
                        } else {
                            child_title.as_str()
                        };
                        let card_title = if title.trim().is_empty() {
                            format!("Pending {kind_str} request")
                        } else {
                            title.to_owned()
                        };
                        let card_content = if detail.trim().is_empty() {
                            format!("Child thread '{parent_label}' needs {kind_str}: {card_title}")
                        } else {
                            format!(
                                "Child thread '{parent_label}' needs {kind_str}: {card_title}\n{}",
                                detail.trim()
                            )
                        };
                        let parent_item = append_system_timeline_item_in_tx(
                            tx,
                            &parent_conv_id,
                            "child_approval_needed",
                            &card_content,
                            None,
                            &json!({
                                "delegation_id": del_id,
                                "batch_id": batch_id,
                                "child_conversation_id": dispatch.conversation_id,
                                "child_request_id": dispatch.request_id,
                                "child_attempt_id": dispatch.attempt_id,
                                "child_title": child_title,
                                "runtime_request_id": rr_id,
                                "request_kind": kind_str,
                                "title": card_title,
                                "detail": detail,
                                "options": options,
                            }),
                            now,
                        )?;
                        evts.push(parent_item);
                        evts.push(append_stream_event(
                            tx,
                            &format!("conversation:{parent_conv_id}"),
                            "delegation_approval_needed",
                            &json!({
                                "delegation_id": del_id,
                                "batch_id": batch_id,
                                "child_conversation_id": dispatch.conversation_id,
                                "runtime_request_id": rr_id,
                                "kind": kind_str,
                                "title": card_title,
                            }),
                        )?);
                    }
                    Ok((Some(rr_id), evts))
                },
                |(_, evts)| {
                    for evt in evts {
                        self.events
                            .publish_workspace(&dispatch.workspace_id, evt.clone());
                    }
                    Ok(())
                },
            )
            .ok()
            .and_then(|(id, _)| id);

        if let Some(rr_id) = inserted_id {
            let inbox_title = if title.trim().is_empty() {
                format!("Pending {kind_str} request")
            } else {
                title.to_owned()
            };
            let _ = self.inbox.upsert_live_item(
                &dispatch.workspace_id,
                dispatch.session_id.as_deref().unwrap_or(""),
                &dispatch.conversation_id,
                "runtime_request",
                &rr_id,
                "attention",
                &inbox_title,
                detail,
            );
        }
    }

    async fn settle_confirmed_attempt(
        self: &Arc<Self>,
        dispatch: &PreparedDispatch,
        outcome: SettlementOutcome,
    ) {
        let Ok(ws_db) = self.workspaces.open(&dispatch.workspace_id) else {
            self.mcp.fence_attempt_immediate(
                &dispatch.conversation_id,
                &dispatch.attempt_id,
                outcome.is_clean_completion(),
            );
            return;
        };

        // Fence this attempt's MCP token immediately and drain all in-flight MCP handlers BEFORE
        // committing settlement, releasing repo locks, or admitting a subsequent attempt.
        let drained = self
            .mcp
            .fence_and_drain_attempt(
                &dispatch.conversation_id,
                &dispatch.attempt_id,
                outcome.is_clean_completion(),
                mcp_drain_timeout(),
            )
            .await;
        if !drained {
            let _ = self.mark_attempt_uncertain_db(
                &ws_db,
                &dispatch.workspace_id,
                dispatch.session_id.as_deref(),
                &dispatch.conversation_id,
                &dispatch.request_id,
                &dispatch.attempt_id,
                &dispatch.provider_instance_id,
                &dispatch.cwd.to_string_lossy(),
                None,
                "in-flight MCP handler did not drain before settlement timeout",
            );
            return;
        }

        let ws_dir = ws_db.workspace_dir().to_path_buf();
        let ws_id = dispatch.workspace_id.clone();
        let session_id = dispatch.session_id.clone();
        let conv_id = dispatch.conversation_id.clone();
        let req_id = dispatch.request_id.clone();
        let att_id = dispatch.attempt_id.clone();
        let pi_id = dispatch.provider_instance_id.clone();
        let cwd_str = dispatch.cwd.to_string_lossy().into_owned();
        let checkout_locks = Arc::clone(&self.checkout_io_locks);
        let events = Arc::clone(&self.events);
        let ws_db_bg = Arc::clone(&ws_db);

        let settle_res = tokio::task::spawn_blocking(move || {
            finalize_and_commit_attempt_settlement(
                &ws_db_bg,
                &ws_dir,
                &ws_id,
                session_id.as_deref(),
                &conv_id,
                &req_id,
                &att_id,
                &pi_id,
                &cwd_str,
                &outcome,
                &checkout_locks,
                &events,
            )
        })
        .await;

        match settle_res {
            Ok(Ok(settled)) => {
                // Clean up scratch dir strictly AFTER confirmed stop + settlement commit.
                for rr_id in settled.expired_runtime_request_ids {
                    let _ = self.inbox.resolve_live_source(
                        &dispatch.workspace_id,
                        "runtime_request",
                        &rr_id,
                    );
                }
                for notice in settled.inbox_upserts {
                    let _ = self.inbox.upsert_live_item(
                        &notice.workspace_id,
                        &notice.session_id,
                        &notice.conversation_id,
                        &notice.source_kind,
                        &notice.source_id,
                        &notice.severity,
                        &notice.title,
                        &notice.body,
                    );
                }
                if let Some(tid) = dispatch.session_id.clone() {
                    let orch = Arc::clone(self);
                    let ws_id_sched = dispatch.workspace_id.clone();
                    tokio::spawn(async move {
                        orch.schedule_session(&ws_id_sched, &tid).await;
                    });
                } else {
                    let orch = Arc::clone(self);
                    let ws_id_sched = dispatch.workspace_id.clone();
                    let conv_id_sched = dispatch.conversation_id.clone();
                    tokio::spawn(async move {
                        let _ = orch
                            .try_admit_conversation(&ws_id_sched, &conv_id_sched)
                            .await;
                    });
                }
            }
            Ok(Err(err)) => {
                // Checkpoint finalization or settlement failed -> retain write locks as `uncertain`!
                let _ = self.mark_attempt_uncertain_db(
                    &ws_db,
                    &dispatch.workspace_id,
                    dispatch.session_id.as_deref(),
                    &dispatch.conversation_id,
                    &dispatch.request_id,
                    &dispatch.attempt_id,
                    &dispatch.provider_instance_id,
                    &dispatch.cwd.to_string_lossy(),
                    None,
                    &format!("checkpoint finalization failed: {err}"),
                );
            }
            Err(join_err) => {
                let _ = self.mark_attempt_uncertain_db(
                    &ws_db,
                    &dispatch.workspace_id,
                    dispatch.session_id.as_deref(),
                    &dispatch.conversation_id,
                    &dispatch.request_id,
                    &dispatch.attempt_id,
                    &dispatch.provider_instance_id,
                    &dispatch.cwd.to_string_lossy(),
                    None,
                    &format!("settlement worker failed: {join_err}"),
                );
            }
        }
    }

    fn recover_single_attempt(
        &self,
        ws_db: &WorkspaceDb,
        ws_id: &str,
        row: &InFlightAttemptRow,
    ) -> Result<RecoveredState, HostError> {
        // Case 1: Proven unspawned (`dispatching`, launch boundary never entered, no PID, not acknowledged).
        if row.status == "dispatching"
            && row.launch_started_at_ms.is_none()
            && row.process_pid.is_none()
            && row.acknowledged_at_ms.is_none()
        {
            let outcome = SettlementOutcome::Interrupted {
                message: "host restarted before provider launch".to_owned(),
            };
            let settled = finalize_and_commit_attempt_settlement(
                ws_db,
                ws_db.workspace_dir(),
                ws_id,
                row.session_id.as_deref(),
                &row.conversation_id,
                &row.request_id,
                &row.attempt_id,
                &row.provider_instance_id,
                &row.cwd,
                &outcome,
                &self.checkout_io_locks,
                &self.events,
            )?;
            for rr_id in settled.expired_runtime_request_ids {
                let _ = self
                    .inbox
                    .resolve_live_source(ws_id, "runtime_request", &rr_id);
            }
            for notice in settled.inbox_upserts {
                let _ = self.inbox.upsert_live_item(
                    &notice.workspace_id,
                    &notice.session_id,
                    &notice.conversation_id,
                    &notice.source_kind,
                    &notice.source_id,
                    &notice.severity,
                    &notice.title,
                    &notice.body,
                );
            }
            return Ok(RecoveredState::Interrupted);
        }

        // Antigravity shell tools can run in a separate PTY group. The ACP
        // process may be gone even when its session stop was unconfirmed.
        if row.requires_session_close {
            self.mark_attempt_uncertain_db(
                ws_db,
                ws_id,
                row.session_id.as_deref(),
                &row.conversation_id,
                &row.request_id,
                &row.attempt_id,
                &row.provider_instance_id,
                &row.cwd,
                row.process_pid,
                "Host restarted during Antigravity execution. Verify that Antigravity and its shell tools have stopped before resolving the attempt.",
            )?;
            return Ok(RecoveredState::Uncertain);
        }

        // Case 2: Known PID -> verify process & process group are confirmed dead.
        if let Some(pid) = row.process_pid.filter(|&p| p > 0) {
            let pid_u32 = pid as u32;
            if is_attempt_process_still_alive(pid_u32, row.process_start_ms) {
                self.mark_attempt_uncertain_db(
                    ws_db,
                    ws_id,
                    row.session_id.as_deref(),
                    &row.conversation_id,
                    &row.request_id,
                    &row.attempt_id,
                    &row.provider_instance_id,
                    &row.cwd,
                    Some(pid),
                    &format!(
                        "provider process {pid} was still alive after host restart; inspect and resolve to release locks"
                    ),
                )?;
                return Ok(RecoveredState::Uncertain);
            }

            // Confirmed dead: reconcile checkpoints and release locks cleanly.
            let was_cancelling = row.status == "cancelling";
            let outcome = if was_cancelling {
                SettlementOutcome::Cancelled {
                    partial_text: String::new(),
                }
            } else {
                SettlementOutcome::Interrupted {
                    message: "host restarted after provider process exited".to_owned(),
                }
            };
            match finalize_and_commit_attempt_settlement(
                ws_db,
                ws_db.workspace_dir(),
                ws_id,
                row.session_id.as_deref(),
                &row.conversation_id,
                &row.request_id,
                &row.attempt_id,
                &row.provider_instance_id,
                &row.cwd,
                &outcome,
                &self.checkout_io_locks,
                &self.events,
            ) {
                Ok(settled) => {
                    for rr_id in settled.expired_runtime_request_ids {
                        let _ = self
                            .inbox
                            .resolve_live_source(ws_id, "runtime_request", &rr_id);
                    }
                    for notice in settled.inbox_upserts {
                        let _ = self.inbox.upsert_live_item(
                            &notice.workspace_id,
                            &notice.session_id,
                            &notice.conversation_id,
                            &notice.source_kind,
                            &notice.source_id,
                            &notice.severity,
                            &notice.title,
                            &notice.body,
                        );
                    }
                    return Ok(if was_cancelling {
                        RecoveredState::Cancelled
                    } else {
                        RecoveredState::Interrupted
                    });
                }
                Err(err) => {
                    self.mark_attempt_uncertain_db(
                        ws_db,
                        ws_id,
                        row.session_id.as_deref(),
                        &row.conversation_id,
                        &row.request_id,
                        &row.attempt_id,
                        &row.provider_instance_id,
                        &row.cwd,
                        Some(pid),
                        &format!("checkpoint reconciliation failed on startup: {err}"),
                    )?;
                    return Ok(RecoveredState::Uncertain);
                }
            }
        }

        // Case 3: PID unknown after launch boundary began (or in running/waiting/cancelling) ->
        // mark `uncertain` and retain locks!
        let reason = if row.status == "dispatching" && row.launch_started_at_ms.is_some() {
            "host restarted after provider launch began before process PID was persisted; inspect changes and resolve to release locks"
        } else {
            "host restarted with unknown provider process PID; inspect changes and resolve to release locks"
        };
        self.mark_attempt_uncertain_db(
            ws_db,
            ws_id,
            row.session_id.as_deref(),
            &row.conversation_id,
            &row.request_id,
            &row.attempt_id,
            &row.provider_instance_id,
            &row.cwd,
            None,
            reason,
        )?;
        Ok(RecoveredState::Uncertain)
    }

    #[allow(clippy::too_many_arguments)]
    fn mark_attempt_uncertain_db(
        &self,
        ws_db: &WorkspaceDb,
        ws_id: &str,
        session_id: Option<&str>,
        conversation_id: &str,
        request_id: &str,
        attempt_id: &str,
        provider_instance_id: &str,
        cwd: &str,
        process_pid: Option<i64>,
        reason: &str,
    ) -> Result<(), HostError> {
        self.mcp
            .fence_attempt_immediate(conversation_id, attempt_id, false);
        let (expired_rr_ids, _) = ws_db.with_tx_post_commit(
            |tx| {
                let now = now_ms();
                let expired =
                    expire_pending_runtime_requests_in_tx(tx, attempt_id, "expired", now)?;
                tx.execute(
                    "UPDATE attempts
                     SET status = 'uncertain',
                         process_pid = COALESCE(process_pid, ?1),
                         error_message = ?2
                     WHERE attempt_id = ?3",
                    params![process_pid, reason, attempt_id],
                )?;
                tx.execute(
                    "UPDATE work_requests
                     SET status = 'uncertain', updated_at_ms = ?1
                     WHERE request_id = ?2 AND status != 'completed'",
                    params![now, request_id],
                )?;
                if !provider_instance_id.is_empty() && !cwd.is_empty() {
                    clear_native_session_in_tx(tx, conversation_id, provider_instance_id, cwd)?;
                }
                let mut evts = Vec::new();
                evts.push(append_stream_event(
                    tx,
                    &format!("conversation:{conversation_id}"),
                    "attempt_uncertain",
                    &json!({
                        "conversation_id": conversation_id,
                        "request_id": request_id,
                        "attempt_id": attempt_id,
                        "error_message": reason,
                    }),
                )?);

                // If this uncertain attempt belongs to a delegated `session_child`, surface it
                // immediately in `session_main` (retaining `delegations.status = 'active'` so the
                // batch never auto-wakes while uncertain).
                let parent_del: Option<(String, String, String, String)> = tx
                    .query_row(
                        "SELECT d.delegation_id, d.batch_id, d.parent_conversation_id, c.title
                         FROM delegations d
                         JOIN conversations c ON c.conversation_id = d.child_conversation_id
                         WHERE d.child_request_id = ?1
                         LIMIT 1",
                        params![request_id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()?;
                if let Some((del_id, batch_id, parent_conv_id, child_title)) = parent_del {
                    let label = if child_title.trim().is_empty() {
                        conversation_id
                    } else {
                        child_title.as_str()
                    };
                    evts.push(append_system_timeline_item_in_tx(
                        tx,
                        &parent_conv_id,
                        "child_uncertain",
                        &format!("Child thread '{label}' stopped in uncertain state: {reason}"),
                        None,
                        &json!({
                            "delegation_id": del_id,
                            "batch_id": batch_id,
                            "child_conversation_id": conversation_id,
                            "child_request_id": request_id,
                            "child_attempt_id": attempt_id,
                            "child_title": child_title,
                            "error_message": reason,
                        }),
                        now,
                    )?);
                    evts.push(append_stream_event(
                        tx,
                        &format!("conversation:{parent_conv_id}"),
                        "delegation_uncertain",
                        &json!({
                            "delegation_id": del_id,
                            "batch_id": batch_id,
                            "child_conversation_id": conversation_id,
                            "attempt_id": attempt_id,
                            "error_message": reason,
                        }),
                    )?);
                }
                Ok((expired, evts))
            },
            |(_, evts)| {
                for evt in evts {
                    self.events.publish_workspace(ws_id, evt.clone());
                }
                Ok(())
            },
        )?;

        for rr_id in expired_rr_ids {
            let _ = self
                .inbox
                .resolve_live_source(ws_id, "runtime_request", &rr_id);
        }
        let _ = self.inbox.upsert_live_item(
            ws_id,
            session_id.unwrap_or(""),
            conversation_id,
            "uncertain_attempt",
            attempt_id,
            "error",
            "Uncertain attempt requires resolution",
            reason,
        );
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Embedded MCP tools for session_main / session_child coordination & repo locks
    // -----------------------------------------------------------------------

    /// Creates a `session_child` conversation, enqueues its initial `parent_delegation` work request,
    /// and persists a `delegations` row atomically in ONE SQLite transaction.
    ///
    /// Delegated children stay `queued` until `ctx.attempt_id` (`session_main`) confirms stop and
    /// releases its locks — never handing off locks mid-turn.
    pub fn mcp_delegate_child(
        &self,
        ctx: &McpAttemptContext,
        input: DelegateChildInput,
        command_id: &str,
    ) -> Result<Value, HostError> {
        if ctx.conversation_kind != "session_main" {
            return Err(HostError::FailedPrecondition(
                "delegate_child is only available inside session_main conversations".to_owned(),
            ));
        }
        let session_id = ctx
            .session_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                HostError::FailedPrecondition(
                    "delegate_child requires a session context".to_owned(),
                )
            })?
            .to_owned();
        let prompt = require_text(&input.prompt, "prompt is required")?.to_owned();
        let raw_title = input
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let raw_pi = input
            .provider_instance_id
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .to_owned();
        let raw_provider = input
            .provider
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .to_owned();
        let raw_role = input
            .role
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .to_owned();
        let raw_model = input
            .model
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .to_owned();
        let raw_effort = input
            .effort
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .to_owned();
        let explicit_options_json = match input.options_json.as_deref() {
            Some(raw) => Some(validate_json_object(raw, "options_json")?),
            None => None,
        };
        let batch_id = input
            .batch_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("batch-{}", ctx.attempt_id));
        let wake_parent = input.wake_parent;

        let payload_hash = hash_payload(&json!({
            "workspace_id": ctx.workspace_id,
            "session_id": session_id,
            "parent_conversation_id": ctx.conversation_id,
            "parent_attempt_id": ctx.attempt_id,
            "prompt": prompt,
            "title": raw_title,
            "target_repos": input.target_repos,
            "provider_instance_id": raw_pi,
            "provider": raw_provider,
            "role": raw_role,
            "model": raw_model,
            "effort": raw_effort,
            "options_json": explicit_options_json,
            "batch_id": batch_id,
            "wake_parent": wake_parent,
        }));

        let ws_db = self.workspaces.open(&ctx.workspace_id)?;

        // Fast-path idempotent receipt check.
        if let Some(receipt_json) = ws_db.with_conn(|conn| {
            lookup_receipt(conn, command_id, "mcp_delegate_child", &payload_hash)
        })? {
            return parse_deduplicated_json(&receipt_json);
        }

        // Load profile & routing rules before opening the workspace write tx (lock order: host.db
        // before workspace.db).
        let (profile_id, routing_rules_json, parent_defaults, parent_options_json) = ws_db
            .with_conn(|conn| {
                let (profile_id, routing_rules_json): (String, String) = conn
                    .query_row(
                        "SELECT profile_id, routing_rules_json FROM workspace_meta LIMIT 1",
                        [],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?
                    .ok_or_else(|| {
                        HostError::NotFound(format!(
                            "workspace '{}' metadata missing",
                            ctx.workspace_id
                        ))
                    })?;
                let parent_row: Option<(String, String, String, String)> = conn
                    .query_row(
                        "SELECT wr.provider_instance_id, wr.model, wr.effort, wr.options_json
                         FROM attempts a
                         JOIN work_requests wr ON wr.request_id = a.request_id
                         WHERE a.attempt_id = ?1",
                        params![ctx.attempt_id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()?;
                let (parent_defaults, parent_opts) = match parent_row {
                    Some((pi, model, effort, opts)) => (
                        Some(ParentExecutionDefaults {
                            provider_instance_id: pi,
                            model,
                            effort,
                        }),
                        opts,
                    ),
                    None => (None, "{}".to_owned()),
                };
                Ok((profile_id, routing_rules_json, parent_defaults, parent_opts))
            })?;
        let profile = self.profiles.get(&profile_id)?;
        let routing_defaults = RoutingDefaults::parse(&routing_rules_json).unwrap_or_default();

        let effective_options_json = match explicit_options_json {
            Some(opts) => opts,
            None => inherit_child_policy_options(&parent_options_json),
        };

        if !input.target_repos.is_empty() {
            ws_db.with_conn(|conn| validate_delegating_attempt(conn, ctx))?;
            self.workspace_manager.materialize_delegation_targets(
                &ctx.workspace_id,
                &session_id,
                &input.target_repos,
            )?;
        }

        let (response, _) = ws_db.with_tx_post_commit(
            |tx| {
                if let Some(receipt_json) =
                    lookup_receipt(tx, command_id, "mcp_delegate_child", &payload_hash)?
                {
                    return Ok((parse_deduplicated_json(&receipt_json)?, Vec::new()));
                }

                let phase: Option<String> = tx
                    .query_row(
                        "SELECT cleanup_phase FROM sessions WHERE session_id = ?1",
                        params![session_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                match phase.as_deref() {
                    Some("active") => {}
                    Some(other) => {
                        return Err(HostError::FailedPrecondition(format!(
                            "cannot delegate child while session '{session_id}' cleanup_phase is '{other}'"
                        )));
                    }
                    None => {
                        return Err(HostError::NotFound(format!(
                            "session '{session_id}' was not found"
                        )));
                    }
                }

                validate_delegating_attempt(tx, ctx)?;

                let session_repos = load_session_repos_conn(tx, &session_id)?;
                let normalized_target_repos =
                    resolve_target_repos(&session_repos, &input.target_repos)?;
                for target_name in &normalized_target_repos {
                    if let Some(repo) = session_repos.iter().find(|r| &r.repo_name == target_name)
                        && repo.checkout_phase == "failed"
                    {
                        return Err(HostError::FailedPrecondition(format!(
                            "session repository '{}' checkout failed; retry checkouts before delegating",
                            repo.repo_name
                        )));
                    }
                }

                let first_repo = normalized_target_repos.first().map(String::as_str);
                let routing_ov = routing_defaults
                    .resolve_for(Some(ConversationKindContext::SessionChild), first_repo);
                let resolved = resolve_delegated_target(
                    &profile,
                    &raw_pi,
                    &raw_provider,
                    &raw_role,
                    "worker",
                    &raw_model,
                    &raw_effort,
                    parent_defaults.as_ref(),
                    &routing_ov,
                )?;
                let resolved_instance = resolved.instance;
                let resolved_model = resolved.model;
                let resolved_effort = resolved.effort;
                let effective_role = resolved.role;
                let driver = provider_kind_to_driver(resolved_instance.provider)?;
                if !execution_supported(driver) {
                    return Err(HostError::Unimplemented(format!(
                        "provider '{}' execution is unavailable on this host",
                        driver.as_str()
                    )));
                }

                let child_title = raw_title.clone().unwrap_or_else(|| {
                    default_child_title(&normalized_target_repos, &prompt)
                });
                let now = now_ms();
                let child_conv_id = format!("conv-{}", Uuid::new_v4());
                let child_request_id = format!("req-{}", Uuid::new_v4());
                let child_user_item_id = format!("item-{}", Uuid::new_v4());
                let delegation_id = format!("del-{}", Uuid::new_v4());
                let target_repos_json = serde_json::to_string(&normalized_target_repos)?;

                tx.execute(
                    "INSERT INTO conversations (
                         conversation_id, kind, session_id, parent_conversation_id, pull_request_id,
                         title, provider_instance_id, pinned_refs_json, snapshot_rel_path,
                         revision, created_at_ms, updated_at_ms
                     ) VALUES (?1, 'session_child', ?2, ?3, NULL, ?4, ?5, '{}', NULL, 1, ?6, ?6)",
                    params![
                        child_conv_id,
                        session_id,
                        ctx.conversation_id,
                        child_title,
                        resolved_instance.provider_instance_id,
                        now
                    ],
                )?;

                let child_req_command_id = format!("{command_id}:req");
                tx.execute(
                    "INSERT INTO work_requests (
                         request_id, command_id, conversation_id, source_kind,
                         provider_instance_id, model, effort, options_json,
                         target_repos_json, anchors_json, prompt, wake_depth,
                         status, created_at_ms, updated_at_ms
                     ) VALUES (?1, ?2, ?3, 'parent_delegation', ?4, ?5, ?6, ?7, ?8, '[]', ?9, 0, 'queued', ?10, ?10)",
                    params![
                        child_request_id,
                        child_req_command_id,
                        child_conv_id,
                        resolved_instance.provider_instance_id,
                        resolved_model,
                        resolved_effort,
                        effective_options_json,
                        target_repos_json,
                        prompt,
                        now
                    ],
                )?;

                tx.execute(
                    "INSERT INTO timeline_items (
                         item_id, conversation_id, item_seq, role, kind, content,
                         anchors_json, attempt_id, metadata_json, created_at_ms
                     ) VALUES (?1, ?2, 1, 'user', 'message', ?3, '[]', NULL, ?4, ?5)",
                    params![
                        child_user_item_id,
                        child_conv_id,
                        prompt,
                        json!({
                            "request_id": child_request_id,
                            "source_kind": "parent_delegation",
                            "delegation_id": delegation_id,
                            "parent_conversation_id": ctx.conversation_id,
                            "parent_attempt_id": ctx.attempt_id,
                        })
                        .to_string(),
                        now
                    ],
                )?;

                tx.execute(
                    "INSERT INTO delegations (
                         delegation_id, command_id, session_id, parent_conversation_id,
                         parent_attempt_id, child_conversation_id, child_request_id,
                         batch_id, wake_parent, status, result_summary,
                         created_at_ms, settled_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'active', '', ?10, NULL)",
                    params![
                        delegation_id,
                        command_id,
                        session_id,
                        ctx.conversation_id,
                        ctx.attempt_id,
                        child_conv_id,
                        child_request_id,
                        batch_id,
                        i64::from(wake_parent),
                        now
                    ],
                )?;

                let repo_summary = if normalized_target_repos.is_empty() {
                    "read-only".to_owned()
                } else {
                    normalized_target_repos.join(", ")
                };
                let card_content = format!(
                    "Delegated child thread '{child_title}' ({repo_summary}): {}",
                    truncate_summary(&prompt)
                );

                let mut evts = Vec::new();
                evts.push(append_system_timeline_item_in_tx(
                    tx,
                    &ctx.conversation_id,
                    "delegation_created",
                    &card_content,
                    Some(&ctx.attempt_id),
                    &json!({
                        "delegation_id": delegation_id,
                        "batch_id": batch_id,
                        "child_conversation_id": child_conv_id,
                        "child_request_id": child_request_id,
                        "title": child_title,
                        "target_repos": normalized_target_repos,
                        "provider_instance_id": resolved_instance.provider_instance_id,
                        "role": effective_role,
                        "model": resolved_model,
                        "effort": resolved_effort,
                        "wake_parent": wake_parent,
                    }),
                    now,
                )?);
                evts.push(append_stream_event(
                    tx,
                    &format!("conversation:{child_conv_id}"),
                    "conversation_created",
                    &json!({
                        "workspace_id": ctx.workspace_id,
                        "conversation_id": child_conv_id,
                        "kind": "session_child",
                        "session_id": session_id,
                        "parent_conversation_id": ctx.conversation_id,
                    }),
                )?);
                evts.push(append_stream_event(
                    tx,
                    &format!("conversation:{child_conv_id}"),
                    "timeline_item_added",
                    &json!({
                        "conversation_id": child_conv_id,
                        "item_id": child_user_item_id,
                        "item_seq": 1,
                        "role": "user",
                        "kind": "message",
                    }),
                )?);
                evts.push(append_stream_event(
                    tx,
                    &format!("conversation:{child_conv_id}"),
                    "work_enqueued",
                    &json!({
                        "conversation_id": child_conv_id,
                        "request_id": child_request_id,
                        "source_kind": "parent_delegation",
                        "status": "queued",
                        "target_repos": normalized_target_repos,
                        "revision": 1,
                    }),
                )?);
                evts.push(append_stream_event(
                    tx,
                    &format!("conversation:{}", ctx.conversation_id),
                    "delegation_created",
                    &json!({
                        "delegation_id": delegation_id,
                        "batch_id": batch_id,
                        "session_id": session_id,
                        "child_conversation_id": child_conv_id,
                        "child_request_id": child_request_id,
                        "target_repos": normalized_target_repos,
                        "wake_parent": wake_parent,
                    }),
                )?);
                evts.push(append_stream_event(
                    tx,
                    &format!("workspace:{}", ctx.workspace_id),
                    "delegation_created",
                    &json!({
                        "delegation_id": delegation_id,
                        "batch_id": batch_id,
                        "session_id": session_id,
                        "child_conversation_id": child_conv_id,
                        "child_request_id": child_request_id,
                        "target_repos": normalized_target_repos,
                        "wake_parent": wake_parent,
                    }),
                )?);

                let resp = json!({
                    "delegation_id": delegation_id,
                    "batch_id": batch_id,
                    "session_id": session_id,
                    "parent_conversation_id": ctx.conversation_id,
                    "parent_attempt_id": ctx.attempt_id,
                    "child_conversation_id": child_conv_id,
                    "child_request_id": child_request_id,
                    "title": child_title,
                    "target_repos": normalized_target_repos,
                    "provider_instance_id": resolved_instance.provider_instance_id,
                    "role": effective_role,
                    "model": resolved_model,
                    "effort": resolved_effort,
                    "wake_parent": wake_parent,
                    "status": "queued",
                    "deduplicated": false,
                });
                insert_receipt(
                    tx,
                    command_id,
                    "mcp_delegate_child",
                    &payload_hash,
                    &resp.to_string(),
                )?;
                Ok((resp, evts))
            },
            |(_, evts)| {
                for evt in evts {
                    self.events.publish_workspace(&ctx.workspace_id, evt.clone());
                }
                Ok(())
            },
        )?;

        Ok(response)
    }

    pub fn mcp_list_child_threads(
        &self,
        ctx: &McpAttemptContext,
        include_settled: bool,
        batch_id_filter: Option<&str>,
    ) -> Result<Value, HostError> {
        let session_id = ctx
            .session_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                HostError::FailedPrecondition(
                    "list_child_threads requires a session context".to_owned(),
                )
            })?;
        let batch_filter = batch_id_filter.map(str::trim).filter(|s| !s.is_empty());
        let ws_db = self.workspaces.open(&ctx.workspace_id)?;

        let children = ws_db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT c.conversation_id, c.title, c.provider_instance_id,
                        c.created_at_ms, c.updated_at_ms,
                        d.delegation_id, d.batch_id, d.wake_parent, d.status, d.result_summary,
                        d.child_request_id,
                        (SELECT wr.request_id FROM work_requests wr
                         WHERE wr.conversation_id = c.conversation_id
                         ORDER BY wr.created_at_ms DESC, wr.rowid DESC LIMIT 1),
                        (SELECT wr.status FROM work_requests wr
                         WHERE wr.conversation_id = c.conversation_id
                         ORDER BY wr.created_at_ms DESC, wr.rowid DESC LIMIT 1),
                        (SELECT wr.target_repos_json FROM work_requests wr
                         WHERE wr.conversation_id = c.conversation_id
                         ORDER BY wr.created_at_ms DESC, wr.rowid DESC LIMIT 1),
                        (SELECT a.attempt_id FROM attempts a
                         JOIN work_requests wr ON wr.request_id = a.request_id
                         WHERE wr.conversation_id = c.conversation_id
                         ORDER BY a.created_at_ms DESC, a.rowid DESC LIMIT 1),
                        (SELECT a.status FROM attempts a
                         JOIN work_requests wr ON wr.request_id = a.request_id
                         WHERE wr.conversation_id = c.conversation_id
                         ORDER BY a.created_at_ms DESC, a.rowid DESC LIMIT 1),
                        (SELECT COUNT(*) FROM work_requests wr
                         WHERE wr.conversation_id = c.conversation_id AND wr.status = 'queued'),
                        (SELECT COUNT(*) FROM runtime_requests rr
                         WHERE rr.conversation_id = c.conversation_id AND rr.status = 'pending')
                 FROM conversations c
                 LEFT JOIN delegations d
                   ON d.delegation_id = (
                       SELECT d2.delegation_id FROM delegations d2
                       WHERE d2.child_conversation_id = c.conversation_id
                       ORDER BY d2.created_at_ms DESC, d2.rowid DESC LIMIT 1
                   )
                 WHERE c.session_id = ?1 AND c.kind = 'session_child'
                 ORDER BY c.created_at_ms ASC, c.rowid ASC",
            )?;

            let mut rows = stmt.query(params![session_id])?;
            let mut out = Vec::new();
            while let Some(row) = rows.next()? {
                let conv_id: String = row.get(0)?;
                let title: String = row.get(1)?;
                let provider_instance_id: String = row.get(2)?;
                let created_at_ms: i64 = row.get(3)?;
                let updated_at_ms: i64 = row.get(4)?;
                let delegation_id: Option<String> = row.get(5)?;
                let batch_id: Option<String> = row.get(6)?;
                let wake_parent: Option<i64> = row.get(7)?;
                let delegation_status: Option<String> = row.get(8)?;
                let result_summary: Option<String> = row.get(9)?;
                let delegated_request_id: Option<String> = row.get(10)?;
                let latest_request_id: Option<String> = row.get(11)?;
                let latest_request_status: Option<String> = row.get(12)?;
                let target_repos_json: Option<String> = row.get(13)?;
                let latest_attempt_id: Option<String> = row.get(14)?;
                let latest_attempt_status: Option<String> = row.get(15)?;
                let queued_count: i64 = row.get(16)?;
                let pending_request_count: i64 = row.get(17)?;

                if let Some(filter) = batch_filter
                    && batch_id.as_deref() != Some(filter)
                {
                    continue;
                }

                let is_settled = matches!(
                    delegation_status.as_deref(),
                    Some("completed" | "failed" | "cancelled")
                ) && !matches!(
                    latest_request_status.as_deref(),
                    Some("queued" | "running" | "uncertain")
                );
                if !include_settled && is_settled {
                    continue;
                }

                let mut lock_stmt = conn.prepare(
                    "SELECT wr.repo_name
                     FROM session_repos tr
                     JOIN workspace_repos wr ON wr.workspace_repo_id = tr.workspace_repo_id
                     JOIN attempts a ON a.attempt_id = tr.write_lock_attempt_id
                     JOIN work_requests req ON req.request_id = a.request_id
                     WHERE tr.session_id = ?1 AND req.conversation_id = ?2
                     ORDER BY wr.repo_name ASC",
                )?;
                let locked_repos: Vec<String> = lock_stmt
                    .query_map(params![session_id, conv_id], |r| r.get(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                drop(lock_stmt);

                let target_repos: Vec<String> = target_repos_json
                    .as_deref()
                    .and_then(|raw| serde_json::from_str(raw).ok())
                    .unwrap_or_default();

                out.push(json!({
                    "conversation_id": conv_id,
                    "title": title,
                    "provider_instance_id": provider_instance_id,
                    "delegation_id": delegation_id,
                    "batch_id": batch_id,
                    "delegation_status": delegation_status,
                    "wake_parent": wake_parent.map(|v| v != 0),
                    "delegated_request_id": delegated_request_id,
                    "latest_request_id": latest_request_id,
                    "latest_request_status": latest_request_status,
                    "latest_attempt_id": latest_attempt_id,
                    "latest_attempt_status": latest_attempt_status,
                    "target_repos": target_repos,
                    "locked_repos": locked_repos,
                    "queued_count": queued_count,
                    "pending_request_count": pending_request_count,
                    "blocked": delegation_status.as_deref() == Some("blocked"),
                    "result_summary": result_summary.unwrap_or_default(),
                    "created_at_ms": created_at_ms,
                    "updated_at_ms": updated_at_ms,
                }));
            }
            Ok(out)
        })?;

        Ok(json!({
            "session_id": session_id,
            "children": children,
        }))
    }

    pub fn mcp_read_child_result(
        &self,
        ctx: &McpAttemptContext,
        child_conversation_id: Option<&str>,
        delegation_id: Option<&str>,
    ) -> Result<Value, HostError> {
        let session_id = ctx
            .session_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                HostError::FailedPrecondition(
                    "read_child_result requires a session context".to_owned(),
                )
            })?;
        let conv_selector = child_conversation_id
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let del_selector = delegation_id.map(str::trim).filter(|s| !s.is_empty());
        if conv_selector.is_none() && del_selector.is_none() {
            return Err(HostError::InvalidArgument(
                "either child_conversation_id or delegation_id is required".to_owned(),
            ));
        }

        let ws_db = self.workspaces.open(&ctx.workspace_id)?;
        let ws_dir = ws_db.workspace_dir().to_path_buf();

        let (
            resolved_conv_id,
            title,
            provider_instance_id,
            delegation_val,
            latest_request_val,
            latest_attempt_val,
            latest_assistant_message,
            progress_updates,
            blockers,
            pending_requests,
            checkpoint_rows,
        ) = ws_db.with_conn(|conn| {
            let resolved_conv_id = if let Some(del_id) = del_selector {
                let row: Option<(String, String)> = conn
                    .query_row(
                        "SELECT child_conversation_id, session_id FROM delegations WHERE delegation_id = ?1",
                        params![del_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((cid, del_session_id)) = row else {
                    return Err(HostError::NotFound(format!(
                        "delegation '{del_id}' was not found"
                    )));
                };
                if del_session_id != session_id {
                    return Err(HostError::InvalidArgument(format!(
                        "delegation '{del_id}' does not belong to session '{session_id}'"
                    )));
                }
                if let Some(explicit_cid) = conv_selector
                    && explicit_cid != cid
                {
                    return Err(HostError::InvalidArgument(format!(
                        "delegation '{del_id}' belongs to conversation '{cid}', not '{explicit_cid}'"
                    )));
                }
                cid
            } else {
                conv_selector.unwrap().to_owned()
            };

            let conv_row: Option<(String, Option<String>, String, String)> = conn
                .query_row(
                    "SELECT kind, session_id, title, provider_instance_id
                     FROM conversations WHERE conversation_id = ?1",
                    params![resolved_conv_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let Some((kind, conv_session_id, title, provider_instance_id)) = conv_row else {
                return Err(HostError::NotFound(format!(
                    "child conversation '{resolved_conv_id}' was not found"
                )));
            };
            if kind != "session_child" || conv_session_id.as_deref() != Some(session_id) {
                return Err(HostError::InvalidArgument(format!(
                    "conversation '{resolved_conv_id}' is not a child thread of session '{session_id}'"
                )));
            }

            let delegation_row: Option<(
                String,
                String,
                String,
                bool,
                String,
                String,
                i64,
                Option<i64>,
            )> = if let Some(del_id) = del_selector {
                conn.query_row(
                    "SELECT delegation_id, batch_id, child_request_id, wake_parent, status,
                            result_summary, created_at_ms, settled_at_ms
                     FROM delegations WHERE delegation_id = ?1",
                    params![del_id],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get::<_, i64>(3)? != 0,
                            r.get(4)?,
                            r.get(5)?,
                            r.get(6)?,
                            r.get(7)?,
                        ))
                    },
                )
                .optional()?
            } else {
                conn.query_row(
                    "SELECT delegation_id, batch_id, child_request_id, wake_parent, status,
                            result_summary, created_at_ms, settled_at_ms
                     FROM delegations
                     WHERE child_conversation_id = ?1
                     ORDER BY created_at_ms DESC, rowid DESC LIMIT 1",
                    params![resolved_conv_id],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get::<_, i64>(3)? != 0,
                            r.get(4)?,
                            r.get(5)?,
                            r.get(6)?,
                            r.get(7)?,
                        ))
                    },
                )
                .optional()?
            };

            let target_request_id = delegation_row.as_ref().map(|d| d.2.clone());
            let delegation_val = delegation_row.map(
                |(del_id, batch_id, child_req_id, wake, status, summary, created, settled)| {
                    json!({
                        "delegation_id": del_id,
                        "batch_id": batch_id,
                        "child_request_id": child_req_id,
                        "wake_parent": wake,
                        "status": status,
                        "result_summary": summary,
                        "created_at_ms": created,
                        "settled_at_ms": settled,
                    })
                },
            );

            let latest_request_row: Option<(String, String, String, String, String, String)> =
                if let Some(req_id) = target_request_id.as_deref() {
                    conn.query_row(
                        "SELECT request_id, source_kind, status, model, effort, target_repos_json
                         FROM work_requests WHERE request_id = ?1",
                        params![req_id],
                        |r| {
                            Ok((
                                r.get(0)?,
                                r.get(1)?,
                                r.get(2)?,
                                r.get(3)?,
                                r.get(4)?,
                                r.get(5)?,
                            ))
                        },
                    )
                    .optional()?
                } else {
                    conn.query_row(
                        "SELECT request_id, source_kind, status, model, effort, target_repos_json
                         FROM work_requests
                         WHERE conversation_id = ?1
                         ORDER BY created_at_ms DESC, rowid DESC LIMIT 1",
                        params![resolved_conv_id],
                        |r| {
                            Ok((
                                r.get(0)?,
                                r.get(1)?,
                                r.get(2)?,
                                r.get(3)?,
                                r.get(4)?,
                                r.get(5)?,
                            ))
                        },
                    )
                    .optional()?
                };

            let effective_req_id = latest_request_row.as_ref().map(|r| r.0.clone());
            let latest_request_val = latest_request_row.map(
                |(req_id, source_kind, status, model, effort, target_json)| {
                    let target_repos: Vec<String> =
                        serde_json::from_str(&target_json).unwrap_or_default();
                    json!({
                        "request_id": req_id,
                        "source_kind": source_kind,
                        "status": status,
                        "model": model,
                        "effort": effort,
                        "target_repos": target_repos,
                    })
                },
            );

            let latest_attempt_row: Option<(
                String,
                i32,
                String,
                String,
                String,
                String,
                String,
                Option<i64>,
            )> = if let Some(req_id) = effective_req_id.as_deref() {
                conn.query_row(
                    "SELECT attempt_id, attempt_no, status, cwd, locked_repos_json,
                            summary, error_message, completed_at_ms
                     FROM attempts
                     WHERE request_id = ?1
                     ORDER BY attempt_no DESC LIMIT 1",
                    params![req_id],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                            r.get(6)?,
                            r.get(7)?,
                        ))
                    },
                )
                .optional()?
            } else {
                None
            };
            let latest_attempt_id = latest_attempt_row.as_ref().map(|a| a.0.clone());
            let latest_attempt_val = latest_attempt_row.map(
                |(att_id, att_no, status, cwd, locked_json, summary, err, completed_at)| {
                    let locked_repos: Vec<String> =
                        serde_json::from_str(&locked_json).unwrap_or_default();
                    json!({
                        "attempt_id": att_id,
                        "attempt_no": att_no,
                        "status": status,
                        "cwd": cwd,
                        "locked_repos": locked_repos,
                        "summary": summary,
                        "error_message": err,
                        "completed_at_ms": completed_at,
                    })
                },
            );

            let (latest_assistant_message, progress_updates, blockers, pending_requests) =
                if let Some(req_id) = effective_req_id.as_deref() {
                    let latest_msg: Option<String> = conn
                        .query_row(
                            "SELECT content FROM timeline_items
                             WHERE conversation_id = ?1
                               AND role = 'assistant'
                               AND kind = 'message'
                               AND (
                                   json_extract(metadata_json, '$.request_id') = ?2
                                   OR attempt_id IN (
                                       SELECT attempt_id FROM attempts WHERE request_id = ?2
                                   )
                               )
                             ORDER BY item_seq DESC LIMIT 1",
                            params![resolved_conv_id, req_id],
                            |r| r.get(0),
                        )
                        .optional()?;

                    let mut prog_stmt = conn.prepare(
                        "SELECT content, metadata_json, created_at_ms
                         FROM timeline_items
                         WHERE conversation_id = ?1
                           AND kind = 'progress'
                           AND (
                               json_extract(metadata_json, '$.request_id') = ?2
                               OR attempt_id IN (
                                   SELECT attempt_id FROM attempts WHERE request_id = ?2
                               )
                           )
                         ORDER BY item_seq ASC",
                    )?;
                    let progress: Vec<Value> = prog_stmt
                        .query_map(params![resolved_conv_id, req_id], |r| {
                            let content: String = r.get(0)?;
                            let meta_str: String = r.get(1)?;
                            let created_at_ms: i64 = r.get(2)?;
                            let meta: Value =
                                serde_json::from_str(&meta_str).unwrap_or_else(|_| json!({}));
                            Ok(json!({
                                "summary": content,
                                "detail": meta.get("detail").cloned().unwrap_or(Value::Null),
                                "percent": meta.get("percent").cloned().unwrap_or(Value::Null),
                                "created_at_ms": created_at_ms,
                            }))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    drop(prog_stmt);

                    let mut blk_stmt = conn.prepare(
                        "SELECT content, metadata_json, created_at_ms
                         FROM timeline_items
                         WHERE conversation_id = ?1
                           AND kind = 'blocker'
                           AND (
                               json_extract(metadata_json, '$.request_id') = ?2
                               OR attempt_id IN (
                                   SELECT attempt_id FROM attempts WHERE request_id = ?2
                               )
                           )
                         ORDER BY item_seq ASC",
                    )?;
                    let blks: Vec<Value> = blk_stmt
                        .query_map(params![resolved_conv_id, req_id], |r| {
                            let content: String = r.get(0)?;
                            let meta_str: String = r.get(1)?;
                            let created_at_ms: i64 = r.get(2)?;
                            let meta: Value =
                                serde_json::from_str(&meta_str).unwrap_or_else(|_| json!({}));
                            Ok(json!({
                                "reason": content,
                                "suggested_options": meta.get("suggested_options").cloned().unwrap_or_else(|| json!([])),
                                "created_at_ms": created_at_ms,
                            }))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    drop(blk_stmt);

                    let mut rr_stmt = conn.prepare(
                        "SELECT rr.runtime_request_id, rr.kind, rr.title, rr.detail,
                                rr.options_json, rr.created_at_ms
                         FROM runtime_requests rr
                         JOIN attempts a ON a.attempt_id = rr.attempt_id
                         WHERE rr.conversation_id = ?1
                           AND rr.status = 'pending'
                           AND a.request_id = ?2
                         ORDER BY rr.created_at_ms ASC",
                    )?;
                    let pending: Vec<Value> = rr_stmt
                        .query_map(params![resolved_conv_id, req_id], |r| {
                            let opts_str: String = r.get(4)?;
                            let opts: Vec<String> =
                                serde_json::from_str(&opts_str).unwrap_or_default();
                            Ok(json!({
                                "runtime_request_id": r.get::<_, String>(0)?,
                                "kind": r.get::<_, String>(1)?,
                                "title": r.get::<_, String>(2)?,
                                "detail": r.get::<_, String>(3)?,
                                "options": opts,
                                "created_at_ms": r.get::<_, i64>(5)?,
                            }))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    drop(rr_stmt);

                    (latest_msg, progress, blks, pending)
                } else {
                    (None, Vec::new(), Vec::new(), Vec::new())
                };

            let checkpoint_rows: Vec<(String, String, String, String, Option<String>, Option<String>)> =
                if let Some(att_id) = latest_attempt_id.as_deref() {
                    let mut cp_stmt = conn.prepare(
                        "SELECT ac.workspace_repo_id, wr.repo_name, ac.canonical_rel_path,
                                ac.before_oid, ac.after_oid, ac.head_oid
                         FROM attempt_checkpoints ac
                         JOIN workspace_repos wr ON wr.workspace_repo_id = ac.workspace_repo_id
                         WHERE ac.attempt_id = ?1
                         ORDER BY wr.repo_name ASC",
                    )?;
                    let rows = cp_stmt
                        .query_map(params![att_id], |r| {
                            Ok((
                                r.get(0)?,
                                r.get(1)?,
                                r.get(2)?,
                                r.get(3)?,
                                r.get(4)?,
                                r.get(5)?,
                            ))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    rows
                } else {
                    Vec::new()
                };

            Ok((
                resolved_conv_id,
                title,
                provider_instance_id,
                delegation_val,
                latest_request_val,
                latest_attempt_val,
                latest_assistant_message,
                progress_updates,
                blockers,
                pending_requests,
                checkpoint_rows,
            ))
        })?;

        let mut checkpoints = Vec::with_capacity(checkpoint_rows.len());
        let mut total_added = 0_i32;
        let mut total_deleted = 0_i32;
        for (repo_id, repo_name, canonical_rel_path, before_oid, after_oid, head_oid) in
            checkpoint_rows
        {
            let (lines_added, lines_deleted) = if let Some(after) = after_oid.as_deref() {
                let repo_path = ws_dir.join(&canonical_rel_path);
                self.checkout_io_locks.with_repo_io_locks(
                    &ctx.workspace_id,
                    session_id,
                    std::slice::from_ref(&repo_id),
                    || {
                        compute_repo_diff_commits(
                            &repo_path,
                            &before_oid,
                            after,
                            head_oid.as_deref(),
                        )
                        .map(|d| (d.lines_added, d.lines_deleted))
                        .unwrap_or((0, 0))
                    },
                )
            } else {
                (0, 0)
            };
            total_added = total_added.saturating_add(lines_added);
            total_deleted = total_deleted.saturating_add(lines_deleted);
            checkpoints.push(json!({
                "workspace_repo_id": repo_id,
                "repo_name": repo_name,
                "before_oid": before_oid,
                "after_oid": after_oid,
                "head_oid": head_oid,
                "lines_added": lines_added,
                "lines_deleted": lines_deleted,
            }));
        }

        Ok(json!({
            "session_id": session_id,
            "child_conversation_id": resolved_conv_id,
            "title": title,
            "provider_instance_id": provider_instance_id,
            "delegation": delegation_val,
            "work_request": latest_request_val,
            "attempt": latest_attempt_val,
            "latest_assistant_message": latest_assistant_message,
            "progress_updates": progress_updates,
            "blockers": blockers,
            "pending_requests": pending_requests,
            "checkpoints": checkpoints,
            "total_lines_added": total_added,
            "total_lines_deleted": total_deleted,
        }))
    }

    /// Records a progress update for a running `session_child` attempt.
    /// Invariant: progress reports NEVER end an attempt or settle a delegation.
    pub fn mcp_report_progress(
        &self,
        ctx: &McpAttemptContext,
        summary: &str,
        detail: Option<&str>,
        percent: Option<i64>,
        command_id: &str,
    ) -> Result<Value, HostError> {
        if ctx.conversation_kind != "session_child" {
            return Err(HostError::FailedPrecondition(
                "report_progress is only available inside session_child conversations".to_owned(),
            ));
        }
        let summary = require_text(summary, "summary is required")?.to_owned();
        let detail_opt = detail
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        if let Some(pct) = percent
            && !(0..=100).contains(&pct)
        {
            return Err(HostError::InvalidArgument(
                "percent must be between 0 and 100".to_owned(),
            ));
        }

        let payload_hash = hash_payload(&json!({
            "workspace_id": ctx.workspace_id,
            "conversation_id": ctx.conversation_id,
            "attempt_id": ctx.attempt_id,
            "summary": summary,
            "detail": detail_opt,
            "percent": percent,
        }));
        let ws_db = self.workspaces.open(&ctx.workspace_id)?;

        if let Some(receipt_json) = ws_db.with_conn(|conn| {
            lookup_receipt(conn, command_id, "mcp_report_progress", &payload_hash)
        })? {
            return parse_deduplicated_json(&receipt_json);
        }

        let (resp, _) = ws_db.with_tx_post_commit(
            |tx| {
                if let Some(receipt_json) =
                    lookup_receipt(tx, command_id, "mcp_report_progress", &payload_hash)?
                {
                    return Ok((parse_deduplicated_json(&receipt_json)?, Vec::new()));
                }

                let att_row: Option<(String, String)> = tx
                    .query_row(
                        "SELECT a.status, a.request_id FROM attempts a WHERE a.attempt_id = ?1",
                        params![ctx.attempt_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((att_status, req_id)) = att_row else {
                    return Err(HostError::NotFound(format!(
                        "attempt '{}' was not found",
                        ctx.attempt_id
                    )));
                };
                if !matches!(
                    att_status.as_str(),
                    "dispatching" | "running" | "waiting_for_input"
                ) {
                    return Err(HostError::FailedPrecondition(format!(
                        "cannot report progress for attempt '{}' in status '{att_status}'",
                        ctx.attempt_id
                    )));
                }

                let now = now_ms();
                let next_seq: i64 = tx.query_row(
                    "SELECT COALESCE(MAX(item_seq), 0) + 1
                     FROM timeline_items WHERE conversation_id = ?1",
                    params![ctx.conversation_id],
                    |r| r.get(0),
                )?;
                let item_id = format!("item-{}", Uuid::new_v4());
                tx.execute(
                    "INSERT INTO timeline_items (
                         item_id, conversation_id, item_seq, role, kind, content,
                         anchors_json, attempt_id, metadata_json, created_at_ms
                     ) VALUES (?1, ?2, ?3, 'assistant', 'progress', ?4, '[]', ?5, ?6, ?7)",
                    params![
                        item_id,
                        ctx.conversation_id,
                        next_seq,
                        summary,
                        ctx.attempt_id,
                        json!({
                            "request_id": req_id,
                            "detail": detail_opt,
                            "percent": percent,
                        })
                        .to_string(),
                        now
                    ],
                )?;
                tx.execute(
                    "UPDATE conversations
                     SET revision = revision + 1, updated_at_ms = ?1
                     WHERE conversation_id = ?2",
                    params![now, ctx.conversation_id],
                )?;

                let mut evts = Vec::new();
                evts.push(append_stream_event(
                    tx,
                    &format!("conversation:{}", ctx.conversation_id),
                    "timeline_item_added",
                    &json!({
                        "conversation_id": ctx.conversation_id,
                        "item_id": item_id,
                        "item_seq": next_seq,
                        "role": "assistant",
                        "kind": "progress",
                        "attempt_id": ctx.attempt_id,
                    }),
                )?);
                evts.push(append_stream_event(
                    tx,
                    &format!("conversation:{}", ctx.conversation_id),
                    "child_progress_reported",
                    &json!({
                        "conversation_id": ctx.conversation_id,
                        "attempt_id": ctx.attempt_id,
                        "summary": summary,
                        "detail": detail_opt,
                        "percent": percent,
                    }),
                )?);

                // If this request is a delegated child request, mirror a lightweight progress
                // stream event to the parent conversation without altering attempt/delegation state.
                let parent_del: Option<(String, String)> = tx
                    .query_row(
                        "SELECT delegation_id, parent_conversation_id
                         FROM delegations
                         WHERE child_request_id = ?1
                         LIMIT 1",
                        params![req_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                if let Some((del_id, parent_conv_id)) = parent_del {
                    evts.push(append_stream_event(
                        tx,
                        &format!("conversation:{parent_conv_id}"),
                        "child_progress_reported",
                        &json!({
                            "delegation_id": del_id,
                            "child_conversation_id": ctx.conversation_id,
                            "attempt_id": ctx.attempt_id,
                            "summary": summary,
                            "detail": detail_opt,
                            "percent": percent,
                        }),
                    )?);
                }

                let resp = json!({
                    "recorded": true,
                    "conversation_id": ctx.conversation_id,
                    "attempt_id": ctx.attempt_id,
                    "item_id": item_id,
                    "summary": summary,
                    "detail": detail_opt,
                    "percent": percent,
                    "attempt_status": att_status,
                    "deduplicated": false,
                });
                insert_receipt(
                    tx,
                    command_id,
                    "mcp_report_progress",
                    &payload_hash,
                    &resp.to_string(),
                )?;
                Ok((resp, evts))
            },
            |(_, evts)| {
                for evt in evts {
                    self.events
                        .publish_workspace(&ctx.workspace_id, evt.clone());
                }
                Ok(())
            },
        )?;

        Ok(resp)
    }

    /// Records an explicit blocker for a `session_child` attempt, surfacing it immediately in
    /// `session_main` (when linked to a delegation) and the developer's Inbox while suppressing
    /// automatic `wake_parent`. Direct user follow-ups stay isolated from delegation settlement.
    pub fn mcp_report_blocker(
        &self,
        ctx: &McpAttemptContext,
        reason: &str,
        suggested_options: &[String],
        command_id: &str,
    ) -> Result<Value, HostError> {
        if ctx.conversation_kind != "session_child" {
            return Err(HostError::FailedPrecondition(
                "report_blocker is only available inside session_child conversations".to_owned(),
            ));
        }
        let session_id = ctx
            .session_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                HostError::FailedPrecondition(
                    "report_blocker requires a session context".to_owned(),
                )
            })?
            .to_owned();
        let reason = require_text(reason, "reason is required")?.to_owned();
        let normalized_options: Vec<String> = suggested_options
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();

        let payload_hash = hash_payload(&json!({
            "workspace_id": ctx.workspace_id,
            "session_id": session_id,
            "conversation_id": ctx.conversation_id,
            "attempt_id": ctx.attempt_id,
            "reason": reason,
            "suggested_options": normalized_options,
        }));
        let ws_db = self.workspaces.open(&ctx.workspace_id)?;

        if let Some(receipt_json) = ws_db.with_conn(|conn| {
            lookup_receipt(conn, command_id, "mcp_report_blocker", &payload_hash)
        })? {
            return parse_deduplicated_json(&receipt_json);
        }

        let ((resp, inbox_notice), _) = ws_db.with_tx_post_commit(
            |tx| {
                if let Some(receipt_json) =
                    lookup_receipt(tx, command_id, "mcp_report_blocker", &payload_hash)?
                {
                    return Ok(((parse_deduplicated_json(&receipt_json)?, None), Vec::new()));
                }

                let att_row: Option<(String, String)> = tx
                    .query_row(
                        "SELECT a.status, a.request_id FROM attempts a WHERE a.attempt_id = ?1",
                        params![ctx.attempt_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((att_status, req_id)) = att_row else {
                    return Err(HostError::NotFound(format!(
                        "attempt '{}' was not found",
                        ctx.attempt_id
                    )));
                };
                if !matches!(
                    att_status.as_str(),
                    "dispatching" | "running" | "waiting_for_input"
                ) {
                    return Err(HostError::FailedPrecondition(format!(
                        "cannot report blocker for attempt '{}' in status '{att_status}'",
                        ctx.attempt_id
                    )));
                }

                let child_title: String = tx
                    .query_row(
                        "SELECT title FROM conversations WHERE conversation_id = ?1",
                        params![ctx.conversation_id],
                        |r| r.get(0),
                    )
                    .optional()?
                    .unwrap_or_default();

                let now = now_ms();
                let next_seq: i64 = tx.query_row(
                    "SELECT COALESCE(MAX(item_seq), 0) + 1
                     FROM timeline_items WHERE conversation_id = ?1",
                    params![ctx.conversation_id],
                    |r| r.get(0),
                )?;
                let item_id = format!("item-{}", Uuid::new_v4());
                tx.execute(
                    "INSERT INTO timeline_items (
                         item_id, conversation_id, item_seq, role, kind, content,
                         anchors_json, attempt_id, metadata_json, created_at_ms
                     ) VALUES (?1, ?2, ?3, 'assistant', 'blocker', ?4, '[]', ?5, ?6, ?7)",
                    params![
                        item_id,
                        ctx.conversation_id,
                        next_seq,
                        reason,
                        ctx.attempt_id,
                        json!({
                            "request_id": req_id,
                            "reason": reason,
                            "suggested_options": normalized_options,
                        })
                        .to_string(),
                        now
                    ],
                )?;
                tx.execute(
                    "UPDATE conversations
                     SET revision = revision + 1, updated_at_ms = ?1
                     WHERE conversation_id = ?2",
                    params![now, ctx.conversation_id],
                )?;

                let mut evts = Vec::new();
                evts.push(append_stream_event(
                    tx,
                    &format!("conversation:{}", ctx.conversation_id),
                    "timeline_item_added",
                    &json!({
                        "conversation_id": ctx.conversation_id,
                        "item_id": item_id,
                        "item_seq": next_seq,
                        "role": "assistant",
                        "kind": "blocker",
                        "attempt_id": ctx.attempt_id,
                    }),
                )?);

                // Match strictly on `child_request_id = req_id` so direct user follow-ups inside a
                // `session_child` never re-settle or overwrite an earlier delegation.
                let del_row: Option<(String, String, String)> = tx
                    .query_row(
                        "SELECT delegation_id, batch_id, parent_conversation_id
                         FROM delegations
                         WHERE child_request_id = ?1
                         LIMIT 1",
                        params![req_id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;

                let (delegation_id_opt, inbox_notice) =
                    if let Some((del_id, batch_id, parent_conv_id)) = del_row {
                        tx.execute(
                            "UPDATE delegations
                             SET status = 'blocked', result_summary = ?1, settled_at_ms = ?2
                             WHERE delegation_id = ?3",
                            params![reason, now, del_id],
                        )?;
                        let label = if child_title.trim().is_empty() {
                            ctx.conversation_id.as_str()
                        } else {
                            child_title.as_str()
                        };
                        evts.push(append_system_timeline_item_in_tx(
                            tx,
                            &parent_conv_id,
                            "child_blocker",
                            &format!("Child thread '{label}' reported a blocker: {reason}"),
                            None,
                            &json!({
                                "delegation_id": del_id,
                                "batch_id": batch_id,
                                "child_conversation_id": ctx.conversation_id,
                                "child_request_id": req_id,
                                "child_attempt_id": ctx.attempt_id,
                                "child_title": child_title,
                                "reason": reason,
                                "suggested_options": normalized_options,
                            }),
                            now,
                        )?);
                        evts.push(append_stream_event(
                            tx,
                            &format!("conversation:{parent_conv_id}"),
                            "delegation_blocked",
                            &json!({
                                "delegation_id": del_id,
                                "batch_id": batch_id,
                                "session_id": session_id,
                                "child_conversation_id": ctx.conversation_id,
                                "reason": reason,
                            }),
                        )?);
                        evts.push(append_stream_event(
                            tx,
                            &format!("workspace:{}", ctx.workspace_id),
                            "delegation_blocked",
                            &json!({
                                "delegation_id": del_id,
                                "batch_id": batch_id,
                                "session_id": session_id,
                                "child_conversation_id": ctx.conversation_id,
                                "reason": reason,
                            }),
                        )?);
                        let notice = PendingInboxUpsert {
                            workspace_id: ctx.workspace_id.clone(),
                            session_id: session_id.clone(),
                            conversation_id: ctx.conversation_id.clone(),
                            source_kind: "delegation_blocker",
                            source_id: del_id.clone(),
                            severity: "attention",
                            title: "Child thread blocked".to_owned(),
                            body: reason.clone(),
                        };
                        (Some(del_id), Some(notice))
                    } else {
                        evts.push(append_stream_event(
                            tx,
                            &format!("conversation:{}", ctx.conversation_id),
                            "child_blocker_reported",
                            &json!({
                                "conversation_id": ctx.conversation_id,
                                "attempt_id": ctx.attempt_id,
                                "reason": reason,
                            }),
                        )?);
                        let notice = PendingInboxUpsert {
                            workspace_id: ctx.workspace_id.clone(),
                            session_id: session_id.clone(),
                            conversation_id: ctx.conversation_id.clone(),
                            source_kind: "child_blocker",
                            source_id: ctx.attempt_id.clone(),
                            severity: "attention",
                            title: "Child thread blocked".to_owned(),
                            body: reason.clone(),
                        };
                        (None, Some(notice))
                    };

                let resp = json!({
                    "recorded": true,
                    "delegation_id": delegation_id_opt,
                    "conversation_id": ctx.conversation_id,
                    "attempt_id": ctx.attempt_id,
                    "item_id": item_id,
                    "status": "blocked",
                    "reason": reason,
                    "suggested_options": normalized_options,
                    "deduplicated": false,
                });
                insert_receipt(
                    tx,
                    command_id,
                    "mcp_report_blocker",
                    &payload_hash,
                    &resp.to_string(),
                )?;
                Ok(((resp, inbox_notice), evts))
            },
            |(_, evts)| {
                for evt in evts {
                    self.events
                        .publish_workspace(&ctx.workspace_id, evt.clone());
                }
                Ok(())
            },
        )?;

        if let Some(notice) = inbox_notice {
            let _ = self.inbox.upsert_live_item(
                &notice.workspace_id,
                &notice.session_id,
                &notice.conversation_id,
                notice.source_kind,
                &notice.source_id,
                notice.severity,
                &notice.title,
                &notice.body,
            );
        }

        Ok(resp)
    }

    /// Strictly non-blocking per-repo dynamic write-lock acquisition under `checkout_io_locks`.
    ///
    /// - If already held by `ctx.attempt_id`: returns `status = "acquired"` (`already_held = true`).
    /// - If held by another attempt: immediately returns `status = "locked_by"` naming the holding
    ///   thread (eliminating AB-BA deadlocks).
    /// - If unlocked: captures the baseline `before` checkpoint on disk and atomically claims the
    ///   write lock + `attempt_checkpoints` row + `attempts.locked_repos_json` in ONE SQLite tx.
    pub fn mcp_acquire_repo_write_lock(
        &self,
        ctx: &McpAttemptContext,
        repo_selector: &str,
        command_id: &str,
    ) -> Result<Value, HostError> {
        if !matches!(
            ctx.conversation_kind.as_str(),
            "session_main" | "session_child"
        ) {
            return Err(HostError::FailedPrecondition(
                "acquire_repo_write_lock is only available inside session_main or session_child conversations"
                    .to_owned(),
            ));
        }
        let session_id = ctx
            .session_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                HostError::FailedPrecondition(
                    "acquire_repo_write_lock requires a session context".to_owned(),
                )
            })?
            .to_owned();
        let selector = require_text(repo_selector, "repo is required")?.to_owned();
        let payload_hash = hash_payload(&json!({
            "workspace_id": ctx.workspace_id,
            "session_id": session_id,
            "conversation_id": ctx.conversation_id,
            "attempt_id": ctx.attempt_id,
            "repo": selector,
        }));

        self.with_command_lock(command_id, || {
            let ws_db = self.workspaces.open(&ctx.workspace_id)?;
            if let Some(receipt_json) = ws_db.with_conn(|conn| {
                lookup_receipt(
                    conn,
                    command_id,
                    "mcp_acquire_repo_write_lock",
                    &payload_hash,
                )
            })? {
                return parse_deduplicated_json(&receipt_json);
            }

            let target_repo = ws_db.with_conn(|conn| {
                load_session_repos_conn(conn, &session_id)?
                    .into_iter()
                    .find(|r| r.repo_name == selector || r.workspace_repo_id == selector)
                    .ok_or_else(|| HostError::NotFound(format!(
                        "repository '{selector}' is not part of session '{session_id}'"
                    )))
            })?;
            let ws_dir = ws_db.workspace_dir().to_path_buf();
            let repo_id = target_repo.workspace_repo_id.clone();
            let repo_name = target_repo.repo_name.clone();
            let repo_rel_path = target_repo.canonical_rel_path.clone();

            enum LockInspection {
                AlreadyHeld {
                    before_ref: Option<String>,
                    before_oid: Option<String>,
                    locked_repos: Vec<String>,
                },
                LockedBy {
                    holder_attempt_id: String,
                    holder_conversation_id: String,
                    holder_conversation_kind: String,
                    holder_conversation_title: String,
                },
                Free,
            }

            let inspect_lock_state = |conn: &Connection| -> Result<LockInspection, HostError> {
                let phase: Option<String> = conn
                    .query_row(
                        "SELECT cleanup_phase FROM sessions WHERE session_id = ?1",
                        params![session_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                if phase.as_deref() != Some("active") {
                    return Err(HostError::FailedPrecondition(format!(
                        "cannot acquire repo write lock while session '{session_id}' cleanup_phase is '{}'",
                        phase.as_deref().unwrap_or("missing")
                    )));
                }

                let att_row: Option<(String, String)> = conn
                    .query_row(
                        "SELECT status, locked_repos_json FROM attempts WHERE attempt_id = ?1",
                        params![ctx.attempt_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((att_status, locked_json)) = att_row else {
                    return Err(HostError::NotFound(format!(
                        "attempt '{}' was not found",
                        ctx.attempt_id
                    )));
                };
                if !matches!(
                    att_status.as_str(),
                    "dispatching" | "running" | "waiting_for_input"
                ) {
                    return Err(HostError::FailedPrecondition(format!(
                        "attempt '{}' in status '{att_status}' cannot acquire write locks",
                        ctx.attempt_id
                    )));
                }

                let repo_state: Option<(String, Option<String>)> = conn
                    .query_row(
                        "SELECT checkout_phase, write_lock_attempt_id
                         FROM session_repos
                         WHERE session_id = ?1 AND workspace_repo_id = ?2",
                        params![session_id, repo_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((checkout_phase, lock_holder)) = repo_state else {
                    return Err(HostError::NotFound(format!(
                        "repository '{repo_name}' is not in session '{session_id}'"
                    )));
                };
                if checkout_phase != "ready" {
                    return Err(HostError::FailedPrecondition(format!(
                        "repository '{repo_name}' checkout_phase is '{checkout_phase}', not 'ready'"
                    )));
                }

                match lock_holder {
                    Some(holder) if holder == ctx.attempt_id => {
                        let cp: Option<(String, String)> = conn
                            .query_row(
                                "SELECT before_ref, before_oid FROM attempt_checkpoints
                                 WHERE attempt_id = ?1 AND workspace_repo_id = ?2",
                                params![ctx.attempt_id, repo_id],
                                |r| Ok((r.get(0)?, r.get(1)?)),
                            )
                            .optional()?;
                        let locked_repos: Vec<String> =
                            serde_json::from_str(&locked_json).unwrap_or_default();
                        Ok(LockInspection::AlreadyHeld {
                            before_ref: cp.as_ref().map(|c| c.0.clone()),
                            before_oid: cp.as_ref().map(|c| c.1.clone()),
                            locked_repos,
                        })
                    }
                    Some(holder) => {
                        let holder_meta: Option<(String, String, String)> = conn
                            .query_row(
                                "SELECT c.conversation_id, c.kind, c.title
                                 FROM attempts a
                                 JOIN work_requests wr ON wr.request_id = a.request_id
                                 JOIN conversations c ON c.conversation_id = wr.conversation_id
                                 WHERE a.attempt_id = ?1",
                                params![holder],
                                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                            )
                            .optional()?;
                        let (h_conv, h_kind, h_title) = holder_meta.unwrap_or_default();
                        Ok(LockInspection::LockedBy {
                            holder_attempt_id: holder,
                            holder_conversation_id: h_conv,
                            holder_conversation_kind: h_kind,
                            holder_conversation_title: h_title,
                        })
                    }
                    None => Ok(LockInspection::Free),
                }
            };

            // Strictly non-blocking checkout I/O acquisition: if another operation (such as
            // checkpoint finalization during settlement, admission, or `SaveFile`) currently holds
            // the repository's checkout I/O mutex, inspect current lock ownership immediately and
            // return `locked_by` (or `busy` if no DB lock holder is recorded yet) without waiting.
            if let Some(result) = self.checkout_io_locks.try_with_repo_io_lock(
                &ctx.workspace_id,
                &session_id,
                &repo_id,
                || {
                    if let Some(receipt_json) = ws_db.with_conn(|conn| {
                        lookup_receipt(
                            conn,
                            command_id,
                            "mcp_acquire_repo_write_lock",
                            &payload_hash,
                        )
                    })? {
                        return parse_deduplicated_json(&receipt_json);
                    }

                    let inspection = ws_db.with_conn(inspect_lock_state)?;

                    match inspection {
                        LockInspection::AlreadyHeld {
                            before_ref,
                            before_oid,
                            locked_repos,
                        } => {
                            let resp = json!({
                                "status": "acquired",
                                "already_held": true,
                                "workspace_repo_id": repo_id,
                                "repo_name": repo_name,
                                "before_ref": before_ref,
                                "before_oid": before_oid,
                                "locked_repos": locked_repos,
                                "deduplicated": false,
                            });
                            ws_db.with_tx(|tx| {
                                insert_receipt(
                                    tx,
                                    command_id,
                                    "mcp_acquire_repo_write_lock",
                                    &payload_hash,
                                    &resp.to_string(),
                                )
                            })?;
                            return Ok(resp);
                        }
                        LockInspection::LockedBy {
                            holder_attempt_id,
                            holder_conversation_id,
                            holder_conversation_kind,
                            holder_conversation_title,
                        } => {
                            let resp = json!({
                                "status": "locked_by",
                                "workspace_repo_id": repo_id,
                                "repo_name": repo_name,
                                "locked_by": {
                                    "attempt_id": holder_attempt_id,
                                    "conversation_id": holder_conversation_id,
                                    "conversation_kind": holder_conversation_kind,
                                    "conversation_title": holder_conversation_title,
                                },
                                "deduplicated": false,
                            });
                            ws_db.with_tx(|tx| {
                                insert_receipt(
                                    tx,
                                    command_id,
                                    "mcp_acquire_repo_write_lock",
                                    &payload_hash,
                                    &resp.to_string(),
                                )
                            })?;
                            return Ok(resp);
                        }
                        LockInspection::Free => {}
                    }

                    // Repo is unlocked: capture baseline `before` checkpoint on disk while holding
                    // `checkout_io_lock`, then commit lock + checkpoint atomically.
                    let repo_path = ws_dir.join(&repo_rel_path);
                    let baseline = capture_baseline_checkpoint(&repo_path, &ctx.attempt_id)
                        .map_err(HostError::Internal)?;

                    let tx_res = ws_db.with_tx_post_commit(
                        |tx| {
                            if let Some(receipt_json) = lookup_receipt(
                                tx,
                                command_id,
                                "mcp_acquire_repo_write_lock",
                                &payload_hash,
                            )? {
                                return Ok((
                                    parse_deduplicated_json(&receipt_json)?,
                                    false,
                                    Vec::new(),
                                ));
                            }

                            let phase: Option<String> = tx
                                .query_row(
                                    "SELECT cleanup_phase FROM sessions WHERE session_id = ?1",
                                    params![session_id],
                                    |r| r.get(0),
                                )
                                .optional()?;
                            if phase.as_deref() != Some("active") {
                                return Err(HostError::FailedPrecondition(format!(
                                    "cannot acquire repo write lock while session '{session_id}' cleanup_phase is '{}'",
                                    phase.as_deref().unwrap_or("missing")
                                )));
                            }

                            let att_row: Option<(String, String)> = tx
                                .query_row(
                                    "SELECT status, locked_repos_json FROM attempts WHERE attempt_id = ?1",
                                    params![ctx.attempt_id],
                                    |r| Ok((r.get(0)?, r.get(1)?)),
                                )
                                .optional()?;
                            let Some((att_status, locked_json)) = att_row else {
                                return Err(HostError::NotFound(format!(
                                    "attempt '{}' was not found",
                                    ctx.attempt_id
                                )));
                            };
                            if !matches!(
                                att_status.as_str(),
                                "dispatching" | "running" | "waiting_for_input"
                            ) {
                                return Err(HostError::FailedPrecondition(format!(
                                    "attempt '{}' in status '{att_status}' cannot acquire write locks",
                                    ctx.attempt_id
                                )));
                            }

                            let holder: Option<Option<String>> = tx
                                .query_row(
                                    "SELECT write_lock_attempt_id FROM session_repos
                                     WHERE session_id = ?1 AND workspace_repo_id = ?2 AND checkout_phase = 'ready'",
                                    params![session_id, repo_id],
                                    |r| r.get(0),
                                )
                                .optional()?;
                            let Some(holder_opt) = holder else {
                                return Err(HostError::FailedPrecondition(format!(
                                    "repository '{repo_name}' is not ready in session '{session_id}'"
                                )));
                            };
                            if let Some(other_holder) = holder_opt {
                                let holder_meta: Option<(String, String, String)> = tx
                                    .query_row(
                                        "SELECT c.conversation_id, c.kind, c.title
                                         FROM attempts a
                                         JOIN work_requests wr ON wr.request_id = a.request_id
                                         JOIN conversations c ON c.conversation_id = wr.conversation_id
                                         WHERE a.attempt_id = ?1",
                                        params![other_holder],
                                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                                    )
                                    .optional()?;
                                let (h_conv, h_kind, h_title) = holder_meta.unwrap_or_default();
                                let resp = json!({
                                    "status": "locked_by",
                                    "workspace_repo_id": repo_id,
                                    "repo_name": repo_name,
                                    "locked_by": {
                                        "attempt_id": other_holder,
                                        "conversation_id": h_conv,
                                        "conversation_kind": h_kind,
                                        "conversation_title": h_title,
                                    },
                                    "deduplicated": false,
                                });
                                insert_receipt(
                                    tx,
                                    command_id,
                                    "mcp_acquire_repo_write_lock",
                                    &payload_hash,
                                    &resp.to_string(),
                                )?;
                                return Ok((resp, false, Vec::new()));
                            }

                            let now = now_ms();
                            tx.execute(
                                "UPDATE session_repos
                                 SET write_lock_attempt_id = ?1, updated_at_ms = ?2
                                 WHERE session_id = ?3 AND workspace_repo_id = ?4",
                                params![ctx.attempt_id, now, session_id, repo_id],
                            )?;
                            tx.execute(
                                "INSERT INTO attempt_checkpoints (
                                     attempt_id, workspace_repo_id, canonical_rel_path,
                                     before_ref, before_oid, before_head_oid, created_at_ms
                                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                                params![
                                    ctx.attempt_id,
                                    repo_id,
                                    repo_rel_path,
                                    baseline.before_ref,
                                    baseline.before_oid,
                                    baseline.before_head_oid,
                                    now
                                ],
                            )?;

                            let mut locked_repos: Vec<String> =
                                serde_json::from_str(&locked_json).unwrap_or_default();
                            if !locked_repos.iter().any(|r| r == &repo_name) {
                                locked_repos.push(repo_name.clone());
                            }
                            let new_locked_json = serde_json::to_string(&locked_repos)?;
                            tx.execute(
                                "UPDATE attempts SET locked_repos_json = ?1 WHERE attempt_id = ?2",
                                params![new_locked_json, ctx.attempt_id],
                            )?;

                            let mut evts = Vec::new();
                            evts.push(append_stream_event(
                                tx,
                                &format!("workspace:{}", ctx.workspace_id),
                                "session_repo_locks_changed",
                                &json!({
                                    "session_id": session_id,
                                    "attempt_id": ctx.attempt_id,
                                    "locked_repos": [&repo_name],
                                }),
                            )?);
                            evts.push(append_stream_event(
                                tx,
                                &format!("conversation:{}", ctx.conversation_id),
                                "attempt_locks_updated",
                                &json!({
                                    "conversation_id": ctx.conversation_id,
                                    "attempt_id": ctx.attempt_id,
                                    "locked_repos": locked_repos,
                                }),
                            )?);

                            let resp = json!({
                                "status": "acquired",
                                "already_held": false,
                                "workspace_repo_id": repo_id,
                                "repo_name": repo_name,
                                "before_ref": baseline.before_ref,
                                "before_oid": baseline.before_oid,
                                "locked_repos": locked_repos,
                                "deduplicated": false,
                            });
                            insert_receipt(
                                tx,
                                command_id,
                                "mcp_acquire_repo_write_lock",
                                &payload_hash,
                                &resp.to_string(),
                            )?;
                            Ok((resp, true, evts))
                        },
                        |(_, _, evts)| {
                            for evt in evts {
                                self.events.publish_workspace(&ctx.workspace_id, evt.clone());
                            }
                            Ok(())
                        },
                    );

                    match tx_res {
                        Ok((resp, acquired, _)) => {
                            if !acquired {
                                let _ = delete_checkpoint_ref(&repo_path, &baseline.before_ref);
                            }
                            Ok(resp)
                        }
                        Err(err) => {
                            let _ = delete_checkpoint_ref(&repo_path, &baseline.before_ref);
                            Err(err)
                        }
                    }
                },
            ) {
                return result;
            }

            // Checkout I/O mutex is currently occupied (e.g., an active writer finalizing its Git
            // checkpoint or an Editor save/admission in progress): return immediately without
            // blocking on the mutex.
            let resp = match ws_db.with_conn(inspect_lock_state)? {
                LockInspection::AlreadyHeld {
                    before_ref,
                    before_oid,
                    locked_repos,
                } => json!({
                    "status": "acquired",
                    "already_held": true,
                    "workspace_repo_id": repo_id,
                    "repo_name": repo_name,
                    "before_ref": before_ref,
                    "before_oid": before_oid,
                    "locked_repos": locked_repos,
                    "deduplicated": false,
                }),
                LockInspection::LockedBy {
                    holder_attempt_id,
                    holder_conversation_id,
                    holder_conversation_kind,
                    holder_conversation_title,
                } => json!({
                    "status": "locked_by",
                    "workspace_repo_id": repo_id,
                    "repo_name": repo_name,
                    "locked_by": {
                        "attempt_id": holder_attempt_id,
                        "conversation_id": holder_conversation_id,
                        "conversation_kind": holder_conversation_kind,
                        "conversation_title": holder_conversation_title,
                    },
                    "deduplicated": false,
                }),
                LockInspection::Free => json!({
                    "status": "busy",
                    "workspace_repo_id": repo_id,
                    "repo_name": repo_name,
                    "reason": "repository checkout I/O is currently in progress; retry shortly",
                    "deduplicated": false,
                }),
            };
            ws_db.with_tx(|tx| {
                insert_receipt(
                    tx,
                    command_id,
                    "mcp_acquire_repo_write_lock",
                    &payload_hash,
                    &resp.to_string(),
                )
            })?;
            Ok(resp)
        })
    }

    /// Atomically creates a developer-initiated `session_child` conversation, enqueues its initial
    /// `work_request`, persists a `delegations` row with `wake_parent = false` and
    /// `parent_attempt_id = NULL`, posts the `delegation_created` card to `session_main`, and admits
    /// the child request immediately (or leaves it queued if target repo write locks are busy).
    pub async fn delegate_child(
        self: &Arc<Self>,
        req: DelegateChildRequest,
    ) -> Result<DelegateChildResponse, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?.to_owned();
        let ws_id = require_text(&req.workspace_id, "workspace_id is required")?.to_owned();
        let session_id = require_text(&req.session_id, "session_id is required")?.to_owned();
        let prompt = require_text(&req.prompt, "prompt is required")?.to_owned();
        let raw_title = non_empty(&req.title).map(str::to_owned);
        let raw_pi = req.provider_instance_id.trim().to_owned();
        let raw_model = req.model.trim().to_owned();
        let raw_effort = req.effort.trim().to_owned();
        let raw_options = req.options_json.trim().to_owned();
        let effective_options_json = if raw_options.is_empty() {
            "{}".to_owned()
        } else {
            serde_json::from_str::<Value>(&raw_options).map_err(|err| {
                HostError::InvalidArgument(format!("options_json must be valid JSON: {err}"))
            })?;
            raw_options
        };
        let target_repos = req.target_repos;

        let payload_hash = hash_payload(&json!({
            "workspace_id": ws_id,
            "session_id": session_id,
            "title": raw_title,
            "prompt": prompt,
            "provider_instance_id": raw_pi,
            "model": raw_model,
            "effort": raw_effort,
            "options_json": effective_options_json,
            "target_repos": target_repos,
        }));

        let orchestrator = Arc::clone(self);
        let handle = tokio::spawn(async move {
            let ws_db = orchestrator.workspaces.open(&ws_id)?;
            let profile_id = ws_db.profile_id()?.ok_or_else(|| {
                HostError::FailedPrecondition(format!("workspace '{ws_id}' has no profile_id"))
            })?;
            let profile = orchestrator.profiles.get(&profile_id)?;
            let routing_rules_json: String = ws_db.with_conn(|conn| {
                conn.query_row(
                    "SELECT routing_rules_json FROM workspace_meta LIMIT 1",
                    [],
                    |r| r.get(0),
                )
                .optional()
                .map(|v| v.unwrap_or_else(|| "{}".to_owned()))
                .map_err(HostError::from)
            })?;
            let routing_defaults = RoutingDefaults::parse(&routing_rules_json).unwrap_or_default();

            if !target_repos.is_empty()
                && ws_db
                    .with_conn(|conn| {
                        lookup_receipt(conn, &command_id, "delegate_child", &payload_hash)
                    })?
                    .is_none()
            {
                orchestrator
                    .workspace_manager
                    .materialize_delegation_targets(&ws_id, &session_id, &target_repos)?;
            }

            let ((child_conv_id, child_request_id, delegation_id, deduplicated), _) = ws_db
                .with_tx_post_commit(
                    |tx| {
                        if let Some(receipt) =
                            lookup_receipt(tx, &command_id, "delegate_child", &payload_hash)?
                        {
                            let parsed: Value = serde_json::from_str(&receipt)?;
                            let c_id = parsed["child_conversation_id"]
                                .as_str()
                                .unwrap_or_default()
                                .to_owned();
                            let r_id = parsed["child_request_id"]
                                .as_str()
                                .unwrap_or_default()
                                .to_owned();
                            let d_id = parsed["delegation_id"]
                                .as_str()
                                .unwrap_or_default()
                                .to_owned();
                            return Ok(((c_id, r_id, d_id, true), Vec::new()));
                        }

                        let phase: Option<String> = tx
                            .query_row(
                                "SELECT cleanup_phase FROM sessions WHERE session_id = ?1",
                                params![session_id],
                                |r| r.get(0),
                            )
                            .optional()?;
                        match phase.as_deref() {
                            Some("active") => {}
                            Some(other) => {
                                return Err(HostError::FailedPrecondition(format!(
                                    "cannot delegate child while session '{session_id}' cleanup_phase is '{other}'"
                                )));
                            }
                            None => {
                                return Err(HostError::NotFound(format!(
                                    "session '{session_id}' was not found"
                                )));
                            }
                        }

                        let parent_conv_id: String = tx
                            .query_row(
                                "SELECT conversation_id FROM conversations
                                 WHERE session_id = ?1 AND kind = 'session_main'
                                 LIMIT 1",
                                params![session_id],
                                |r| r.get(0),
                            )
                            .optional()?
                            .ok_or_else(|| {
                                HostError::FailedPrecondition(format!(
                                    "session '{session_id}' has no main conversation"
                                ))
                            })?;

                        let session_repos = load_session_repos_conn(tx, &session_id)?;
                        let normalized_target_repos =
                            resolve_target_repos(&session_repos, &target_repos)?;
                        for target_name in &normalized_target_repos {
                            if let Some(repo) =
                                session_repos.iter().find(|r| &r.repo_name == target_name)
                                && repo.checkout_phase == "failed"
                            {
                                return Err(HostError::FailedPrecondition(format!(
                                    "session repository '{}' checkout failed; retry checkouts before delegating",
                                    repo.repo_name
                                )));
                            }
                        }

                        let first_repo = normalized_target_repos.first().map(String::as_str);
                        let routing_ov = routing_defaults
                            .resolve_for(Some(ConversationKindContext::SessionChild), first_repo);
                        let resolved_instance =
                            resolve_child_provider_instance(&profile, &raw_pi, "", &routing_ov)?;
                        let driver = provider_kind_to_driver(resolved_instance.provider)?;
                        if !execution_supported(driver) {
                            return Err(HostError::Unimplemented(format!(
                                "provider '{}' execution is unavailable on this host",
                                driver.as_str()
                            )));
                        }

                        let resolved_model = if !raw_model.is_empty() {
                            raw_model.clone()
                        } else if let Some(m) = routing_ov
                            .model
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            m.to_owned()
                        } else {
                            resolved_instance.default_model.trim().to_owned()
                        };
                        let resolved_effort = if !raw_effort.is_empty() {
                            raw_effort.clone()
                        } else if let Some(e) = routing_ov
                            .effort
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            e.to_owned()
                        } else {
                            resolved_instance.default_effort.trim().to_owned()
                        };

                        let child_title = raw_title.clone().unwrap_or_else(|| {
                            default_child_title(&normalized_target_repos, &prompt)
                        });
                        let now = now_ms();
                        let child_conv_id = format!("conv-{}", Uuid::new_v4());
                        let child_request_id = format!("req-{}", Uuid::new_v4());
                        let child_user_item_id = format!("item-{}", Uuid::new_v4());
                        let delegation_id = format!("del-{}", Uuid::new_v4());
                        let batch_id = format!("ui-{}", Uuid::new_v4());
                        let target_repos_json = serde_json::to_string(&normalized_target_repos)?;

                        tx.execute(
                            "INSERT INTO conversations (
                                 conversation_id, kind, session_id, parent_conversation_id, pull_request_id,
                                 title, provider_instance_id, pinned_refs_json, snapshot_rel_path,
                                 revision, created_at_ms, updated_at_ms
                             ) VALUES (?1, 'session_child', ?2, ?3, NULL, ?4, ?5, '{}', NULL, 1, ?6, ?6)",
                            params![
                                child_conv_id,
                                session_id,
                                parent_conv_id,
                                child_title,
                                resolved_instance.provider_instance_id,
                                now
                            ],
                        )?;

                        let child_req_command_id = format!("{command_id}:req");
                        tx.execute(
                            "INSERT INTO work_requests (
                                 request_id, command_id, conversation_id, source_kind,
                                 provider_instance_id, model, effort, options_json,
                                 target_repos_json, anchors_json, prompt, wake_depth,
                                 status, created_at_ms, updated_at_ms
                             ) VALUES (?1, ?2, ?3, 'parent_delegation', ?4, ?5, ?6, ?7, ?8, '[]', ?9, 0, 'queued', ?10, ?10)",
                            params![
                                child_request_id,
                                child_req_command_id,
                                child_conv_id,
                                resolved_instance.provider_instance_id,
                                resolved_model,
                                resolved_effort,
                                effective_options_json,
                                target_repos_json,
                                prompt,
                                now
                            ],
                        )?;

                        tx.execute(
                            "INSERT INTO timeline_items (
                                 item_id, conversation_id, item_seq, role, kind, content,
                                 anchors_json, attempt_id, metadata_json, created_at_ms
                             ) VALUES (?1, ?2, 1, 'user', 'message', ?3, '[]', NULL, ?4, ?5)",
                            params![
                                child_user_item_id,
                                child_conv_id,
                                prompt,
                                json!({
                                    "request_id": child_request_id,
                                    "source_kind": "parent_delegation",
                                    "delegation_id": delegation_id,
                                    "parent_conversation_id": parent_conv_id,
                                })
                                .to_string(),
                                now
                            ],
                        )?;

                        tx.execute(
                            "INSERT INTO delegations (
                                 delegation_id, command_id, session_id, parent_conversation_id,
                                 parent_attempt_id, child_conversation_id, child_request_id,
                                 batch_id, wake_parent, status, result_summary,
                                 created_at_ms, settled_at_ms
                             ) VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6, ?7, 0, 'active', '', ?8, NULL)",
                            params![
                                delegation_id,
                                command_id,
                                session_id,
                                parent_conv_id,
                                child_conv_id,
                                child_request_id,
                                batch_id,
                                now
                            ],
                        )?;

                        let repo_summary = if normalized_target_repos.is_empty() {
                            "read-only".to_owned()
                        } else {
                            normalized_target_repos.join(", ")
                        };
                        let card_content = format!(
                            "Delegated child thread '{child_title}' ({repo_summary}): {}",
                            truncate_summary(&prompt)
                        );

                        let mut evts = Vec::new();
                        evts.push(append_system_timeline_item_in_tx(
                            tx,
                            &parent_conv_id,
                            "delegation_created",
                            &card_content,
                            None,
                            &json!({
                                "delegation_id": delegation_id,
                                "batch_id": batch_id,
                                "child_conversation_id": child_conv_id,
                                "child_request_id": child_request_id,
                                "title": child_title,
                                "target_repos": normalized_target_repos,
                                "provider_instance_id": resolved_instance.provider_instance_id,
                                "model": resolved_model,
                                "effort": resolved_effort,
                                "wake_parent": false,
                            }),
                            now,
                        )?);
                        evts.push(append_stream_event(
                            tx,
                            &format!("conversation:{child_conv_id}"),
                            "conversation_created",
                            &json!({
                                "workspace_id": ws_id,
                                "conversation_id": child_conv_id,
                                "kind": "session_child",
                                "session_id": session_id,
                                "parent_conversation_id": parent_conv_id,
                            }),
                        )?);
                        evts.push(append_stream_event(
                            tx,
                            &format!("conversation:{child_conv_id}"),
                            "timeline_item_added",
                            &json!({
                                "conversation_id": child_conv_id,
                                "item_id": child_user_item_id,
                                "item_seq": 1,
                                "role": "user",
                                "kind": "message",
                            }),
                        )?);
                        evts.push(append_stream_event(
                            tx,
                            &format!("conversation:{child_conv_id}"),
                            "work_enqueued",
                            &json!({
                                "conversation_id": child_conv_id,
                                "request_id": child_request_id,
                                "source_kind": "parent_delegation",
                                "status": "queued",
                                "target_repos": normalized_target_repos,
                                "revision": 1,
                            }),
                        )?);
                        evts.push(append_stream_event(
                            tx,
                            &format!("conversation:{parent_conv_id}"),
                            "delegation_created",
                            &json!({
                                "delegation_id": delegation_id,
                                "batch_id": batch_id,
                                "session_id": session_id,
                                "child_conversation_id": child_conv_id,
                                "child_request_id": child_request_id,
                                "target_repos": normalized_target_repos,
                                "wake_parent": false,
                            }),
                        )?);
                        evts.push(append_stream_event(
                            tx,
                            &format!("workspace:{ws_id}"),
                            "delegation_created",
                            &json!({
                                "delegation_id": delegation_id,
                                "batch_id": batch_id,
                                "session_id": session_id,
                                "child_conversation_id": child_conv_id,
                                "child_request_id": child_request_id,
                                "target_repos": normalized_target_repos,
                                "wake_parent": false,
                            }),
                        )?);

                        let receipt = json!({
                            "delegation_id": delegation_id,
                            "child_conversation_id": child_conv_id,
                            "child_request_id": child_request_id,
                        });
                        insert_receipt(
                            tx,
                            &command_id,
                            "delegate_child",
                            &payload_hash,
                            &receipt.to_string(),
                        )?;
                        Ok(((child_conv_id, child_request_id, delegation_id, false), evts))
                    },
                    |(_, evts)| {
                        for evt in evts {
                            orchestrator.events.publish_workspace(&ws_id, evt.clone());
                        }
                        Ok(())
                    },
                )?;

            // Ensure admission runs immediately (including on deduplicated retries if still queued).
            let is_queued = ws_db.with_conn(|conn| {
                let status: Option<String> = conn
                    .query_row(
                        "SELECT status FROM work_requests WHERE request_id = ?1",
                        params![child_request_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                Ok(status.as_deref() == Some("queued"))
            })?;
            if is_queued {
                let _ = orchestrator
                    .try_admit_conversation(&ws_id, &child_conv_id)
                    .await?;
            }

            let (conversation, work_request, delegation) = ws_db.with_conn(|conn| {
                let conv =
                    load_workspace_conversation_snapshot(conn, &ws_id, &child_conv_id, 100, 0)?;
                let wr = load_work_request_record(conn, &child_request_id)?;
                let del = load_delegation_record(conn, &delegation_id)?;
                Ok((conv, wr, del))
            })?;

            Ok::<_, HostError>(DelegateChildResponse {
                conversation: Some(conversation),
                work_request: Some(work_request),
                delegation: Some(delegation),
                deduplicated,
            })
        });

        handle.await.map_err(|err| {
            HostError::Internal(anyhow::anyhow!("delegate_child session panicked: {err}"))
        })?
    }

    /// Creates a fresh `session_review` conversation pinned to every repository in `session_id`,
    /// enqueues its initial prompt, and admits it to materialize a full-layout disposable CoW
    /// snapshot under `<session-root>/review-snapshots/<conversation-id>/`.
    ///
    /// Runs creation through admission inside a host-owned Tokio session so dropping the caller's RPC
    /// future mid-pinning cannot strand the review in `queued`, and deduplicated retries resume
    /// admission whenever the persisted initial review request is still `queued`.
    pub async fn start_review(
        self: &Arc<Self>,
        req: StartReviewRequest,
    ) -> Result<StartReviewResponse, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?.to_owned();
        let ws_id = require_text(&req.workspace_id, "workspace_id is required")?.to_owned();
        let session_id = require_text(&req.session_id, "session_id is required")?.to_owned();
        let prompt = non_empty(&req.prompt)
            .unwrap_or(DEFAULT_REVIEW_PROMPT)
            .to_owned();
        let input = StartReviewInput {
            prompt: Some(prompt),
            title: None,
            target_repos: req.target_repos,
            provider_instance_id: non_empty(&req.provider_instance_id).map(str::to_owned),
            provider: None,
            role: None,
            model: non_empty(&req.model).map(str::to_owned),
            effort: non_empty(&req.effort).map(str::to_owned),
            options_json: None,
        };

        let orchestrator = Arc::clone(self);
        let handle = tokio::spawn(async move {
            let orch_bg = Arc::clone(&orchestrator);
            let ws_id_bg = ws_id.clone();
            let session_id_bg = session_id.clone();
            let command_id_bg = command_id.clone();
            let created = tokio::task::spawn_blocking(move || {
                orch_bg.create_review_conversation_blocking(
                    &ws_id_bg,
                    &session_id_bg,
                    &command_id_bg,
                    "start_review",
                    None,
                    input,
                )
            })
            .await
            .map_err(|err| HostError::Internal(anyhow::anyhow!("start_review worker: {err}")))??;

            // Always ensure the initial review request is admitted—including on deduplicated
            // retries after a dropped call or recoverable snapshot-preparation failure.
            orchestrator
                .ensure_review_request_admitted(
                    &ws_id,
                    &created.review_conversation_id,
                    &created.review_request_id,
                )
                .await?;

            let ws_db = orchestrator.workspaces.open(&ws_id)?;
            let (conversation, work_request) = ws_db.with_conn(|conn| {
                let conv = load_workspace_conversation_snapshot(
                    conn,
                    &ws_id,
                    &created.review_conversation_id,
                    100,
                    0,
                )?;
                let wr = load_work_request_record(conn, &created.review_request_id)?;
                Ok((conv, wr))
            })?;

            Ok::<_, HostError>(StartReviewResponse {
                conversation: Some(conversation),
                work_request: Some(work_request),
                deduplicated: created.deduplicated,
            })
        });

        handle.await.map_err(|err| {
            HostError::Internal(anyhow::anyhow!("start_review session panicked: {err}"))
        })?
    }

    /// Host-owned execution for MCP `start_review`: pins and persists (or replays) the review
    /// conversation and immediately admits its initial request—resuming admission on deduplicated
    /// retries and propagating snapshot-preparation errors honestly so callers can retry cleanly.
    pub async fn mcp_start_review_and_admit(
        self: &Arc<Self>,
        ctx: McpAttemptContext,
        input: StartReviewInput,
        command_id: String,
    ) -> Result<Value, HostError> {
        if ctx.conversation_kind != "session_main" {
            return Err(HostError::FailedPrecondition(
                "start_review is only available inside session_main conversations".to_owned(),
            ));
        }
        let session_id = ctx
            .session_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                HostError::FailedPrecondition("start_review requires a session context".to_owned())
            })?
            .to_owned();

        let orchestrator = Arc::clone(self);
        let handle = tokio::spawn(async move {
            let orch_bg = Arc::clone(&orchestrator);
            let ws_id = ctx.workspace_id.clone();
            let ws_id_bg = ws_id.clone();
            let session_id_bg = session_id.clone();
            let conv_id_bg = ctx.conversation_id.clone();
            let att_id_bg = ctx.attempt_id.clone();
            let command_id_bg = command_id.clone();
            let created = tokio::task::spawn_blocking(move || {
                orch_bg.create_review_conversation_blocking(
                    &ws_id_bg,
                    &session_id_bg,
                    &command_id_bg,
                    "mcp_start_review",
                    Some((conv_id_bg.as_str(), att_id_bg.as_str())),
                    input,
                )
            })
            .await
            .map_err(|err| {
                HostError::Internal(anyhow::anyhow!("mcp_start_review worker: {err}"))
            })??;

            let (live_status, live_attempt_id) = orchestrator
                .ensure_review_request_admitted(
                    &ws_id,
                    &created.review_conversation_id,
                    &created.review_request_id,
                )
                .await?;

            let mut value = created.to_mcp_json();
            if let Some(obj) = value.as_object_mut() {
                obj.insert("status".to_owned(), json!(live_status));
                if let Some(att_id) = live_attempt_id {
                    obj.insert("attempt_id".to_owned(), json!(att_id));
                }
            }
            Ok::<_, HostError>(value)
        });

        handle.await.map_err(|err| {
            HostError::Internal(anyhow::anyhow!("mcp_start_review session panicked: {err}"))
        })?
    }

    async fn ensure_review_request_admitted(
        self: &Arc<Self>,
        workspace_id: &str,
        review_conversation_id: &str,
        review_request_id: &str,
    ) -> Result<(String, Option<String>), HostError> {
        let ws_db = self.workspaces.open(workspace_id)?;
        let is_queued = ws_db.with_conn(|conn| {
            let status: Option<String> = conn
                .query_row(
                    "SELECT status FROM work_requests WHERE request_id = ?1",
                    params![review_request_id],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(status.as_deref() == Some("queued"))
        })?;

        if is_queued {
            let _ = self
                .try_admit_conversation(workspace_id, review_conversation_id)
                .await?;
        }

        ws_db.with_conn(|conn| {
            let req_status: String = conn
                .query_row(
                    "SELECT status FROM work_requests WHERE request_id = ?1",
                    params![review_request_id],
                    |r| r.get(0),
                )
                .optional()?
                .unwrap_or_else(|| "queued".to_owned());
            let latest_att: Option<(String, String)> = conn
                .query_row(
                    "SELECT attempt_id, status FROM attempts
                     WHERE request_id = ?1
                     ORDER BY attempt_no DESC LIMIT 1",
                    params![review_request_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            match latest_att {
                Some((att_id, att_status)) => Ok((att_status, Some(att_id))),
                None => Ok((req_status, None)),
            }
        })
    }

    /// Reads pinned `base_oid..pinned_oid` diffs for a `session_review` conversation from its
    /// immutable review manifest (never inspecting live write-locked canonical working trees).
    pub fn mcp_read_session_diff(
        &self,
        ctx: &McpAttemptContext,
        repo_filter: Option<&str>,
        include_patch: bool,
        include_unchanged: bool,
    ) -> Result<Value, HostError> {
        if ctx.conversation_kind != "session_review" {
            return Err(HostError::FailedPrecondition(
                "read_session_diff is only available inside session_review conversations"
                    .to_owned(),
            ));
        }
        let ws_db = self.workspaces.open(&ctx.workspace_id)?;
        let ws_dir = ws_db.workspace_dir().to_path_buf();
        let (session_id, pinned_refs_json, snapshot_rel_path) = ws_db.with_conn(|conn| {
            let row: Option<(Option<String>, String, Option<String>)> = conn
                .query_row(
                    "SELECT session_id, pinned_refs_json, snapshot_rel_path
                     FROM conversations
                     WHERE conversation_id = ?1 AND kind = 'session_review'",
                    params![ctx.conversation_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let Some((Some(session_id), pinned_refs_json, snapshot_rel_path)) = row else {
                return Err(HostError::NotFound(format!(
                    "review conversation '{}' was not found",
                    ctx.conversation_id
                )));
            };
            Ok((session_id, pinned_refs_json, snapshot_rel_path))
        })?;

        let manifest = parse_pinned_review_manifest(&pinned_refs_json)?;
        if manifest.is_empty() {
            return Err(HostError::FailedPrecondition(format!(
                "review conversation '{}' has no pinned repository manifest",
                ctx.conversation_id
            )));
        }

        let trimmed_filter = repo_filter.map(str::trim).filter(|s| !s.is_empty());
        if let Some(filter) = trimmed_filter {
            let exists = manifest
                .iter()
                .any(|(repo_id, entry)| repo_id == filter || entry.repo_name == filter);
            if !exists {
                return Err(HostError::InvalidArgument(format!(
                    "repository '{filter}' is not part of this review manifest"
                )));
            }
        }

        let mut total_lines_added: i32 = 0;
        let mut total_lines_deleted: i32 = 0;
        let mut repos_out = Vec::new();

        for (repo_id, entry) in &manifest {
            if let Some(filter) = trimmed_filter
                && repo_id != filter
                && entry.repo_name != filter
            {
                continue;
            }
            if trimmed_filter.is_none() && !include_unchanged && !entry.modified && !entry.targeted
            {
                continue;
            }

            let snapshot_repo_path = snapshot_rel_path
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|rel| ws_dir.join(rel).join(&entry.repo_name))
                .filter(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()));

            let diff = if let Some(snap_path) = snapshot_repo_path {
                compute_repo_diff_commits(&snap_path, &entry.base_oid, &entry.pinned_oid, None)
                    .map_err(HostError::Internal)?
            } else {
                let canonical_path = ws_dir.join(&entry.canonical_rel_path);
                self.checkout_io_locks.with_repo_io_locks(
                    &ctx.workspace_id,
                    &session_id,
                    std::slice::from_ref(repo_id),
                    || {
                        compute_repo_diff_commits(
                            &canonical_path,
                            &entry.base_oid,
                            &entry.pinned_oid,
                            None,
                        )
                        .map_err(HostError::Internal)
                    },
                )?
            };

            total_lines_added = total_lines_added.saturating_add(diff.lines_added);
            total_lines_deleted = total_lines_deleted.saturating_add(diff.lines_deleted);

            let mut item = json!({
                "workspace_repo_id": repo_id,
                "repo_name": entry.repo_name,
                "base_oid": entry.base_oid,
                "pinned_oid": entry.pinned_oid,
                "modified": entry.modified,
                "targeted": entry.targeted,
                "dirty_at_pin": entry.dirty,
                "locked_at_pin": entry.locked_at_pin,
                "pin_source": entry.pin_source,
                "lines_added": diff.lines_added,
                "lines_deleted": diff.lines_deleted,
            });
            if include_patch {
                item["unified_patch"] = Value::String(diff.unified_patch);
            }
            repos_out.push(item);
        }

        Ok(json!({
            "session_id": session_id,
            "conversation_id": ctx.conversation_id,
            "total_lines_added": total_lines_added,
            "total_lines_deleted": total_lines_deleted,
            "repos": repos_out,
        }))
    }

    fn create_review_conversation_blocking(
        &self,
        ws_id: &str,
        session_id: &str,
        command_id: &str,
        command_kind: &str,
        parent_caller: Option<(&str, &str)>,
        input: StartReviewInput,
    ) -> Result<CreatedReviewConversation, HostError> {
        let prompt = input
            .prompt
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_REVIEW_PROMPT)
            .to_owned();
        let raw_title = input
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let raw_pi = input
            .provider_instance_id
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .to_owned();
        let raw_provider = input
            .provider
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .to_owned();
        let raw_role = input
            .role
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .to_owned();
        let raw_model = input
            .model
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .to_owned();
        let raw_effort = input
            .effort
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .to_owned();
        let explicit_options_json = match input.options_json.as_deref() {
            Some(raw) => Some(validate_json_object(raw, "options_json")?),
            None => None,
        };

        let payload_hash = hash_payload(&json!({
            "workspace_id": ws_id,
            "session_id": session_id,
            "parent_conversation_id": parent_caller.map(|(c, _)| c),
            "parent_attempt_id": parent_caller.map(|(_, a)| a),
            "prompt": prompt,
            "title": raw_title,
            "target_repos": input.target_repos,
            "provider_instance_id": raw_pi,
            "provider": raw_provider,
            "role": raw_role,
            "model": raw_model,
            "effort": raw_effort,
            "options_json": explicit_options_json,
        }));

        self.with_command_lock(&format!("review:{ws_id}:{command_id}"), || {
            if let Some(hook) = self
                .test_hooks()
                .and_then(|h| h.inside_start_review_worker.clone())
            {
                hook(command_id);
            }
            let ws_db = self.workspaces.open(ws_id)?;
            if let Some(receipt_json) = ws_db.with_conn(|conn| {
                lookup_receipt(conn, command_id, command_kind, &payload_hash)
            })? {
                return CreatedReviewConversation::from_receipt_json(&receipt_json);
            }

            // Load profile & workspace routing before acquiring checkout locks (lock order:
            // host.db before workspace.db / checkout locks).
            let (profile_id, routing_rules_json, parent_defaults, parent_options_json) = ws_db
                .with_conn(|conn| {
                    let (profile_id, routing_rules_json): (String, String) = conn
                        .query_row(
                            "SELECT profile_id, routing_rules_json FROM workspace_meta LIMIT 1",
                            [],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?
                        .ok_or_else(|| {
                            HostError::NotFound(format!("workspace '{ws_id}' metadata missing"))
                        })?;
                    let parent_row: Option<(String, String, String, String)> =
                        if let Some((_, parent_att_id)) = parent_caller {
                            conn.query_row(
                                "SELECT wr.provider_instance_id, wr.model, wr.effort, wr.options_json
                                 FROM attempts a
                                 JOIN work_requests wr ON wr.request_id = a.request_id
                                 WHERE a.attempt_id = ?1",
                                params![parent_att_id],
                                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                            )
                            .optional()?
                        } else {
                            None
                        };
                    let (parent_defaults, parent_opts) = match parent_row {
                        Some((pi, model, effort, opts)) => (
                            Some(ParentExecutionDefaults {
                                provider_instance_id: pi,
                                model,
                                effort,
                            }),
                            opts,
                        ),
                        None => (None, "{}".to_owned()),
                    };
                    Ok((profile_id, routing_rules_json, parent_defaults, parent_opts))
                })?;
            let profile = self.profiles.get(&profile_id)?;
            let routing_defaults = RoutingDefaults::parse(&routing_rules_json).unwrap_or_default();
            let effective_options_json = match explicit_options_json {
                Some(opts) => opts,
                None => inherit_child_policy_options(&parent_options_json),
            };


            let ws_dir = ws_db.workspace_dir().to_path_buf();

            self.checkout_io_locks.with_session_layout_lock(ws_id, session_id, || {
                let initial_repos = ws_db.with_conn(|conn| {
                    let phase: Option<String> = conn
                        .query_row(
                            "SELECT cleanup_phase FROM sessions WHERE session_id = ?1",
                            params![session_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    match phase.as_deref() {
                        Some("active") => {}
                        Some(other) => {
                            return Err(HostError::FailedPrecondition(format!(
                                "cannot start review while session '{session_id}' cleanup_phase is '{other}'"
                            )));
                        }
                        None => {
                            return Err(HostError::NotFound(format!(
                                "session '{session_id}' was not found"
                            )));
                        }
                    }
                    load_session_repos_conn(conn, session_id)
                })?;

                if initial_repos.is_empty() {
                    return Err(HostError::FailedPrecondition(format!(
                        "session '{session_id}' has no repositories"
                    )));
                }
                let normalized_target_repos =
                    resolve_target_repos(&initial_repos, &input.target_repos)?;
                for repo in &initial_repos {
                    if repo.checkout_phase == "failed" {
                        return Err(HostError::FailedPrecondition(format!(
                            "session repository '{}' checkout failed; retry checkouts before starting a review",
                            repo.repo_name
                        )));
                    }
                    if repo.checkout_phase != "ready" {
                        return Err(HostError::FailedPrecondition(format!(
                            "session repository '{}' checkout is '{}' (deferred while a root-writable turn is active); wait for all session checkouts to become ready before starting a full-layout review",
                            repo.repo_name, repo.checkout_phase
                        )));
                    }
                }

                let ready_repo_ids: Vec<String> = initial_repos
                    .iter()
                    .map(|r| r.workspace_repo_id.clone())
                    .collect();

                self.checkout_io_locks.with_repo_io_locks(
                    ws_id,
                    session_id,
                    &ready_repo_ids,
                    || {
                        if let Some(receipt_json) = ws_db.with_conn(|conn| {
                            lookup_receipt(conn, command_id, command_kind, &payload_hash)
                        })? {
                            return CreatedReviewConversation::from_receipt_json(&receipt_json);
                        }

                        // Re-read fresh session state & repo lock holders inside `checkout_io_locks`.
                        let (session_main_conv_id, fresh_repos) = ws_db.with_conn(|conn| {
                            let phase: Option<String> = conn
                                .query_row(
                                    "SELECT cleanup_phase FROM sessions WHERE session_id = ?1",
                                    params![session_id],
                                    |r| r.get(0),
                                )
                                .optional()?;
                            if phase.as_deref() != Some("active") {
                                return Err(HostError::FailedPrecondition(format!(
                                    "cannot start review while session '{session_id}' cleanup_phase is '{}'",
                                    phase.as_deref().unwrap_or("missing")
                                )));
                            }

                            if let Some((parent_conv_id, parent_att_id)) = parent_caller {
                                let row: Option<(String, String)> = conn
                                    .query_row(
                                        "SELECT a.status, wr.conversation_id
                                         FROM attempts a
                                         JOIN work_requests wr ON wr.request_id = a.request_id
                                         WHERE a.attempt_id = ?1",
                                        params![parent_att_id],
                                        |r| Ok((r.get(0)?, r.get(1)?)),
                                    )
                                    .optional()?;
                                let Some((att_status, att_conv)) = row else {
                                    return Err(HostError::FailedPrecondition(format!(
                                        "parent attempt '{parent_att_id}' was not found"
                                    )));
                                };
                                if att_conv != parent_conv_id {
                                    return Err(HostError::FailedPrecondition(format!(
                                        "parent attempt '{parent_att_id}' does not belong to conversation '{parent_conv_id}'"
                                    )));
                                }
                                if !matches!(
                                    att_status.as_str(),
                                    "dispatching" | "running" | "waiting_for_input"
                                ) {
                                    return Err(HostError::FailedPrecondition(format!(
                                        "parent attempt '{parent_att_id}' in status '{att_status}' cannot start a review"
                                    )));
                                }
                            }

                            let main_conv: Option<String> = conn
                                .query_row(
                                    "SELECT conversation_id FROM conversations
                                     WHERE session_id = ?1 AND kind = 'session_main'
                                     LIMIT 1",
                                    params![session_id],
                                    |r| r.get(0),
                                )
                                .optional()?;
                            let repos = load_session_repos_conn(conn, session_id)?;
                            Ok((main_conv, repos))
                        })?;

                        for repo in &fresh_repos {
                            if repo.checkout_phase == "failed" {
                                return Err(HostError::FailedPrecondition(format!(
                                    "session repository '{}' checkout failed; retry checkouts before starting a review",
                                    repo.repo_name
                                )));
                            }
                            if repo.checkout_phase != "ready" {
                                return Err(HostError::FailedPrecondition(format!(
                                    "session repository '{}' checkout is '{}' (deferred while a root-writable turn is active); wait for all session checkouts to become ready before starting a full-layout review",
                                    repo.repo_name, repo.checkout_phase
                                )));
                            }
                        }
                        let ready_set: HashSet<&str> =
                            ready_repo_ids.iter().map(String::as_str).collect();
                        if fresh_repos
                            .iter()
                            .any(|r| !ready_set.contains(r.workspace_repo_id.as_str()))
                        {
                            return Err(HostError::FailedPrecondition(format!(
                                "session '{session_id}' repository layout changed during review pinning; retry starting the review"
                            )));
                        }
                        let repos_to_pin = fresh_repos;
                        if repos_to_pin.is_empty() {
                            return Err(HostError::FailedPrecondition(format!(
                                "session '{session_id}' has no ready repositories to review"
                            )));
                        }

                        let review_conv_id = format!("conv-{}", Uuid::new_v4());
                        let mut created_review_refs: Vec<(PathBuf, String)> = Vec::new();
                        let mut manifest: BTreeMap<String, PinnedReviewRepo> = BTreeMap::new();

                        for repo in &repos_to_pin {
                            let repo_path = ws_dir.join(&repo.canonical_rel_path);
                            let baseline_checkpoint_oid = ws_db
                                .with_conn(|conn| {
                                    latest_completed_checkpoint_oid(
                                        conn,
                                        session_id,
                                        &repo.workspace_repo_id,
                                    )
                                })?
                                .unwrap_or_default();
                            if repo.write_lock_attempt_id.is_some() {
                                // Locked repo: NEVER inspect live working tree! Pin strictly to
                                // the latest completed canonical `attempt_checkpoints.after_oid`
                                // (or `base_oid` if no attempt has completed yet).
                                let (pinned_oid, effective_base_oid, pin_source) =
                                    if baseline_checkpoint_oid.is_empty() {
                                        (repo.base_oid.clone(), repo.base_oid.clone(), "base")
                                    } else {
                                        let effective_base = resolve_effective_base_oid_for_target(
                                            &repo_path,
                                            &repo.base_ref,
                                            &baseline_checkpoint_oid,
                                            &repo.base_oid,
                                        );
                                        (
                                            baseline_checkpoint_oid.clone(),
                                            effective_base,
                                            "checkpoint",
                                        )
                                    };
                                let modified = !effective_base_oid.is_empty()
                                    && pinned_oid != effective_base_oid;
                                manifest.insert(
                                    repo.workspace_repo_id.clone(),
                                    PinnedReviewRepo {
                                        repo_name: repo.repo_name.clone(),
                                        canonical_rel_path: repo.canonical_rel_path.clone(),
                                        base_oid: effective_base_oid,
                                        pinned_oid,
                                        baseline_checkpoint_oid,
                                        modified,
                                        targeted: false,
                                        dirty: false,
                                        locked_at_pin: true,
                                        pin_source: pin_source.to_owned(),
                                        review_ref: None,
                                    },
                                );
                            } else {
                                // Idle repo: pin dirty working tree via synthetic commit under
                                // `refs/devcroft/reviews/<conv_id>/<repo>`, or clean `HEAD` (+
                                // protective review ref if not already retained by a checkpoint).
                                let effective_base_oid = resolve_effective_base_oid(
                                    &repo_path,
                                    &repo.base_ref,
                                    &repo.base_oid,
                                );
                                let pin_res = pin_idle_repo_for_review(
                                    &repo_path,
                                    &review_conv_id,
                                    &repo.repo_name,
                                    &effective_base_oid,
                                    |head_oid| {
                                        ws_db.with_conn(|conn| {
                                            is_oid_retained_by_session_checkpoint(
                                                conn,
                                                session_id,
                                                &repo.workspace_repo_id,
                                                head_oid,
                                            )
                                        })
                                    },
                                );
                                match pin_res {
                                    Ok(pin) => {
                                        if let Some(ref_name) = &pin.review_ref {
                                            created_review_refs
                                                .push((repo_path.clone(), ref_name.clone()));
                                        }
                                        manifest.insert(
                                            repo.workspace_repo_id.clone(),
                                            PinnedReviewRepo {
                                                repo_name: repo.repo_name.clone(),
                                                canonical_rel_path: repo.canonical_rel_path.clone(),
                                                base_oid: effective_base_oid,
                                                pinned_oid: pin.pinned_oid,
                                                baseline_checkpoint_oid,
                                                modified: pin.modified,
                                                targeted: false,
                                                dirty: pin.dirty,
                                                locked_at_pin: false,
                                                pin_source: pin.pin_source.to_owned(),
                                                review_ref: pin.review_ref,
                                            },
                                        );
                                    }
                                    Err(err) => {
                                        for (prev_path, prev_ref) in &created_review_refs {
                                            let _ = delete_review_ref(prev_path, prev_ref);
                                        }
                                        return Err(err);
                                    }
                                }
                            }
                        }

                        // Compute `targeted` focus set: explicit `target_repos` if provided,
                        // otherwise all modified repos (falling back to all repos if clean).
                        let any_modified = manifest.values().any(|e| e.modified);
                        for entry in manifest.values_mut() {
                            entry.targeted = if !normalized_target_repos.is_empty() {
                                normalized_target_repos
                                    .iter()
                                    .any(|name| name == &entry.repo_name)
                            } else if any_modified {
                                entry.modified
                            } else {
                                true
                            };
                        }

                        let targeted_repo_names: Vec<String> = manifest
                            .values()
                            .filter(|e| e.targeted)
                            .map(|e| e.repo_name.clone())
                            .collect();
                        let first_repo = targeted_repo_names.first().map(String::as_str);
                        let routing_ov = routing_defaults
                            .resolve_for(Some(ConversationKindContext::SessionReview), first_repo);
                        let resolved = match resolve_delegated_target(
                            &profile,
                            &raw_pi,
                            &raw_provider,
                            &raw_role,
                            "reviewer",
                            &raw_model,
                            &raw_effort,
                            parent_defaults.as_ref(),
                            &routing_ov,
                        ) {
                            Ok(res) => res,
                            Err(err) => {
                                for (prev_path, prev_ref) in &created_review_refs {
                                    let _ = delete_review_ref(prev_path, prev_ref);
                                }
                                return Err(err);
                            }
                        };
                        let resolved_instance = resolved.instance;
                        let resolved_model = resolved.model;
                        let resolved_effort = resolved.effort;
                        let effective_role = resolved.role;
                        let driver = match provider_kind_to_driver(resolved_instance.provider) {
                            Ok(driver) => driver,
                            Err(err) => {
                                for (prev_path, prev_ref) in &created_review_refs {
                                    let _ = delete_review_ref(prev_path, prev_ref);
                                }
                                return Err(err);
                            }
                        };
                        if !execution_supported(driver) {
                            for (prev_path, prev_ref) in &created_review_refs {
                                let _ = delete_review_ref(prev_path, prev_ref);
                            }
                            return Err(HostError::Unimplemented(format!(
                                "provider '{}' execution is unavailable on this host",
                                driver.as_str()
                            )));
                        }

                        let review_title = raw_title
                            .clone()
                            .unwrap_or_else(|| default_review_title(&manifest));
                        let pinned_refs_json = serde_json::to_string(&manifest)?;
                        let snapshot_rel_path =
                            format!("sessions/{session_id}/review-snapshots/{review_conv_id}");
                        let review_request_id = format!("req-{}", Uuid::new_v4());
                        let review_user_item_id = format!("item-{}", Uuid::new_v4());
                        let source_kind = if parent_caller.is_some() {
                            "parent_delegation"
                        } else {
                            "user"
                        };
                        let parent_conv_id = parent_caller
                            .map(|(c, _)| c.to_owned())
                            .or(session_main_conv_id);
                        let parent_att_id = parent_caller.map(|(_, a)| a.to_owned());

                        let tx_res = ws_db.with_tx_post_commit(
                            |tx| {
                                if let Some(receipt_json) =
                                    lookup_receipt(tx, command_id, command_kind, &payload_hash)?
                                {
                                    let existing =
                                        CreatedReviewConversation::from_receipt_json(&receipt_json)?;
                                    return Ok((existing, Vec::new()));
                                }

                                let now = now_ms();
                                tx.execute(
                                    "INSERT INTO conversations (
                                         conversation_id, kind, session_id, parent_conversation_id,
                                         pull_request_id, title, provider_instance_id,
                                         pinned_refs_json, snapshot_rel_path,
                                         revision, created_at_ms, updated_at_ms
                                     ) VALUES (?1, 'session_review', ?2, ?3, NULL, ?4, ?5, ?6, ?7, 1, ?8, ?8)",
                                    params![
                                        review_conv_id,
                                        session_id,
                                        parent_conv_id,
                                        review_title,
                                        resolved_instance.provider_instance_id,
                                        pinned_refs_json,
                                        snapshot_rel_path,
                                        now
                                    ],
                                )?;

                                let review_req_command_id = format!("{command_id}:req");
                                tx.execute(
                                    "INSERT INTO work_requests (
                                         request_id, command_id, conversation_id, source_kind,
                                         provider_instance_id, model, effort, options_json,
                                         target_repos_json, anchors_json, prompt, wake_depth,
                                         status, created_at_ms, updated_at_ms
                                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, '[]', '[]', ?9, 0, 'queued', ?10, ?10)",
                                    params![
                                        review_request_id,
                                        review_req_command_id,
                                        review_conv_id,
                                        source_kind,
                                        resolved_instance.provider_instance_id,
                                        resolved_model,
                                        resolved_effort,
                                        effective_options_json,
                                        prompt,
                                        now
                                    ],
                                )?;

                                tx.execute(
                                    "INSERT INTO timeline_items (
                                         item_id, conversation_id, item_seq, role, kind, content,
                                         anchors_json, attempt_id, metadata_json, created_at_ms
                                     ) VALUES (?1, ?2, 1, 'user', 'message', ?3, '[]', NULL, ?4, ?5)",
                                    params![
                                        review_user_item_id,
                                        review_conv_id,
                                        prompt,
                                        json!({
                                            "request_id": review_request_id,
                                            "source_kind": source_kind,
                                            "target_repos": targeted_repo_names,
                                        })
                                        .to_string(),
                                        now
                                    ],
                                )?;

                                let mut evts = Vec::new();
                                if let Some(main_cid) = parent_conv_id.as_deref() {
                                    let pin_badges: Vec<String> = manifest
                                        .values()
                                        .filter(|e| e.targeted || e.modified)
                                        .map(|e| {
                                            format!(
                                                "{} @ {}",
                                                e.repo_name,
                                                short_oid(&e.pinned_oid)
                                            )
                                        })
                                        .collect();
                                    let badge_text = if pin_badges.is_empty() {
                                        "clean session".to_owned()
                                    } else {
                                        pin_badges.join(" · ")
                                    };
                                    let card_content = format!(
                                        "Started independent review '{review_title}' ({badge_text})"
                                    );
                                    evts.push(append_system_timeline_item_in_tx(
                                        tx,
                                        main_cid,
                                        "review_started",
                                        &card_content,
                                        parent_att_id.as_deref(),
                                        &json!({
                                            "review_conversation_id": review_conv_id,
                                            "review_request_id": review_request_id,
                                            "title": review_title,
                                            "target_repos": targeted_repo_names,
                                            "pinned_refs": manifest,
                                            "provider_instance_id": resolved_instance.provider_instance_id,
                                            "role": effective_role,
                                            "model": resolved_model,
                                            "effort": resolved_effort,
                                        }),
                                        now,
                                    )?);
                                    evts.push(append_stream_event(
                                        tx,
                                        &format!("conversation:{main_cid}"),
                                        "review_started",
                                        &json!({
                                            "session_id": session_id,
                                            "review_conversation_id": review_conv_id,
                                            "review_request_id": review_request_id,
                                            "title": review_title,
                                            "target_repos": targeted_repo_names,
                                        }),
                                    )?);
                                }

                                evts.push(append_stream_event(
                                    tx,
                                    &format!("conversation:{review_conv_id}"),
                                    "conversation_created",
                                    &json!({
                                        "workspace_id": ws_id,
                                        "conversation_id": review_conv_id,
                                        "kind": "session_review",
                                        "session_id": session_id,
                                        "parent_conversation_id": parent_conv_id,
                                    }),
                                )?);
                                evts.push(append_stream_event(
                                    tx,
                                    &format!("conversation:{review_conv_id}"),
                                    "timeline_item_added",
                                    &json!({
                                        "conversation_id": review_conv_id,
                                        "item_id": review_user_item_id,
                                        "item_seq": 1,
                                        "role": "user",
                                        "kind": "message",
                                    }),
                                )?);
                                evts.push(append_stream_event(
                                    tx,
                                    &format!("conversation:{review_conv_id}"),
                                    "work_enqueued",
                                    &json!({
                                        "conversation_id": review_conv_id,
                                        "request_id": review_request_id,
                                        "source_kind": source_kind,
                                        "status": "queued",
                                        "target_repos": [],
                                        "revision": 1,
                                    }),
                                )?);
                                evts.push(append_stream_event(
                                    tx,
                                    &format!("workspace:{ws_id}"),
                                    "review_started",
                                    &json!({
                                        "session_id": session_id,
                                        "review_conversation_id": review_conv_id,
                                        "review_request_id": review_request_id,
                                        "title": review_title,
                                        "target_repos": targeted_repo_names,
                                    }),
                                )?);

                                let created = CreatedReviewConversation {
                                    session_id: session_id.to_owned(),
                                    review_conversation_id: review_conv_id.clone(),
                                    review_request_id: review_request_id.clone(),
                                    title: review_title.clone(),
                                    provider_instance_id: resolved_instance
                                        .provider_instance_id
                                        .clone(),
                                    role: effective_role.clone(),
                                    model: resolved_model.clone(),
                                    effort: resolved_effort.clone(),
                                    snapshot_rel_path: snapshot_rel_path.clone(),
                                    pinned_refs: manifest.clone(),
                                    target_repos: targeted_repo_names.clone(),
                                    deduplicated: false,
                                };
                                insert_receipt(
                                    tx,
                                    command_id,
                                    command_kind,
                                    &payload_hash,
                                    &serde_json::to_string(&created)?,
                                )?;
                                Ok((created, evts))
                            },
                            |(_, evts)| {
                                for evt in evts {
                                    self.events.publish_workspace(ws_id, evt.clone());
                                }
                                Ok(())
                            },
                        );

                        match tx_res {
                            Ok((created, _)) => {
                                if created.deduplicated {
                                    for (prev_path, prev_ref) in &created_review_refs {
                                        let _ = delete_review_ref(prev_path, prev_ref);
                                    }
                                }
                                Ok(created)
                            }
                            Err(err) => {
                                for (prev_path, prev_ref) in &created_review_refs {
                                    let _ = delete_review_ref(prev_path, prev_ref);
                                }
                                Err(err)
                            }
                        }
                    },
                )
            })
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CreatedReviewConversation {
    session_id: String,
    review_conversation_id: String,
    review_request_id: String,
    title: String,
    provider_instance_id: String,
    #[serde(default)]
    role: String,
    model: String,
    effort: String,
    snapshot_rel_path: String,
    pinned_refs: BTreeMap<String, PinnedReviewRepo>,
    target_repos: Vec<String>,
    #[serde(default)]
    deduplicated: bool,
}

impl CreatedReviewConversation {
    fn from_receipt_json(receipt_json: &str) -> Result<Self, HostError> {
        let mut parsed: Self = serde_json::from_str(receipt_json)?;
        parsed.deduplicated = true;
        Ok(parsed)
    }

    fn to_mcp_json(&self) -> Value {
        json!({
            "session_id": self.session_id,
            "review_conversation_id": self.review_conversation_id,
            "review_request_id": self.review_request_id,
            "title": self.title,
            "provider_instance_id": self.provider_instance_id,
            "role": self.role,
            "model": self.model,
            "effort": self.effort,
            "snapshot_rel_path": self.snapshot_rel_path,
            "pinned_refs": self.pinned_refs,
            "target_repos": self.target_repos,
            "status": "queued",
            "deduplicated": self.deduplicated,
        })
    }
}

enum RecoveredState {
    Interrupted,
    Cancelled,
    Uncertain,
}

#[derive(Debug, Clone)]
struct PendingInboxUpsert {
    workspace_id: String,
    session_id: String,
    conversation_id: String,
    source_kind: &'static str,
    source_id: String,
    severity: &'static str,
    title: String,
    body: String,
}

#[derive(Debug, Clone)]
struct CheckpointStatSummary {
    workspace_repo_id: String,
    before_oid: String,
    after_oid: String,
    head_oid: String,
    lines_added: i32,
    lines_deleted: i32,
}

struct SettledResult {
    expired_runtime_request_ids: Vec<String>,
    inbox_upserts: Vec<PendingInboxUpsert>,
}

pub(crate) fn mcp_drain_timeout() -> Duration {
    std::env::var("DEVCROFT_NEXT_MCP_DRAIN_TIMEOUT_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|&v| v > 0)
        .map(Duration::from_millis)
        .unwrap_or(DEFAULT_MCP_DRAIN_TIMEOUT)
}

/// Core atomic admission function executed under `session_layout_lock` (for session conversations) and
/// `checkout_io_locks` (for all repos being locked). Captures pre-dispatch `before` checkpoints
/// before committing `work_requests.status = 'running'`, `attempts`, `session_repos.write_lock_attempt_id`,
/// and `attempt_checkpoints` in ONE SQLite transaction.
#[allow(clippy::too_many_arguments)]
fn admit_conversation_locked(
    workspace_id: &str,
    conversation_id: &str,
    ws_db: &WorkspaceDb,
    data_root: &Path,
    profile: &Profile,
    routing_rules_json: &str,
    repo_index_md: &str,
    checkout_locks: &CheckoutIoLocks,
    events: &EventBus,
) -> Result<Option<PreparedDispatch>, HostError> {
    // 1. Inspect conversation + oldest queued work_request + session repo state.
    let candidate = ws_db.with_conn(|conn| load_admission_candidate(conn, conversation_id))?;
    let Some(candidate) = candidate else {
        return Ok(None);
    };

    let instance = profile
        .provider_instances
        .iter()
        .find(|pi| pi.provider_instance_id == candidate.provider_instance_id)
        .ok_or_else(|| {
            HostError::FailedPrecondition(format!(
                "provider_instance_id '{}' no longer exists in profile '{}'",
                candidate.provider_instance_id, profile.profile_id
            ))
        })?;
    let driver = provider_kind_to_driver(instance.provider)?;
    let account = crate::profiles::managed_account(data_root, profile, instance, driver)?;
    let approval_policy = resolve_approval_policy(&candidate.options_json, instance);
    let cancel_grace_ms = resolve_cancel_grace_ms(&candidate.options_json, driver);

    let ws_dir = ws_db.workspace_dir().to_path_buf();

    // Pull request review conversations use their separate checkout and hold no session repo locks.
    let Some(session_id) = candidate.session_id.clone() else {
        let (cwd, pr_instructions) = if candidate.conversation_kind == "pr_review" {
            let pr_id = candidate
                .pull_request_id
                .as_deref()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    HostError::FailedPrecondition(
                        "pr_review conversation is missing pull_request_id".to_owned(),
                    )
                })?;
            let (pr, repo_name) = ws_db.with_conn(|conn| {
                let pr = crate::pull_requests::find_pr_by_id(conn, workspace_id, pr_id)?
                    .ok_or_else(|| {
                        HostError::NotFound(format!("pull request '{pr_id}' was not found"))
                    })?;
                let repo_name: String = conn
                    .query_row(
                        "SELECT repo_name FROM workspace_repos WHERE workspace_repo_id = ?1",
                        [&pr.workspace_repo_id],
                        |r| r.get(0),
                    )
                    .optional()?
                    .unwrap_or_else(|| pr.repo_name.clone());
                Ok((pr, repo_name))
            })?;
            let checkout_dir = crate::pull_requests::ensure_empty_pr_checkout_dir(
                &ws_dir,
                &repo_name,
                pr.pr_number,
            )?;
            let instructions = format!(
                "You are reviewing GitHub Pull Request #{num} in `{repo}`: \"{title}\" by @{author}.\n\
                 - Pull Request ID: `{pr_id}`\n\
                 - URL: {url}\n\
                 - Base: `{base_ref}` ({base_oid}) <- Head: `{head_ref}` ({head_oid})\n\
                 - State: `{state}`\n\n\
                 Use `read_pr_diff`, `read_pr_comments`, `draft_pr_comment`, and (when full repo context is needed) `materialize_pr_checkout`. \
                 Never claim comments were posted to GitHub; `draft_pr_comment` only saves local drafts for user approval.",
                num = pr.pr_number,
                repo = repo_name,
                title = pr.title,
                author = pr.author,
                url = pr.url,
                base_ref = pr.base_ref,
                base_oid = pr.base_oid,
                head_ref = pr.head_ref,
                head_oid = pr.head_oid,
                state = pr.state,
            );
            (checkout_dir, Some(instructions))
        } else {
            (ws_dir.join("repos"), None)
        };
        let canonical_cwd = std::fs::canonicalize(&cwd).unwrap_or(cwd);
        let attempt_id = format!("att-{}", Uuid::new_v4());
        let (resume_session, handoff) = ws_db.with_conn(|conn| {
            load_session_and_handoff(
                conn,
                conversation_id,
                &candidate.provider_instance_id,
                &canonical_cwd,
                &candidate.request_id,
            )
        })?;

        let (attempt_record, _) = ws_db.with_tx_post_commit(
            |tx| {
                if !is_conversation_free_and_request_queued(
                    tx,
                    conversation_id,
                    &candidate.request_id,
                )? {
                    return Ok((None, None));
                }
                let attempt_no: i32 = tx.query_row(
                    "SELECT COALESCE(MAX(attempt_no), 0) + 1 FROM attempts WHERE request_id = ?1",
                    params![candidate.request_id],
                    |r| r.get(0),
                )?;
                let now = now_ms();
                tx.execute(
                    "UPDATE work_requests SET status = 'running', updated_at_ms = ?1 WHERE request_id = ?2",
                    params![now, candidate.request_id],
                )?;
                promote_admitted_user_item_in_tx(tx, "", conversation_id, &candidate.request_id, now)?;
                tx.execute(
                    "INSERT INTO attempts (
                         attempt_id, request_id, attempt_no, status, cwd,
                         locked_repos_json, created_at_ms
                     ) VALUES (?1, ?2, ?3, 'dispatching', ?4, '[]', ?5)",
                    params![
                        attempt_id,
                        candidate.request_id,
                        attempt_no,
                        canonical_cwd.to_string_lossy(),
                        now
                    ],
                )?;
                let evt = append_stream_event(
                    tx,
                    &format!("conversation:{conversation_id}"),
                    "attempt_started",
                    &json!({
                        "conversation_id": conversation_id,
                        "request_id": candidate.request_id,
                        "attempt_id": attempt_id,
                        "attempt_no": attempt_no,
                        "status": "dispatching",
                        "locked_repos": [],
                        "cwd": canonical_cwd.to_string_lossy(),
                    }),
                )?;
                let rec = load_attempt_record(tx, &attempt_id)?;
                Ok((Some(rec), Some(evt)))
            },
            |(_, evt)| {
                if let Some(evt) = evt {
                    events.publish_workspace(workspace_id, evt.clone());
                }
                Ok(())
            },
        )?;

        let Some(attempt_record) = attempt_record else {
            return Ok(None);
        };
        return Ok(Some(PreparedDispatch {
            workspace_id: workspace_id.to_owned(),
            session_id: None,
            pull_request_id: candidate.pull_request_id,
            conversation_id: conversation_id.to_owned(),
            conversation_kind: candidate.conversation_kind,
            request_id: candidate.request_id,
            attempt_id,
            provider_instance_id: candidate.provider_instance_id,
            driver,
            account,
            profile_instructions_md: profile.instructions_md.clone(),
            profile_skills_dir: non_empty(&profile.skills_dir).map(PathBuf::from),
            profile_agent_roles: Vec::new(),
            profile_routing_rules_md: String::new(),
            profile_providers: Vec::new(),
            profile_mcp_servers: crate::profiles::parse_profile_mcp_servers(
                &profile.mcp_servers_json,
            ),
            workspace_dir: ws_dir,
            routing_rules_json: routing_rules_json.to_owned(),
            repo_index_md: repo_index_md.to_owned(),
            model: candidate.model,
            effort: candidate.effort,
            options_json: candidate.options_json,
            prompt: candidate.prompt,
            attachments: candidate.attachments,
            cwd: canonical_cwd,
            approval_policy,
            session_repos_root: None,
            locked_repos: Vec::new(),
            read_only_sibling_repos: Vec::new(),
            extra_instructions_md: pr_instructions,
            linked_tasks_md: None,
            resume_session,
            conversation_handoff: handoff,
            cancel_grace_ms,
            attempt_record,
        }));
    };

    // Session conversation (`session_main`, `session_child`, or `session_review`).
    let linked_tasks_md =
        ws_db.with_conn(|conn| crate::tasks::launch_context(conn, workspace_id, &session_id))?;
    if candidate.conversation_kind == "session_review" {
        let (session_title, pinned_refs_json, snapshot_rel_path) =
            match ws_db.with_conn(|conn| {
                let phase_and_title: Option<(String, String)> = conn
                    .query_row(
                        "SELECT cleanup_phase, title FROM sessions WHERE session_id = ?1",
                        params![session_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((phase, title)) = phase_and_title else {
                    return Ok(None);
                };
                if phase != "active" {
                    return Ok(None);
                }
                let conv_row: Option<(String, Option<String>)> = conn
                    .query_row(
                        "SELECT pinned_refs_json, snapshot_rel_path
                     FROM conversations
                     WHERE conversation_id = ?1",
                        params![conversation_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((pinned_json, Some(snap_rel))) = conv_row else {
                    return Ok(None);
                };
                if snap_rel.trim().is_empty() {
                    return Ok(None);
                }
                Ok(Some((title, pinned_json, snap_rel)))
            })? {
                Some(v) => v,
                None => return Ok(None),
            };

        let manifest = parse_pinned_review_manifest(&pinned_refs_json)?;
        if manifest.is_empty() {
            return Err(HostError::FailedPrecondition(format!(
                "session_review conversation '{conversation_id}' has an empty pinned_refs_json manifest"
            )));
        }

        let manifest_repo_ids: Vec<String> = manifest.keys().cloned().collect();
        let specs: Vec<ReviewSnapshotRepoSpec> = manifest
            .iter()
            .map(|(repo_id, entry)| ReviewSnapshotRepoSpec {
                workspace_repo_id: repo_id.clone(),
                repo_name: entry.repo_name.clone(),
                canonical_path: ws_dir.join(&entry.canonical_rel_path),
                pinned_oid: entry.pinned_oid.clone(),
            })
            .collect();

        return checkout_locks.with_repo_io_locks(
            workspace_id,
            &session_id,
            &manifest_repo_ids,
            || {
                let still_eligible = ws_db.with_conn(|conn| {
                    if !is_conversation_free_and_request_queued(
                        conn,
                        conversation_id,
                        &candidate.request_id,
                    )? {
                        return Ok(false);
                    }
                    let phase: Option<String> = conn
                        .query_row(
                            "SELECT cleanup_phase FROM sessions WHERE session_id = ?1",
                            params![session_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    Ok(phase.as_deref() == Some("active"))
                })?;
                if !still_eligible {
                    return Ok(None);
                }

                let attempt_id = format!("att-{}", Uuid::new_v4());
                let snapshot_dir = ws_dir.join(&snapshot_rel_path);
                materialize_review_snapshot(&snapshot_dir, &specs).map_err(|err| {
                    HostError::FailedPrecondition(format!(
                        "failed to materialize disposable review snapshot: {err:#}"
                    ))
                })?;
                let canonical_snapshot_dir =
                    std::fs::canonicalize(&snapshot_dir).unwrap_or(snapshot_dir.clone());

                // Load session/handoff strictly from this `session_review` conversation's own
                // timeline — NEVER any implementation (`session_main`/`session_child`) history.
                let (resume_session, handoff) = ws_db.with_conn(|conn| {
                    load_session_and_handoff(
                        conn,
                        conversation_id,
                        &candidate.provider_instance_id,
                        &canonical_snapshot_dir,
                        &candidate.request_id,
                    )
                })?;

                let tx_res = ws_db.with_tx_post_commit(
                    |tx| {
                        if !is_conversation_free_and_request_queued(
                            tx,
                            conversation_id,
                            &candidate.request_id,
                        )? {
                            return Ok((None, Vec::new()));
                        }
                        let phase: Option<String> = tx
                            .query_row(
                                "SELECT cleanup_phase FROM sessions WHERE session_id = ?1",
                                params![session_id],
                                |r| r.get(0),
                            )
                            .optional()?;
                        if phase.as_deref() != Some("active") {
                            return Ok((None, Vec::new()));
                        }

                        let attempt_no: i32 = tx.query_row(
                            "SELECT COALESCE(MAX(attempt_no), 0) + 1 FROM attempts WHERE request_id = ?1",
                            params![candidate.request_id],
                            |r| r.get(0),
                        )?;
                        let now = now_ms();

                        tx.execute(
                            "UPDATE work_requests
                             SET status = 'running', updated_at_ms = ?1
                             WHERE request_id = ?2",
                            params![now, candidate.request_id],
                        )?;
                        tx.execute(
                            "INSERT INTO attempts (
                                 attempt_id, request_id, attempt_no, status, cwd,
                                 locked_repos_json, created_at_ms
                             ) VALUES (?1, ?2, ?3, 'dispatching', ?4, '[]', ?5)",
                            params![
                                attempt_id,
                                candidate.request_id,
                                attempt_no,
                                canonical_snapshot_dir.to_string_lossy(),
                                now
                            ],
                        )?;

                        let evt = append_stream_event(
                            tx,
                            &format!("conversation:{conversation_id}"),
                            "attempt_started",
                            &json!({
                                "conversation_id": conversation_id,
                                "request_id": candidate.request_id,
                                "attempt_id": attempt_id,
                                "attempt_no": attempt_no,
                                "status": "dispatching",
                                "locked_repos": [],
                                "cwd": canonical_snapshot_dir.to_string_lossy(),
                                "snapshot_rel_path": snapshot_rel_path,
                            }),
                        )?;
                        let rec = load_attempt_record(tx, &attempt_id)?;
                        Ok((Some(rec), vec![evt]))
                    },
                    |(rec, evts)| {
                        if rec.is_some() {
                            for evt in evts {
                                events.publish_workspace(workspace_id, evt.clone());
                            }
                        }
                        Ok(())
                    },
                );

                let attempt_record = match tx_res {
                    Ok((Some(rec), _)) => rec,
                    Ok((None, _)) => {
                        let _ = remove_review_snapshot_dir(&ws_dir, &snapshot_rel_path);
                        return Ok(None);
                    }
                    Err(err) => {
                        let _ = remove_review_snapshot_dir(&ws_dir, &snapshot_rel_path);
                        return Err(err);
                    }
                };

                let extra_instructions_md =
                    Some(build_review_extra_instructions(&session_title, &manifest));

                Ok(Some(PreparedDispatch {
                    workspace_id: workspace_id.to_owned(),
                    session_id: Some(session_id.clone()),
                    pull_request_id: None,
                    conversation_id: conversation_id.to_owned(),
                    conversation_kind: candidate.conversation_kind,
                    request_id: candidate.request_id,
                    attempt_id,
                    provider_instance_id: candidate.provider_instance_id,
                    driver,
                    account,
                    profile_instructions_md: profile.instructions_md.clone(),
                    profile_skills_dir: non_empty(&profile.skills_dir).map(PathBuf::from),
                    profile_agent_roles: Vec::new(),
                    profile_routing_rules_md: String::new(),
                    profile_providers: Vec::new(),
                    profile_mcp_servers: crate::profiles::parse_profile_mcp_servers(
                        &profile.mcp_servers_json,
                    ),
                    workspace_dir: ws_dir,
                    routing_rules_json: routing_rules_json.to_owned(),
                    repo_index_md: repo_index_md.to_owned(),
                    model: candidate.model,
                    effort: candidate.effort,
                    options_json: candidate.options_json,
                    prompt: candidate.prompt,
                    attachments: candidate.attachments,
                    cwd: canonical_snapshot_dir.clone(),
                    approval_policy,
                    session_repos_root: Some(canonical_snapshot_dir),
                    locked_repos: Vec::new(),
                    read_only_sibling_repos: Vec::new(),
                    extra_instructions_md,
                    linked_tasks_md,
                    resume_session,
                    conversation_handoff: handoff,
                    cancel_grace_ms,
                    attempt_record,
                }))
            },
        );
    }

    // Delegated child requests stay queued until their `parent_attempt_id` confirms stop and
    // releases its locks — never handing off locks mid-turn or admitting partial batches while
    // `session_main` is still emitting delegations.
    if ws_db.with_conn(|conn| is_delegated_parent_attempt_active(conn, &candidate.request_id))? {
        return Ok(None);
    }

    let (session_rel_path, session_repos) = ws_db
        .with_conn(|conn| {
            let session_row: Option<(String, String)> = conn
                .query_row(
                    "SELECT cleanup_phase, session_rel_path FROM sessions WHERE session_id = ?1",
                    params![session_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((phase, rel_path)) = session_row else {
                return Ok(None);
            };
            if phase != "active" {
                return Ok(None);
            }
            let repos = load_session_repos_conn(conn, &session_id)?;
            Ok(Some((rel_path, repos)))
        })?
        .map_or((String::new(), Vec::new()), |(r, v)| (r, v));

    if session_rel_path.is_empty() {
        return Ok(None);
    }

    // Explicit targets wait for their checkouts and locks. The main thread can
    // explore and acquire more repos even when other checkouts are unavailable.
    let mut extra_instructions_md = None;
    let repos_to_lock: Vec<SessionRepoRow> = if !candidate.target_repos.is_empty() {
        let mut selected = Vec::with_capacity(candidate.target_repos.len());
        for target_name in &candidate.target_repos {
            let Some(repo) = session_repos.iter().find(|r| &r.repo_name == target_name) else {
                return Ok(None);
            };
            if repo.checkout_phase != "ready" || repo.write_lock_attempt_id.is_some() {
                return Ok(None);
            }
            selected.push(repo.clone());
        }
        selected
    } else if candidate.conversation_kind == "session_main" {
        let locked_by_others: Vec<_> = session_repos
            .iter()
            .filter(|repo| repo.write_lock_attempt_id.is_some())
            .map(|repo| format!("`{}`", repo.repo_name))
            .collect();
        if !locked_by_others.is_empty() {
            extra_instructions_md = Some(format!(
                "## Active Repository Locks\nChild threads hold write locks on {}. This turn starts without locks. Use acquire_repo_write_lock before editing any checked-out repository.",
                locked_by_others.join(", ")
            ));
            Vec::new()
        } else {
            session_repos
                .iter()
                .filter(|repo| repo.checkout_phase == "ready")
                .cloned()
                .collect()
        }
    } else {
        Vec::new()
    };

    let role_guidance = match candidate.conversation_kind.as_str() {
        "session_main" => Some(
            "## Devcroft Session Coordination Tools\nYou are the session's main thread (`session_main`). \
             You can edit repositories you hold a write lock for or coordinate parallel work via the `devcroft` MCP tools: \
             `query_repo_index`, `checkout_repo` (materializes repos and acquires write locks in this turn), `delegate_child` (spawns interactive `session_child` threads that queue until this turn finishes \
             and then run in parallel across disjoint repos; pass `role` per the Delegation & Routing Rules), \
             `start_review` (launches an independent fresh-context `session_review` in a full-layout disposable CoW snapshot; \
             pass `role` per the Delegation & Routing Rules), `list_child_threads`, `read_child_result`, and \
             non-blocking `acquire_repo_write_lock`."
                .to_owned(),
        ),
        "session_child" => Some(
            "## Devcroft Child Thread Tools\nYou are an interactive child thread (`session_child`). \
             You can read all sibling repositories under `$DEVCROFT_SESSION_ROOT`, write strictly within your locked repository set, \
             and use the `devcroft` MCP tools: `query_repo_index`, `checkout_repo`, non-blocking `acquire_repo_write_lock`, \
             `report_progress` (informational only; never ends your turn), and `report_blocker` \
             (surfaces a blocker immediately to Main and Inbox and pauses automatic parent wake-up)."
                .to_owned(),
        ),
        _ => None,
    };
    extra_instructions_md = match (extra_instructions_md, role_guidance) {
        (Some(a), Some(b)) => Some(format!("{a}\n\n{b}")),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };

    let lock_repo_ids: Vec<String> = repos_to_lock
        .iter()
        .map(|r| r.workspace_repo_id.clone())
        .collect();
    let all_repo_names: Vec<String> = session_repos
        .iter()
        .filter(|r| r.checkout_phase == "ready")
        .map(|r| r.repo_name.clone())
        .collect();
    let locked_repo_names: Vec<String> =
        repos_to_lock.iter().map(|r| r.repo_name.clone()).collect();

    checkout_locks.with_repo_io_locks(workspace_id, &session_id, &lock_repo_ids, || {
        // Re-check conversation and repo locks inside repo_io_locks before touching disk.
        let still_eligible = ws_db.with_conn(|conn| {
            if !is_conversation_free_and_request_queued(conn, conversation_id, &candidate.request_id)?
            {
                return Ok(false);
            }
            if is_delegated_parent_attempt_active(conn, &candidate.request_id)? {
                return Ok(false);
            }
            let phase: Option<String> = conn
                .query_row(
                    "SELECT cleanup_phase FROM sessions WHERE session_id = ?1",
                    params![session_id],
                    |r| r.get(0),
                )
                .optional()?;
            if phase.as_deref() != Some("active") {
                return Ok(false);
            }
            for repo_id in &lock_repo_ids {
                let lock_holder: Option<Option<String>> = conn
                    .query_row(
                        "SELECT write_lock_attempt_id FROM session_repos
                         WHERE session_id = ?1 AND workspace_repo_id = ?2 AND checkout_phase = 'ready'",
                        params![session_id, repo_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                if !matches!(lock_holder, Some(None)) {
                    return Ok(false);
                }
            }
            Ok(true)
        })?;
        if !still_eligible {
            return Ok(None);
        }

        let attempt_id = format!("att-{}", Uuid::new_v4());
        let repos_root = ws_dir.join(&session_rel_path).join("repos");
        let cwd = std::fs::canonicalize(&repos_root)?;
        let read_only_sibling_repos = all_repo_names
            .into_iter()
            .filter(|name| !locked_repo_names.contains(name))
            .collect();

        // Capture pre-dispatch `before` checkpoints on disk while holding `checkout_io_locks`!
        let mut captured_baselines: Vec<(SessionRepoRow, BaselineCheckpoint)> =
            Vec::with_capacity(repos_to_lock.len());
        for repo in &repos_to_lock {
            let repo_path = ws_dir.join(&repo.canonical_rel_path);
            match capture_baseline_checkpoint(&repo_path, &attempt_id) {
                Ok(baseline) => captured_baselines.push((repo.clone(), baseline)),
                Err(err) => {
                    for (prev_repo, prev_cp) in &captured_baselines {
                        let _ = delete_checkpoint_ref(
                            &ws_dir.join(&prev_repo.canonical_rel_path),
                            &prev_cp.before_ref,
                        );
                    }
                    return Err(HostError::Internal(err));
                }
            }
        }

        let (resume_session, handoff) = ws_db.with_conn(|conn| {
            load_session_and_handoff(
                conn,
                conversation_id,
                &candidate.provider_instance_id,
                &cwd,
                &candidate.request_id,
            )
        })?;

        let locked_repos_json = serde_json::to_string(&locked_repo_names)?;
        // Commit work_request='running', attempt='dispatching', repo write locks, AND baseline
        // attempt_checkpoints ALL in ONE atomic SQLite transaction!
        let tx_res = ws_db.with_tx_post_commit(
            |tx| {
                if !is_conversation_free_and_request_queued(
                    tx,
                    conversation_id,
                    &candidate.request_id,
                )? {
                    return Ok((None, Vec::new()));
                }
                if is_delegated_parent_attempt_active(tx, &candidate.request_id)? {
                    return Ok((None, Vec::new()));
                }
                let phase: Option<String> = tx
                    .query_row(
                        "SELECT cleanup_phase FROM sessions WHERE session_id = ?1",
                        params![session_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                if phase.as_deref() != Some("active") {
                    return Ok((None, Vec::new()));
                }
                for repo in &repos_to_lock {
                    let holder: Option<Option<String>> = tx
                        .query_row(
                            "SELECT write_lock_attempt_id FROM session_repos
                             WHERE session_id = ?1 AND workspace_repo_id = ?2 AND checkout_phase = 'ready'",
                            params![session_id, repo.workspace_repo_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if !matches!(holder, Some(None)) {
                        return Ok((None, Vec::new()));
                    }
                }

                let attempt_no: i32 = tx.query_row(
                    "SELECT COALESCE(MAX(attempt_no), 0) + 1 FROM attempts WHERE request_id = ?1",
                    params![candidate.request_id],
                    |r| r.get(0),
                )?;
                let now = now_ms();

                tx.execute(
                    "UPDATE work_requests
                     SET status = 'running', updated_at_ms = ?1
                     WHERE request_id = ?2",
                    params![now, candidate.request_id],
                )?;
                promote_admitted_user_item_in_tx(tx, "", conversation_id, &candidate.request_id, now)?;

                tx.execute(
                    "INSERT INTO attempts (
                         attempt_id, request_id, attempt_no, status, cwd,
                         locked_repos_json, created_at_ms
                     ) VALUES (?1, ?2, ?3, 'dispatching', ?4, ?5, ?6)",
                    params![
                        attempt_id,
                        candidate.request_id,
                        attempt_no,
                        cwd.to_string_lossy(),
                        locked_repos_json,
                        now
                    ],
                )?;

                for (repo, baseline) in &captured_baselines {
                    tx.execute(
                        "UPDATE session_repos
                         SET write_lock_attempt_id = ?1, updated_at_ms = ?2
                         WHERE session_id = ?3 AND workspace_repo_id = ?4",
                        params![attempt_id, now, session_id, repo.workspace_repo_id],
                    )?;
                    tx.execute(
                        "INSERT INTO attempt_checkpoints (
                             attempt_id, workspace_repo_id, canonical_rel_path,
                             before_ref, before_oid, before_head_oid, created_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                        params![
                            attempt_id,
                            repo.workspace_repo_id,
                            repo.canonical_rel_path,
                            baseline.before_ref,
                            baseline.before_oid,
                            baseline.before_head_oid,
                            now
                        ],
                    )?;
                }

                let mut evts = Vec::new();
                evts.push(append_stream_event(
                    tx,
                    &format!("conversation:{conversation_id}"),
                    "attempt_started",
                    &json!({
                        "conversation_id": conversation_id,
                        "request_id": candidate.request_id,
                        "attempt_id": attempt_id,
                        "attempt_no": attempt_no,
                        "status": "dispatching",
                        "locked_repos": locked_repo_names,
                        "cwd": cwd.to_string_lossy(),
                    }),
                )?);
                if !locked_repo_names.is_empty() {
                    evts.push(append_stream_event(
                        tx,
                        &format!("workspace:{workspace_id}"),
                        "session_repo_locks_changed",
                        &json!({
                            "session_id": session_id,
                            "attempt_id": attempt_id,
                            "locked_repos": locked_repo_names,
                        }),
                    )?);
                }

                let rec = load_attempt_record(tx, &attempt_id)?;
                Ok((Some(rec), evts))
            },
            |(rec, evts)| {
                if rec.is_some() {
                    for evt in evts {
                        events.publish_workspace(workspace_id, evt.clone());
                    }
                }
                Ok(())
            },
        );

        let attempt_record = match tx_res {
            Ok((Some(rec), _)) => rec,
            Ok((None, _)) => {
                for (repo, baseline) in &captured_baselines {
                    let _ = delete_checkpoint_ref(
                        &ws_dir.join(&repo.canonical_rel_path),
                        &baseline.before_ref,
                    );
                }
                return Ok(None);
            }
            Err(err) => {
                for (repo, baseline) in &captured_baselines {
                    let _ = delete_checkpoint_ref(
                        &ws_dir.join(&repo.canonical_rel_path),
                        &baseline.before_ref,
                    );
                }
                return Err(err);
            }
        };

        let (profile_agent_roles, profile_routing_rules_md, profile_providers) =
            if candidate.conversation_kind == "session_main" {
                profile_context_fields(profile)
            } else {
                (Vec::new(), String::new(), Vec::new())
            };

        Ok(Some(PreparedDispatch {
            workspace_id: workspace_id.to_owned(),
            session_id: Some(session_id.clone()),
            pull_request_id: None,
            conversation_id: conversation_id.to_owned(),
            conversation_kind: candidate.conversation_kind,
            request_id: candidate.request_id,
            attempt_id,
            provider_instance_id: candidate.provider_instance_id,
            driver,
            account,
            profile_instructions_md: profile.instructions_md.clone(),
            profile_skills_dir: non_empty(&profile.skills_dir).map(PathBuf::from),
            profile_agent_roles,
            profile_routing_rules_md,
            profile_providers,
            profile_mcp_servers: crate::profiles::parse_profile_mcp_servers(
                &profile.mcp_servers_json,
            ),
            workspace_dir: ws_dir,
            routing_rules_json: routing_rules_json.to_owned(),
            repo_index_md: repo_index_md.to_owned(),
            model: candidate.model,
            effort: candidate.effort,
            options_json: candidate.options_json,
            prompt: candidate.prompt,
            attachments: candidate.attachments,
            cwd: cwd,
            approval_policy,
            session_repos_root: Some(repos_root),
            locked_repos: locked_repo_names,
            read_only_sibling_repos,
            extra_instructions_md,
            linked_tasks_md,
            resume_session,
            conversation_handoff: handoff,
            cancel_grace_ms,
            attempt_record,
        }))
    })
}

pub(crate) fn promote_admitted_user_item_in_tx(
    tx: &rusqlite::Transaction<'_>,
    table_prefix: &str,
    conversation_id: &str,
    request_id: &str,
    now: i64,
) -> Result<(), HostError> {
    let table = format!("{table_prefix}timeline_items");
    let item: Option<(String, i64)> = tx
        .query_row(
            &format!(
                "SELECT item_id, item_seq FROM {table}
                 WHERE conversation_id = ?1
                   AND role = 'user'
                   AND json_extract(metadata_json, '$.request_id') = ?2
                 LIMIT 1"
            ),
            params![conversation_id, request_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((item_id, item_seq)) = item else {
        return Ok(());
    };
    let max_seq: i64 = tx.query_row(
        &format!("SELECT COALESCE(MAX(item_seq), 0) FROM {table} WHERE conversation_id = ?1"),
        params![conversation_id],
        |r| r.get(0),
    )?;
    if item_seq < max_seq {
        tx.execute(
            &format!("UPDATE {table} SET item_seq = ?1, created_at_ms = ?2 WHERE item_id = ?3"),
            params![max_seq + 1, now, item_id],
        )?;
    }
    Ok(())
}

/// Finalizes or prunes checkpoints under `checkout_io_locks` and commits checkpoint updates,
/// assistant timeline item, attempt/work_request outcomes, and lock release in ONE SQLite tx.
#[allow(clippy::too_many_arguments)]
fn finalize_and_commit_attempt_settlement(
    ws_db: &WorkspaceDb,
    ws_dir: &Path,
    ws_id: &str,
    session_id: Option<&str>,
    conversation_id: &str,
    request_id: &str,
    attempt_id: &str,
    provider_instance_id: &str,
    cwd: &str,
    outcome: &SettlementOutcome,
    checkout_locks: &CheckoutIoLocks,
    events: &EventBus,
) -> Result<SettledResult, HostError> {
    let locked_repo_ids: Vec<String> = ws_db.with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT workspace_repo_id FROM session_repos WHERE write_lock_attempt_id = ?1
             UNION
             SELECT workspace_repo_id FROM attempt_checkpoints WHERE attempt_id = ?1",
        )?;
        let rows = stmt
            .query_map(params![attempt_id], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    })?;

    let lock_session_id = session_id.unwrap_or("");
    checkout_locks.with_repo_io_locks(ws_id, lock_session_id, &locked_repo_ids, || {
        let baselines = ws_db.list_attempt_checkpoints(attempt_id)?;
        let mut finalized: Vec<(AttemptCheckpointRow, FinalizedCheckpoint)> =
            Vec::with_capacity(baselines.len());
        let mut changed_stats: Vec<CheckpointStatSummary> = Vec::new();
        for cp in baselines {
            let repo_path = ws_dir.join(&cp.canonical_rel_path);
            let res = finalize_checkpoint_on_disk(
                &repo_path,
                attempt_id,
                &cp.before_oid,
                &cp.before_head_oid,
            )
            .map_err(HostError::Internal)?;
            if let FinalizedCheckpoint::Changed {
                after_oid,
                head_oid,
                ..
            } = &res
            {
                let (lines_added, lines_deleted) = compute_repo_diff_commits(
                    &repo_path,
                    &cp.before_oid,
                    after_oid,
                    Some(head_oid),
                )
                .map(|d| (d.lines_added, d.lines_deleted))
                .unwrap_or((0, 0));
                changed_stats.push(CheckpointStatSummary {
                    workspace_repo_id: cp.workspace_repo_id.clone(),
                    before_oid: cp.before_oid.clone(),
                    after_oid: after_oid.clone(),
                    head_oid: head_oid.clone(),
                    lines_added,
                    lines_deleted,
                });
            }
            finalized.push((cp, res));
        }

        let review_meta: Option<(Option<String>, Option<String>, String, String)> =
            ws_db.with_conn(|conn| {
                conn.query_row(
                    "SELECT snapshot_rel_path, parent_conversation_id, title, pinned_refs_json
                     FROM conversations
                     WHERE conversation_id = ?1 AND kind = 'session_review'",
                    params![conversation_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()
                .map_err(HostError::from)
            })?;

        // For `session_review`, delete the disposable snapshot working directory BEFORE committing
        // SQLite settlement (while this attempt is still active in SQLite) so a queued follow-up
        // review turn can never race and have its freshly re-materialized snapshot deleted.
        // Review Git refs (`refs/devcroft/reviews/<conv_id>/*`) are intentionally retained until
        // session archive/delete.
        if let Some((Some(snap_rel), _, _, _)) = &review_meta
            && !snap_rel.trim().is_empty()
        {
            remove_review_snapshot_dir(ws_dir, snap_rel).map_err(HostError::Internal)?;
        }

        let mut refs_to_delete: Vec<(PathBuf, String)> = Vec::new();
        let ((expired_rr_ids, inbox_upserts), _) = ws_db.with_tx_post_commit(
            |tx| {
                let mut changed_repo_ids = Vec::new();
                for (cp, res) in &finalized {
                    match res {
                        FinalizedCheckpoint::Changed {
                            after_ref,
                            after_oid,
                            head_oid,
                        } => {
                            tx.execute(
                                "UPDATE attempt_checkpoints
                                 SET after_ref = ?1, after_oid = ?2, head_oid = ?3
                                 WHERE attempt_id = ?4 AND workspace_repo_id = ?5",
                                params![
                                    after_ref,
                                    after_oid,
                                    head_oid,
                                    attempt_id,
                                    cp.workspace_repo_id
                                ],
                            )?;
                            changed_repo_ids.push(cp.workspace_repo_id.clone());
                        }
                        FinalizedCheckpoint::Unchanged => {
                            tx.execute(
                                "DELETE FROM attempt_checkpoints
                                 WHERE attempt_id = ?1 AND workspace_repo_id = ?2",
                                params![attempt_id, cp.workspace_repo_id],
                            )?;
                            refs_to_delete
                                .push((ws_dir.join(&cp.canonical_rel_path), cp.before_ref.clone()));
                        }
                    }
                }

                let now = now_ms();
                let rr_final_status = if matches!(outcome, SettlementOutcome::Cancelled { .. }) {
                    "cancelled"
                } else {
                    "expired"
                };
                let expired_rr_ids =
                    expire_pending_runtime_requests_in_tx(tx, attempt_id, rr_final_status, now)?;

                let mut evts = Vec::new();

                let (assistant_text, summary_text, error_text) = match outcome {
                    SettlementOutcome::Completed { final_text, .. } => (
                        Some(final_text.as_str()),
                        truncate_summary(final_text),
                        String::new(),
                    ),
                    SettlementOutcome::Failed {
                        message,
                        partial_text,
                    } => (
                        non_empty(partial_text.trim()),
                        String::new(),
                        message.clone(),
                    ),
                    SettlementOutcome::Cancelled { partial_text } => (
                        non_empty(partial_text.trim()),
                        "Cancelled".to_owned(),
                        String::new(),
                    ),
                    SettlementOutcome::Interrupted { message } => {
                        (None, String::new(), message.clone())
                    }
                };

                let (already_completed,proactive):(bool,bool)=tx.query_row("SELECT status='completed',source_kind='provider_proactive' FROM work_requests WHERE request_id=?1",[request_id],|r|Ok((r.get(0)?,r.get(1)?)))?;
                let mut latest_item_seq: Option<i64> = None;
                if !already_completed && let Some(text) = assistant_text
                    && (!text.trim().is_empty() || outcome.is_clean_completion())
                {
                    let next_seq: i64 = tx.query_row(
                        "SELECT COALESCE(MAX(item_seq), 0) + 1
                         FROM timeline_items
                         WHERE conversation_id = ?1",
                        params![conversation_id],
                        |r| r.get(0),
                    )?;
                    let item_id = format!("item-{}", Uuid::new_v4());
                    let mut metadata = json!({
                        "request_id": request_id,
                        "status": outcome.status_str(),
                        "progress": outcome.progress(),
                    });
                    if !outcome.steps().is_empty() {
                        metadata["steps"] = json!(outcome.steps());
                    }
                    if !changed_stats.is_empty() {
                        let total_added: i64 =
                            changed_stats.iter().map(|s| i64::from(s.lines_added)).sum();
                        let total_deleted: i64 =
                            changed_stats.iter().map(|s| i64::from(s.lines_deleted)).sum();
                        let mut repo_names = Vec::new();
                        for stat in &changed_stats {
                            let name: String = tx
                                .query_row(
                                    "SELECT repo_name FROM workspace_repos WHERE workspace_repo_id = ?1",
                                    params![stat.workspace_repo_id],
                                    |r| r.get(0),
                                )
                                .optional()?
                                .unwrap_or_else(|| stat.workspace_repo_id.clone());
                            repo_names.push(name);
                        }
                        metadata["checkpoints"] = json!({
                            "total_added": total_added,
                            "total_deleted": total_deleted,
                            "repos": repo_names,
                        });
                    }
                    tx.execute(
                        "INSERT INTO timeline_items (
                             item_id, conversation_id, item_seq, role, kind, content,
                             anchors_json, attempt_id, metadata_json, created_at_ms
                         ) VALUES (?1, ?2, ?3, 'assistant', 'message', ?4, '[]', ?5, ?6, ?7)",
                        params![
                            item_id,
                            conversation_id,
                            next_seq,
                            text,
                            attempt_id,
                            metadata.to_string(),
                            now
                        ],
                    )?;
                    tx.execute(
                        "UPDATE conversations
                         SET revision = revision + 1, updated_at_ms = ?1
                         WHERE conversation_id = ?2",
                        params![now, conversation_id],
                    )?;
                    latest_item_seq = Some(next_seq);
                    evts.push(append_stream_event(
                        tx,
                        &format!("conversation:{conversation_id}"),
                        "timeline_item_added",
                        &json!({
                            "conversation_id": conversation_id,
                            "item_id": item_id,
                            "item_seq": next_seq,
                            "role": "assistant",
                            "kind": "message",
                            "attempt_id": attempt_id,
                        }),
                    )?);
                }

                if outcome.is_clean_completion() {
                    let coverage_seq = match latest_item_seq {
                        Some(seq) => seq,
                        None => tx.query_row(
                            "SELECT COALESCE(MAX(ti.item_seq), 0)
                             FROM timeline_items ti
                             LEFT JOIN work_requests wr
                               ON ((ti.role = 'user' AND ti.kind = 'message') OR ti.kind = 'child_completion_wake')
                              AND wr.request_id = json_extract(ti.metadata_json, '$.request_id')
                             WHERE ti.conversation_id = ?1
                               AND COALESCE(wr.status, '') != 'queued'",
                            params![conversation_id],
                            |r| r.get(0),
                        )?,
                    };
                    if coverage_seq > 0 {
                        tx.execute(
                            "UPDATE native_sessions
                             SET coverage_item_seq = ?1, updated_at_ms = ?2
                             WHERE conversation_id = ?3
                               AND provider_instance_id = ?4
                               AND cwd = ?5",
                            params![
                                coverage_seq,
                                now,
                                conversation_id,
                                provider_instance_id,
                                cwd
                            ],
                        )?;
                    }
                } else {
                    clear_native_session_in_tx(tx, conversation_id, provider_instance_id, cwd)?;
                }

                let mut released_stmt = tx.prepare(
                    "SELECT wr.repo_name
                     FROM session_repos tr
                     JOIN workspace_repos wr ON wr.workspace_repo_id = tr.workspace_repo_id
                     WHERE tr.write_lock_attempt_id = ?1
                     ORDER BY wr.repo_name ASC",
                )?;
                let released_repos: Vec<String> = released_stmt
                    .query_map(params![attempt_id], |r| r.get(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                drop(released_stmt);

                tx.execute(
                    "UPDATE session_repos
                     SET write_lock_attempt_id = NULL, updated_at_ms = ?1
                     WHERE write_lock_attempt_id = ?2",
                    params![now, attempt_id],
                )?;

                tx.execute(
                    "UPDATE attempts
                     SET status = ?1, summary = ?2, error_message = ?3, completed_at_ms = ?4
                     WHERE attempt_id = ?5",
                    params![
                        outcome.status_str(),
                        summary_text,
                        error_text,
                        now,
                        attempt_id
                    ],
                )?;

                tx.execute(
                    "UPDATE work_requests
                     SET status = ?1, updated_at_ms = ?2
                     WHERE request_id = ?3 AND status != 'completed'",
                    params![outcome.status_str(), now, request_id],
                )?;

                let mut inbox_upserts = settle_delegation_in_tx(
                    tx,
                    ws_id,
                    session_id,
                    conversation_id,
                    request_id,
                    attempt_id,
                    outcome,
                    &changed_stats,
                    now,
                    true,
                    &mut evts,
                )?;
                if outcome.is_clean_completion() && !already_completed {
                    inbox_upserts.push(PendingInboxUpsert {
                        workspace_id: ws_id.to_owned(),
                        session_id: session_id.unwrap_or_default().to_owned(),
                        conversation_id: conversation_id.to_owned(),
                        source_kind: COMPLETION_SOURCE,
                        source_id: attempt_id.to_owned(),
                        severity: "info",
                        title: if proactive{crate::inbox::BACKGROUND_TITLE}else{COMPLETION_TITLE}.to_owned(),
                        body: summary_text.clone(),
                    });
                }

                if let Some((_, Some(parent_conv_id), review_title, pinned_refs_json)) = &review_meta
                {
                    let manifest =
                        parse_pinned_review_manifest(pinned_refs_json).unwrap_or_default();
                    let pin_badges: Vec<String> = manifest
                        .values()
                        .filter(|e| e.targeted || e.modified)
                        .map(|e| format!("{} @ {}", e.repo_name, short_oid(&e.pinned_oid)))
                        .collect();
                    let badge_text = if pin_badges.is_empty() {
                        "snapshot".to_owned()
                    } else {
                        pin_badges.join(" · ")
                    };
                    let label = if review_title.trim().is_empty() {
                        conversation_id
                    } else {
                        review_title.as_str()
                    };
                    match outcome {
                        SettlementOutcome::Completed { final_text, .. } => {
                            let summary = truncate_summary(final_text);
                            let content = if summary.is_empty() {
                                format!("Review '{label}' ({badge_text}) completed.")
                            } else {
                                format!("Review '{label}' ({badge_text}) completed: {summary}")
                            };
                            evts.push(append_system_timeline_item_in_tx(
                                tx,
                                parent_conv_id,
                                "review_completed",
                                &content,
                                None,
                                &json!({
                                    "review_conversation_id": conversation_id,
                                    "review_request_id": request_id,
                                    "review_attempt_id": attempt_id,
                                    "title": review_title,
                                    "pinned_refs": manifest,
                                    "summary": summary,
                                }),
                                now,
                            )?);
                            evts.push(append_stream_event(
                                tx,
                                &format!("conversation:{parent_conv_id}"),
                                "review_completed",
                                &json!({
                                    "session_id": session_id,
                                    "review_conversation_id": conversation_id,
                                    "review_request_id": request_id,
                                    "review_attempt_id": attempt_id,
                                    "summary": summary,
                                }),
                            )?);
                            evts.push(append_stream_event(
                                tx,
                                &format!("workspace:{ws_id}"),
                                "review_completed",
                                &json!({
                                    "session_id": session_id,
                                    "review_conversation_id": conversation_id,
                                    "review_request_id": request_id,
                                    "review_attempt_id": attempt_id,
                                }),
                            )?);
                        }
                        SettlementOutcome::Failed { message, .. } => {
                            let err_summary = truncate_summary(message);
                            let content = format!(
                                "Review '{label}' ({badge_text}) failed: {err_summary}"
                            );
                            evts.push(append_system_timeline_item_in_tx(
                                tx,
                                parent_conv_id,
                                "review_failed",
                                &content,
                                None,
                                &json!({
                                    "review_conversation_id": conversation_id,
                                    "review_request_id": request_id,
                                    "review_attempt_id": attempt_id,
                                    "title": review_title,
                                    "pinned_refs": manifest,
                                    "error_message": message,
                                }),
                                now,
                            )?);
                            evts.push(append_stream_event(
                                tx,
                                &format!("conversation:{parent_conv_id}"),
                                "review_failed",
                                &json!({
                                    "session_id": session_id,
                                    "review_conversation_id": conversation_id,
                                    "review_request_id": request_id,
                                    "review_attempt_id": attempt_id,
                                    "error_message": message,
                                }),
                            )?);
                        }
                        SettlementOutcome::Cancelled { .. }
                        | SettlementOutcome::Interrupted { .. } => {}
                    }
                }

                evts.push(append_stream_event(
                    tx,
                    &format!("conversation:{conversation_id}"),
                    "attempt_settled",
                    &json!({
                        "conversation_id": conversation_id,
                        "request_id": request_id,
                        "attempt_id": attempt_id,
                        "status": outcome.status_str(),
                        "released_repos": released_repos,
                        "changed_repo_ids": changed_repo_ids,
                        "error_message": error_text,
                    }),
                )?);
                if !released_repos.is_empty() {
                    evts.push(append_stream_event(
                        tx,
                        &format!("workspace:{ws_id}"),
                        "session_repo_locks_changed",
                        &json!({
                            "session_id": session_id,
                            "attempt_id": attempt_id,
                            "released_repos": released_repos,
                        }),
                    )?);
                }

                Ok(((expired_rr_ids, inbox_upserts), evts))
            },
            |(_, evts)| {
                for evt in evts {
                    events.publish_workspace(ws_id, evt.clone());
                }
                Ok(())
            },
        )?;

        for (repo_path, before_ref) in refs_to_delete {
            let _ = delete_checkpoint_ref(&repo_path, &before_ref);
        }

        Ok(SettledResult {
            expired_runtime_request_ids: expired_rr_ids,
            inbox_upserts,
        })
    })
}

struct AdmissionCandidate {
    conversation_kind: String,
    session_id: Option<String>,
    pull_request_id: Option<String>,
    request_id: String,
    provider_instance_id: String,
    model: String,
    effort: String,
    options_json: String,
    target_repos: Vec<String>,
    prompt: String,
    attachments: Vec<devcroft_next_agent_runtime::PromptAttachment>,
}

fn load_admission_candidate(
    conn: &Connection,
    conversation_id: &str,
) -> Result<Option<AdmissionCandidate>, HostError> {
    let busy: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM work_requests
             WHERE conversation_id = ?1 AND status IN ('running', 'uncertain')
             LIMIT 1",
            params![conversation_id],
            |r| r.get(0),
        )
        .optional()?;
    if busy.is_some() {
        return Ok(None);
    }

    let active_att: Option<i64> = conn
        .query_row(
            "SELECT 1
             FROM attempts a
             JOIN work_requests wr ON wr.request_id = a.request_id
             WHERE wr.conversation_id = ?1
               AND a.status IN ('dispatching', 'running', 'background_running', 'waiting_for_input', 'cancelling', 'uncertain')
             LIMIT 1",
            params![conversation_id],
            |r| r.get(0),
        )
        .optional()?;
    if active_att.is_some() {
        return Ok(None);
    }

    conn.query_row(
        "SELECT c.kind, c.session_id, c.pull_request_id, wr.request_id, wr.provider_instance_id,
                wr.model, wr.effort, wr.options_json, wr.target_repos_json, wr.prompt, wr.anchors_json
         FROM work_requests wr
         JOIN conversations c ON c.conversation_id = wr.conversation_id
         WHERE wr.conversation_id = ?1 AND wr.status = 'queued'
         ORDER BY wr.created_at_ms ASC, wr.rowid ASC
         LIMIT 1",
        params![conversation_id],
        |row| {
            let target_json: String = row.get(8)?;
            let anchors_json: String = row.get(10)?;
            Ok(AdmissionCandidate {
                conversation_kind: row.get(0)?,
                session_id: row.get(1)?,
                pull_request_id: row.get(2)?,
                request_id: row.get(3)?,
                provider_instance_id: row.get(4)?,
                model: row.get(5)?,
                effort: row.get(6)?,
                options_json: row.get(7)?,
                target_repos: serde_json::from_str(&target_json).unwrap_or_default(),
                prompt: prompt_with_artifact_anchors(row.get(9)?, &anchors_json),
                attachments: extract_prompt_attachments(&anchors_json),
            })
        },
    )
    .optional()
    .map_err(Into::into)
}

fn is_conversation_free_and_request_queued(
    conn: &Connection,
    conversation_id: &str,
    request_id: &str,
) -> Result<bool, HostError> {
    let busy: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM work_requests
             WHERE conversation_id = ?1 AND status IN ('running', 'uncertain')
             LIMIT 1",
            params![conversation_id],
            |r| r.get(0),
        )
        .optional()?;
    if busy.is_some() {
        return Ok(false);
    }

    let active_att: Option<i64> = conn
        .query_row(
            "SELECT 1
             FROM attempts a
             JOIN work_requests wr ON wr.request_id = a.request_id
             WHERE wr.conversation_id = ?1
               AND a.status IN ('dispatching', 'running', 'background_running', 'waiting_for_input', 'cancelling', 'uncertain')
             LIMIT 1",
            params![conversation_id],
            |r| r.get(0),
        )
        .optional()?;
    if active_att.is_some() {
        return Ok(false);
    }

    let oldest_queued: Option<String> = conn
        .query_row(
            "SELECT request_id FROM work_requests
             WHERE conversation_id = ?1 AND status = 'queued'
             ORDER BY created_at_ms ASC, rowid ASC
             LIMIT 1",
            params![conversation_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(oldest_queued.as_deref() == Some(request_id))
}

struct InFlightAttemptRow {
    attempt_id: String,
    request_id: String,
    status: String,
    cwd: String,
    process_pid: Option<i64>,
    process_start_ms: Option<i64>,
    launch_started_at_ms: Option<i64>,
    acknowledged_at_ms: Option<i64>,
    conversation_id: String,
    session_id: Option<String>,
    provider_instance_id: String,
    requires_session_close: bool,
}

fn query_in_flight_attempts(conn: &Connection) -> Result<Vec<InFlightAttemptRow>, HostError> {
    let mut stmt = conn.prepare(
        "SELECT a.attempt_id, a.request_id, a.status, a.cwd,
                a.process_pid, a.process_start_ms, a.launch_started_at_ms,
                a.acknowledged_at_ms, wr.conversation_id, c.session_id, wr.provider_instance_id,
                a.requires_session_close
         FROM attempts a
         JOIN work_requests wr ON wr.request_id = a.request_id
         JOIN conversations c ON c.conversation_id = wr.conversation_id
         WHERE a.status IN ('dispatching', 'running', 'background_running', 'waiting_for_input', 'cancelling')
         ORDER BY a.created_at_ms ASC, a.rowid ASC",
    )?;
    let rows = stmt
        .query_map([], |r| {
            Ok(InFlightAttemptRow {
                attempt_id: r.get(0)?,
                request_id: r.get(1)?,
                status: r.get(2)?,
                cwd: r.get(3)?,
                process_pid: r.get(4)?,
                process_start_ms: r.get(5)?,
                launch_started_at_ms: r.get(6)?,
                acknowledged_at_ms: r.get(7)?,
                conversation_id: r.get(8)?,
                session_id: r.get(9)?,
                provider_instance_id: r.get(10)?,
                requires_session_close: r.get(11)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn load_attempt_execution_meta(
    conn: &Connection,
    attempt_id: &str,
) -> Result<InFlightAttemptRow, HostError> {
    conn.query_row(
        "SELECT a.attempt_id, a.request_id, a.status, a.cwd,
                a.process_pid, a.process_start_ms, a.launch_started_at_ms,
                a.acknowledged_at_ms, wr.conversation_id, c.session_id, wr.provider_instance_id,
                a.requires_session_close
         FROM attempts a
         JOIN work_requests wr ON wr.request_id = a.request_id
         JOIN conversations c ON c.conversation_id = wr.conversation_id
         WHERE a.attempt_id = ?1",
        params![attempt_id],
        |r| {
            Ok(InFlightAttemptRow {
                attempt_id: r.get(0)?,
                request_id: r.get(1)?,
                status: r.get(2)?,
                cwd: r.get(3)?,
                process_pid: r.get(4)?,
                process_start_ms: r.get(5)?,
                launch_started_at_ms: r.get(6)?,
                acknowledged_at_ms: r.get(7)?,
                conversation_id: r.get(8)?,
                session_id: r.get(9)?,
                provider_instance_id: r.get(10)?,
                requires_session_close: r.get(11)?,
            })
        },
    )
    .optional()?
    .ok_or_else(|| HostError::NotFound(format!("attempt '{attempt_id}' was not found")))
}

fn load_session_repos_conn(
    conn: &Connection,
    session_id: &str,
) -> Result<Vec<SessionRepoRow>, HostError> {
    let mut stmt = conn.prepare(
        "SELECT tr.session_id, tr.workspace_repo_id, wr.repo_name, wr.discovery_rel_path,
                wr.default_branch, tr.strategy, tr.canonical_rel_path, tr.branch_name,
                tr.base_ref, tr.base_oid, tr.checkout_phase, tr.checkout_error,
                tr.write_lock_attempt_id, tr.updated_at_ms
         FROM session_repos tr
         JOIN workspace_repos wr ON wr.workspace_repo_id = tr.workspace_repo_id
         WHERE tr.session_id = ?1
         ORDER BY wr.repo_name ASC",
    )?;
    let rows = stmt
        .query_map(params![session_id], |row| {
            Ok(SessionRepoRow {
                session_id: row.get(0)?,
                workspace_repo_id: row.get(1)?,
                repo_name: row.get(2)?,
                discovery_rel_path: row.get(3)?,
                default_branch: row.get(4)?,
                strategy: row.get(5)?,
                canonical_rel_path: row.get(6)?,
                branch_name: row.get(7)?,
                base_ref: row.get(8)?,
                base_oid: row.get(9)?,
                checkout_phase: row.get(10)?,
                checkout_error: row.get(11)?,
                write_lock_attempt_id: row.get(12)?,
                updated_at_ms: row.get(13)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn load_session_and_handoff(
    conn: &Connection,
    conversation_id: &str,
    provider_instance_id: &str,
    target_cwd: &Path,
    current_request_id: &str,
) -> Result<(Option<NativeSessionRecord>, Option<String>), HostError> {
    let mut stmt = conn.prepare(
        "SELECT native_session_id, conversation_id, provider_instance_id,
                cwd, native_ref, coverage_item_seq
         FROM native_sessions
         WHERE conversation_id = ?1 AND provider_instance_id = ?2
         ORDER BY updated_at_ms ASC, rowid ASC",
    )?;
    let candidates: Vec<NativeSessionRecord> = stmt
        .query_map(params![conversation_id, provider_instance_id], |row| {
            Ok(NativeSessionRecord {
                native_session_id: row.get(0)?,
                conversation_id: row.get(1)?,
                provider_instance_id: row.get(2)?,
                cwd: PathBuf::from(row.get::<_, String>(3)?),
                native_ref: row.get(4)?,
                coverage_item_seq: row.get(5)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);

    // Exclude BOTH the current request's own prompt item (user message or child_completion_wake)
    // AND any later still-queued prompt items so neither native-session coverage checks nor
    // role-attributed handoffs leak future queued prompts into the currently admitting attempt.
    let latest_prior_seq: i64 = conn.query_row(
        "SELECT COALESCE(MAX(ti.item_seq), 0)
         FROM timeline_items ti
         LEFT JOIN work_requests wr
           ON ((ti.role = 'user' AND ti.kind = 'message') OR ti.kind = 'child_completion_wake')
          AND wr.request_id = json_extract(ti.metadata_json, '$.request_id')
         WHERE ti.conversation_id = ?1
           AND NOT (((ti.role = 'user' AND ti.kind = 'message') OR ti.kind = 'child_completion_wake')
                    AND json_extract(ti.metadata_json, '$.request_id') = ?2)
           AND COALESCE(wr.status, '') != 'queued'",
        params![conversation_id, current_request_id],
        |r| r.get(0),
    )?;

    let matched = match_native_session(
        &candidates,
        conversation_id,
        provider_instance_id,
        target_cwd,
    )
    .filter(|session| session.coverage_item_seq >= latest_prior_seq)
    .cloned();
    // Build bounded role-attributed history handoff from items already delivered to the
    // conversation's execution history (excluding the active prompt and any later queued prompts).
    let mut items_stmt = conn.prepare(
        "SELECT ti.role, ti.content, ti.anchors_json
         FROM timeline_items ti
         LEFT JOIN work_requests wr
           ON ((ti.role = 'user' AND ti.kind = 'message') OR ti.kind = 'child_completion_wake')
          AND wr.request_id = json_extract(ti.metadata_json, '$.request_id')
         WHERE ti.conversation_id = ?1
           AND NOT (((ti.role = 'user' AND ti.kind = 'message') OR ti.kind = 'child_completion_wake')
                    AND json_extract(ti.metadata_json, '$.request_id') = ?2)
           AND COALESCE(wr.status, '') != 'queued'
         ORDER BY ti.item_seq DESC
         LIMIT ?3",
    )?;
    let raw_items: Vec<(String, String)> = items_stmt
        .query_map(
            params![
                conversation_id,
                current_request_id,
                MAX_HANDOFF_ITEMS as i64
            ],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    prompt_with_artifact_anchors(row.get(1)?, &row.get::<_, String>(2)?),
                ))
            },
        )?
        .collect::<Result<Vec<_>, _>>()?;

    let handoff = format_handoff_from_newest(raw_items, MAX_HANDOFF_CHARS);
    Ok((matched, handoff))
}

pub(crate) fn format_handoff_from_newest(
    items_newest_first: Vec<(String, String)>,
    max_bytes: usize,
) -> Option<String> {
    if items_newest_first.is_empty() || max_bytes == 0 {
        return None;
    }
    const TRUNC_SUFFIX: &str = "…[truncated]\n";
    let mut selected: Vec<String> = Vec::new();
    let mut used = 0usize;

    for (role, content) in items_newest_first {
        let trimmed = content.trim();
        if trimmed.is_empty() {
            continue;
        }
        let entry = format!("[{role}]: {trimmed}\n");
        let remaining = max_bytes.saturating_sub(used);
        if remaining == 0 {
            break;
        }
        if entry.len() <= remaining {
            used += entry.len();
            selected.push(entry);
        } else if remaining >= 64 || selected.is_empty() {
            let prefix_budget = remaining.saturating_sub(TRUNC_SUFFIX.len());
            let mut cut = prefix_budget.min(entry.len());
            while cut > 0 && !entry.is_char_boundary(cut) {
                cut -= 1;
            }
            let truncated = format!("{}{TRUNC_SUFFIX}", &entry[..cut]);
            selected.push(truncated);
            break;
        } else {
            break;
        }
    }

    if selected.is_empty() {
        return None;
    }
    selected.reverse();
    let handoff = selected.concat();
    (!handoff.trim().is_empty()).then_some(handoff)
}

fn upsert_native_session_in_tx(
    tx: &rusqlite::Transaction<'_>,
    conversation_id: &str,
    provider_instance_id: &str,
    cwd: &str,
    native_ref: &str,
    now: i64,
) -> Result<(), HostError> {
    let existing: Option<String> = tx
        .query_row(
            "SELECT native_session_id FROM native_sessions
             WHERE conversation_id = ?1 AND provider_instance_id = ?2 AND cwd = ?3
             LIMIT 1",
            params![conversation_id, provider_instance_id, cwd],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(id) = existing {
        tx.execute(
            "UPDATE native_sessions SET native_ref = ?1, updated_at_ms = ?2 WHERE native_session_id = ?3",
            params![native_ref, now, id],
        )?;
    } else {
        tx.execute(
            "INSERT INTO native_sessions (
                 native_session_id, conversation_id, provider_instance_id,
                 cwd, native_ref, coverage_item_seq, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?6)",
            params![
                format!("ns-{}", Uuid::new_v4()),
                conversation_id,
                provider_instance_id,
                cwd,
                native_ref,
                now
            ],
        )?;
    }
    Ok(())
}

fn clear_native_session_in_tx(
    tx: &rusqlite::Transaction<'_>,
    conversation_id: &str,
    provider_instance_id: &str,
    cwd: &str,
) -> Result<(), HostError> {
    tx.execute(
        "DELETE FROM native_sessions
         WHERE conversation_id = ?1 AND provider_instance_id = ?2 AND cwd = ?3",
        params![conversation_id, provider_instance_id, cwd],
    )?;
    Ok(())
}

fn expire_pending_runtime_requests_in_tx(
    tx: &rusqlite::Transaction<'_>,
    attempt_id: &str,
    target_status: &str,
    now: i64,
) -> Result<Vec<String>, HostError> {
    let mut stmt = tx.prepare(
        "SELECT runtime_request_id FROM runtime_requests
         WHERE attempt_id = ?1 AND status = 'pending'",
    )?;
    let ids: Vec<String> = stmt
        .query_map(params![attempt_id], |r| r.get(0))?
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);

    if !ids.is_empty() {
        tx.execute(
            "UPDATE runtime_requests
             SET status = ?1, resolved_at_ms = ?2
             WHERE attempt_id = ?3 AND status = 'pending'",
            params![target_status, now, attempt_id],
        )?;
    }
    Ok(ids)
}

fn validate_delegating_attempt(
    conn: &rusqlite::Connection,
    ctx: &McpAttemptContext,
) -> Result<(), HostError> {
    let parent_attempt_row: Option<(String, String)> = conn
        .query_row(
            "SELECT a.status, wr.conversation_id
             FROM attempts a
             JOIN work_requests wr ON wr.request_id = a.request_id
             WHERE a.attempt_id = ?1",
            params![ctx.attempt_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((parent_att_status, parent_att_conv)) = parent_attempt_row else {
        return Err(HostError::FailedPrecondition(format!(
            "parent attempt '{}' was not found",
            ctx.attempt_id
        )));
    };
    if parent_att_conv != ctx.conversation_id {
        return Err(HostError::FailedPrecondition(format!(
            "parent attempt '{}' does not belong to conversation '{}'",
            ctx.attempt_id, ctx.conversation_id
        )));
    }
    if !matches!(
        parent_att_status.as_str(),
        "dispatching" | "running" | "waiting_for_input"
    ) {
        return Err(HostError::FailedPrecondition(format!(
            "parent attempt '{}' in status '{}' cannot delegate new children",
            ctx.attempt_id, parent_att_status
        )));
    }

    Ok(())
}

fn resolve_target_repos(
    session_repos: &[SessionRepoRow],
    requested: &[String],
) -> Result<Vec<String>, HostError> {
    let mut normalized = Vec::with_capacity(requested.len());
    let mut seen = HashSet::new();
    for raw in requested {
        let token = raw.trim();
        if token.is_empty() {
            continue;
        }
        let matched = session_repos
            .iter()
            .find(|r| r.repo_name == token || r.workspace_repo_id == token)
            .ok_or_else(|| {
                HostError::InvalidArgument(format!(
                    "target repository '{token}' is not part of this session"
                ))
            })?;
        if seen.insert(matched.repo_name.clone()) {
            normalized.push(matched.repo_name.clone());
        }
    }
    Ok(normalized)
}

pub(crate) fn resolve_conversation_provider_instance<'a>(
    profile: &'a Profile,
    pinned_pi_id: &str,
    requested_pi_id: &str,
    routing_override: &devcroft_next_agent_runtime::RoutingOverride,
) -> Result<&'a ProviderInstance, HostError> {
    let pinned = pinned_pi_id.trim();
    let requested = requested_pi_id.trim();

    if !requested.is_empty() {
        return profile
            .provider_instances
            .iter()
            .find(|pi| pi.provider_instance_id == requested)
            .ok_or_else(|| {
                HostError::InvalidArgument(format!(
                    "provider_instance_id '{requested}' does not belong to workspace profile '{}'",
                    profile.profile_id
                ))
            });
    }

    if !pinned.is_empty() {
        return profile
            .provider_instances
            .iter()
            .find(|pi| pi.provider_instance_id == pinned)
            .ok_or_else(|| {
                HostError::FailedPrecondition(format!(
                    "conversation's pinned provider instance '{pinned}' was not found in profile '{}'",
                    profile.profile_id
                ))
            });
    }

    if let Some(route_id) = routing_override
        .provider_instance_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && let Some(found) = profile
            .provider_instances
            .iter()
            .find(|pi| pi.provider_instance_id == route_id)
    {
        return Ok(found);
    }

    if let Some(route_provider) = routing_override
        .provider
        .as_deref()
        .and_then(ProviderDriver::parse)
        && let Some(found) = profile
            .provider_instances
            .iter()
            .find(|pi| provider_kind_to_driver(pi.provider).ok() == Some(route_provider))
    {
        return Ok(found);
    }

    profile.provider_instances.first().ok_or_else(|| {
        HostError::FailedPrecondition(format!(
            "profile '{}' has no configured provider instances",
            profile.profile_id
        ))
    })
}

pub(crate) fn provider_kind_to_driver(raw: i32) -> Result<ProviderDriver, HostError> {
    match ProviderKind::try_from(raw).unwrap_or(ProviderKind::Unspecified) {
        ProviderKind::Codex => Ok(ProviderDriver::Codex),
        ProviderKind::Claude => Ok(ProviderDriver::Claude),
        ProviderKind::Antigravity => Ok(ProviderDriver::Antigravity),
        ProviderKind::Scripted => Ok(ProviderDriver::Scripted),
        ProviderKind::Unspecified => Err(HostError::InvalidArgument(
            "provider instance has unspecified provider kind".to_owned(),
        )),
    }
}

pub(crate) fn resolve_approval_policy(
    options_json: &str,
    instance: &ProviderInstance,
) -> ApprovalPolicy {
    let parse_str = |raw: &str| -> Option<ApprovalPolicy> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "never" => Some(ApprovalPolicy::Never),
            "untrusted" => Some(ApprovalPolicy::Untrusted),
            "on-request" | "on_request" => Some(ApprovalPolicy::OnRequest),
            _ => None,
        }
    };
    if let Ok(val) = serde_json::from_str::<Value>(options_json)
        && let Some(raw) = val.get("approval_policy").and_then(Value::as_str)
        && let Some(policy) = parse_str(raw)
    {
        return policy;
    }
    if let Ok(val) = serde_json::from_str::<Value>(&instance.config_json)
        && let Some(raw) = val.get("approval_policy").and_then(Value::as_str)
        && let Some(policy) = parse_str(raw)
    {
        return policy;
    }
    ApprovalPolicy::OnRequest
}

pub(crate) fn execution_supported(driver: ProviderDriver) -> bool {
    match driver {
        ProviderDriver::Codex | ProviderDriver::Claude | ProviderDriver::Scripted => true,
        ProviderDriver::Antigravity => cfg!(target_os = "macos"),
    }
}

pub(crate) fn resolve_cancel_grace_ms(options_json: &str, driver: ProviderDriver) -> u64 {
    if let Ok(val) = serde_json::from_str::<Value>(options_json)
        && let Some(ms) = val.get("cancel_grace_ms").and_then(Value::as_u64)
        && ms > 0
    {
        return ms;
    }
    if let Ok(raw) = std::env::var("DEVCROFT_NEXT_CANCEL_GRACE_MS")
        && let Ok(ms) = raw.parse::<u64>()
        && ms > 0
    {
        return ms;
    }
    match driver {
        ProviderDriver::Scripted => DEFAULT_SCRIPTED_CANCEL_GRACE_MS,
        ProviderDriver::Antigravity => DEFAULT_ANTIGRAVITY_CANCEL_GRACE_MS,
        _ => DEFAULT_CODEX_CANCEL_GRACE_MS,
    }
}

pub(crate) fn parse_uncertain_resolution(raw: &str) -> Result<&'static str, HostError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "interrupted" | "mark_interrupted" | "release_locks" | "force_kill" => {
            Ok("interrupted")
        }
        "cancelled" | "canceled" | "mark_cancelled" => Ok("cancelled"),
        "failed" | "mark_failed" => Ok("failed"),
        "completed" | "mark_completed" => Ok("completed"),
        other => Err(HostError::InvalidArgument(format!(
            "unsupported resolution '{other}'; expected interrupted | cancelled | failed | completed | force_kill"
        ))),
    }
}

/// Checks whether a persisted attempt process (or any descendant in its process group) is still
/// alive, distinguishing the original process from an OS-recycled PID using `expected_start_ms`.
pub(crate) fn is_attempt_process_still_alive(pid: u32, expected_start_ms: Option<i64>) -> bool {
    if pid == 0 {
        return false;
    }
    let leader_exists = unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
        || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
    if leader_exists {
        if let (Some(expected), Some(actual)) = (expected_start_ms, process_start_time_ms(pid)) {
            if (actual - expected).abs() > 2_000 {
                // Leader PID was recycled by an unrelated process.
                return false;
            }
        }
        return true;
    }
    is_process_group_alive(pid)
}

fn db_kind_to_context(kind: &str) -> Option<ConversationKindContext> {
    match kind {
        "session_main" => Some(ConversationKindContext::SessionMain),
        "session_child" => Some(ConversationKindContext::SessionChild),
        "session_review" => Some(ConversationKindContext::SessionReview),
        "pr_review" => Some(ConversationKindContext::PrReview),
        "general" => Some(ConversationKindContext::General),
        _ => None,
    }
}

fn load_enqueue_receipt_response(
    ws_db: &WorkspaceDb,
    receipt_json: &str,
) -> Result<EnqueueWorkResponse, HostError> {
    let parsed: Value = serde_json::from_str(receipt_json)?;
    let request_id = parsed
        .get("request_id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let user_item_id = parsed
        .get("user_item_id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let conversation_revision = parsed
        .get("conversation_revision")
        .and_then(Value::as_i64)
        .unwrap_or(0);

    let (work_request, attempt, user_item) = ws_db.with_conn(|conn| {
        let wr = load_work_request_record(conn, request_id)?;
        let item = load_timeline_item_record(conn, user_item_id)?;
        let att_id: Option<String> = conn
            .query_row(
                "SELECT attempt_id FROM attempts
                 WHERE request_id = ?1
                 ORDER BY attempt_no DESC LIMIT 1",
                params![request_id],
                |r| r.get(0),
            )
            .optional()?;
        let att = match att_id {
            Some(id) => Some(load_attempt_record(conn, &id)?),
            None => None,
        };
        Ok((wr, att, item))
    })?;

    Ok(EnqueueWorkResponse {
        work_request: Some(work_request),
        attempt,
        user_item: Some(user_item),
        conversation_revision,
        deduplicated: true,
    })
}

fn load_retry_receipt_response(
    ws_db: &WorkspaceDb,
    receipt_json: &str,
) -> Result<RetryAttemptResponse, HostError> {
    let parsed: Value = serde_json::from_str(receipt_json)?;
    let request_id = parsed
        .get("request_id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let prior_max = parsed
        .get("prior_max_attempt_no")
        .and_then(Value::as_i64)
        .unwrap_or(0);

    let (work_request, attempt) = ws_db.with_conn(|conn| {
        let wr = load_work_request_record(conn, request_id)?;
        let att_id: Option<String> = conn
            .query_row(
                "SELECT attempt_id FROM attempts
                 WHERE request_id = ?1 AND attempt_no > ?2
                 ORDER BY attempt_no DESC LIMIT 1",
                params![request_id, prior_max],
                |r| r.get(0),
            )
            .optional()?;
        let att = match att_id {
            Some(id) => Some(load_attempt_record(conn, &id)?),
            None => None,
        };
        Ok((wr, att))
    })?;

    Ok(RetryAttemptResponse {
        work_request: Some(work_request),
        attempt,
        deduplicated: true,
    })
}

fn load_resolve_receipt_response(
    ws_db: &WorkspaceDb,
    receipt_json: &str,
) -> Result<ResolveUncertainAttemptResponse, HostError> {
    let parsed: Value = serde_json::from_str(receipt_json)?;
    let attempt_id = parsed
        .get("attempt_id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let released_repos: Vec<String> = parsed
        .get("released_repos")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let attempt = ws_db.with_conn(|conn| load_attempt_record(conn, attempt_id))?;
    Ok(ResolveUncertainAttemptResponse {
        attempt: Some(attempt),
        released_repos,
        deduplicated: true,
    })
}

pub(crate) fn validate_json_object(raw: &str, field: &str) -> Result<String, HostError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok("{}".to_owned());
    }
    let parsed: Value = serde_json::from_str(trimmed)
        .map_err(|err| HostError::InvalidArgument(format!("invalid {field}: {err}")))?;
    if !parsed.is_object() {
        return Err(HostError::InvalidArgument(format!(
            "{field} must be a JSON object"
        )));
    }
    Ok(parsed.to_string())
}

pub(crate) fn validate_json_value_or_empty(raw: &str, field: &str) -> Result<String, HostError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok("{}".to_owned());
    }
    let parsed: Value = serde_json::from_str(trimmed)
        .map_err(|err| HostError::InvalidArgument(format!("invalid {field}: {err}")))?;
    Ok(parsed.to_string())
}

pub(crate) fn non_empty(value: &str) -> Option<&str> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

pub(crate) fn truncate_summary(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= 240 {
        trimmed.to_owned()
    } else {
        let mut out: String = trimmed.chars().take(240).collect();
        out.push('…');
        out
    }
}

/// Returns `true` when `request_id` is a `delegations.child_request_id` whose `parent_attempt_id`
/// is still active or uncertain — preventing mid-turn lock handoff and premature partial-batch
/// dispatch while `session_main` is still running.
fn is_delegated_parent_attempt_active(
    conn: &Connection,
    request_id: &str,
) -> Result<bool, HostError> {
    let active: Option<i64> = conn
        .query_row(
            "SELECT 1
             FROM delegations d
             JOIN attempts pa ON pa.attempt_id = d.parent_attempt_id
             WHERE d.child_request_id = ?1
               AND pa.status IN ('dispatching', 'running', 'background_running', 'waiting_for_input', 'cancelling', 'uncertain')
             LIMIT 1",
            params![request_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(active.is_some())
}

#[allow(clippy::too_many_arguments)]
fn settle_delegation_in_tx(
    tx: &rusqlite::Transaction<'_>,
    ws_id: &str,
    session_id: Option<&str>,
    conversation_id: &str,
    request_id: &str,
    attempt_id: &str,
    outcome: &SettlementOutcome,
    changed_stats: &[CheckpointStatSummary],
    now: i64,
    allow_auto_wake: bool,
    evts: &mut Vec<EventEnvelope>,
) -> Result<Vec<PendingInboxUpsert>, HostError> {
    // Match strictly on `child_request_id = request_id` so direct user follow-ups inside a
    // `session_child` (`source_kind = 'user'`) NEVER re-settle the original delegation or auto-wake
    // `session_main`.
    let del_row: Option<(String, String, String, Option<String>, String, bool, String)> = tx
        .query_row(
            "SELECT delegation_id, session_id, parent_conversation_id, parent_attempt_id,
                    batch_id, wake_parent, status
             FROM delegations
             WHERE child_request_id = ?1
             LIMIT 1",
            params![request_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get::<_, i64>(5)? != 0,
                    r.get(6)?,
                ))
            },
        )
        .optional()?;
    let Some((
        delegation_id,
        del_session_id,
        parent_conv_id,
        parent_attempt_id,
        batch_id,
        wake_parent,
        current_del_status,
    )) = del_row
    else {
        return Ok(Vec::new());
    };

    // Preserve explicit `blocked` status recorded via `report_blocker` mid-turn: never overwrite
    // it with `completed` and never auto-wake `session_main`.
    if current_del_status == "blocked" {
        return Ok(Vec::new());
    }

    let child_title: String = tx
        .query_row(
            "SELECT title FROM conversations WHERE conversation_id = ?1",
            params![conversation_id],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or_default();
    let child_label = if child_title.trim().is_empty() {
        conversation_id
    } else {
        child_title.as_str()
    };

    let mut inbox_upserts = Vec::new();
    match outcome {
        SettlementOutcome::Completed { final_text, .. } => {
            let summary = truncate_summary(final_text);
            tx.execute(
                "UPDATE delegations
                 SET status = 'completed', result_summary = ?1, settled_at_ms = ?2
                 WHERE delegation_id = ?3",
                params![summary, now, delegation_id],
            )?;

            let mut repo_names_by_id: HashMap<String, String> = HashMap::new();
            let mut rn_stmt =
                tx.prepare("SELECT workspace_repo_id, repo_name FROM workspace_repos")?;
            let rn_rows =
                rn_stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            for pair in rn_rows {
                let (id, name) = pair?;
                repo_names_by_id.insert(id, name);
            }
            drop(rn_stmt);

            let mut total_added = 0_i32;
            let mut total_deleted = 0_i32;
            let mut checkpoint_json = Vec::with_capacity(changed_stats.len());
            let mut repo_tags = Vec::with_capacity(changed_stats.len());
            for cp in changed_stats {
                let repo_name = repo_names_by_id
                    .get(&cp.workspace_repo_id)
                    .cloned()
                    .unwrap_or_else(|| cp.workspace_repo_id.clone());
                total_added = total_added.saturating_add(cp.lines_added);
                total_deleted = total_deleted.saturating_add(cp.lines_deleted);
                repo_tags.push(format!(
                    "{repo_name} (+{} -{})",
                    cp.lines_added, cp.lines_deleted
                ));
                checkpoint_json.push(json!({
                    "workspace_repo_id": cp.workspace_repo_id,
                    "repo_name": repo_name,
                    "before_oid": cp.before_oid,
                    "after_oid": cp.after_oid,
                    "head_oid": cp.head_oid,
                    "lines_added": cp.lines_added,
                    "lines_deleted": cp.lines_deleted,
                }));
            }

            let diff_suffix = if repo_tags.is_empty() {
                "no file changes".to_owned()
            } else {
                format!("diff: {}", repo_tags.join(", "))
            };
            let card_content = if summary.is_empty() {
                format!("Child thread '{child_label}' completed ({diff_suffix}).")
            } else {
                format!("Child thread '{child_label}' completed ({diff_suffix}): {summary}")
            };

            evts.push(append_system_timeline_item_in_tx(
                tx,
                &parent_conv_id,
                "child_completed",
                &card_content,
                None,
                &json!({
                    "delegation_id": delegation_id,
                    "batch_id": batch_id,
                    "child_conversation_id": conversation_id,
                    "child_request_id": request_id,
                    "child_attempt_id": attempt_id,
                    "child_title": child_title,
                    "summary": summary,
                    "checkpoints": checkpoint_json,
                    "total_lines_added": total_added,
                    "total_lines_deleted": total_deleted,
                }),
                now,
            )?);
            evts.push(append_stream_event(
                tx,
                &format!("conversation:{parent_conv_id}"),
                "delegation_settled",
                &json!({
                    "delegation_id": delegation_id,
                    "batch_id": batch_id,
                    "session_id": del_session_id,
                    "child_conversation_id": conversation_id,
                    "status": "completed",
                    "total_lines_added": total_added,
                    "total_lines_deleted": total_deleted,
                }),
            )?);
            evts.push(append_stream_event(
                tx,
                &format!("workspace:{ws_id}"),
                "delegation_settled",
                &json!({
                    "delegation_id": delegation_id,
                    "batch_id": batch_id,
                    "session_id": del_session_id,
                    "child_conversation_id": conversation_id,
                    "status": "completed",
                }),
            )?);

            // Evaluate bounded `wake_parent` inside this same SQLite transaction so archive/delete
            // cleanup, batch completion, and wake deduplication never race.
            if allow_auto_wake && wake_parent {
                let effective_session_id = session_id.unwrap_or(del_session_id.as_str());
                if let Some(notice) = maybe_enqueue_parent_wake_in_tx(
                    tx,
                    ws_id,
                    effective_session_id,
                    &parent_conv_id,
                    parent_attempt_id.as_deref(),
                    &batch_id,
                    now,
                    evts,
                )? {
                    inbox_upserts.push(notice);
                }
            }
        }
        SettlementOutcome::Failed { message, .. } | SettlementOutcome::Interrupted { message } => {
            let err_summary = truncate_summary(message);
            tx.execute(
                "UPDATE delegations
                 SET status = 'failed', result_summary = ?1, settled_at_ms = ?2
                 WHERE delegation_id = ?3",
                params![err_summary, now, delegation_id],
            )?;
            let card_content = if err_summary.is_empty() {
                format!("Child thread '{child_label}' failed.")
            } else {
                format!("Child thread '{child_label}' failed: {err_summary}")
            };
            evts.push(append_system_timeline_item_in_tx(
                tx,
                &parent_conv_id,
                "child_failed",
                &card_content,
                None,
                &json!({
                    "delegation_id": delegation_id,
                    "batch_id": batch_id,
                    "child_conversation_id": conversation_id,
                    "child_request_id": request_id,
                    "child_attempt_id": attempt_id,
                    "child_title": child_title,
                    "status": outcome.status_str(),
                    "error_message": message,
                }),
                now,
            )?);
            evts.push(append_stream_event(
                tx,
                &format!("conversation:{parent_conv_id}"),
                "delegation_settled",
                &json!({
                    "delegation_id": delegation_id,
                    "batch_id": batch_id,
                    "session_id": del_session_id,
                    "child_conversation_id": conversation_id,
                    "status": "failed",
                    "error_message": message,
                }),
            )?);
            evts.push(append_stream_event(
                tx,
                &format!("workspace:{ws_id}"),
                "delegation_settled",
                &json!({
                    "delegation_id": delegation_id,
                    "batch_id": batch_id,
                    "session_id": del_session_id,
                    "child_conversation_id": conversation_id,
                    "status": "failed",
                }),
            )?);
            inbox_upserts.push(PendingInboxUpsert {
                workspace_id: ws_id.to_owned(),
                session_id: del_session_id,
                conversation_id: conversation_id.to_owned(),
                source_kind: "delegation_failed",
                source_id: delegation_id,
                severity: "attention",
                title: "Child thread failed".to_owned(),
                body: if err_summary.is_empty() {
                    format!("Child thread '{child_label}' failed.")
                } else {
                    err_summary
                },
            });
        }
        SettlementOutcome::Cancelled { .. } => {
            tx.execute(
                "UPDATE delegations
                 SET status = 'cancelled', result_summary = 'Cancelled', settled_at_ms = ?1
                 WHERE delegation_id = ?2",
                params![now, delegation_id],
            )?;
            evts.push(append_system_timeline_item_in_tx(
                tx,
                &parent_conv_id,
                "child_cancelled",
                &format!("Child thread '{child_label}' was cancelled."),
                None,
                &json!({
                    "delegation_id": delegation_id,
                    "batch_id": batch_id,
                    "child_conversation_id": conversation_id,
                    "child_request_id": request_id,
                    "child_attempt_id": attempt_id,
                    "child_title": child_title,
                    "status": "cancelled",
                }),
                now,
            )?);
            evts.push(append_stream_event(
                tx,
                &format!("conversation:{parent_conv_id}"),
                "delegation_settled",
                &json!({
                    "delegation_id": delegation_id,
                    "batch_id": batch_id,
                    "session_id": del_session_id,
                    "child_conversation_id": conversation_id,
                    "status": "cancelled",
                }),
            )?);
            evts.push(append_stream_event(
                tx,
                &format!("workspace:{ws_id}"),
                "delegation_settled",
                &json!({
                    "delegation_id": delegation_id,
                    "batch_id": batch_id,
                    "session_id": del_session_id,
                    "child_conversation_id": conversation_id,
                    "status": "cancelled",
                }),
            )?);
        }
    }

    Ok(inbox_upserts)
}

#[allow(clippy::too_many_arguments)]
fn maybe_enqueue_parent_wake_in_tx(
    tx: &rusqlite::Transaction<'_>,
    ws_id: &str,
    session_id: &str,
    parent_conv_id: &str,
    parent_attempt_id: Option<&str>,
    batch_id: &str,
    now: i64,
    evts: &mut Vec<EventEnvelope>,
) -> Result<Option<PendingInboxUpsert>, HostError> {
    // 1. Verify session cleanup_phase == 'active' inside this same SQLite transaction.
    let cleanup_phase: Option<String> = tx
        .query_row(
            "SELECT cleanup_phase FROM sessions WHERE session_id = ?1",
            params![session_id],
            |r| r.get(0),
        )
        .optional()?;
    if cleanup_phase.as_deref() != Some("active") {
        return Ok(None);
    }

    // 2. Verify all delegations in `(session_id, batch_id)` with `wake_parent = 1` succeeded cleanly
    //    and no delegation in the batch is blocked, failed, or cancelled.
    let incomplete_or_bad: i64 = tx.query_row(
        "SELECT COUNT(*) FROM delegations
         WHERE session_id = ?1
           AND batch_id = ?2
           AND (
               (wake_parent = 1 AND status != 'completed')
               OR status IN ('blocked', 'failed', 'cancelled')
           )",
        params![session_id, batch_id],
        |r| r.get(0),
    )?;
    if incomplete_or_bad > 0 {
        return Ok(None);
    }

    // 3. Verify no parent attempt in this batch is still active/uncertain.
    let active_parent: Option<i64> = tx
        .query_row(
            "SELECT 1
             FROM delegations d
             JOIN attempts pa ON pa.attempt_id = d.parent_attempt_id
             WHERE d.session_id = ?1
               AND d.batch_id = ?2
               AND pa.status IN ('dispatching', 'running', 'background_running', 'waiting_for_input', 'cancelling', 'uncertain')
             LIMIT 1",
            params![session_id, batch_id],
            |r| r.get(0),
        )
        .optional()?;
    if active_parent.is_some() {
        return Ok(None);
    }

    // 4. Pause automatic wake-up if any pending approval/question exists on `session_main` or any
    //    conversation in this batch.
    let pending_approval: Option<i64> = tx
        .query_row(
            "SELECT 1 FROM runtime_requests
             WHERE status = 'pending'
               AND (
                   conversation_id = ?1
                   OR conversation_id IN (
                       SELECT child_conversation_id FROM delegations
                       WHERE session_id = ?2 AND batch_id = ?3
                   )
               )
             LIMIT 1",
            params![parent_conv_id, session_id, batch_id],
            |r| r.get(0),
        )
        .optional()?;
    if pending_approval.is_some() {
        return Ok(None);
    }

    // 5. Deduplicate wakes per `(session_id, batch_id)`.
    let wake_command_id = format!("wake:{session_id}:{batch_id}");
    let already_woken: Option<i64> = tx
        .query_row(
            "SELECT 1 FROM work_requests WHERE command_id = ?1 LIMIT 1",
            params![wake_command_id],
            |r| r.get(0),
        )
        .optional()?;
    if already_woken.is_some() {
        return Ok(None);
    }

    // 6. Compute bounded `wake_depth = max(parent_request.wake_depth) + 1`.
    //    Depths 1, 2, 3 are allowed; depth 4+ is skipped with an Inbox notice.
    let parent_wake_depth: i32 = tx.query_row(
        "SELECT COALESCE(MAX(wr.wake_depth), 0)
         FROM delegations d
         LEFT JOIN attempts pa ON pa.attempt_id = d.parent_attempt_id
         LEFT JOIN work_requests wr ON wr.request_id = pa.request_id
         WHERE d.session_id = ?1 AND d.batch_id = ?2",
        params![session_id, batch_id],
        |r| r.get(0),
    )?;
    let next_wake_depth = parent_wake_depth.saturating_add(1);

    // Gather completed children summary for both the wake prompt and the limit-reached notice.
    let mut child_stmt = tx.prepare(
        "SELECT d.delegation_id, d.child_conversation_id, c.title, d.result_summary
         FROM delegations d
         JOIN conversations c ON c.conversation_id = d.child_conversation_id
         WHERE d.session_id = ?1 AND d.batch_id = ?2 AND d.wake_parent = 1
         ORDER BY d.created_at_ms ASC, d.rowid ASC",
    )?;
    let batch_children: Vec<(String, String, String, String)> = child_stmt
        .query_map(params![session_id, batch_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    drop(child_stmt);

    let child_lines: Vec<String> = batch_children
        .iter()
        .map(|(del_id, cid, title, summary)| {
            let label = if title.trim().is_empty() {
                cid.as_str()
            } else {
                title.as_str()
            };
            if summary.trim().is_empty() {
                format!("- {label} (conversation `{cid}`, delegation `{del_id}`): completed")
            } else {
                format!("- {label} (conversation `{cid}`, delegation `{del_id}`): {summary}")
            }
        })
        .collect();

    if next_wake_depth > MAX_AUTO_WAKE_DEPTH {
        let notice_body = if child_lines.is_empty() {
            format!(
                "Batch `{batch_id}` finished after reaching the maximum automatic wake depth ({MAX_AUTO_WAKE_DEPTH}). Review child results in Main."
            )
        } else {
            format!(
                "Batch `{batch_id}` finished (automatic wake depth limit {MAX_AUTO_WAKE_DEPTH} reached):\n{}",
                child_lines.join("\n")
            )
        };
        evts.push(append_system_timeline_item_in_tx(
            tx,
            parent_conv_id,
            "wake_limit_reached",
            WAKE_LIMIT_NOTICE,
            None,
            &json!({
                "batch_id": batch_id,
                "wake_depth": next_wake_depth,
                "max_wake_depth": MAX_AUTO_WAKE_DEPTH,
                "children_count": batch_children.len(),
                "body": notice_body,
            }),
            now,
        )?);
        evts.push(append_stream_event(
            tx,
            &format!("conversation:{parent_conv_id}"),
            "wake_limit_reached",
            &json!({
                "conversation_id": parent_conv_id,
                "session_id": session_id,
                "batch_id": batch_id,
                "wake_depth": next_wake_depth,
                "message": WAKE_LIMIT_NOTICE,
            }),
        )?);
        evts.push(append_stream_event(
            tx,
            &format!("workspace:{ws_id}"),
            "wake_limit_reached",
            &json!({
                "conversation_id": parent_conv_id,
                "session_id": session_id,
                "batch_id": batch_id,
                "wake_depth": next_wake_depth,
                "message": WAKE_LIMIT_NOTICE,
            }),
        )?);
        return Ok(Some(PendingInboxUpsert {
            workspace_id: ws_id.to_owned(),
            session_id: session_id.to_owned(),
            conversation_id: parent_conv_id.to_owned(),
            source_kind: "wake_limit_reached",
            source_id: format!("{session_id}:{batch_id}"),
            severity: "attention",
            title: WAKE_LIMIT_NOTICE.to_owned(),
            body: notice_body,
        }));
    }

    // Inherit provider_instance_id, model, effort, and options_json from the delegating parent
    // work_request (falling back to the latest parent work_request or pinned provider).
    let parent_req_meta: Option<(String, String, String, String)> =
        if let Some(pa_id) = parent_attempt_id {
            tx.query_row(
                "SELECT wr.provider_instance_id, wr.model, wr.effort, wr.options_json
             FROM attempts a
             JOIN work_requests wr ON wr.request_id = a.request_id
             WHERE a.attempt_id = ?1",
                params![pa_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?
        } else {
            None
        };
    let parent_req_meta = match parent_req_meta {
        Some(meta) => Some(meta),
        None => tx
            .query_row(
                "SELECT provider_instance_id, model, effort, options_json
                 FROM work_requests
                 WHERE conversation_id = ?1
                 ORDER BY created_at_ms DESC, rowid DESC LIMIT 1",
                params![parent_conv_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?,
    };
    let (pi_id, model, effort, parent_options_json) = match parent_req_meta {
        Some(meta) => meta,
        None => {
            let pinned: String = tx
                .query_row(
                    "SELECT provider_instance_id FROM conversations WHERE conversation_id = ?1",
                    params![parent_conv_id],
                    |r| r.get(0),
                )
                .optional()?
                .unwrap_or_default();
            if pinned.is_empty() {
                return Ok(None);
            }
            (pinned, String::new(), String::new(), "{}".to_owned())
        }
    };

    let wake_options_json = derive_wake_options_json(&parent_options_json);
    let wake_prompt = format!(
        "Delegated child batch `{batch_id}` completed (automatic wake {next_wake_depth}/{MAX_AUTO_WAKE_DEPTH}):\n{}\n\n\
         Review the results (use `read_child_result` for full details or checkpoint diffs) and continue the session.",
        child_lines.join("\n")
    );
    let wake_request_id = format!("req-{}", Uuid::new_v4());

    tx.execute(
        "INSERT INTO work_requests (
             request_id, command_id, conversation_id, source_kind,
             provider_instance_id, model, effort, options_json,
             target_repos_json, anchors_json, prompt, wake_depth,
             status, created_at_ms, updated_at_ms
         ) VALUES (?1, ?2, ?3, 'child_completion_wake', ?4, ?5, ?6, ?7, '[]', '[]', ?8, ?9, 'queued', ?10, ?10)",
        params![
            wake_request_id,
            wake_command_id,
            parent_conv_id,
            pi_id,
            model,
            effort,
            wake_options_json,
            wake_prompt,
            next_wake_depth,
            now
        ],
    )?;

    evts.push(append_system_timeline_item_in_tx(
        tx,
        parent_conv_id,
        "child_completion_wake",
        &wake_prompt,
        None,
        &json!({
            "request_id": wake_request_id,
            "source_kind": "child_completion_wake",
            "batch_id": batch_id,
            "wake_depth": next_wake_depth,
        }),
        now,
    )?);
    evts.push(append_stream_event(
        tx,
        &format!("conversation:{parent_conv_id}"),
        "work_enqueued",
        &json!({
            "conversation_id": parent_conv_id,
            "request_id": wake_request_id,
            "source_kind": "child_completion_wake",
            "batch_id": batch_id,
            "wake_depth": next_wake_depth,
            "status": "queued",
            "target_repos": [],
        }),
    )?);

    Ok(None)
}

#[derive(Debug, Clone)]
struct ParentExecutionDefaults {
    provider_instance_id: String,
    model: String,
    effort: String,
}

struct ResolvedDelegatedTarget<'a> {
    instance: &'a ProviderInstance,
    role: String,
    model: String,
    effort: String,
}

pub(crate) fn profile_context_fields(
    profile: &Profile,
) -> (Vec<AgentRoleSpec>, String, Vec<ProviderRoutingSummary>) {
    let roles = profile
        .agent_roles
        .iter()
        .map(|r| AgentRoleSpec {
            name: r.name.clone(),
            description: r.description.clone(),
        })
        .collect();
    let providers = profile
        .provider_instances
        .iter()
        .map(|pi| {
            let provider = provider_kind_to_driver(pi.provider)
                .map(|d| d.as_str().to_owned())
                .unwrap_or_else(|_| "unknown".to_owned());
            ProviderRoutingSummary {
                provider_instance_id: pi.provider_instance_id.clone(),
                provider,
                display_name: pi.display_name.clone(),
                default_model: pi.default_model.clone(),
                default_effort: pi.default_effort.clone(),
                role_bindings: pi
                    .role_bindings
                    .iter()
                    .map(|b| AgentRoleBindingSpec {
                        role: b.role.clone(),
                        model: b.model.clone(),
                        effort: b.effort.clone(),
                    })
                    .collect(),
            }
        })
        .collect();
    (roles, profile.routing_rules_md.clone(), providers)
}

#[allow(clippy::too_many_arguments)]
fn resolve_delegated_target<'a>(
    profile: &'a Profile,
    requested_pi_id: &str,
    requested_provider: &str,
    requested_role: &str,
    default_role: &str,
    requested_model: &str,
    requested_effort: &str,
    parent_defaults: Option<&ParentExecutionDefaults>,
    routing_override: &devcroft_next_agent_runtime::RoutingOverride,
) -> Result<ResolvedDelegatedTarget<'a>, HostError> {
    let req_pi = requested_pi_id.trim();
    let req_prov = requested_provider.trim();
    let instance = if !req_pi.is_empty() || !req_prov.is_empty() {
        resolve_child_provider_instance(profile, req_pi, req_prov, routing_override)?
    } else if let Some(parent) = parent_defaults
        && let Some(found) = profile
            .provider_instances
            .iter()
            .find(|pi| pi.provider_instance_id == parent.provider_instance_id)
    {
        found
    } else {
        resolve_child_provider_instance(profile, "", "", routing_override)?
    };

    let same_provider_as_parent =
        parent_defaults.is_some_and(|p| p.provider_instance_id == instance.provider_instance_id);
    let effective_role = if !requested_role.trim().is_empty() {
        requested_role.trim().to_owned()
    } else {
        default_role.to_owned()
    };

    let binding = instance.role_bindings.iter().find(|b| {
        b.role.eq_ignore_ascii_case(&effective_role)
            && (!b.model.trim().is_empty() || !b.effort.trim().is_empty())
    });

    let req_model = requested_model.trim();
    let req_effort = requested_effort.trim();
    let parent_model = parent_defaults
        .map(|p| p.model.trim())
        .filter(|s| !s.is_empty());
    let parent_effort = parent_defaults
        .map(|p| p.effort.trim())
        .filter(|s| !s.is_empty());
    let route_model = routing_override
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let route_effort = routing_override
        .effort
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let (model, effort) = if let Some(binding) = binding {
        let b_model = binding.model.trim();
        let b_effort = binding.effort.trim();
        let model = if !req_model.is_empty() {
            req_model.to_owned()
        } else if !b_model.is_empty() {
            b_model.to_owned()
        } else if same_provider_as_parent && let Some(pm) = parent_model {
            pm.to_owned()
        } else {
            instance.default_model.trim().to_owned()
        };
        let effort = if !req_effort.is_empty() {
            req_effort.to_owned()
        } else if !b_effort.is_empty() {
            b_effort.to_owned()
        } else if b_model.is_empty()
            && same_provider_as_parent
            && let Some(pe) = parent_effort
        {
            pe.to_owned()
        } else {
            instance.default_effort.trim().to_owned()
        };
        (model, effort)
    } else if same_provider_as_parent {
        let model = if !req_model.is_empty() {
            req_model.to_owned()
        } else if let Some(pm) = parent_model {
            pm.to_owned()
        } else {
            instance.default_model.trim().to_owned()
        };
        let effort = if !req_effort.is_empty() {
            req_effort.to_owned()
        } else if let Some(pe) = parent_effort {
            pe.to_owned()
        } else {
            instance.default_effort.trim().to_owned()
        };
        (model, effort)
    } else {
        // Cross-provider (or UI-initiated without parent): never copy parent's model slug onto a
        // different provider; use explicit override, workspace routing (UI only), or instance default.
        let model = if !req_model.is_empty() {
            req_model.to_owned()
        } else if parent_defaults.is_none()
            && let Some(rm) = route_model
        {
            rm.to_owned()
        } else {
            instance.default_model.trim().to_owned()
        };
        let effort = if !req_effort.is_empty() {
            req_effort.to_owned()
        } else if parent_defaults.is_none()
            && let Some(re) = route_effort
        {
            re.to_owned()
        } else {
            instance.default_effort.trim().to_owned()
        };
        (model, effort)
    };

    Ok(ResolvedDelegatedTarget {
        instance,
        role: effective_role,
        model,
        effort,
    })
}

fn resolve_child_provider_instance<'a>(
    profile: &'a Profile,
    requested_pi_id: &str,
    requested_provider: &str,
    routing_override: &devcroft_next_agent_runtime::RoutingOverride,
) -> Result<&'a ProviderInstance, HostError> {
    let req_pi = requested_pi_id.trim();
    if !req_pi.is_empty() {
        return profile
            .provider_instances
            .iter()
            .find(|pi| pi.provider_instance_id == req_pi)
            .ok_or_else(|| {
                HostError::InvalidArgument(format!(
                    "provider_instance_id '{req_pi}' does not belong to workspace profile '{}'",
                    profile.profile_id
                ))
            });
    }

    let req_prov = requested_provider.trim();
    if !req_prov.is_empty() {
        let driver = ProviderDriver::parse(req_prov)
            .ok_or_else(|| HostError::InvalidArgument(format!("unknown provider '{req_prov}'")))?;
        return profile
            .provider_instances
            .iter()
            .find(|pi| provider_kind_to_driver(pi.provider).ok() == Some(driver))
            .ok_or_else(|| {
                HostError::InvalidArgument(format!(
                    "provider '{}' is not configured in workspace profile '{}'",
                    driver.as_str(),
                    profile.profile_id
                ))
            });
    }

    resolve_conversation_provider_instance(profile, "", "", routing_override)
}

fn default_child_title(target_repos: &[String], prompt: &str) -> String {
    let snippet: String = prompt
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or(prompt)
        .trim()
        .chars()
        .take(64)
        .collect();
    if target_repos.is_empty() {
        if snippet.is_empty() {
            "Child thread".to_owned()
        } else {
            snippet
        }
    } else {
        let repos = target_repos.join(", ");
        if snippet.is_empty() {
            format!("Child: {repos}")
        } else {
            format!("{repos}: {snippet}")
        }
    }
}

/// Copies safe runtime policy options (`approval_policy`, `network_access`, `cancel_grace_ms`)
/// from a parent work request onto a delegated child when the caller did not pass explicit
/// `options_json` (without copying parent-turn `ScriptSpec` fields).
fn inherit_child_policy_options(parent_options_json: &str) -> String {
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(parent_options_json) else {
        return "{}".to_owned();
    };
    let mut out = serde_json::Map::new();
    for key in ["approval_policy", "network_access", "cancel_grace_ms"] {
        if let Some(val) = map.get(key) {
            out.insert(key.to_owned(), val.clone());
        }
    }
    Value::Object(out).to_string()
}

/// Derives `options_json` for a `child_completion_wake` turn on `session_main`.
/// If the parent request's `options_json` carries a `next_wake_options` JSON object, unwraps it
/// so deterministic tests can chain distinct wake-turn scripts; otherwise inherits the parent's
/// `options_json` (preserving `approval_policy`, `network_access`, etc.).
fn derive_wake_options_json(parent_options_json: &str) -> String {
    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(parent_options_json)
        && let Some(next_opts) = map.get("next_wake_options")
        && next_opts.is_object()
    {
        return next_opts.to_string();
    }
    let trimmed = parent_options_json.trim();
    if trimmed.is_empty() {
        "{}".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn parse_deduplicated_json(receipt_json: &str) -> Result<Value, HostError> {
    let mut parsed: Value = serde_json::from_str(receipt_json)?;
    if let Some(obj) = parsed.as_object_mut() {
        obj.insert("deduplicated".to_owned(), Value::Bool(true));
    }
    Ok(parsed)
}

fn parse_pinned_review_manifest(
    pinned_refs_json: &str,
) -> Result<BTreeMap<String, PinnedReviewRepo>, HostError> {
    let trimmed = pinned_refs_json.trim();
    if trimmed.is_empty() || trimmed == "{}" {
        return Ok(BTreeMap::new());
    }
    serde_json::from_str(trimmed).map_err(|err| {
        HostError::FailedPrecondition(format!("invalid review pinned_refs_json manifest: {err}"))
    })
}

fn latest_completed_checkpoint_oid(
    conn: &Connection,
    session_id: &str,
    workspace_repo_id: &str,
) -> Result<Option<String>, HostError> {
    conn.query_row(
        "SELECT ac.after_oid
         FROM attempt_checkpoints ac
         JOIN attempts a ON a.attempt_id = ac.attempt_id
         JOIN work_requests wr ON wr.request_id = a.request_id
         JOIN conversations c ON c.conversation_id = wr.conversation_id
         WHERE c.session_id = ?1
           AND ac.workspace_repo_id = ?2
           AND ac.after_oid IS NOT NULL
           AND ac.after_oid != ''
         ORDER BY ac.created_at_ms DESC, ac.rowid DESC
         LIMIT 1",
        params![session_id, workspace_repo_id],
        |r| r.get::<_, String>(0),
    )
    .optional()
    .map_err(Into::into)
}

fn is_oid_retained_by_session_checkpoint(
    conn: &Connection,
    session_id: &str,
    workspace_repo_id: &str,
    oid: &str,
) -> Result<bool, HostError> {
    let retained: Option<i64> = conn
        .query_row(
            "SELECT 1
             FROM attempt_checkpoints ac
             JOIN attempts a ON a.attempt_id = ac.attempt_id
             JOIN work_requests wr ON wr.request_id = a.request_id
             JOIN conversations c ON c.conversation_id = wr.conversation_id
             WHERE c.session_id = ?1
               AND ac.workspace_repo_id = ?2
               AND ac.after_oid = ?3
               AND ac.after_ref IS NOT NULL
             LIMIT 1",
            params![session_id, workspace_repo_id, oid],
            |r| r.get(0),
        )
        .optional()?;
    Ok(retained.is_some())
}

fn short_oid(oid: &str) -> &str {
    if oid.len() > 7 { &oid[..7] } else { oid }
}

fn default_review_title(manifest: &BTreeMap<String, PinnedReviewRepo>) -> String {
    let focus: Vec<&PinnedReviewRepo> = manifest.values().filter(|e| e.targeted).collect();
    let chosen: Vec<&PinnedReviewRepo> = if !focus.is_empty() {
        focus
    } else {
        manifest.values().collect()
    };
    match chosen.as_slice() {
        [] => "Review".to_owned(),
        [one] => format!("Review: {} @ {}", one.repo_name, short_oid(&one.pinned_oid)),
        [a, b] => format!(
            "Review: {} @ {} · {} @ {}",
            a.repo_name,
            short_oid(&a.pinned_oid),
            b.repo_name,
            short_oid(&b.pinned_oid)
        ),
        many => format!("Review: {} repos", many.len()),
    }
}

fn build_review_extra_instructions(
    session_title: &str,
    manifest: &BTreeMap<String, PinnedReviewRepo>,
) -> String {
    let mut lines = vec![
        "## Independent Code Review Context".to_owned(),
        format!("- Session goal: {}", session_title.trim()),
        "- You have zero implementation conversation history so your review remains independent and unbiased.".to_owned(),
        "- Every session repository is materialized at its exact pinned commit inside this disposable snapshot directory (`$DEVCROFT_SESSION_ROOT/<repo>`), preserving relative sibling paths (such as `../shared`).".to_owned(),
        "- You may run builds, tests, and linters freely inside this disposable snapshot; any files written here are discarded after your turn stops and never affect the canonical session checkouts.".to_owned(),
        "- Use the `devcroft` MCP tool `read_session_diff` to inspect exact pinned diffs (`base_oid..pinned_oid`) without reading live implementation trees.".to_owned(),
        String::new(),
        "### Pinned Repository Manifest".to_owned(),
    ];
    for entry in manifest.values() {
        let mut flags = Vec::new();
        if entry.targeted {
            flags.push("review target");
        }
        if entry.modified {
            flags.push("modified");
        } else {
            flags.push("unchanged sibling");
        }
        if entry.dirty {
            flags.push("pinned dirty worktree");
        }
        if entry.locked_at_pin {
            flags.push("canonical repo locked at pin; pinned to latest checkpoint/base");
        }
        lines.push(format!(
            "- `{}`: base `{}` -> pinned `{}` ({}; source: `{}`)",
            entry.repo_name,
            short_oid(&entry.base_oid),
            short_oid(&entry.pinned_oid),
            flags.join(", "),
            entry.pin_source,
        ));
    }
    lines.join("\n")
}

#[allow(dead_code)]
fn _assert_proto_types(
    _: (
        &WorkRequestRecord,
        &AttemptRecord,
        &TimelineItem,
        &RuntimeRequestRecord,
    ),
) {
}

#[test]
fn completed_turn_keeps_only_updates_before_the_reply() {
    for (stream, answer, updates) in [
        ("First.\n\nSecond.\n\nDone.\n", "Done.", "First.\n\nSecond."),
        ("First.", "Done.", "First."),
        ("Almost Done.", "Done.", "Almost Done."),
        ("Done.", "Done.", ""),
        ("Done.", "", ""),
    ] {
        let outcome = SettlementOutcome::completed(stream, answer.into());
        assert_eq!(outcome.progress(), updates);
        assert!(
            matches!(outcome, SettlementOutcome::Completed { final_text, .. } if final_text == "Done.")
        );
    }
}

#[cfg(test)]
mod role_resolution_tests {
    use super::*;
    use devcroft_next_agent_runtime::RoutingOverride;
    use devcroft_next_protocol::v1::AgentRoleBinding;

    fn sample_profile() -> Profile {
        Profile {
            profile_id: "prof-1".to_owned(),
            name: "Personal".to_owned(),
            provider_instances: vec![
                ProviderInstance {
                    provider_instance_id: "pi-codex".to_owned(),
                    profile_id: "prof-1".to_owned(),
                    provider: ProviderKind::Codex as i32,
                    display_name: "Codex".to_owned(),
                    default_model: "gpt-5.3-codex".to_owned(),
                    default_effort: "medium".to_owned(),
                    config_json: "{}".to_owned(),
                    role_bindings: vec![AgentRoleBinding {
                        role: "expert-reviewer".to_owned(),
                        model: "gpt-5.4".to_owned(),
                        effort: "high".to_owned(),
                    }],
                    created_at_ms: 0,
                    updated_at_ms: 0,
                },
                ProviderInstance {
                    provider_instance_id: "pi-claude".to_owned(),
                    profile_id: "prof-1".to_owned(),
                    provider: ProviderKind::Claude as i32,
                    display_name: "Claude".to_owned(),
                    default_model: "claude-sonnet-4-6".to_owned(),
                    default_effort: "medium".to_owned(),
                    config_json: "{}".to_owned(),
                    role_bindings: vec![
                        AgentRoleBinding {
                            role: "worker".to_owned(),
                            model: "claude-sonnet-4-6".to_owned(),
                            effort: "medium".to_owned(),
                        },
                        AgentRoleBinding {
                            role: "expert-worker".to_owned(),
                            model: "claude-opus-4-6".to_owned(),
                            effort: "max".to_owned(),
                        },
                    ],
                    created_at_ms: 0,
                    updated_at_ms: 0,
                },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn resolves_same_provider_role_binding_and_inherits_parent_when_unbound() {
        let profile = sample_profile();
        let parent = ParentExecutionDefaults {
            provider_instance_id: "pi-claude".to_owned(),
            model: "claude-opus-4-6".to_owned(),
            effort: "high".to_owned(),
        };
        let empty_routing = RoutingOverride::default();

        // Omitting provider stays on Claude (not Codex which is first in Profile) and applies `worker`.
        let worker = resolve_delegated_target(
            &profile,
            "",
            "",
            "",
            "worker",
            "",
            "",
            Some(&parent),
            &empty_routing,
        )
        .expect("resolve worker");
        assert_eq!(worker.instance.provider_instance_id, "pi-claude");
        assert_eq!(worker.role, "worker");
        assert_eq!(worker.model, "claude-sonnet-4-6");
        assert_eq!(worker.effort, "medium");

        // Explicit `expert-worker` uses Claude's expert-worker binding.
        let expert = resolve_delegated_target(
            &profile,
            "",
            "",
            "expert-worker",
            "worker",
            "",
            "",
            Some(&parent),
            &empty_routing,
        )
        .expect("resolve expert-worker");
        assert_eq!(expert.instance.provider_instance_id, "pi-claude");
        assert_eq!(expert.model, "claude-opus-4-6");
        assert_eq!(expert.effort, "max");

        // Unbound `reviewer` on same provider inherits Main's model and effort!
        let reviewer = resolve_delegated_target(
            &profile,
            "",
            "",
            "reviewer",
            "reviewer",
            "",
            "",
            Some(&parent),
            &empty_routing,
        )
        .expect("resolve unbound reviewer");
        assert_eq!(reviewer.instance.provider_instance_id, "pi-claude");
        assert_eq!(reviewer.model, "claude-opus-4-6");
        assert_eq!(reviewer.effort, "high");

        // Explicit model/effort overrides beat the role binding.
        let explicit = resolve_delegated_target(
            &profile,
            "",
            "",
            "worker",
            "worker",
            "claude-haiku-4-5",
            "low",
            Some(&parent),
            &empty_routing,
        )
        .expect("resolve explicit override");
        assert_eq!(explicit.model, "claude-haiku-4-5");
        assert_eq!(explicit.effort, "low");
    }

    #[test]
    fn resolves_cross_provider_role_binding_and_uses_target_default_when_unbound() {
        let profile = sample_profile();
        let parent = ParentExecutionDefaults {
            provider_instance_id: "pi-claude".to_owned(),
            model: "claude-opus-4-6".to_owned(),
            effort: "high".to_owned(),
        };
        let empty_routing = RoutingOverride::default();

        // Cross-provider bound role uses Codex's expert-reviewer binding.
        let cross_bound = resolve_delegated_target(
            &profile,
            "",
            "codex",
            "expert-reviewer",
            "reviewer",
            "",
            "",
            Some(&parent),
            &empty_routing,
        )
        .expect("resolve cross-provider bound");
        assert_eq!(cross_bound.instance.provider_instance_id, "pi-codex");
        assert_eq!(cross_bound.model, "gpt-5.4");
        assert_eq!(cross_bound.effort, "high");

        // Cross-provider unbound role uses Codex's default_model/default_effort (never Claude's slug).
        let cross_unbound = resolve_delegated_target(
            &profile,
            "",
            "codex",
            "worker",
            "worker",
            "",
            "",
            Some(&parent),
            &empty_routing,
        )
        .expect("resolve cross-provider unbound");
        assert_eq!(cross_unbound.instance.provider_instance_id, "pi-codex");
        assert_eq!(cross_unbound.model, "gpt-5.3-codex");
        assert_eq!(cross_unbound.effort, "medium");
    }

    #[test]
    fn resolve_conversation_provider_instance_allows_mid_thread_switching() {
        let profile = sample_profile();
        let empty_routing = RoutingOverride::default();

        // Explicit request switches away from pinned provider.
        let switched = resolve_conversation_provider_instance(
            &profile,
            "pi-claude",
            "pi-codex",
            &empty_routing,
        )
        .expect("switch to pi-codex");
        assert_eq!(switched.provider_instance_id, "pi-codex");

        // Empty request stays on pinned provider.
        let stayed =
            resolve_conversation_provider_instance(&profile, "pi-claude", "", &empty_routing)
                .expect("stay on pi-claude");
        assert_eq!(stayed.provider_instance_id, "pi-claude");

        // Unknown provider is rejected with InvalidArgument.
        let err = resolve_conversation_provider_instance(
            &profile,
            "pi-claude",
            "pi-unknown",
            &empty_routing,
        )
        .unwrap_err();
        assert!(matches!(err, HostError::InvalidArgument(_)));
    }

    #[test]
    fn format_handoff_from_newest_preserves_recent_decision_after_oversized_answer() {
        let huge_answer = "x".repeat(12_000);
        // Newest-first order: user decision came AFTER the >8 KiB assistant answer.
        let items_newest_first = vec![
            ("user".to_owned(), "Let's ship option B.".to_owned()),
            ("assistant".to_owned(), huge_answer.clone()),
            ("user".to_owned(), "Initial question".to_owned()),
        ];
        let handoff =
            super::format_handoff_from_newest(items_newest_first, 8 * 1024).expect("non-empty");
        assert!(
            handoff.len() <= 8 * 1024,
            "handoff length {} exceeded budget",
            handoff.len()
        );
        assert!(
            handoff.contains("[user]: Let's ship option B."),
            "newest user decision must be preserved in full"
        );
        assert!(
            handoff.contains("…[truncated]"),
            "oversized assistant answer should be safely truncated"
        );
        // Chronological order: assistant answer appears before the newer user decision.
        let ans_pos = handoff.find("[assistant]:").expect("assistant entry");
        let dec_pos = handoff
            .find("[user]: Let's ship option B.")
            .expect("user decision");
        assert!(ans_pos < dec_pos);

        // Even a single >8 KiB item as the only history yields a non-empty truncated handoff.
        let single = super::format_handoff_from_newest(
            vec![("assistant".to_owned(), huge_answer)],
            8 * 1024,
        )
        .expect("non-empty truncated single item");
        assert!(single.len() <= 8 * 1024);
        assert!(single.starts_with("[assistant]: "));
        assert!(single.ends_with("…[truncated]\n"));
    }
}
