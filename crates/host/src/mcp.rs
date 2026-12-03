use std::{
    collections::{HashMap, HashSet, VecDeque},
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

use anyhow::{Context, Result, bail};
use devcroft_next_agent_runtime::McpServerSpec;
use devcroft_next_protocol::v1::{
    CreateTaskRequest, RefreshRepoIndexRequest, RepoBasePin, RepoDriftDisclosure,
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    sync::{Notify, watch},
    task::JoinHandle,
};
use uuid::Uuid;

use crate::{
    content::ContentManager,
    error::HostError,
    orchestrator::{DelegateChildInput, Orchestrator, StartReviewInput},
    pull_requests::PullRequestManager,
    wiki::WikiManager,
    workspaces::{WorkspaceChatTurnContext, WorkspaceManager},
};

mod artifacts;
mod pull_requests;
mod stdio;
mod wiki;

pub use stdio::{run_stdio_bridge, stdio_bridge};

pub const DEVCROFT_MCP_SERVER_NAME: &str = "devcroft";
pub const DEFAULT_MCP_DRAIN_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_HTTP_HEADERS: usize = 128;
const MAX_HTTP_HEADER_LINE_BYTES: usize = 16 * 1024;
const MAX_HTTP_BODY_BYTES: usize = 4 * 1024 * 1024;
const KEEP_ALIVE_IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_REVOKED_TOKENS_TRACKED: usize = 2048;

#[derive(Debug, Clone, Default)]
pub struct McpAttemptContext {
    pub provider: String,
    pub workspace_id: String,
    pub profile_id: Option<String>,
    pub pull_request_id: Option<String>,
    pub conversation_id: String,
    pub conversation_kind: String,
    pub task_id: Option<String>,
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
pub struct McpTestHooks {
    /// Invoked inside `tools/call` while the in-flight call guard is held and right before the
    /// tool handler executes. Arguments: `(attempt_id, tool_name)`.
    pub before_tool_execute: Option<Arc<dyn Fn(&str, &str) + Send + Sync>>,
}

struct ConversationFenceState {
    active_attempt_id: Option<String>,
    in_flight: usize,
    drained_tx: watch::Sender<usize>,
}

impl ConversationFenceState {
    fn new() -> Self {
        let (drained_tx, _) = watch::channel(0);
        Self {
            active_attempt_id: None,
            in_flight: 0,
            drained_tx,
        }
    }
}

#[derive(Debug, Clone)]
enum TokenScope {
    /// Preferred per-attempt credential: permanently bound to one `attempt_id`.
    Attempt(McpAttemptContext),
    /// Reused long-lived session credential (for persistent provider sessions):
    /// resolves against the conversation's `active_attempt_id`, rejects calls while
    /// `active_attempt_id` is `None` (draining/idle), and is revoked immediately on any
    /// non-clean stop.
    Session {
        workspace_id: String,
        conversation_id: String,
        conversation_kind: String,
        task_id: Option<String>,
    },
}

struct McpState {
    conversations: HashMap<String, ConversationFenceState>,
    tokens: HashMap<String, TokenScope>,
    attempt_tokens: HashMap<String, String>,
    session_tokens_by_conversation: HashMap<String, Vec<String>>,
    fenced_attempts: HashSet<String>,
    fenced_attempts_order: VecDeque<String>,
    revoked_reasons: HashMap<String, String>,
    revoked_order: VecDeque<String>,
}

impl McpState {
    fn new() -> Self {
        Self {
            conversations: HashMap::new(),
            tokens: HashMap::new(),
            attempt_tokens: HashMap::new(),
            session_tokens_by_conversation: HashMap::new(),
            fenced_attempts: HashSet::new(),
            fenced_attempts_order: VecDeque::new(),
            revoked_reasons: HashMap::new(),
            revoked_order: VecDeque::new(),
        }
    }

    fn record_fenced_attempt(&mut self, attempt_id: String) {
        if self.fenced_attempts.insert(attempt_id.clone()) {
            self.fenced_attempts_order.push_back(attempt_id);
            while self.fenced_attempts_order.len() > MAX_REVOKED_TOKENS_TRACKED {
                if let Some(old) = self.fenced_attempts_order.pop_front() {
                    self.fenced_attempts.remove(&old);
                }
            }
        }
    }

    fn record_revoked(&mut self, token: String, reason: String) {
        if self.revoked_reasons.insert(token.clone(), reason).is_none() {
            self.revoked_order.push_back(token);
            while self.revoked_order.len() > MAX_REVOKED_TOKENS_TRACKED {
                if let Some(old) = self.revoked_order.pop_front() {
                    self.revoked_reasons.remove(&old);
                }
            }
        }
    }
}

struct RunningListener {
    addr: SocketAddr,
    shutdown: Arc<Notify>,
    accept_task: JoinHandle<()>,
}

#[derive(Debug)]
enum AuthFailure {
    Unauthorized(String),
    Fenced(String),
}

struct InFlightCallGuard {
    server: Arc<McpServer>,
    conversation_id: String,
    context: McpAttemptContext,
    attempt_scoped: bool,
}

impl Drop for InFlightCallGuard {
    fn drop(&mut self) {
        let mut state = self.server.state.lock().expect("mcp state lock");
        if let Some(conv) = state.conversations.get_mut(&self.conversation_id) {
            conv.in_flight = conv.in_flight.saturating_sub(1);
            conv.drained_tx.send_replace(conv.in_flight);
        }
    }
}

pub struct McpServer {
    workspaces: Arc<WorkspaceManager>,
    content: Arc<ContentManager>,
    wiki: Arc<WikiManager>,
    pull_requests: Arc<PullRequestManager>,
    orchestrator: Mutex<Option<Weak<Orchestrator>>>,
    state: Mutex<McpState>,
    local_addr: Mutex<Option<SocketAddr>>,
    listener: tokio::sync::Mutex<Option<RunningListener>>,
    test_hooks: Mutex<Option<Arc<McpTestHooks>>>,
}

impl McpServer {
    pub fn new(
        workspaces: Arc<WorkspaceManager>,
        content: Arc<ContentManager>,
        wiki: Arc<WikiManager>,
        pull_requests: Arc<PullRequestManager>,
    ) -> Arc<Self> {
        Arc::new(Self {
            workspaces,
            content,
            wiki,
            pull_requests,
            orchestrator: Mutex::new(None),
            state: Mutex::new(McpState::new()),
            local_addr: Mutex::new(None),
            listener: tokio::sync::Mutex::new(None),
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
    pub fn set_test_hooks(&self, hooks: Option<Arc<McpTestHooks>>) {
        *self.test_hooks.lock().expect("mcp test_hooks lock") = hooks;
    }

    fn test_hooks(&self) -> Option<Arc<McpTestHooks>> {
        self.test_hooks.lock().expect("mcp test_hooks lock").clone()
    }

    pub fn local_addr(&self) -> Option<SocketAddr> {
        *self.local_addr.lock().expect("mcp local_addr lock")
    }

    /// Starts the embedded loopback HTTP MCP server on `127.0.0.1:0` if not already running.
    pub async fn start(self: &Arc<Self>) -> Result<SocketAddr> {
        let mut guard = self.listener.lock().await;
        if let Some(running) = guard.as_ref() {
            return Ok(running.addr);
        }

        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .context("bind embedded MCP server on 127.0.0.1:0")?;
        let addr = listener
            .local_addr()
            .context("read embedded MCP server local address")?;
        let shutdown = Arc::new(Notify::new());

        let server = Arc::clone(self);
        let loop_shutdown = Arc::clone(&shutdown);
        let accept_task = tokio::spawn(async move {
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

        *self.local_addr.lock().expect("mcp local_addr lock") = Some(addr);
        *guard = Some(RunningListener {
            addr,
            shutdown,
            accept_task,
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
        {
            let mut state = self.state.lock().expect("mcp state lock");
            let active_tokens: Vec<String> = state.tokens.keys().cloned().collect();
            for token in active_tokens {
                state.tokens.remove(&token);
                state.record_revoked(token, "embedded MCP server shut down".to_owned());
            }
            state.attempt_tokens.clear();
            state.session_tokens_by_conversation.clear();
            for conv in state.conversations.values_mut() {
                conv.active_attempt_id = None;
            }
        }
        *self.local_addr.lock().expect("mcp local_addr lock") = None;
        if let Ok(mut guard) = self.listener.try_lock()
            && let Some(running) = guard.take()
        {
            running.shutdown.notify_waiters();
            running.accept_task.abort();
        }
    }

    /// Registers a per-attempt bound MCP token for `ctx`. Fails if `ctx.attempt_id` was already
    /// fenced/cancelled, if another attempt is active, or if any prior MCP handler is still in
    /// flight on `ctx.conversation_id`.
    pub fn register_attempt(&self, ctx: McpAttemptContext) -> Result<McpAttemptLease, HostError> {
        let token = generate_token();
        {
            let mut state = self.state.lock().expect("mcp state lock");
            if state.fenced_attempts.contains(&ctx.attempt_id) {
                return Err(HostError::FailedPrecondition(format!(
                    "attempt '{}' was already fenced; refusing MCP token registration",
                    ctx.attempt_id
                )));
            }
            let conv = state
                .conversations
                .entry(ctx.conversation_id.clone())
                .or_insert_with(ConversationFenceState::new);
            if let Some(existing) = &conv.active_attempt_id {
                return Err(HostError::FailedPrecondition(format!(
                    "conversation '{}' already has active MCP attempt '{}'; cannot register '{}'",
                    ctx.conversation_id, existing, ctx.attempt_id
                )));
            }
            if conv.in_flight > 0 {
                return Err(HostError::FailedPrecondition(format!(
                    "conversation '{}' still has {} in-flight MCP call(s); cannot admit '{}'",
                    ctx.conversation_id, conv.in_flight, ctx.attempt_id
                )));
            }
            conv.active_attempt_id = Some(ctx.attempt_id.clone());
            state
                .attempt_tokens
                .insert(ctx.attempt_id.clone(), token.clone());
            state
                .tokens
                .insert(token.clone(), TokenScope::Attempt(ctx.clone()));
        }

        let (url, server_spec) = self.build_endpoint(&token);
        Ok(McpAttemptLease {
            attempt_id: ctx.attempt_id,
            token,
            url,
            server_spec,
        })
    }

    pub fn is_attempt_fenced(&self, attempt_id: &str) -> bool {
        self.state
            .lock()
            .expect("mcp state lock")
            .fenced_attempts
            .contains(attempt_id)
    }

    /// Registers a long-lived session-scoped MCP token for a reused provider session.
    /// Requests using this token only execute while the conversation has an active bound attempt,
    /// reject during idle/drain windows, and are permanently revoked on any non-clean stop.
    pub fn register_session(
        &self,
        workspace_id: impl Into<String>,
        conversation_id: impl Into<String>,
        conversation_kind: impl Into<String>,
        task_id: Option<String>,
    ) -> McpSessionLease {
        let workspace_id = workspace_id.into();
        let conversation_id = conversation_id.into();
        let conversation_kind = conversation_kind.into();
        let token = generate_token();
        {
            let mut state = self.state.lock().expect("mcp state lock");
            state
                .conversations
                .entry(conversation_id.clone())
                .or_insert_with(ConversationFenceState::new);
            state
                .session_tokens_by_conversation
                .entry(conversation_id.clone())
                .or_default()
                .push(token.clone());
            state.tokens.insert(
                token.clone(),
                TokenScope::Session {
                    workspace_id,
                    conversation_id: conversation_id.clone(),
                    conversation_kind,
                    task_id,
                },
            );
        }

        let (url, server_spec) = self.build_endpoint(&token);
        McpSessionLease {
            conversation_id,
            token,
            url,
            server_spec,
        }
    }

    /// Immediately fences `attempt_id` by revoking its per-attempt token and clearing
    /// `active_attempt_id` for `conversation_id`. When `clean_stop` is `false`, all session-scoped
    /// tokens for `conversation_id` are immediately and permanently revoked.
    pub fn fence_attempt_immediate(
        &self,
        conversation_id: &str,
        attempt_id: &str,
        clean_stop: bool,
    ) {
        let mut state = self.state.lock().expect("mcp state lock");
        self.fence_attempt_locked(&mut state, conversation_id, attempt_id, clean_stop);
    }

    /// Immediately fences `attempt_id` and awaits all in-flight MCP handlers for `conversation_id`
    /// to finish draining up to `drain_timeout`. Returns `true` when `in_flight == 0`, or `false`
    /// if the drain timed out (in which case the caller MUST NOT admit a subsequent attempt).
    pub async fn fence_and_drain_attempt(
        &self,
        conversation_id: &str,
        attempt_id: &str,
        clean_stop: bool,
        drain_timeout: Duration,
    ) -> bool {
        let rx_opt = {
            let mut state = self.state.lock().expect("mcp state lock");
            self.fence_attempt_locked(&mut state, conversation_id, attempt_id, clean_stop);
            state.conversations.get(conversation_id).map(|conv| {
                if conv.in_flight == 0 {
                    None
                } else {
                    conv.drained_tx.send_replace(conv.in_flight);
                    Some(conv.drained_tx.subscribe())
                }
            })
        };

        let Some(Some(mut rx)) = rx_opt else {
            return true;
        };
        if *rx.borrow_and_update() == 0 {
            return true;
        }
        tokio::time::timeout(drain_timeout, rx.wait_for(|&n| n == 0))
            .await
            .is_ok_and(|res| res.is_ok())
    }

    /// Returns the number of currently executing MCP handlers for `conversation_id`.
    pub fn in_flight_count(&self, conversation_id: &str) -> usize {
        self.state
            .lock()
            .expect("mcp state lock")
            .conversations
            .get(conversation_id)
            .map(|c| c.in_flight)
            .unwrap_or(0)
    }

    /// Returns `(url, token)` for an active registered attempt when the server is listening.
    pub fn active_endpoint_for_attempt(&self, attempt_id: &str) -> Option<(String, String)> {
        let token = self
            .state
            .lock()
            .expect("mcp state lock")
            .attempt_tokens
            .get(attempt_id)
            .cloned()?;
        let (url, _) = self.build_endpoint(&token);
        Some((url?, token))
    }

    fn fence_attempt_locked(
        &self,
        state: &mut McpState,
        conversation_id: &str,
        attempt_id: &str,
        clean_stop: bool,
    ) {
        state.record_fenced_attempt(attempt_id.to_owned());
        if let Some(token) = state.attempt_tokens.remove(attempt_id) {
            state.tokens.remove(&token);
            state.record_revoked(
                token,
                format!("attempt '{attempt_id}' is no longer active (fenced)"),
            );
        }
        if let Some(conv) = state.conversations.get_mut(conversation_id)
            && conv.active_attempt_id.as_deref() == Some(attempt_id)
        {
            conv.active_attempt_id = None;
        }
        if !clean_stop
            && let Some(session_tokens) =
                state.session_tokens_by_conversation.remove(conversation_id)
        {
            for token in session_tokens {
                state.tokens.remove(&token);
                state.record_revoked(
                    token,
                    format!(
                        "session for conversation '{conversation_id}' revoked after non-clean stop of attempt '{attempt_id}'"
                    ),
                );
            }
        }
    }

    fn build_endpoint(&self, token: &str) -> (Option<String>, Option<McpServerSpec>) {
        let Some(addr) = self.local_addr() else {
            return (None, None);
        };
        let url = format!("http://{addr}/mcp/{token}");
        let mut spec = McpServerSpec::http(DEVCROFT_MCP_SERVER_NAME, url.clone());
        spec.http_headers
            .insert("Authorization".to_owned(), format!("Bearer {token}"));
        (Some(url), Some(spec))
    }

    fn begin_authorized_call(
        self: &Arc<Self>,
        token: &str,
    ) -> Result<InFlightCallGuard, AuthFailure> {
        let mut state = self.state.lock().expect("mcp state lock");
        let Some(scope) = state.tokens.get(token).cloned() else {
            if let Some(reason) = state.revoked_reasons.get(token) {
                return Err(AuthFailure::Fenced(format!("MCP call rejected: {reason}")));
            }
            return Err(AuthFailure::Unauthorized(
                "unknown or missing MCP bearer token".to_owned(),
            ));
        };

        match scope {
            TokenScope::Attempt(ctx) => {
                let conv = state
                    .conversations
                    .get_mut(&ctx.conversation_id)
                    .ok_or_else(|| {
                        AuthFailure::Fenced(format!(
                            "MCP call rejected: conversation '{}' has no active fence",
                            ctx.conversation_id
                        ))
                    })?;
                if conv.active_attempt_id.as_deref() != Some(ctx.attempt_id.as_str()) {
                    return Err(AuthFailure::Fenced(format!(
                        "MCP call rejected: caller attempt '{}' does not match active attempt",
                        ctx.attempt_id
                    )));
                }
                conv.in_flight += 1;
                conv.drained_tx.send_replace(conv.in_flight);
                Ok(InFlightCallGuard {
                    server: Arc::clone(self),
                    conversation_id: ctx.conversation_id.clone(),
                    context: ctx,
                    attempt_scoped: true,
                })
            }
            TokenScope::Session {
                workspace_id,
                conversation_id,
                conversation_kind,
                task_id,
            } => {
                let conv = state
                    .conversations
                    .get_mut(&conversation_id)
                    .ok_or_else(|| {
                        AuthFailure::Fenced(format!(
                            "MCP call rejected: conversation '{conversation_id}' is not active"
                        ))
                    })?;
                let Some(active_attempt_id) = conv.active_attempt_id.clone() else {
                    return Err(AuthFailure::Fenced(format!(
                        "MCP call rejected: conversation '{conversation_id}' has no active attempt"
                    )));
                };
                conv.in_flight += 1;
                conv.drained_tx.send_replace(conv.in_flight);
                Ok(InFlightCallGuard {
                    server: Arc::clone(self),
                    conversation_id: conversation_id.clone(),
                    context: McpAttemptContext {
                        provider: String::new(),
                        workspace_id,
                        profile_id: None,
                        pull_request_id: None,
                        conversation_id,
                        conversation_kind,
                        task_id,
                        attempt_id: active_attempt_id,
                    },
                    attempt_scoped: false,
                })
            }
        }
    }

    async fn handle_jsonrpc(self: &Arc<Self>, token: &str, body: &[u8]) -> HttpResponse {
        let parsed: Value = match serde_json::from_slice(body) {
            Ok(v) => v,
            Err(err) => {
                return jsonrpc_http_response(
                    400,
                    "Bad Request",
                    None,
                    json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": {
                            "code": -32700,
                            "message": format!("Parse error: {err}"),
                        }
                    }),
                );
            }
        };

        let Some(obj) = parsed.as_object() else {
            return jsonrpc_http_response(
                400,
                "Bad Request",
                None,
                json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": {
                        "code": -32600,
                        "message": "Invalid Request: expected JSON-RPC object",
                    }
                }),
            );
        };

        let req_id = obj.get("id").cloned();
        let Some(method) = obj.get("method").and_then(Value::as_str) else {
            return jsonrpc_http_response(
                400,
                "Bad Request",
                None,
                json!({
                    "jsonrpc": "2.0",
                    "id": req_id.unwrap_or(Value::Null),
                    "error": {
                        "code": -32600,
                        "message": "Invalid Request: missing method",
                    }
                }),
            );
        };
        let params = obj.get("params").cloned().unwrap_or_else(|| json!({}));

        let guard = match self.begin_authorized_call(token) {
            Ok(guard) => guard,
            Err(AuthFailure::Unauthorized(msg)) => {
                return jsonrpc_http_response(
                    401,
                    "Unauthorized",
                    None,
                    json!({
                        "jsonrpc": "2.0",
                        "id": req_id.unwrap_or(Value::Null),
                        "error": {
                            "code": -32001,
                            "message": msg,
                        }
                    }),
                );
            }
            Err(AuthFailure::Fenced(msg)) => {
                return jsonrpc_http_response(
                    403,
                    "Forbidden",
                    None,
                    json!({
                        "jsonrpc": "2.0",
                        "id": req_id.unwrap_or(Value::Null),
                        "error": {
                            "code": -32001,
                            "message": msg,
                        }
                    }),
                );
            }
        };

        // Notifications (no `id` or `notifications/*`) receive 202 Accepted per Streamable HTTP spec.
        if req_id.is_none() || method.starts_with("notifications/") {
            return HttpResponse::empty(202, "Accepted", Some(token.to_owned()));
        }
        let id = req_id.unwrap_or(Value::Null);

        match method {
            "initialize" => {
                let requested_version = params
                    .get("protocolVersion")
                    .and_then(Value::as_str)
                    .unwrap_or("2025-03-26");
                let protocol_version = match requested_version {
                    "2024-11-05" | "2025-03-26" | "2025-06-18" => requested_version,
                    _ => "2025-03-26",
                };
                jsonrpc_http_response(
                    200,
                    "OK",
                    Some(token.to_owned()),
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "protocolVersion": protocol_version,
                            "capabilities": {
                                "tools": { "listChanged": false }
                            },
                            "serverInfo": {
                                "name": "devcroft-next-host",
                                "version": env!("CARGO_PKG_VERSION"),
                            }
                        }
                    }),
                )
            }
            "ping" => jsonrpc_http_response(
                200,
                "OK",
                Some(token.to_owned()),
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {}
                }),
            ),
            "tools/list" => {
                let tools = tools_for_conversation_kind(
                    &guard.context.conversation_kind,
                    guard.attempt_scoped,
                );
                jsonrpc_http_response(
                    200,
                    "OK",
                    Some(token.to_owned()),
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "tools": tools
                        }
                    }),
                )
            }
            "tools/call" => {
                let Some(tool_name) = params.get("name").and_then(Value::as_str) else {
                    return jsonrpc_http_response(
                        200,
                        "OK",
                        Some(token.to_owned()),
                        json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "error": {
                                "code": -32602,
                                "message": "Invalid params: missing tool name",
                            }
                        }),
                    );
                };
                if !is_tool_allowed(&guard.context.conversation_kind, tool_name) {
                    return jsonrpc_http_response(
                        200,
                        "OK",
                        Some(token.to_owned()),
                        json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "error": {
                                "code": -32601,
                                "message": format!(
                                    "tool '{tool_name}' is not permitted for conversation kind '{}'",
                                    guard.context.conversation_kind
                                ),
                            }
                        }),
                    );
                }
                if requires_attempt(tool_name) && !guard.attempt_scoped {
                    return jsonrpc_http_response(
                        200,
                        "OK",
                        Some(token.to_owned()),
                        json!({"jsonrpc": "2.0", "id": id, "error": {
                            "code": -32601, "message": format!("{tool_name} requires an attempt-scoped lease")
                        }}),
                    );
                }

                let arguments = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                if !arguments.is_object() {
                    return jsonrpc_http_response(
                        200,
                        "OK",
                        Some(token.to_owned()),
                        json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "error": {
                                "code": -32602,
                                "message": "Invalid params: tool arguments must be a JSON object",
                            }
                        }),
                    );
                }

                let tool_call_id = extract_tool_call_id(&params, &arguments, &id);
                let workspaces = Arc::clone(&self.workspaces);
                let content = Arc::clone(&self.content);
                let wiki = Arc::clone(&self.wiki);
                let pull_requests_mgr = Arc::clone(&self.pull_requests);
                let orchestrator = self.upgrade_orchestrator();
                let ctx = guard.context.clone();
                let tool_name_owned = tool_name.to_owned();
                let hook = self
                    .test_hooks()
                    .and_then(|h| h.before_tool_execute.clone());

                let call_res = if matches!(
                    tool_name,
                    pull_requests::READ_DIFF
                        | pull_requests::READ_COMMENTS
                        | pull_requests::DRAFT_COMMENT
                        | pull_requests::MATERIALIZE_CHECKOUT
                ) {
                    let shared_command_id = format!("mcp:{}:{tool_call_id}", ctx.attempt_id);
                    if let Some(hook) = hook {
                        let att_for_hook = ctx.attempt_id.clone();
                        let name_for_hook = tool_name_owned.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            hook(&att_for_hook, &name_for_hook);
                        })
                        .await;
                    }
                    let res = pull_requests::execute(
                        &pull_requests_mgr,
                        &ctx,
                        &tool_name_owned,
                        &arguments,
                        shared_command_id,
                    )
                    .await;
                    Ok(res)
                } else if tool_name == "start_review" {
                    let shared_command_id = format!("mcp:{}:{tool_call_id}", ctx.attempt_id);
                    if let Some(hook) = hook {
                        let att_for_hook = ctx.attempt_id.clone();
                        let name_for_hook = tool_name_owned.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            hook(&att_for_hook, &name_for_hook);
                        })
                        .await;
                    }
                    let parsed = parse_start_review_input(&arguments);
                    let res = match (orchestrator, parsed) {
                        (None, _) => Err(HostError::FailedPrecondition(
                            "host orchestrator is not attached or is shutting down".to_owned(),
                        )),
                        (_, Err(err)) => Err(err),
                        (Some(orch), Ok(input)) => {
                            orch.mcp_start_review_and_admit(ctx, input, shared_command_id)
                                .await
                        }
                    };
                    Ok(res)
                } else {
                    tokio::task::spawn_blocking(move || {
                        if let Some(hook) = hook {
                            hook(&ctx.attempt_id, &tool_name_owned);
                        }
                        execute_mcp_tool(
                            &workspaces,
                            &content,
                            &wiki,
                            orchestrator.as_deref(),
                            &ctx,
                            &tool_name_owned,
                            &arguments,
                            &tool_call_id,
                        )
                    })
                    .await
                };

                // Hold `guard` alive through execution completion before dropping.
                drop(guard);

                let tool_result = match call_res {
                    Ok(Ok(value)) => {
                        let text = serde_json::to_string_pretty(&value)
                            .unwrap_or_else(|_| value.to_string());
                        json!({
                            "content": [{ "type": "text", "text": text }],
                            "structuredContent": value,
                            "isError": false
                        })
                    }
                    Ok(Err(host_err)) => {
                        let (code, message) = host_error_code_and_message(&host_err);
                        let err_payload = json!({
                            "error": {
                                "code": code,
                                "message": message,
                            }
                        });
                        let text = serde_json::to_string_pretty(&err_payload)
                            .unwrap_or_else(|_| err_payload.to_string());
                        json!({
                            "content": [{ "type": "text", "text": text }],
                            "structuredContent": err_payload,
                            "isError": true
                        })
                    }
                    Err(join_err) => {
                        let err_payload = json!({
                            "error": {
                                "code": "internal",
                                "message": format!("MCP tool worker panicked: {join_err}"),
                            }
                        });
                        json!({
                            "content": [{ "type": "text", "text": err_payload.to_string() }],
                            "structuredContent": err_payload,
                            "isError": true
                        })
                    }
                };

                jsonrpc_http_response(
                    200,
                    "OK",
                    Some(token.to_owned()),
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": tool_result
                    }),
                )
            }
            _ => jsonrpc_http_response(
                200,
                "OK",
                Some(token.to_owned()),
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {
                        "code": -32601,
                        "message": format!("Method not found: {method}"),
                    }
                }),
            ),
        }
    }
}

