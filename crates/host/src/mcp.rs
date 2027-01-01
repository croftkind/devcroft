use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

use anyhow::{Context, Result};
use devcroft_agent_runtime::McpServerSpec;
use devcroft_protocol::v1::{
    CheckoutRepoSpec, CheckoutSessionReposRequest, GetSessionRequest, RefreshRepoIndexRequest,
};
use serde_json::{Value, json};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::Notify,
    task::JoinHandle,
};
use uuid::Uuid;

use crate::{
    content::ContentManager,
    error::HostError,
    orchestrator::{DelegateChildInput, Orchestrator, StartReviewInput},
    pull_requests::PullRequestManager,
    tasks::TaskManager,
    wiki::WikiManager,
    workspaces::WorkspaceManager,
};

mod artifacts;
mod fence;
mod media;
mod pull_requests;
mod router;
mod schema;
mod stdio;
mod tasks;
mod wiki;

use fence::{AuthFailure, McpState};
pub use schema::allowed_tool_names;
pub use stdio::{run_stdio_bridge, stdio_bridge};

pub const DEVCROFT_MCP_SERVER_NAME: &str = "devcroft";
pub const DEFAULT_MCP_DRAIN_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_HTTP_HEADERS: usize = 128;
const MAX_HTTP_HEADER_LINE_BYTES: usize = 16 * 1024;
const MAX_HTTP_BODY_BYTES: usize = 4 * 1024 * 1024;
const KEEP_ALIVE_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Default)]
pub struct McpAttemptContext {
    pub execution_cwd: std::path::PathBuf,
    pub scratch_dir: std::path::PathBuf,
    pub provider: String,
    pub workspace_id: String,
    pub profile_id: Option<String>,
    pub pull_request_id: Option<String>,
    pub conversation_id: String,
    pub conversation_kind: String,
    pub session_id: Option<String>,
    pub attempt_id: String,
}

#[derive(Debug, Clone)]
pub struct McpAttemptLease {
    pub attempt_id: String,
    pub token: String,
    pub url: Option<String>,
    pub server_spec: Option<McpServerSpec>,
}

#[derive(Debug, Clone)]
pub struct McpSessionLease {
    pub conversation_id: String,
    pub token: String,
    pub url: Option<String>,
    pub server_spec: Option<McpServerSpec>,
}

#[doc(hidden)]
#[derive(Default)]
#[cfg(any(test, feature = "dev-seed"))]
pub struct McpTestHooks {
    /// Invoked inside `tools/call` while the in-flight call guard is held and right before the
    /// tool handler executes. Arguments: `(attempt_id, tool_name)`.
    pub before_tool_execute: Option<Arc<dyn Fn(&str, &str) + Send + Sync>>,
}

#[derive(Default)]
struct ListenerState {
    generation: u64,
    running: Option<RunningListener>,
}

struct RunningListener {
    addr: SocketAddr,
    shutdown: Arc<Notify>,
    accept_session: JoinHandle<()>,
}

pub struct McpServer {
    workspaces: Arc<WorkspaceManager>,
    content: Arc<ContentManager>,
    wiki: Arc<WikiManager>,
    pull_requests: Arc<PullRequestManager>,
    tasks: Arc<TaskManager>,
    orchestrator: Mutex<Option<Weak<Orchestrator>>>,
    state: Mutex<McpState>,
    listener: Mutex<ListenerState>,
    #[cfg(any(test, feature = "dev-seed"))]
    test_hooks: Mutex<Option<Arc<McpTestHooks>>>,
}

impl McpServer {
    pub fn new(
        workspaces: Arc<WorkspaceManager>,
        content: Arc<ContentManager>,
        wiki: Arc<WikiManager>,
        pull_requests: Arc<PullRequestManager>,
        tasks: Arc<TaskManager>,
    ) -> Arc<Self> {
        Arc::new(Self {
            workspaces,
            content,
            wiki,
            pull_requests,
            tasks,
            orchestrator: Mutex::new(None),
            state: Mutex::new(McpState::new()),
            listener: Mutex::default(),
            #[cfg(any(test, feature = "dev-seed"))]
            test_hooks: Mutex::new(None),
        })
    }

    pub fn attach_orchestrator(&self, orchestrator: Weak<Orchestrator>) {
        *self.orchestrator.lock().expect("mcp orchestrator lock") = Some(orchestrator);
    }

