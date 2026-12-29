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

use devcroft_agent_runtime::{
    AntigravityAdapter, ApprovalPolicy, ClaudeAdapter, CodexAdapter, ConversationKindContext,
    DispatchTurnRequest, LaunchContextInput, LaunchContextMaterializer, NativeSessionRecord,
    OpenCodeAdapter, ProfileAccountConfig, ProviderAdapter, ProviderDriver, ProviderEvent,
    ProviderRoutingSummary, ProviderTurnHandle, RuntimeRequestKind as AgentRuntimeRequestKind,
    is_process_alive, is_process_group_alive, match_native_session, process_start_time_ms,
    terminate_process_group,
};
use devcroft_protocol::v1::{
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
        capture_baseline_checkpoint, compute_repo_diff_commits, compute_repo_numstat_commits,
        delete_checkpoint_ref, delete_review_ref, finalize_checkpoint_on_disk,
        materialize_review_snapshot, pin_idle_repo_for_review,
        reconcile_orphaned_review_snapshots_in_workspace, remove_review_snapshot_dir,
        resolve_effective_base_oid, resolve_effective_base_oid_for_target,
    },
    content::{
        MessageAnchor, SessionArtifactRelation, extract_prompt_attachments,
        link_session_artifact_in_tx, materialize_file_attachments, parse_message_anchors,
        prompt_with_artifact_anchors, validate_artifact_anchor, validate_provider_attachments,
    },
    db::{
        AttemptCheckpointRow, EventBus, HostDb, SessionRepoRow, WorkspaceDb, WorkspaceRegistry,
        append_stream_event,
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

#[derive(Debug, Clone, Serialize)]
pub struct DelegateChildInput {
    pub prompt: String,
    pub title: Option<String>,
    pub target_repos: Vec<String>,
    pub provider_instance_id: Option<String>,
    pub provider: Option<String>,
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
    pub(crate) delivered_scope_hashes: Mutex<(String, String)>,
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
    profile_providers: Vec<ProviderRoutingSummary>,
    profile_mcp_servers: Vec<devcroft_agent_runtime::McpServerSpec>,
    workspace_dir: PathBuf,
    repo_index_md: String,
    model: String,
    effort: String,
    options_json: String,
    prompt: String,
    attachments: Vec<devcroft_agent_runtime::PromptAttachment>,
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
#[cfg(any(test, feature = "dev-seed"))]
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
    pub force_kill_wait_ms: Option<u64>,
    pub resolve_wait_ms: Option<u64>,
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
    #[cfg(any(test, feature = "dev-seed"))]
    pub(crate) scripted: devcroft_agent_runtime::ScriptedProvider,
    pub(crate) codex: CodexAdapter,
    pub(crate) claude: ClaudeAdapter,
    pub(crate) antigravity: AntigravityAdapter,
    pub(crate) opencode: OpenCodeAdapter,
    pub(crate) active_attempts: Mutex<HashMap<String, Arc<ActiveAttemptRuntime>>>,
    command_locks: CommandLocks,
    #[cfg(any(test, feature = "dev-seed"))]
    test_hooks: Mutex<Option<Arc<OrchestratorTestHooks>>>,
}

type CommandLocks = Mutex<HashMap<String, Arc<Mutex<()>>>>;

fn run_command<R>(locks: &CommandLocks, key: &str, f: impl FnOnce() -> R) -> R {
    struct Entry<'a> {
        locks: &'a CommandLocks,
        key: &'a str,
        lock: Arc<Mutex<()>>,
    }
    impl Drop for Entry<'_> {
        fn drop(&mut self) {
            let mut map = self.locks.lock().expect("command locks");
            // The map and this guard are the final two references.
            if Arc::strong_count(&self.lock) == 2 {
                map.remove(self.key);
            }
        }
    }
    let lock = locks
        .lock()
        .expect("command locks")
        .entry(key.to_owned())
        .or_default()
        .clone();
    let entry = Entry { locks, key, lock };
    // The mutex only serializes callers. No data needs recovery after a panic.
    let _guard = entry.lock.lock().unwrap_or_else(|err| err.into_inner());
    f()
}