fn generate_token() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

fn extract_tool_call_id(params: &Value, arguments: &Value, rpc_id: &Value) -> String {
    if let Some(id) = arguments
        .get("tool_call_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return id.to_owned();
    }
    if let Some(meta) = params.get("_meta").and_then(Value::as_object)
        && let Some(id) = meta
            .get("tool_call_id")
            .or_else(|| meta.get("call_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        return id.to_owned();
    }
    match rpc_id {
        Value::String(s) if !s.trim().is_empty() => format!("rpc-{}", s.trim()),
        Value::Number(n) => format!("rpc-{n}"),
        _ => format!("ephemeral-{}", Uuid::new_v4()),
    }
}

fn host_error_code_and_message(err: &HostError) -> (&'static str, String) {
    match err {
        HostError::InvalidArgument(msg) => ("invalid_argument", msg.clone()),
        HostError::CommandConflict(msg) => ("command_conflict", msg.clone()),
        HostError::NotFound(msg) => ("not_found", msg.clone()),
        HostError::FailedPrecondition(msg) => ("failed_precondition", msg.clone()),
        HostError::Unimplemented(msg) => ("unimplemented", msg.clone()),
        HostError::Internal(inner) => ("internal", format!("{inner:#}")),
    }
}

pub fn allowed_tool_names(conversation_kind: &str) -> &'static [&'static str] {
    macro_rules! tools {
        ($($tool:literal),* $(,)?) => { &[wiki::SEARCH, wiki::READ, wiki::UPSERT, wiki::DELETE, $($tool),*] }
    }
    match conversation_kind {
        "workspace_chat" => tools![
            "query_repo_index",
            "refresh_repo_index",
            "git_status",
            "sync_repo",
            "checkout_ref",
            "draft_task",
            "create_task",
            "list_artifacts",
            "read_artifact",
            "read_artifact_asset",
            "publish_artifact",
        ],
        "task_main" => tools![
            "query_repo_index",
            "acquire_repo_write_lock",
            "delegate_child",
            "start_review",
            "list_child_threads",
            "read_child_result",
            "list_artifacts",
            "read_artifact",
            "read_artifact_asset",
            "publish_artifact",
        ],
        "task_child" => tools![
            "query_repo_index",
            "acquire_repo_write_lock",
            "report_progress",
            "report_blocker",
            "list_artifacts",
            "read_artifact",
            "read_artifact_asset",
            "publish_artifact",
        ],
        "task_review" => tools![
            "read_task_diff",
            "list_artifacts",
            "read_artifact",
            "read_artifact_asset",
        ],
        "pr_review" => tools![
            "read_pr_diff",
            "read_pr_comments",
            "draft_pr_comment",
            "materialize_pr_checkout",
            "list_artifacts",
            "read_artifact",
            "read_artifact_asset",
            "publish_artifact",
        ],
        "general" => tools![],
        _ => &[],
    }
}