    fn upgrade_orchestrator(&self) -> Option<Arc<Orchestrator>> {
        self.orchestrator
            .lock()
            .expect("mcp orchestrator lock")
            .as_ref()
            .and_then(Weak::upgrade)
    }

    #[doc(hidden)]
    #[cfg(any(test, feature = "dev-seed"))]
    pub fn set_test_hooks(&self, hooks: Option<Arc<McpTestHooks>>) {
        *self.test_hooks.lock().expect("mcp test_hooks lock") = hooks;
    }

    #[cfg(any(test, feature = "dev-seed"))]
    fn test_hooks(&self) -> Option<Arc<McpTestHooks>> {
        self.test_hooks.lock().expect("mcp test_hooks lock").clone()
    }

    #[cfg(any(test, feature = "dev-seed"))]
    #[doc(hidden)]
    pub fn clear_recent_calls(&self) {
        self.state.lock().unwrap().recent_calls.clear();
    }

    pub fn local_addr(&self) -> Option<SocketAddr> {
        self.listener
            .lock()
            .expect("mcp listener")
            .running
            .as_ref()
            .map(|r| r.addr)
    }

    /// Starts the embedded loopback HTTP MCP server on `127.0.0.1:0` if not already running.
    pub async fn start(self: &Arc<Self>) -> Result<SocketAddr> {
        let generation = {
            let guard = self.listener.lock().expect("mcp listener");
            if let Some(running) = &guard.running {
                return Ok(running.addr);
            }
            guard.generation
        };
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .context("bind embedded MCP server on 127.0.0.1:0")?;
        let addr = listener
            .local_addr()
            .context("read embedded MCP server local address")?;
        let mut guard = self.listener.lock().expect("mcp listener");
        anyhow::ensure!(
            generation == guard.generation,
            "MCP server shut down while binding"
        );
        if let Some(running) = &guard.running {
            return Ok(running.addr);
        }
        let shutdown = Arc::new(Notify::new());

        let server = Arc::clone(self);
        let loop_shutdown = Arc::clone(&shutdown);
        let accept_session = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = loop_shutdown.notified() => break,
                    accepted = listener.accept() => {
                        match accepted {
                            Ok((stream, _peer)) => {
                                let conn_server = Arc::clone(&server);
                                let conn_shutdown = Arc::clone(&loop_shutdown);
                                tokio::spawn(async move {
                                    serve_connection(conn_server, stream, conn_shutdown).await;
                                });
                            }
                            Err(err) => {
                                eprintln!("Embedded MCP server accept error: {err}");
                                tokio::time::sleep(Duration::from_millis(25)).await;
                            }
                        }
                    }
                }
            }
        });

        guard.running = Some(RunningListener {
            addr,
            shutdown,
            accept_session,
        });
        Ok(addr)
    }

    pub async fn ensure_started(self: &Arc<Self>) -> Result<SocketAddr> {
        if let Some(addr) = self.local_addr() {
            return Ok(addr);
        }
        self.start().await
    }

    /// Revokes all active attempt and session tokens and stops the loopback accept loop.
    pub fn shutdown(&self) {
        self.revoke_all_tokens();
        let mut guard = self.listener.lock().expect("mcp listener");
        guard.generation += 1;
        if let Some(running) = guard.running.take() {
            running.shutdown.notify_waiters();
            running.accept_session.abort();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn execute_mcp_tool(
    workspaces: &WorkspaceManager,
    content: &ContentManager,
    wiki: &WikiManager,
    tasks: &TaskManager,
    orchestrator: Option<&Orchestrator>,
    ctx: &McpAttemptContext,
    tool_name: &str,
    args: &Value,
    tool_call_id: &str,
) -> Result<Value, HostError> {
    // Shared `(attempt_id, tool_call_id)` receipt key across all mutating MCP tools so reusing the
    // same call ID for a different tool or different arguments produces `command_conflict`.
    let shared_command_id = format!("mcp:{}:{tool_call_id}", ctx.attempt_id);
    match tool_name {
        "search_conversation_history" => {
            require_orchestrator(orchestrator)?.search_history(ctx, args)
        }
        "attach_screenshot" => media::attach(content, ctx, args, tool_call_id),
        wiki::SEARCH | wiki::READ | wiki::UPSERT | wiki::DELETE => {
            wiki::execute(wiki, ctx, tool_name, args, &shared_command_id)
        }
        "list_artifact_topics"
        | "list_artifacts"
        | "read_artifact"
        | "read_artifact_asset"
        | "create_artifact"
        | "update_artifact"
        | "restore_artifact_revision" => {
            artifacts::execute(content, ctx, tool_name, args, shared_command_id)
        }
        "query_repo_index" => {
            let result = workspaces.query_repo_index(&ctx.workspace_id)?;
            serde_json::to_value(result).map_err(|err| HostError::Internal(err.into()))
        }
        "refresh_repo_index" => {
            let (ws, deduplicated) =
                workspaces.refresh_repo_index_with_meta(RefreshRepoIndexRequest {
                    workspace_id: ctx.workspace_id.clone(),
                })?;
            let repos: Vec<Value> = ws
                .repos
                .iter()
                .filter(|r| r.removed_at_ms == 0)
                .map(|r| {
                    json!({
                        "workspace_repo_id": r.workspace_repo_id,
                        "repo_name": r.repo_name,
                        "default_branch": r.default_branch,
                        "indexed_commit_sha": r.indexed_commit_sha,
                    })
                })
                .collect();
            // A replayed refresh returns the live workspace without rebuilding the index, and
            // checkouts/syncs/membership changes may have happened since; report real staleness.
            let stale = workspaces.is_repo_index_stale(&ctx.workspace_id)?;
            Ok(json!({
                "workspace_id": ctx.workspace_id,
                "repo_index_md": ws.repo_index_md,
                "repo_index_updated_at_ms": ws.repo_index_updated_at_ms,
                "stale": stale,
                "repo_count": repos.len(),
                "repos": repos,
                "deduplicated": deduplicated,
            }))
        }
        "checkout_repo" => {
            let session_id = ctx.session_id.clone().ok_or_else(|| {
                HostError::FailedPrecondition("checkout_repo requires a session".to_owned())
            })?;
            let orchestrator = require_orchestrator(orchestrator)?;
            let repos = optional_string_array_arg(args, "repos")?;
            let base_ref = optional_string_arg(args, "base_ref")?.unwrap_or_default();
            let branch_name = optional_string_arg(args, "branch_name")?.unwrap_or_default();
            let continue_branch = args
                .get("continue_branch")
                .map(|value| {
                    value.as_bool().ok_or_else(|| {
                        HostError::InvalidArgument("continue_branch must be boolean".into())
                    })
                })
                .transpose()?
                .unwrap_or(false);
            let source_session_id =
                optional_string_arg(args, "source_session_id")?.unwrap_or_default();
            let pr_number = args
                .get("pr_number")
                .map(|value| {
                    value.as_i64().filter(|n| *n > 0).ok_or_else(|| {
                        HostError::InvalidArgument("pr_number must be a positive integer".into())
                    })
                })
                .transpose()?
                .unwrap_or_default();
            let specs = repos
                .iter()
                .map(|repo| {
                    let resolved = workspaces.resolve_active_repo(&ctx.workspace_id, repo)?;
                    Ok(CheckoutRepoSpec {
                        workspace_repo_id: resolved.workspace_repo_id,
                        base_ref: base_ref.clone(),
                        branch_name: branch_name.clone(),
                        continue_branch,
                        pr_number,
                        source_session_id: source_session_id.clone(),
                    })
                })
                .collect::<Result<Vec<_>, HostError>>()?;
            let session = workspaces.checkout_session_repos(CheckoutSessionReposRequest {
                workspace_id: ctx.workspace_id.clone(),
                session_id,
                repos: specs.clone(),
            })?;
            let ws_root = workspaces.workspace_dir(&ctx.workspace_id)?;
            let mut checked_out = Vec::new();
            for spec in specs {
                let repo = session
                    .repos
                    .iter()
                    .find(|r| {
                        r.source_repo_id == spec.workspace_repo_id
                            && if spec.branch_name.trim().is_empty() {
                                r.workspace_repo_id == spec.workspace_repo_id
                            } else {
                                r.branch_name == spec.branch_name.trim()
                            }
                    })
                    .ok_or_else(|| {
                        HostError::FailedPrecondition("checkout is missing".to_owned())
                    })?;
                let lock = orchestrator.mcp_acquire_repo_write_lock(
                    ctx,
                    &repo.workspace_repo_id,
                    &format!("{shared_command_id}:lock:{}", repo.workspace_repo_id),
                )?;
                checked_out.push(json!({
                    "workspace_repo_id": repo.workspace_repo_id, "source_repo_id": repo.source_repo_id, "repo_name": repo.repo_name,
                    "path": ws_root.join(&repo.canonical_rel_path), "branch_name": repo.branch_name, "upstream": repo.upstream,
                    "base_ref": repo.base_ref, "base_oid": repo.base_oid, "write_lock": lock,
                }));
            }
            Ok(json!({ "repos": checked_out }))
        }
        "list_session_repos" => {
            let session = workspaces.get_session(&GetSessionRequest {
                workspace_id: ctx.workspace_id.clone(),
                session_id: ctx.session_id.clone().unwrap_or_default(),
            })?;
            let repos: Vec<_> = session.repos.iter().map(|repo| json!({
                "workspace_repo_id": repo.workspace_repo_id, "source_repo_id": repo.source_repo_id, "repo_name": repo.repo_name,
                "branch_name": repo.branch_name, "upstream": repo.upstream, "base_ref": repo.base_ref, "base_oid": repo.base_oid,
                "checkout_phase": repo.checkout_phase, "write_lock_attempt_id": repo.write_lock_attempt_id,
                "canonical_rel_path": repo.canonical_rel_path,
            })).collect();
            Ok(json!({ "repos": repos }))
        }
        "acquire_repo_write_lock" => {
            let orch = require_orchestrator(orchestrator)?;
            let repo = require_string_arg(args, "repo")?;
            orch.mcp_acquire_repo_write_lock(ctx, repo, &shared_command_id)
        }
        "delegate_child" => {
            let orch = require_orchestrator(orchestrator)?;
            let prompt = require_string_arg(args, "prompt")?.to_owned();
            let title = optional_string_arg(args, "title")?;
            let target_repos = optional_string_array_arg(args, "target_repos")?;
            let provider_instance_id = optional_string_arg(args, "provider_instance_id")?;
            let provider = optional_string_arg(args, "provider")?;
            let model = optional_string_arg(args, "model")?;
            let effort = optional_string_arg(args, "effort")?;
            let options_json = match args.get("options_json") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) => Some(s.clone()),
                Some(obj @ Value::Object(_)) => Some(obj.to_string()),
                Some(_) => {
                    return Err(HostError::InvalidArgument(
                        "options_json must be a JSON object or JSON object string".to_owned(),
                    ));
                }
            };
            let batch_id = optional_string_arg(args, "batch_id")?;
            let wake_parent = match args.get("wake_parent") {
                None | Some(Value::Null) => true,
                Some(Value::Bool(flag)) => *flag,
                Some(_) => {
                    return Err(HostError::InvalidArgument(
                        "wake_parent must be a boolean".to_owned(),
                    ));
                }
            };
            let brief_source_ids = optional_string_array_arg(args, "brief_source_ids")?;
            let share_context = match args.get("share_context") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(value)) => *value,
                _ => {
                    return Err(HostError::InvalidArgument(
                        "share_context must be a boolean".into(),
                    ));
                }
            };
            if !brief_source_ids.is_empty() && !share_context {
                return Err(HostError::InvalidArgument(
                    "Selected sources require share_context=true".into(),
                ));
            }
            orch.mcp_delegate_child(
                ctx,
                DelegateChildInput {
                    brief_source_ids,
                    prompt,
                    title,
                    target_repos,
                    provider_instance_id,
                    provider,
                    model,
                    effort,
                    options_json,
                    batch_id,
                    wake_parent,
                },
                &shared_command_id,
            )
        }
        "read_session_diff" => {
            let orch = require_orchestrator(orchestrator)?;
            let repo = optional_string_arg(args, "repo")?;
            let include_patch = match args.get("include_patch") {
                None | Some(Value::Null) => true,
                Some(Value::Bool(flag)) => *flag,
                Some(_) => {
                    return Err(HostError::InvalidArgument(
                        "include_patch must be a boolean".to_owned(),
                    ));
                }
            };
            let include_unchanged = match args.get("include_unchanged") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(flag)) => *flag,
                Some(_) => {
                    return Err(HostError::InvalidArgument(
                        "include_unchanged must be a boolean".to_owned(),
                    ));
                }
            };
            orch.mcp_read_session_diff(ctx, repo.as_deref(), include_patch, include_unchanged)
        }
        "list_child_threads" => {
            let orch = require_orchestrator(orchestrator)?;
            let include_settled = match args.get("include_settled") {
                None | Some(Value::Null) => true,
                Some(Value::Bool(flag)) => *flag,
                Some(_) => {
                    return Err(HostError::InvalidArgument(
                        "include_settled must be a boolean".to_owned(),
                    ));
                }
            };
            let batch_id = optional_string_arg(args, "batch_id")?;
            orch.mcp_list_child_threads(ctx, include_settled, batch_id.as_deref())
        }
        "read_child_result" => {
            let orch = require_orchestrator(orchestrator)?;
            let child_conversation_id = optional_string_arg(args, "child_conversation_id")?;
            let delegation_id = optional_string_arg(args, "delegation_id")?;
            orch.mcp_read_child_result(
                ctx,
                child_conversation_id.as_deref(),
                delegation_id.as_deref(),
            )
        }
        "report_progress" => {
            let orch = require_orchestrator(orchestrator)?;
            let summary = require_string_arg(args, "summary")?;
            let detail = optional_string_arg(args, "detail")?;
            let percent = match args.get("percent") {
                None | Some(Value::Null) => None,
                Some(Value::Number(n)) => Some(n.as_i64().ok_or_else(|| {
                    HostError::InvalidArgument("percent must be an integer".to_owned())
                })?),
                Some(_) => {
                    return Err(HostError::InvalidArgument(
                        "percent must be an integer between 0 and 100".to_owned(),
                    ));
                }
            };
            orch.mcp_report_progress(ctx, summary, detail.as_deref(), percent)
        }
        "report_blocker" => {
            let orch = require_orchestrator(orchestrator)?;
            let reason = require_string_arg(args, "reason")?;
            let suggested_options = optional_string_array_arg(args, "suggested_options")?;
            orch.mcp_report_blocker(ctx, reason, &suggested_options)
        }
        other if tasks::schema(other).is_some() => tasks::execute(tasks, ctx, other, args),
        other => Err(HostError::InvalidArgument(format!(
            "unknown MCP tool '{other}'"
        ))),
    }
}