fn command_fingerprint(message: &impl prost::Message) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(message.encode_to_vec()))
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
        let opencode = OpenCodeAdapter::new(workspaces.data_root().to_path_buf());
        let orch = Arc::new(Self {
            host_db,
            workspaces,
            profiles,
            workspace_manager,
            inbox,
            events,
            checkout_io_locks,
            mcp: Arc::clone(&mcp),
            #[cfg(any(test, feature = "dev-seed"))]
            scripted: devcroft_agent_runtime::ScriptedProvider,
            codex: CodexAdapter::new(),
            claude: ClaudeAdapter::new(),
            antigravity,
            opencode,
            active_attempts: Mutex::new(HashMap::new()),
            command_locks: Mutex::new(HashMap::new()),
            #[cfg(any(test, feature = "dev-seed"))]
            test_hooks: Mutex::new(None),
        });
        mcp.attach_orchestrator(Arc::downgrade(&orch));
        orch
    }

    async fn worker<T: Send + 'static>(
        self: &Arc<Self>,
        work: impl FnOnce(&Arc<Self>) -> Result<T, HostError> + Send + 'static,
    ) -> Result<T, HostError> {
        let host = self.clone();
        tokio::task::spawn_blocking(move || work(&host))
            .await
            .map_err(|err| HostError::Internal(anyhow::anyhow!("orchestrator worker: {err}")))?
    }

    fn with_command_lock<R>(&self, key: &str, f: impl FnOnce() -> R) -> R {
        run_command(&self.command_locks, key, f)
    }

    pub fn mcp_server(&self) -> &Arc<McpServer> {
        &self.mcp
    }

    #[doc(hidden)]
    #[cfg(any(test, feature = "dev-seed"))]
    pub fn set_test_hooks(&self, hooks: Option<Arc<OrchestratorTestHooks>>) {
        *self.test_hooks.lock().expect("test_hooks lock") = hooks;
    }

    #[cfg(any(test, feature = "dev-seed"))]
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

    pub fn live_trace_json_for_conversation(&self, conversation_id: &str) -> String {
        let guard = self.active_attempts.lock().expect("active_attempts lock");
        guard
            .values()
            .find(|rt| rt.conversation_id == conversation_id && !rt.is_settled())
            .map(|rt| rt.live_trace_json())
            .unwrap_or_default()
    }

    // -----------------------------------------------------------------------
    // Embedded MCP tools for session_main / session_child coordination & repo locks
    // -----------------------------------------------------------------------
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CreatedReviewConversation {
    session_id: String,
    review_conversation_id: String,
    review_request_id: String,
    title: String,
    provider_instance_id: String,
    #[serde(default)]
    model: String,
    effort: String,
    snapshot_rel_path: String,
    pinned_refs: BTreeMap<String, PinnedReviewRepo>,
    target_repos: Vec<String>,
    #[serde(default)]
    deduplicated: bool,
}