fn is_tool_allowed(conversation_kind: &str, tool_name: &str) -> bool {
    allowed_tool_names(conversation_kind).contains(&tool_name)
}

fn requires_attempt(name: &str) -> bool {
    matches!(
        name,
        "publish_artifact" | wiki::UPSERT | wiki::DELETE | pull_requests::DRAFT_COMMENT
    )
}

fn tools_for_conversation_kind(conversation_kind: &str, attempt_scoped: bool) -> Vec<Value> {
    allowed_tool_names(conversation_kind)
        .iter()
        .filter(|&&name| attempt_scoped || !requires_attempt(name))
        .map(|name| tool_schema(name))
        .collect()
}

fn tool_schema(name: &str) -> Value {
    match name {
        wiki::SEARCH | wiki::READ | wiki::UPSERT | wiki::DELETE => wiki::tool_schema(name),
        pull_requests::READ_DIFF
        | pull_requests::READ_COMMENTS
        | pull_requests::DRAFT_COMMENT
        | pull_requests::MATERIALIZE_CHECKOUT => pull_requests::tool_schema(name),
        "list_artifacts" | "read_artifact" | "read_artifact_asset" | "publish_artifact" => {
            artifacts::tool_schema(name)
        }
        "query_repo_index" => json!({
            "name": "query_repo_index",
            "description": "Read the workspace Repository Index markdown, staleness status, and live branch/commit head for each active workspace repository.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            },
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            }
        }),
        "refresh_repo_index" => json!({
            "name": "refresh_repo_index",
            "description": "Rebuild and persist the workspace Repository Index from the workspace discovery clones.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tool_call_id": {
                        "type": "string",
                        "description": "Optional deterministic idempotency key within this attempt."
                    }
                },
                "additionalProperties": false
            },
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            }
        }),
        "git_status" => json!({
            "name": "git_status",
            "description": "Inspect branch, HEAD commit OID, upstream ahead/behind counts, and working-tree status for a workspace repository.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "repo": {
                        "type": "string",
                        "description": "Workspace repository name or workspace_repo_id."
                    }
                },
                "required": ["repo"],
                "additionalProperties": false
            },
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            }
        }),
        "sync_repo" => json!({
            "name": "sync_repo",
            "description": "Fetch from origin (--prune) and fast-forward the current branch of a workspace repository under a per-repo lock without disturbing active tasks. Fails cleanly if the working tree has uncommitted edits or has diverged.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "repo": {
                        "type": "string",
                        "description": "Workspace repository name or workspace_repo_id."
                    },
                    "tool_call_id": {
                        "type": "string",
                        "description": "Optional deterministic idempotency key within this attempt."
                    }
                },
                "required": ["repo"],
                "additionalProperties": false
            },
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            }
        }),
        "checkout_ref" => json!({
            "name": "checkout_ref",
            "description": "Switch a workspace repository discovery clone to a specific branch or commit ref using strict ref resolution (exact OID/HEAD, local branch, or origin/<branch>) without disturbing active tasks. Refuses to clobber uncommitted changes and records the checked-out commit for this turn.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "repo": {
                        "type": "string",
                        "description": "Workspace repository name or workspace_repo_id."
                    },
                    "ref": {
                        "type": "string",
                        "description": "Target branch name, remote branch, full ref, or commit OID."
                    },
                    "tool_call_id": {
                        "type": "string",
                        "description": "Optional deterministic idempotency key within this attempt."
                    }
                },
                "required": ["repo", "ref"],
                "additionalProperties": false
            },
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            }
        }),
        "draft_task" | "create_task" => json!({
            "name": name,
            "description": if name == "draft_task" {
                "Post a task proposal card to this Workspace Chat. The user can review its title and description, then create the isolated task from the card. Use once per suggested task."
            } else {
                "Create a new isolated Task immediately when explicitly requested. Pins each repo to this turn's discussed commit unless overridden in base_pins, and returns live drift disclosures."
            },
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": {
                        "type": "string",
                        "description": "Concise task title."
                    },
                    "description": {
                        "type": "string",
                        "description": "Editable task description used when the user starts the task."
                    },
                    "base_pins": {
                        "type": "array",
                        "description": "Optional per-repo explicit base ref overrides.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "repo": {
                                    "type": "string",
                                    "description": "Repository name or workspace_repo_id."
                                },
                                "workspace_repo_id": {
                                    "type": "string",
                                    "description": "Repository workspace_repo_id (alias for repo)."
                                },
                                "base_ref": {
                                    "type": "string",
                                    "description": "Explicit branch, ref, or commit OID."
                                }
                            },
                            "required": ["base_ref"],
                            "additionalProperties": false
                        }
                    },
                    "artifact_ids": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional workspace artifact IDs linked to the new task."
                    },
                    "tool_call_id": {
                        "type": "string",
                        "description": "Optional deterministic idempotency key within this attempt."
                    }
                },
                "required": ["title"],
                "additionalProperties": false
            },
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            }
        }),
        "acquire_repo_write_lock" => json!({
            "name": "acquire_repo_write_lock",
            "description": "Strictly non-blocking per-repo write-lock acquisition for the current task attempt. Returns status='acquired' (with baseline before checkpoint) if unlocked or already held, status='locked_by' naming the holding thread if another attempt owns the lock, or status='busy' if checkout I/O is currently in progress.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "repo": {
                        "type": "string",
                        "description": "Task repository name or workspace_repo_id."
                    },
                    "tool_call_id": {
                        "type": "string",
                        "description": "Optional deterministic idempotency key within this attempt."
                    }
                },
                "required": ["repo"],
                "additionalProperties": false
            },
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            }
        }),
        "delegate_child" => json!({
            "name": "delegate_child",
            "description": "Spawn an interactive task_child thread for parallel or cross-provider work within the task. Persists a durable delegation and queues the child until this task_main turn stops (never handing off locks mid-turn); disjoint target_repos execute in parallel once admitted while same-repo writers serialize.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "prompt": {
                        "type": "string",
                        "description": "Clear instruction for the delegated child thread."
                    },
                    "title": {
                        "type": "string",
                        "description": "Optional concise human-readable title for the child thread."
                    },
                    "target_repos": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional list of task repository names or workspace_repo_ids to write-lock exclusively for this child (empty = read-only exploration)."
                    },
                    "provider_instance_id": {
                        "type": "string",
                        "description": "Optional provider_instance_id within the workspace's Profile. Omit to stay on task_main's current provider."
                    },
                    "provider": {
                        "type": "string",
                        "description": "Optional provider kind (codex, claude, antigravity, scripted) resolved against the workspace's Profile. Omit to stay on task_main's current provider."
                    },
                    "role": {
                        "type": "string",
                        "description": "Optional agent role preset (e.g. 'worker', 'expert-worker', or a custom Profile role). Resolves model and effort from the target provider's role bindings, falling back to task_main's model/effort (same provider) or the target provider's default (cross-provider)."
                    },
                    "model": {
                        "type": "string",
                        "description": "Optional explicit model override for the child thread (overrides role preset)."
                    },
                    "effort": {
                        "type": "string",
                        "description": "Optional explicit effort override for the child thread (overrides role preset)."
                    },
                    "options_json": {
                        "type": "string",
                        "description": "Optional JSON object string of provider turn options."
                    },
                    "batch_id": {
                        "type": "string",
                        "description": "Optional batch identifier grouping sibling delegations; defaults to this turn's batch."
                    },
                    "wake_parent": {
                        "type": "boolean",
                        "description": "Automatically wake task_main once all delegations in batch_id succeed cleanly (default: true; bounded to wake_depth <= 3)."
                    },
                    "tool_call_id": {
                        "type": "string",
                        "description": "Optional deterministic idempotency key within this attempt."
                    }
                },
                "required": ["prompt"],
                "additionalProperties": false
            },
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            }
        }),
        "start_review" => json!({
            "name": "start_review",
            "description": "Start an independent fresh-context code review (`task_review`) in a full-layout disposable CoW snapshot of every task repository (zero implementation chat history). Locked repos pin strictly to their latest completed checkpoint (or base_oid) without reading live working trees; idle repos pin clean HEAD (with a protective review ref) or dirty working trees under refs/devcroft/reviews/<conversation-id>/<repo>. Runs in parallel with implementation.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "prompt": {
                        "type": "string",
                        "description": "Optional review focus or instructions for the independent reviewer."
                    },
                    "title": {
                        "type": "string",
                        "description": "Optional concise title for the review thread."
                    },
                    "target_repos": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional subset of task repository names or workspace_repo_ids to focus the review on (all sibling repos remain materialized for cross-repo builds/tests)."
                    },
                    "provider_instance_id": {
                        "type": "string",
                        "description": "Optional provider_instance_id within the workspace's Profile. Omit to stay on task_main's current provider."
                    },
                    "provider": {
                        "type": "string",
                        "description": "Optional provider kind (codex, claude, antigravity, scripted) resolved against the workspace's Profile. Omit to stay on task_main's current provider."
                    },
                    "role": {
                        "type": "string",
                        "description": "Optional agent role preset (e.g. 'reviewer', 'expert-reviewer', or a custom Profile role). Resolves model and effort from the target provider's role bindings, falling back to task_main's model/effort (same provider) or the target provider's default (cross-provider)."
                    },
                    "model": {
                        "type": "string",
                        "description": "Optional explicit model override for the review thread (overrides role preset)."
                    },
                    "effort": {
                        "type": "string",
                        "description": "Optional explicit effort override for the review thread (overrides role preset)."
                    },
                    "options_json": {
                        "type": "string",
                        "description": "Optional JSON object string of provider turn options."
                    },
                    "tool_call_id": {
                        "type": "string",
                        "description": "Optional deterministic idempotency key within this attempt."
                    }
                },
                "additionalProperties": false
            },
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            }
        }),
        "read_task_diff" => json!({
            "name": "read_task_diff",
            "description": "Read the pinned repository diffs (`base_oid..pinned_oid`) for this `task_review` snapshot without inspecting live canonical working trees.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "repo": {
                        "type": "string",
                        "description": "Optional task repository name or workspace_repo_id filter."
                    },
                    "include_patch": {
                        "type": "boolean",
                        "description": "Include unified diff patch text for each repo (default: true)."
                    },
                    "include_unchanged": {
                        "type": "boolean",
                        "description": "Include unchanged sibling repositories in the response (default: false)."
                    }
                },
                "additionalProperties": false
            },
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            }
        }),
        "list_child_threads" => json!({
            "name": "list_child_threads",
            "description": "List child threads (task_child) in the current task along with their delegation status, active repo locks, queue counts, blockers, and summaries.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "include_settled": {
                        "type": "boolean",
                        "description": "Include completed/failed/cancelled child threads (default: true)."
                    },
                    "batch_id": {
                        "type": "string",
                        "description": "Optional delegation batch_id filter."
                    }
                },
                "additionalProperties": false
            },
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            }
        }),
        "read_child_result" => json!({
            "name": "read_child_result",
            "description": "Read detailed execution state, final assistant output, progress notes, blockers, pending approvals, and checkpoint diff stats for a child thread in this task.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "child_conversation_id": {
                        "type": "string",
                        "description": "Target task_child conversation_id."
                    },
                    "delegation_id": {
                        "type": "string",
                        "description": "Target delegation_id."
                    }
                },
                "additionalProperties": false
            },
            "annotations": {
                "readOnlyHint": true,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            }
        }),
        "report_progress" => json!({
            "name": "report_progress",
            "description": "Record an informational progress update for this child thread. Progress reports never end the attempt or settle the delegation.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "summary": {
                        "type": "string",
                        "description": "Concise progress summary."
                    },
                    "detail": {
                        "type": "string",
                        "description": "Optional additional detail."
                    },
                    "percent": {
                        "type": "integer",
                        "minimum": 0,
                        "maximum": 100,
                        "description": "Optional completion percentage (0-100)."
                    },
                    "tool_call_id": {
                        "type": "string",
                        "description": "Optional deterministic idempotency key within this attempt."
                    }
                },
                "required": ["summary"],
                "additionalProperties": false
            },
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            }
        }),
        "report_blocker" => json!({
            "name": "report_blocker",
            "description": "Report an explicit blocker requiring human input or decision. Surfaces immediately in task_main and the Inbox, marks a delegated child as blocked, and pauses automatic parent wake-up.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "reason": {
                        "type": "string",
                        "description": "Clear explanation of the blocker and what input is needed."
                    },
                    "suggested_options": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional suggested resolutions or choices for the developer."
                    },
                    "tool_call_id": {
                        "type": "string",
                        "description": "Optional deterministic idempotency key within this attempt."
                    }
                },
                "required": ["reason"],
                "additionalProperties": false
            },
            "annotations": {
                "readOnlyHint": false,
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            }
        }),
        _ => json!({ "name": name }),
    }
}