fn parse_start_review_input(args: &Value) -> Result<StartReviewInput, HostError> {
    let prompt = optional_string_arg(args, "prompt")?;
    let title = optional_string_arg(args, "title")?;
    let target_repos = optional_string_array_arg(args, "target_repos")?;
    let provider_instance_id = optional_string_arg(args, "provider_instance_id")?;
    let provider = optional_string_arg(args, "provider")?;
    let model = optional_string_arg(args, "model")?;
    let effort = optional_string_arg(args, "effort")?;
    let options_json = match args.get("options_json") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(obj @ Value::Object(_)) => Some(obj.to_string()),
        Some(_) => {
            return Err(HostError::InvalidArgument(
                "options_json must be a JSON object or JSON object string".to_owned(),
            ));
        }
    };
    Ok(StartReviewInput {
        prompt,
        title,
        target_repos,
        provider_instance_id,
        provider,
        model,
        effort,
        options_json,
    })
}

fn require_orchestrator(orchestrator: Option<&Orchestrator>) -> Result<&Orchestrator, HostError> {
    orchestrator.ok_or_else(|| {
        HostError::FailedPrecondition(
            "host orchestrator is not attached or is shutting down".to_owned(),
        )
    })
}

fn optional_string_arg(args: &Value, field: &str) -> Result<Option<String>, HostError> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(HostError::InvalidArgument(format!(
            "argument '{field}' must be a string"
        ))),
    }
}

fn optional_string_array_arg(args: &Value, field: &str) -> Result<Vec<String>, HostError> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str().map(str::to_owned).ok_or_else(|| {
                    HostError::InvalidArgument(format!("{field} entries must be strings"))
                })
            })
            .collect(),
        Some(_) => Err(HostError::InvalidArgument(format!(
            "{field} must be an array of strings"
        ))),
    }
}

fn require_string_arg<'a>(args: &'a Value, field: &str) -> Result<&'a str, HostError> {
    args.get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| HostError::InvalidArgument(format!("argument '{field}' is required")))
}

mod http;
use http::{HttpResponse, jsonrpc_http_response, response, serve_connection};
