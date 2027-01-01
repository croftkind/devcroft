pub mod accounts;
mod acp;
mod antigravity;
pub mod claude;
pub mod codex;
pub mod context;
pub mod image_codec;
mod opencode;
pub mod process;
mod rpc_session;
#[cfg(any(test, feature = "dev-seed"))]
pub mod scripted;
pub mod usage;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

pub use accounts::{
    DEVCROFT_HOST_ENV_VARS, ProfileAccountConfig, ProviderDriver, ScrubbedEnv,
    expand_ssh_command_for_current_home, expand_tilde_path_for_current_home,
};
pub use acp::{
    MAX_ACP_FRAME_BYTES as ANTIGRAVITY_MAX_ACP_FRAME_BYTES,
    MAX_ACP_FRAME_BYTES as OPENCODE_MAX_ACP_FRAME_BYTES,
};
pub use antigravity::AntigravityAdapter;
pub use claude::ClaudeAdapter;
pub use codex::CodexAdapter;
pub use context::{
    ConversationKindContext, DiscoveredSkill, LaunchContextInput, LaunchContextMaterializer,
    MaterializedLaunchContext, ProviderRoutingSummary,
};
pub use opencode::OpenCodeAdapter;
pub use process::{
    is_process_alive, is_process_group_alive, process_start_time_ms, terminate_process_group,
};
#[cfg(any(test, feature = "dev-seed"))]
pub use scripted::{
    ScriptBackgroundTask, ScriptChunk, ScriptFileWrite, ScriptRequest, ScriptSpec, ScriptedProvider,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderAvailabilityState {
    Authenticated,
    SignedOut,
    MissingBinary,
    UnsupportedMode,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderAvailabilityReport {
    pub state: ProviderAvailabilityState,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderEffortOption {
    pub value: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderModelInfo {
    pub slug: String,
    pub display_name: String,
    pub description: String,
    pub is_default: bool,
    pub default_effort: String,
    pub supported_efforts: Vec<ProviderEffortOption>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeRequestKind {
    Permission,
    Question,
}

impl RuntimeRequestKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Permission => "permission",
            Self::Question => "question",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ApprovalPolicy {
    #[default]
    OnRequest,
    Untrusted,
    Never,
}

impl ApprovalPolicy {
    pub fn as_codex_str(self) -> &'static str {
        match self {
            Self::OnRequest => "on-request",
            Self::Untrusted => "untrusted",
            Self::Never => "never",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerSpec {
    pub name: String,
    #[serde(skip)]
    pub trusted_tools: Vec<String>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub bearer_token_env_var: Option<String>,
    #[serde(default)]
    pub http_headers: BTreeMap<String, String>,
}

impl McpServerSpec {
    pub fn stdio(name: impl Into<String>, command: impl Into<String>, args: Vec<String>) -> Self {
        Self {
            name: name.into(),
            trusted_tools: Vec::new(),
            command: Some(command.into()),
            args,
            env: BTreeMap::new(),
            url: None,
            bearer_token_env_var: None,
            http_headers: BTreeMap::new(),
        }
    }

    pub fn http(name: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            trusted_tools: Vec::new(),
            command: None,
            args: Vec::new(),
            env: BTreeMap::new(),
            url: Some(url.into()),
            bearer_token_env_var: None,
            http_headers: BTreeMap::new(),
        }
    }
}

/// Persisted `native_sessions` record candidate matched by `(conversation_id, provider_instance_id, cwd)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeSessionRecord {
    pub native_session_id: String,
    pub conversation_id: String,
    pub provider_instance_id: String,
    pub cwd: PathBuf,
    pub native_ref: String,
    pub coverage_item_seq: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolCallKind {
    Shell,
    Read,
    Edit,
    Search,
    Mcp,
    Web,
    Subagent,
    Other,
}

impl ToolCallKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Shell => "shell",
            Self::Read => "read",
            Self::Edit => "edit",
            Self::Search => "search",
            Self::Mcp => "mcp",
            Self::Web => "web",
            Self::Subagent => "subagent",
            Self::Other => "other",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolCallStatus {
    Running,
    Completed,
    Failed,
    Cancelled,
}

impl ToolCallStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ProviderEvent {
    BackgroundTaskStarted {
        task_id: String,
        kind: String,
        title: String,
    },
    BackgroundTaskUpdated {
        task_id: String,
        detail: String,
    },
    BackgroundTaskCompleted {
        task_id: String,
        status: String,
        summary: String,
    },
    ProactiveTurnPending {
        trigger_task_id: Option<String>,
        summary: String,
    },
    TurnCompleted {
        final_text: String,
    },
    TurnFailed {
        message: String,
    },
    TurnCancelled,
    SessionClosed,
    SessionStopUnconfirmed {
        process_pid: u32,
        message: String,
    },
    TitleUpdated(String),
    UsageUpdated(usage::ProviderUsage),
    ProcessStarted {
        process_pid: u32,
        process_start_ms: i64,
    },
    Acknowledged {
        /// True only for the turn that starts a native session and receives any
        /// supplied conversation handoff, including after a failed resume.
        fresh_session: bool,
        native_conversation_id: String,
        native_turn_id: String,
        cwd: PathBuf,
    },
    ThoughtDelta {
        text: String,
    },
    TextDelta {
        text: String,
    },
    ToolCallStarted {
        tool_call_id: String,
        kind: ToolCallKind,
        title: String,
        target: String,
    },
    ToolCallUpdated {
        tool_call_id: String,
        title: Option<String>,
        target: Option<String>,
        detail: Option<String>,
    },
    ToolCallFinished {
        tool_call_id: String,
        status: ToolCallStatus,
        exit_code: Option<i64>,
        output: String,
    },
    RuntimeRequest {
        native_request_id: String,
        kind: RuntimeRequestKind,
        title: String,
        detail: String,
        options: Vec<String>,
        metadata_json: String,
    },
    Completed {
        final_text: String,
    },
    Failed {
        message: String,
    },
    Cancelled,
    /// Emitted instead of `Completed`/`Cancelled`/`Failed` whenever the provider process group
    /// could not be confirmed dead and reaped, signaling the host to mark the attempt `uncertain`
    /// and retain repository write locks until resolved.
    StopUnconfirmed {
        process_pid: u32,
        message: String,
    },
}

#[derive(Clone)]
pub struct PromptAttachment {
    pub path: PathBuf,
    pub name: String,
    pub mime_type: String,
    bytes: std::sync::Arc<[u8]>,
}

impl std::fmt::Debug for PromptAttachment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PromptAttachment")
            .field("name", &self.name)
            .field("size", &self.bytes.len())
            .finish_non_exhaustive()
    }
}

impl PromptAttachment {
    pub fn new(path: PathBuf, name: String, mime_type: String, bytes: Vec<u8>) -> Self {
        Self {
            path,
            name,
            mime_type,
            bytes: bytes.into(),
        }
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn is_image(&self) -> bool {
        let mime = self.mime_type.trim().to_ascii_lowercase();
        if mime.starts_with("image/") || crate::image_codec::looks_like_image(&self.bytes) {
            return true;
        }
        let lower = self.name.to_ascii_lowercase();
        lower.ends_with(".png")
            || lower.ends_with(".jpg")
            || lower.ends_with(".jpeg")
            || lower.ends_with(".gif")
            || lower.ends_with(".webp")
    }

    pub fn read_utf8_text(&self, max_bytes: usize) -> Option<String> {
        if self.is_image() {
            return None;
        }
        let bytes = self.bytes();
        let truncated = bytes.len() > max_bytes;
        let slice = if truncated {
            &bytes[..max_bytes]
        } else {
            bytes
        };
        let text = match std::str::from_utf8(slice) {
            Ok(s) => s,
            Err(err) if truncated && err.error_len().is_none() => {
                // Multibyte UTF-8 character straddled `max_bytes`; keep the valid prefix.
                std::str::from_utf8(&slice[..err.valid_up_to()]).ok()?
            }
            Err(_) => return None,
        };
        if text.contains('\0') {
            return None;
        }
        if truncated {
            Some(format!("{text}\n[... truncated at {max_bytes} bytes]"))
        } else {
            Some(text.to_owned())
        }
    }
}

pub fn format_non_image_attachments_for_prompt(
    prompt: &str,
    attachments: &[PromptAttachment],
) -> String {
    let mut out = prompt.to_owned();
    for att in attachments.iter().filter(|a| !a.is_image()) {
        if let Some(content) = att.read_utf8_text(64 * 1024) {
            out.push_str(&format!(
                "\n\n<attached_file name=\"{}\" path=\"{}\">\n{}\n</attached_file>",
                att.name,
                att.path.display(),
                content
            ));
        } else {
            out.push_str(&format!(
                "\n\n[Attached binary file: {} ({}) at {}]",
                att.name,
                att.mime_type,
                att.path.display()
            ));
        }
    }
    out
}

#[derive(Debug, Clone)]
pub struct DispatchTurnRequest {
    pub attempt_id: String,
    pub conversation_id: String,
    pub provider_instance_id: String,
    pub account: ProfileAccountConfig,
    pub cwd: PathBuf,
    pub approval_policy: ApprovalPolicy,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub prompt: String,
    pub attachments: Vec<PromptAttachment>,
    pub launch_context: MaterializedLaunchContext,
    pub resume_session: Option<NativeSessionRecord>,
    pub mcp_servers: Vec<McpServerSpec>,
    pub options_json: String,
    pub ephemeral: bool,
}

/// Selects the latest matching `native_sessions` record for `(conversation_id, provider_instance_id, cwd)`.
pub fn match_native_session<'a>(
    candidates: &'a [NativeSessionRecord],
    conversation_id: &str,
    provider_instance_id: &str,
    target_cwd: &Path,
) -> Option<&'a NativeSessionRecord> {
    let target_canonical = canonical_or_normalized(target_cwd);
    candidates.iter().rev().find(|session| {
        session.conversation_id == conversation_id
            && session.provider_instance_id == provider_instance_id
            && !session.native_ref.trim().is_empty()
            && canonical_or_normalized(&session.cwd) == target_canonical
    })
}

/// Launch instructions must be session-stable. Supply mutable repository scope
/// only in SendTurnRequest, replacing it on each new user turn.
#[derive(Debug, Clone)]
pub struct StartSessionRequest {
    pub owner_attempt_id: String,
    pub conversation_id: String,
    pub provider_instance_id: String,
    pub account: ProfileAccountConfig,
    pub cwd: PathBuf,
    pub approval_policy: ApprovalPolicy,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub launch_context: MaterializedLaunchContext,
    pub resume_session: Option<NativeSessionRecord>,
    pub mcp_servers: Vec<McpServerSpec>,
    pub options_json: String,
}

#[derive(Debug, Clone, Default)]
pub struct SendTurnRequest {
    pub request_id: String,
    pub prompt: String,
    pub attachments: Vec<PromptAttachment>,
    pub turn_scope_refresh_md: Option<String>,
    pub options_json: String,
}

impl StartSessionRequest {
    fn dispatch(&self, turn: SendTurnRequest) -> DispatchTurnRequest {
        DispatchTurnRequest {
            attempt_id: self.owner_attempt_id.clone(),
            prompt: turn.prompt,
            attachments: turn.attachments,
            ephemeral: false,
            options_json: if turn.options_json.is_empty() {
                self.options_json.clone()
            } else {
                turn.options_json
            },
            conversation_id: self.conversation_id.clone(),
            provider_instance_id: self.provider_instance_id.clone(),
            account: self.account.clone(),
            cwd: self.cwd.clone(),
            model: self.model.clone(),
            effort: self.effort.clone(),
            launch_context: self.launch_context.clone(),
            resume_session: self.resume_session.clone(),
            mcp_servers: self.mcp_servers.clone(),
            approval_policy: self.approval_policy,
        }
    }
}

pub trait ProviderSession: Send + Sync {
    fn start_session(
        &self,
        request: StartSessionRequest,
        events: mpsc::UnboundedSender<ProviderEvent>,
    ) -> Result<ProviderSessionHandle>;
}

enum SessionCommand {
    Send(SendTurnRequest),
    Cancel,
    Stop(String),
    Answer(String, String, String),
    AdmitProactiveTurn,
    DenyProactiveTurn,
    Shutdown(bool),
}

pub struct ProviderSessionHandle {
    tx: mpsc::UnboundedSender<SessionCommand>,
    pid: Option<u32>,
}

impl ProviderSessionHandle {
    fn channel(pid: Option<u32>) -> (Self, mpsc::UnboundedReceiver<SessionCommand>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (Self { tx, pid }, rx)
    }
    fn send(&self, cmd: SessionCommand) -> Result<()> {
        self.tx
            .send(cmd)
            .map_err(|_| anyhow::anyhow!("session closed"))
    }
    pub fn send_turn(&self, req: SendTurnRequest) -> Result<()> {
        self.send(SessionCommand::Send(req))
    }
    pub fn cancel_turn(&self) -> Result<()> {
        self.send(SessionCommand::Cancel)
    }
    pub fn stop_task(&self, id: &str) -> Result<()> {
        self.send(SessionCommand::Stop(id.into()))
    }
    pub fn answer_request(&self, id: &str, decision: &str, answer_json: &str) -> Result<()> {
        self.send(SessionCommand::Answer(
            id.into(),
            decision.into(),
            answer_json.into(),
        ))
    }
    pub fn admit_proactive_turn(&self) -> Result<()> {
        self.send(SessionCommand::AdmitProactiveTurn)
    }
    pub fn deny_proactive_turn(&self) -> Result<()> {
        self.send(SessionCommand::DenyProactiveTurn)
    }
    pub fn shutdown(&self, force: bool) -> Result<()> {
        self.send(SessionCommand::Shutdown(force))
    }
    pub fn process_pid(&self) -> Option<u32> {
        self.pid
    }
}

pub trait ProviderTurnHandle: Send + Sync {
    fn cancel(&self) -> Result<()>;

    fn force_kill(&self) -> Result<()> {
        self.cancel()
    }

    fn answer_request(
        &self,
        native_request_id: &str,
        decision: &str,
        answer_json: &str,
    ) -> Result<()>;

    fn process_pid(&self) -> Option<u32> {
        None
    }
}

pub trait ProviderAdapter: Send + Sync {
    fn driver(&self) -> ProviderDriver;

    fn dispatch_turn(
        &self,
        req: DispatchTurnRequest,
        events: mpsc::UnboundedSender<ProviderEvent>,
    ) -> Result<Box<dyn ProviderTurnHandle>>;
}

pub(crate) fn canonical_or_normalized(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_utf8_text_preserves_valid_prefix_when_multibyte_char_crosses_limit() {
        let dir = tempfile::tempdir().unwrap();
        let utf8_file = dir.path().join("boundary.txt");
        let mut content = "a".repeat(65_535);
        content.push('é');
        content.push_str(" trailing text");
        std::fs::write(&utf8_file, content.as_bytes()).unwrap();

        let att = PromptAttachment {
            bytes: std::fs::read(&utf8_file).unwrap().into(),
            path: utf8_file,
            name: "boundary.txt".to_owned(),
            mime_type: "text/plain".to_owned(),
        };
        let text = att
            .read_utf8_text(64 * 1024)
            .expect("multibyte boundary truncation must preserve valid UTF-8 prefix");
        assert!(text.starts_with(&"a".repeat(65_535)));
        assert!(text.ends_with("\n[... truncated at 65536 bytes]"));

        // Actual invalid UTF-8 bytes are still rejected as binary.
        let bin_file = dir.path().join("binary.bin");
        std::fs::write(&bin_file, [0xff, 0xfe, 0x00, 0x41]).unwrap();
        let bin_att = PromptAttachment {
            bytes: std::fs::read(&bin_file).unwrap().into(),
            path: bin_file,
            name: "binary.bin".to_owned(),
            mime_type: "application/octet-stream".to_owned(),
        };
        assert!(bin_att.read_utf8_text(64 * 1024).is_none());
    }
}

mod binary;
pub use binary::find_binary;
pub mod redaction;
mod transport;
mod turn_handle;

#[derive(Serialize, Deserialize)]
struct NativeRef {
    id: String,
    reuse_key: String,
}
fn encode_native_ref(id: &str, reuse_key: &str) -> String {
    serde_json::to_string(&NativeRef {
        id: id.into(),
        reuse_key: reuse_key.into(),
    })
    .expect("native session reference")
}
fn parse_resumable_session_id(raw: &str, key: &str) -> Option<String> {
    let session: NativeRef = serde_json::from_str(raw).ok()?;
    (session.reuse_key == key && !session.id.trim().is_empty())
        .then(|| session.id.trim().to_owned())
}