#[allow(clippy::too_many_arguments)]
fn execute_mcp_tool(
    workspaces: &WorkspaceManager,
    content: &ContentManager,
    wiki: &WikiManager,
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
        wiki::SEARCH | wiki::READ | wiki::UPSERT | wiki::DELETE => {
            wiki::execute(wiki, ctx, tool_name, args, &shared_command_id)
        }
        "list_artifacts" | "read_artifact" | "read_artifact_asset" | "publish_artifact" => {
            artifacts::execute(content, ctx, tool_name, args, shared_command_id)
        }
        "query_repo_index" => {
            let result = workspaces.query_repo_index(&ctx.workspace_id)?;
            serde_json::to_value(result).map_err(|err| HostError::Internal(err.into()))
        }
        "refresh_repo_index" => {
            let (ws, deduplicated) =
                workspaces.refresh_repo_index_with_meta(RefreshRepoIndexRequest {
                    command_id: shared_command_id,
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
        "git_status" => {
            let repo = require_string_arg(args, "repo")?;
            let status = workspaces.workspace_repo_git_status(&ctx.workspace_id, repo)?;
            serde_json::to_value(status).map_err(|err| HostError::Internal(err.into()))
        }
        "sync_repo" => {
            let repo = require_string_arg(args, "repo")?;
            let turn_ctx = WorkspaceChatTurnContext {
                conversation_id: ctx.conversation_id.clone(),
                attempt_id: ctx.attempt_id.clone(),
            };
            let synced = workspaces.workspace_chat_sync_repo(
                &ctx.workspace_id,
                repo,
                &shared_command_id,
                &turn_ctx,
            )?;
            serde_json::to_value(synced).map_err(|err| HostError::Internal(err.into()))
        }
        "checkout_ref" => {
            let repo = require_string_arg(args, "repo")?;
            let target_ref = require_string_arg(args, "ref")?;
            let turn_ctx = WorkspaceChatTurnContext {
                conversation_id: ctx.conversation_id.clone(),
                attempt_id: ctx.attempt_id.clone(),
            };
            let checked = workspaces.workspace_chat_checkout_ref(
                &ctx.workspace_id,
                repo,
                target_ref,
                &shared_command_id,
                &turn_ctx,
            )?;
            serde_json::to_value(checked).map_err(|err| HostError::Internal(err.into()))
        }
        "draft_task" | "create_task" => {
            let title = require_string_arg(args, "title")?;
            let description = args
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let artifact_ids: Vec<String> = match args.get("artifact_ids") {
                None | Some(Value::Null) => Vec::new(),
                Some(Value::Array(items)) => items
                    .iter()
                    .map(|item| {
                        item.as_str().map(str::to_owned).ok_or_else(|| {
                            HostError::InvalidArgument(
                                "artifact_ids entries must be strings".to_owned(),
                            )
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()?,
                Some(_) => {
                    return Err(HostError::InvalidArgument(
                        "artifact_ids must be an array of strings".to_owned(),
                    ));
                }
            };

            let mut base_pins = Vec::new();
            if let Some(pins_val) = args.get("base_pins")
                && !pins_val.is_null()
            {
                let Some(arr) = pins_val.as_array() else {
                    return Err(HostError::InvalidArgument(
                        "base_pins must be an array of objects".to_owned(),
                    ));
                };
                for pin_val in arr {
                    let Some(obj) = pin_val.as_object() else {
                        return Err(HostError::InvalidArgument(
                            "each base_pin must be an object".to_owned(),
                        ));
                    };
                    let selector = obj
                        .get("workspace_repo_id")
                        .or_else(|| obj.get("repo"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| {
                            HostError::InvalidArgument(
                                "base_pin requires 'repo' or 'workspace_repo_id'".to_owned(),
                            )
                        })?;
                    let base_ref = obj
                        .get("base_ref")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| {
                            HostError::InvalidArgument("base_pin requires 'base_ref'".to_owned())
                        })?;
                    let resolved_repo =
                        workspaces.resolve_active_repo(&ctx.workspace_id, selector)?;
                    base_pins.push(RepoBasePin {
                        workspace_repo_id: resolved_repo.workspace_repo_id,
                        base_ref: base_ref.to_owned(),
                    });
                }
            }

            let request = CreateTaskRequest {
                command_id: shared_command_id,
                workspace_id: ctx.workspace_id.clone(),
                title: title.to_owned(),
                source_chat_id: ctx.conversation_id.clone(),
                source_attempt_id: ctx.attempt_id.clone(),
                base_pins,
                artifact_ids,
                description,
            };
            if tool_name == "draft_task" {
                return workspaces.draft_task(request);
            }
            let (task, deduplicated) = workspaces.create_task_with_meta(request)?;

            let summary = task.summary.as_ref();
            let repos: Vec<Value> = task
                .repos
                .iter()
                .map(|r| {
                    json!({
                        "workspace_repo_id": r.workspace_repo_id,
                        "repo_name": r.repo_name,
                        "branch_name": r.branch_name,
                        "base_ref": r.base_ref,
                        "base_oid": r.base_oid,
                        "checkout_phase": r.checkout_phase,
                    })
                })
                .collect();
            let disclosures: Vec<Value> = task
                .drift_disclosures
                .iter()
                .map(drift_disclosure_to_json)
                .collect();

            Ok(json!({
                "task_id": summary.map(|s| s.task_id.as_str()).unwrap_or(""),
                "title": summary.map(|s| s.title.as_str()).unwrap_or(title),
                "source_chat_id": ctx.conversation_id,
                "source_attempt_id": ctx.attempt_id,
                "main_conversation_id": task.main_conversation_id,
                "task_rel_path": task.task_rel_path,
                "repos": repos,
                "drift_disclosures": disclosures,
                "deduplicated": deduplicated,
            }))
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
            let role = optional_string_arg(args, "role")?;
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
            orch.mcp_delegate_child(
                ctx,
                DelegateChildInput {
                    prompt,
                    title,
                    target_repos,
                    provider_instance_id,
                    provider,
                    role,
                    model,
                    effort,
                    options_json,
                    batch_id,
                    wake_parent,
                },
                &shared_command_id,
            )
        }
        "read_task_diff" => {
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
            orch.mcp_read_task_diff(ctx, repo.as_deref(), include_patch, include_unchanged)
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
            orch.mcp_report_progress(ctx, summary, detail.as_deref(), percent, &shared_command_id)
        }
        "report_blocker" => {
            let orch = require_orchestrator(orchestrator)?;
            let reason = require_string_arg(args, "reason")?;
            let suggested_options = optional_string_array_arg(args, "suggested_options")?;
            orch.mcp_report_blocker(ctx, reason, &suggested_options, &shared_command_id)
        }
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
    let role = optional_string_arg(args, "role")?;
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
        role,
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

fn drift_disclosure_to_json(d: &RepoDriftDisclosure) -> Value {
    json!({
        "workspace_repo_id": d.workspace_repo_id,
        "repo_name": d.repo_name,
        "discussed_ref_name": d.discussed_ref_name,
        "discussed_oid": d.discussed_oid,
        "live_ref_name": d.live_ref_name,
        "live_oid": d.live_oid,
        "head_moved": d.head_moved,
        "has_uncommitted_changes": d.has_uncommitted_changes,
        "summary": d.summary,
    })
}

fn require_string_arg<'a>(args: &'a Value, field: &str) -> Result<&'a str, HostError> {
    args.get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| HostError::InvalidArgument(format!("argument '{field}' is required")))
}

// ---------------------------------------------------------------------------
// Minimal HTTP/1.1 Streamable HTTP transport on loopback TCP
// ---------------------------------------------------------------------------

struct HttpRequest {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

struct HttpResponse {
    status_code: u16,
    reason: &'static str,
    content_type: Option<&'static str>,
    session_id: Option<String>,
    extra_headers: Vec<(&'static str, &'static str)>,
    body: Vec<u8>,
}

impl HttpResponse {
    fn empty(status_code: u16, reason: &'static str, session_id: Option<String>) -> Self {
        Self {
            status_code,
            reason,
            content_type: None,
            session_id,
            extra_headers: Vec::new(),
            body: Vec::new(),
        }
    }
}

fn jsonrpc_http_response(
    status_code: u16,
    reason: &'static str,
    session_id: Option<String>,
    payload: Value,
) -> HttpResponse {
    let body = serde_json::to_vec(&payload).unwrap_or_else(|_| b"{}".to_vec());
    HttpResponse {
        status_code,
        reason,
        content_type: Some("application/json"),
        session_id,
        extra_headers: Vec::new(),
        body,
    }
}

async fn serve_connection(server: Arc<McpServer>, stream: TcpStream, shutdown: Arc<Notify>) {
    let _ = stream.set_nodelay(true);
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);

    loop {
        let req_res = tokio::select! {
            _ = shutdown.notified() => break,
            res = tokio::time::timeout(KEEP_ALIVE_IDLE_TIMEOUT, read_http_request(&mut reader)) => {
                match res {
                    Ok(inner) => inner,
                    Err(_) => break,
                }
            }
        };

        let req = match req_res {
            Ok(Some(req)) => req,
            Ok(None) => break,
            Err(err) => {
                let resp = jsonrpc_http_response(
                    400,
                    "Bad Request",
                    None,
                    json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": {
                            "code": -32700,
                            "message": format!("HTTP parse error: {err:#}"),
                        }
                    }),
                );
                let _ = write_http_response(&mut write_half, &resp, true).await;
                break;
            }
        };

        let close_conn = req
            .headers
            .get("connection")
            .is_some_and(|v| v.to_ascii_lowercase().contains("close"));

        let response = route_http_request(&server, &req).await;
        if write_http_response(&mut write_half, &response, close_conn)
            .await
            .is_err()
        {
            break;
        }
        if close_conn {
            break;
        }
    }
}

async fn route_http_request(server: &Arc<McpServer>, req: &HttpRequest) -> HttpResponse {
    let token = match extract_and_verify_request_token(&req.path, &req.headers) {
        Ok(token) => token,
        Err(msg) => {
            return jsonrpc_http_response(
                401,
                "Unauthorized",
                None,
                json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": {
                        "code": -32001,
                        "message": msg,
                    }
                }),
            );
        }
    };

    match req.method.as_str() {
        "POST" => server.handle_jsonrpc(&token, &req.body).await,
        "DELETE" => HttpResponse::empty(204, "No Content", None),
        "GET" => {
            // Confirm caller is authorized before signaling that standalone SSE GET is unused.
            match server.begin_authorized_call(&token) {
                Ok(_guard) => HttpResponse {
                    status_code: 405,
                    reason: "Method Not Allowed",
                    content_type: None,
                    session_id: None,
                    extra_headers: vec![("Allow", "POST, DELETE")],
                    body: Vec::new(),
                },
                Err(AuthFailure::Unauthorized(msg)) => jsonrpc_http_response(
                    401,
                    "Unauthorized",
                    None,
                    json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": { "code": -32001, "message": msg }
                    }),
                ),
                Err(AuthFailure::Fenced(msg)) => jsonrpc_http_response(
                    403,
                    "Forbidden",
                    None,
                    json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": { "code": -32001, "message": msg }
                    }),
                ),
            }
        }
        _ => HttpResponse {
            status_code: 405,
            reason: "Method Not Allowed",
            content_type: None,
            session_id: None,
            extra_headers: vec![("Allow", "POST, DELETE")],
            body: Vec::new(),
        },
    }
}

