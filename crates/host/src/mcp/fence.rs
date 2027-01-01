use super::router::RecentCall;
use super::*;
use std::collections::{HashMap, HashSet, VecDeque};
use tokio::sync::watch;

const MAX_REVOKED_TOKENS_TRACKED: usize = 2048;

struct ConversationFenceState {
    accepting_turn_calls: bool,
    active_attempt_id: Option<String>,
    in_flight: usize,
    drained_tx: watch::Sender<usize>,
}

impl ConversationFenceState {
    fn new() -> Self {
        let (drained_tx, _) = watch::channel(0);
        Self {
            accepting_turn_calls: false,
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
    /// `active_attempt_id` is `None` (draining/idle), and is revoked when the owner stops.
    Session {
        workspace_id: String,
        conversation_id: String,
        conversation_kind: String,
        session_id: Option<String>,
    },
}

pub(super) struct McpState {
    pub(super) recent_calls: VecDeque<RecentCall>,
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
    pub(super) fn new() -> Self {
        Self {
            recent_calls: VecDeque::new(),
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

#[derive(Debug)]
pub(super) enum AuthFailure {
    Unauthorized(String),
    Fenced(String),
}

pub(super) struct InFlightCallGuard {
    server: Arc<McpServer>,
    conversation_id: String,
    pub(super) context: McpAttemptContext,
    pub(super) attempt_scoped: bool,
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

impl McpServer {
    pub(super) fn revoke_all_tokens(&self) {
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
            conv.accepting_turn_calls = true;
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
    /// reject during idle/drain windows, and are permanently revoked when that execution owner stops.
    pub fn register_session(
        &self,
        workspace_id: impl Into<String>,
        conversation_id: impl Into<String>,
        conversation_kind: impl Into<String>,
        session_id: Option<String>,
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
                    session_id,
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
    /// `active_attempt_id` for `conversation_id`. All session-scoped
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

    pub(crate) fn resume_turn_calls(&self, conversation: &str, owner: &str) -> bool {
        let mut state = self.state.lock().expect("mcp state lock");
        let Some(fence) = state.conversations.get_mut(conversation) else {
            return false;
        };
        if fence.active_attempt_id.as_deref() != Some(owner) || fence.in_flight != 0 {
            return false;
        }
        fence.accepting_turn_calls = true;
        true
    }

    pub(crate) async fn pause_turn_calls(
        &self,
        conversation: &str,
        owner: &str,
        timeout: Duration,
    ) -> bool {
        let mut rx = {
            let mut state = self.state.lock().expect("mcp state lock");
            let Some(fence) = state.conversations.get_mut(conversation) else {
                return false;
            };
            if fence.active_attempt_id.as_deref() != Some(owner) {
                return false;
            }
            fence.accepting_turn_calls = false;
            if fence.in_flight == 0 {
                return true;
            }
            fence.drained_tx.subscribe()
        };
        tokio::time::timeout(timeout, rx.wait_for(|&n| n == 0))
            .await
            .is_ok_and(|r| r.is_ok())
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
        _clean_stop: bool,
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
        if let Some(session_tokens) = state.session_tokens_by_conversation.remove(conversation_id) {
            for token in session_tokens {
                state.tokens.remove(&token);
                state.record_revoked(
                    token,
                    format!(
                        "session for conversation '{conversation_id}' revoked at end of attempt '{attempt_id}'"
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

    pub(super) fn begin_authorized_call(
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
                if !conv.accepting_turn_calls {
                    return Err(AuthFailure::Fenced(
                        "MCP calls require an admitted turn".into(),
                    ));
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
                session_id,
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
                if !conv.accepting_turn_calls {
                    return Err(AuthFailure::Fenced(
                        "MCP calls require an admitted turn".into(),
                    ));
                }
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
                        session_id,
                        attempt_id: active_attempt_id,
                        ..Default::default()
                    },
                    attempt_scoped: false,
                })
            }
        }
    }
}
fn generate_token() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}