impl CreatedReviewConversation {
    fn to_mcp_json(&self) -> Value {
        json!({
            "session_id": self.session_id,
            "review_conversation_id": self.review_conversation_id,
            "review_request_id": self.review_request_id,
            "title": self.title,
            "provider_instance_id": self.provider_instance_id,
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

impl PendingInboxUpsert {
    fn deliver(self, inbox: &InboxManager) {
        if let Err(error) = inbox.upsert_live_item(
            &self.workspace_id,
            &self.session_id,
            &self.conversation_id,
            self.source_kind,
            &self.source_id,
            self.severity,
            &self.title,
            &self.body,
        ) {
            eprintln!("Failed to deliver {} inbox item: {error}", self.source_kind);
        }
    }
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
    std::env::var("DEVCROFT_MCP_DRAIN_TIMEOUT_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|&v| v > 0)
        .map(Duration::from_millis)
        .unwrap_or(DEFAULT_MCP_DRAIN_TIMEOUT)
}

pub(crate) fn promote_admitted_user_item_in_tx(
    tx: &rusqlite::Transaction<'_>,
    conversation_id: &str,
    request_id: &str,
    now: i64,
) -> Result<(), HostError> {
    let item: Option<(String, i64)> = tx
        .query_row(
            &format!(
                "SELECT item_id, item_seq FROM timeline_items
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
        &format!(
            "SELECT COALESCE(MAX(item_seq), 0) FROM timeline_items WHERE conversation_id = ?1"
        ),
        params![conversation_id],
        |r| r.get(0),
    )?;
    if item_seq < max_seq {
        tx.execute(
            &format!("UPDATE main.timeline_items SET item_seq = ?1, created_at_ms = ?2 WHERE item_id = ?3"),
            params![max_seq + 1, now, item_id],
        )?;
    }
    Ok(())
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
    attachments: Vec<devcroft_agent_runtime::PromptAttachment>,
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

fn load_session_repos_conn(
    conn: &Connection,
    session_id: &str,
) -> Result<Vec<SessionRepoRow>, HostError> {
    let mut stmt = conn.prepare(
        "SELECT tr.session_id, tr.workspace_repo_id, wr.repo_name, wr.discovery_rel_path,
                wr.default_branch, tr.strategy, tr.canonical_rel_path, tr.branch_name,
                tr.base_ref, tr.base_oid, tr.checkout_phase, tr.checkout_error,
                tr.write_lock_attempt_id, tr.updated_at_ms, wr.source_repo_id
         FROM session_repos tr
         JOIN checkout_repos wr ON wr.workspace_repo_id = tr.workspace_repo_id
         WHERE tr.session_id = ?1
         ORDER BY wr.repo_name ASC",
    )?;
    let rows = stmt
        .query_map(params![session_id], |row| {
            Ok(SessionRepoRow {
                source_repo_id: row.get(14)?,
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
    // A native /compact operates on the provider's existing history. A child
    // result posted since the last turn is still pending for the next prompt.
    let latest_prior_seq: i64 = conn.query_row(
        "SELECT COALESCE(MAX(ti.item_seq), 0)
         FROM timeline_items ti
         LEFT JOIN work_requests wr
           ON ((ti.role = 'user' AND ti.kind = 'message') OR ti.kind = 'child_completion_wake')
          AND wr.request_id = json_extract(ti.metadata_json, '$.request_id')
         WHERE ti.conversation_id = ?1
           AND NOT (((ti.role = 'user' AND ti.kind = 'message') OR ti.kind = 'child_completion_wake')
                    AND json_extract(ti.metadata_json, '$.request_id') = ?2)
           AND COALESCE(wr.status, '') != 'queued'
           AND NOT (ti.role = 'system' AND ti.kind IN ('child_completed','child_failed','child_cancelled')
                    AND EXISTS (SELECT 1 FROM work_requests WHERE request_id = ?2 AND trim(prompt) = '/compact'))",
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
    let (boundary, checkpoint) = rollover::latest_checkpoint(conn, conversation_id)?;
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
           AND ti.item_seq > ?4
         ORDER BY ti.item_seq DESC
         LIMIT ?3",
    )?;
    let raw_items: Vec<(String, String)> = items_stmt
        .query_map(
            params![
                conversation_id,
                current_request_id,
                MAX_HANDOFF_ITEMS as i64,
                boundary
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
    let handoff = match (checkpoint, handoff) {
        (Some(saved), Some(recent)) => Some(format!("{saved}\n\nSince checkpoint:\n{recent}")),
        (saved, recent) => saved.or(recent),
    };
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

pub(crate) fn compute_scope_refresh(
    execution_scope: &str,
    linked_tasks: Option<&str>,
    prev_scope_hash: &str,
    prev_tasks_hash: &str,
) -> (Option<String>, String, String) {
    let exec_trimmed = execution_scope.trim();
    let scope_hash = if exec_trimmed.is_empty() {
        String::new()
    } else {
        use sha2::Digest;
        format!("{:x}", sha2::Sha256::digest(exec_trimmed.as_bytes()))
    };
    let tasks_trimmed = linked_tasks.map(str::trim).filter(|s| !s.is_empty());
    let tasks_hash = tasks_trimmed
        .map(|s| {
            use sha2::Digest;
            format!("{:x}", sha2::Sha256::digest(s.as_bytes()))
        })
        .unwrap_or_default();

    let mut parts = Vec::new();
    if !scope_hash.is_empty() && scope_hash != prev_scope_hash {
        parts.push(exec_trimmed.to_owned());
    }
    if tasks_hash != prev_tasks_hash {
        if let Some(tasks) = tasks_trimmed {
            parts.push(tasks.to_owned());
        } else if !prev_tasks_hash.is_empty() {
            parts.push(
                "## Linked Tasks\n\nNo tasks are currently linked to this session.".to_owned(),
            );
        }
    }
    let refresh = (!parts.is_empty()).then(|| parts.join("\n\n"));
    (refresh, scope_hash, tasks_hash)
}

pub(crate) fn combine_scope_and_tasks(
    execution_scope: &str,
    linked_tasks: Option<&str>,
) -> Option<String> {
    let mut parts = Vec::new();
    let exec_trimmed = execution_scope.trim();
    if !exec_trimmed.is_empty() {
        parts.push(exec_trimmed.to_owned());
    }
    if let Some(tasks) = linked_tasks.map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(tasks.to_owned());
    }
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}

pub(crate) fn load_native_session_scope_hashes(
    conn: &Connection,
    native_session_id: &str,
) -> Result<(String, String), HostError> {
    Ok(conn
        .query_row(
            "SELECT last_scope_hash, last_tasks_hash
             FROM native_sessions
             WHERE native_session_id = ?1",
            params![native_session_id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?
        .unwrap_or_default())
}

fn upsert_native_session_in_tx(
    tx: &rusqlite::Transaction<'_>,
    conversation_id: &str,
    provider_instance_id: &str,
    cwd: &str,
    native_ref: &str,
    last_scope_hash: &str,
    last_tasks_hash: &str,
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
            "UPDATE main.native_sessions
             SET native_ref = ?1, last_scope_hash = ?2, last_tasks_hash = ?3, updated_at_ms = ?4
             WHERE native_session_id = ?5",
            params![native_ref, last_scope_hash, last_tasks_hash, now, id],
        )?;
    } else {
        tx.execute(
            "INSERT INTO main.native_sessions (
                 native_session_id, conversation_id, provider_instance_id,
                 cwd, native_ref, coverage_item_seq, last_scope_hash, last_tasks_hash,
                 created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?7, ?8, ?8)",
            params![
                format!("ns-{}", Uuid::new_v4()),
                conversation_id,
                provider_instance_id,
                cwd,
                native_ref,
                last_scope_hash,
                last_tasks_hash,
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
        "DELETE FROM main.native_sessions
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
            "UPDATE main.runtime_requests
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
        ProviderKind::Opencode => Ok(ProviderDriver::OpenCode),
        #[cfg(any(test, feature = "dev-seed"))]
        ProviderKind::Scripted => Ok(ProviderDriver::Scripted),
        #[cfg(not(any(test, feature = "dev-seed")))]
        ProviderKind::Scripted => Err(HostError::InvalidArgument("Unsupported provider".into())),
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
        ProviderDriver::Codex
        | ProviderDriver::Claude
        | ProviderDriver::OpenCode
        | ProviderDriver::Scripted => true,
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
    if let Ok(raw) = std::env::var("DEVCROFT_CANCEL_GRACE_MS")
        && let Ok(ms) = raw.parse::<u64>()
        && ms > 0
    {
        return ms;
    }
    match driver {
        ProviderDriver::Scripted => DEFAULT_SCRIPTED_CANCEL_GRACE_MS,
        ProviderDriver::Antigravity | ProviderDriver::OpenCode => {
            DEFAULT_ANTIGRAVITY_CANCEL_GRACE_MS
        }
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

// SQLite stores a signed 64-bit integer. A truncating cast could turn a
// corrupt row into a different, valid process group before runtime checks.
fn persisted_attempt_pid(raw: i64) -> Option<u32> {
    u32::try_from(raw)
        .ok()
        .filter(|&pid| (2..=i32::MAX as u32).contains(&pid))
}

#[test]
fn persisted_attempt_pids_cannot_wrap_to_an_unrelated_group() {
    for raw in [-1, 0, 1, i64::from(i32::MAX) + 1, (1_i64 << 32) + 42] {
        assert_eq!(persisted_attempt_pid(raw), None);
    }
    assert_eq!(persisted_attempt_pid(42), Some(42));
}

/// Checks whether a persisted attempt process (or any descendant in its process group) is still
/// alive, distinguishing the original process from an OS-recycled PID using `expected_start_ms`.
pub(crate) fn is_attempt_process_still_alive(pid: u32, expected_start_ms: Option<i64>) -> bool {
    if !is_process_alive(pid, None) {
        return is_process_group_alive(pid);
    }
    // A live but recycled leader does not belong to this attempt.
    if let (Some(expected), Some(actual)) = (expected_start_ms, process_start_time_ms(pid)) {
        return actual.abs_diff(expected) <= 2_000;
    }
    true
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

#[derive(Debug, Clone)]
struct ParentExecutionDefaults {
    provider_instance_id: String,
    model: String,
    effort: String,
}

struct ResolvedDelegatedTarget<'a> {
    instance: &'a ProviderInstance,
    model: String,
    effort: String,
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
mod delegation_tests {
    use super::*;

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
                    cached_models: vec![],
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
                    cached_models: vec![],
                    created_at_ms: 0,
                    updated_at_ms: 0,
                },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn delegation_resolves_catalog_and_inheritance() {
        use devcroft_protocol::v1::{ProviderEffortOption, ProviderModelInfo};
        let mut profile = sample_profile();
        profile.provider_instances[0].cached_models = vec![
            ProviderModelInfo {
                slug: "gpt-6.3-astra".into(),
                display_name: "Astra".into(),
                default_effort: "medium".into(),
                supported_efforts: ["medium", "high", "xhigh"]
                    .into_iter()
                    .map(|v| ProviderEffortOption {
                        value: v.into(),
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            },
            ProviderModelInfo {
                slug: "gpt-fixed".into(),
                ..Default::default()
            },
        ];
        let parent = ParentExecutionDefaults {
            provider_instance_id: "pi-codex".into(),
            model: "gpt-6.3-astra".into(),
            effort: "high".into(),
        };
        let resolve = |provider, model, effort| {
            resolve_delegated_target(&profile, "", provider, model, effort, Some(&parent))
        };
        let astra = resolve("Codex", "astra 6.3", "high").unwrap();
        assert_eq!(astra.model, "gpt-6.3-astra");
        assert_eq!(astra.effort, "high");
        assert_eq!(resolve("", "", "").unwrap().effort, "high");
        assert_eq!(
            resolve("claude", "", "").unwrap().model,
            "claude-sonnet-4-6"
        );
        assert_eq!(resolve("codex", "", "").unwrap().model, "gpt-5.3-codex");
        assert_eq!(resolve("", "Astra", "").unwrap().effort, "medium");
        assert_eq!(resolve("", "", "x-high").unwrap().effort, "xhigh");
        assert_eq!(resolve("", "", "med").unwrap().effort, "medium");
        assert_eq!(resolve("", "fixed", "").unwrap().effort, "");
        assert!(resolve("", "fixed", "high").is_err());
        for name in ["missing", "gpt"] {
            assert!(
                resolve("", name, "")
                    .err()
                    .unwrap()
                    .to_string()
                    .contains("gpt-6.3-astra")
            );
        }
    }

    #[test]
    fn resolve_conversation_provider_instance_allows_mid_thread_switching() {
        let profile = sample_profile();

        // Explicit request switches away from pinned provider.
        let switched = resolve_conversation_provider_instance(&profile, "pi-claude", "pi-codex")
            .expect("switch to pi-codex");
        assert_eq!(switched.provider_instance_id, "pi-codex");

        // Empty request stays on pinned provider.
        let stayed = resolve_conversation_provider_instance(&profile, "pi-claude", "")
            .expect("stay on pi-claude");
        assert_eq!(stayed.provider_instance_id, "pi-claude");

        // Unknown provider is rejected with InvalidArgument.
        let err = resolve_conversation_provider_instance(&profile, "pi-claude", "pi-unknown")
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

    #[test]
    fn command_lock_evicts_after_concurrent_waiters_finish() {
        use std::sync::{
            Arc, Barrier, Mutex,
            atomic::{AtomicUsize, Ordering},
        };
        let map: Arc<Mutex<std::collections::HashMap<String, Arc<Mutex<()>>>>> =
            Arc::new(Mutex::new(std::collections::HashMap::new()));
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        let barrier = Arc::new(Barrier::new(4));

        let panicked = std::panic::catch_unwind(|| {
            super::run_command(&map, "shared-cmd", || panic!("worker failed"))
        });
        assert!(panicked.is_err());
        assert!(map.lock().unwrap().is_empty());

        std::thread::scope(|s| {
            for _ in 0..4 {
                let map = Arc::clone(&map);
                let active = Arc::clone(&active);
                let max_active = Arc::clone(&max_active);
                let barrier = Arc::clone(&barrier);
                s.spawn(move || {
                    barrier.wait();
                    super::run_command(
                        &map,
                        "shared-cmd",
                        Box::new(move || {
                            let prev = active.fetch_add(1, Ordering::SeqCst);
                            max_active.fetch_max(prev + 1, Ordering::SeqCst);
                            std::thread::sleep(std::time::Duration::from_millis(5));
                            active.fetch_sub(1, Ordering::SeqCst);
                        }),
                    );
                });
            }
        });

        assert_eq!(max_active.load(Ordering::SeqCst), 1);
        assert!(
            map.lock().unwrap().is_empty(),
            "command_locks map must be empty after all waiters finish"
        );
    }

    #[test]
    fn compute_scope_refresh_hash_gates_scope_and_linked_tasks() {
        let scope_a = "## Devcroft Session Execution Scope\n- Checked-out: none";
        let scope_b = "## Devcroft Session Execution Scope\n- Checked-out: `devcroft`";
        let tasks_1 = "## Linked Tasks\n\n### #78 Fix cache";
        let tasks_2 = "## Linked Tasks\n\n### #78 Fix cache (in_progress)";

        // Turn 1 (fresh native session): both scope and linked tasks are sent.
        let (refresh_1, sh1, th1) = compute_scope_refresh(scope_a, Some(tasks_1), "", "");
        let refresh_1 = refresh_1.expect("fresh turn should emit scope + tasks");
        assert!(refresh_1.contains(scope_a));
        assert!(refresh_1.contains(tasks_1));

        // Turn 2 (unchanged): nothing is re-sent.
        let (refresh_2, sh2, th2) = compute_scope_refresh(scope_a, Some(tasks_1), &sh1, &th1);
        assert!(
            refresh_2.is_none(),
            "unchanged scope and linked tasks must not be duplicated"
        );
        assert_eq!(sh2, sh1);
        assert_eq!(th2, th1);

        // Turn 3 (repo checked out, tasks unchanged): only execution scope is sent.
        let (refresh_3, sh3, th3) = compute_scope_refresh(scope_b, Some(tasks_1), &sh2, &th2);
        let refresh_3 = refresh_3.expect("changed scope should be sent");
        assert!(refresh_3.contains(scope_b));
        assert!(!refresh_3.contains("#78 Fix cache"));
        assert_ne!(sh3, sh2);
        assert_eq!(th3, th2);

        // Turn 4 (task updated, scope unchanged): only linked tasks are sent.
        let (refresh_4, sh4, th4) = compute_scope_refresh(scope_b, Some(tasks_2), &sh3, &th3);
        let refresh_4 = refresh_4.expect("changed linked tasks should be sent");
        assert!(!refresh_4.contains("Devcroft Session Execution Scope"));
        assert!(refresh_4.contains(tasks_2));
        assert_eq!(sh4, sh3);
        assert_ne!(th4, th3);

        // Turn 5 (all tasks unlinked): concise cleared notice is emitted once, then omitted.
        let (refresh_5, sh5, th5) = compute_scope_refresh(scope_b, None, &sh4, &th4);
        assert!(
            refresh_5
                .as_deref()
                .unwrap_or_default()
                .contains("No tasks are currently linked")
        );
        assert!(th5.is_empty());
        let (refresh_6, _, _) = compute_scope_refresh(scope_b, None, &sh5, &th5);
        assert!(refresh_6.is_none());
    }
}

mod recovery;
use recovery::load_attempt_execution_meta;
mod admission;
mod dispatch;
mod events;
mod queue;
mod rollover;
mod settlement;
pub(crate) mod warm;
use settlement::finalize_and_commit_attempt_settlement;
mod delegation;
mod mcp_ops;
use delegation::{
    default_child_title, inherit_child_policy_options, is_delegated_parent_attempt_active,
    latest_main_defaults, profile_context_fields, resolve_delegated_target,
    settle_delegation_in_tx,
};
mod reviews;
use reviews::{build_review_extra_instructions, parse_pinned_review_manifest, short_oid};