fn extract_and_verify_request_token(
    raw_path: &str,
    headers: &HashMap<String, String>,
) -> Result<String, String> {
    let path = raw_path.split('?').next().unwrap_or(raw_path);
    let path_token: Option<&str> = if path == "/mcp" || path == "/mcp/" {
        None
    } else if let Some(rest) = path.strip_prefix("/mcp/") {
        let trimmed = rest.trim_end_matches('/');
        if trimmed.is_empty() || trimmed.contains('/') {
            return Err("invalid MCP endpoint path".to_owned());
        }
        Some(trimmed)
    } else {
        return Err(format!("unknown MCP endpoint path '{path}'"));
    };

    let bearer_token: Option<&str> = headers.get("authorization").and_then(|val| {
        let mut parts = val.splitn(2, ' ');
        let scheme = parts.next()?;
        let tok = parts.next()?.trim();
        if scheme.eq_ignore_ascii_case("bearer") && !tok.is_empty() {
            Some(tok)
        } else {
            None
        }
    });

    let custom_header_token: Option<&str> = headers
        .get("x-devcroft-mcp-token")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());

    let candidates: Vec<&str> = [path_token, bearer_token, custom_header_token]
        .into_iter()
        .flatten()
        .collect();
    let Some(&first) = candidates.first() else {
        return Err("missing MCP authentication token".to_owned());
    };
    if candidates.iter().any(|&c| c != first) {
        return Err("conflicting MCP authentication tokens between URL and headers".to_owned());
    }
    Ok(first.to_owned())
}

async fn read_http_request<R: AsyncBufReadExt + AsyncReadExt + Unpin>(
    reader: &mut R,
) -> Result<Option<HttpRequest>> {
    let mut request_line = String::new();
    let n = read_bounded_line(reader, &mut request_line, MAX_HTTP_HEADER_LINE_BYTES).await?;
    if n == 0 {
        return Ok(None);
    }
    let trimmed = request_line.trim_end_matches(['\r', '\n']);
    let mut parts = trimmed.split_whitespace();
    let Some(method) = parts.next() else {
        bail!("empty HTTP request line");
    };
    let Some(path) = parts.next() else {
        bail!("missing HTTP request path");
    };
    let Some(_version) = parts.next() else {
        bail!("missing HTTP version");
    };

    let mut headers = HashMap::new();
    for _ in 0..MAX_HTTP_HEADERS {
        let mut line = String::new();
        let read = read_bounded_line(reader, &mut line, MAX_HTTP_HEADER_LINE_BYTES).await?;
        if read == 0 {
            bail!("unexpected EOF while reading HTTP headers");
        }
        let line_trimmed = line.trim_end_matches(['\r', '\n']);
        if line_trimmed.is_empty() {
            break;
        }
        let Some((name, value)) = line_trimmed.split_once(':') else {
            bail!("malformed HTTP header");
        };
        headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
    }

    let is_chunked = headers
        .get("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
    let body = if is_chunked {
        read_chunked_body(reader).await?
    } else if let Some(len_str) = headers.get("content-length") {
        let len: usize = len_str
            .parse()
            .with_context(|| format!("invalid Content-Length '{len_str}'"))?;
        if len > MAX_HTTP_BODY_BYTES {
            bail!("HTTP request body exceeds {MAX_HTTP_BODY_BYTES} bytes");
        }
        let mut buf = vec![0u8; len];
        reader.read_exact(&mut buf).await?;
        buf
    } else {
        Vec::new()
    };

    Ok(Some(HttpRequest {
        method: method.to_owned(),
        path: path.to_owned(),
        headers,
        body,
    }))
}

async fn read_bounded_line<R: AsyncBufReadExt + Unpin>(
    reader: &mut R,
    out: &mut String,
    max_bytes: usize,
) -> Result<usize> {
    let mut bytes = Vec::new();
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            break;
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if bytes.len() + take > max_bytes {
                bail!("HTTP line exceeds {max_bytes} bytes");
            }
            bytes.extend_from_slice(&available[..take]);
            reader.consume(take);
            break;
        }
        let take = available.len();
        if bytes.len() + take > max_bytes {
            bail!("HTTP line exceeds {max_bytes} bytes");
        }
        bytes.extend_from_slice(available);
        reader.consume(take);
    }
    let len = bytes.len();
    *out = String::from_utf8(bytes).context("HTTP header line is not valid UTF-8")?;
    Ok(len)
}

async fn read_chunked_body<R: AsyncBufReadExt + AsyncReadExt + Unpin>(
    reader: &mut R,
) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    loop {
        let mut size_line = String::new();
        let read = read_bounded_line(reader, &mut size_line, 1024).await?;
        if read == 0 {
            bail!("unexpected EOF while reading chunk size");
        }
        let size_hex = size_line
            .trim_end_matches(['\r', '\n'])
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        let chunk_size = usize::from_str_radix(size_hex, 16)
            .with_context(|| format!("invalid chunk size '{size_hex}'"))?;
        if chunk_size == 0 {
            // Drain optional trailer headers until blank line.
            loop {
                let mut trailer = String::new();
                let r = read_bounded_line(reader, &mut trailer, MAX_HTTP_HEADER_LINE_BYTES).await?;
                if r == 0 || trailer.trim_end_matches(['\r', '\n']).is_empty() {
                    break;
                }
            }
            break;
        }
        if body.len().saturating_add(chunk_size) > MAX_HTTP_BODY_BYTES {
            bail!("chunked HTTP body exceeds {MAX_HTTP_BODY_BYTES} bytes");
        }
        let start = body.len();
        body.resize(start + chunk_size, 0);
        reader.read_exact(&mut body[start..]).await?;
        let mut crlf = [0u8; 2];
        reader.read_exact(&mut crlf).await?;
    }
    Ok(body)
}

async fn write_http_response<W: AsyncWriteExt + Unpin>(
    writer: &mut W,
    resp: &HttpResponse,
    close: bool,
) -> Result<()> {
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Length: {}\r\nConnection: {}\r\n",
        resp.status_code,
        resp.reason,
        resp.body.len(),
        if close { "close" } else { "keep-alive" }
    );
    if let Some(ct) = resp.content_type {
        head.push_str(&format!("Content-Type: {ct}\r\n"));
    }
    if let Some(session_id) = &resp.session_id {
        head.push_str(&format!("Mcp-Session-Id: {session_id}\r\n"));
    }
    for (k, v) in &resp.extra_headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");

    writer.write_all(head.as_bytes()).await?;
    if !resp.body.is_empty() {
        writer.write_all(&resp.body).await?;
    }
    writer.flush().await?;
    Ok(())
}
