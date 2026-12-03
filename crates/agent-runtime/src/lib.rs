pub mod accounts;
mod antigravity;
pub mod claude;
pub mod codex;
pub mod context;
pub mod layout;
pub mod process;
pub mod scratch;
pub mod scripted;
pub mod usage;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

pub use accounts::{ProfileAccountConfig, ProviderDriver, ScrubbedEnv};
pub use antigravity::AntigravityAdapter;
pub use claude::{ClaudeAdapter, build_claude_settings};
pub use codex::{CodexAdapter, build_codex_sandbox_policy};
pub use context::{
    AgentRoleBindingSpec, AgentRoleSpec, ConversationKindContext, DEFAULT_ROUTING_RULES_MD,
    DiscoveredSkill, LaunchContextInput, LaunchContextMaterializer, MaterializedLaunchContext,
    ProviderRoutingSummary, RoutingDefaults, RoutingOverride,
};
pub use layout::{TaskExecutionLayout, match_native_session};
pub use process::{
    is_process_alive, is_process_group_alive, process_start_time_ms, terminate_process_group,
};
pub use scratch::{
    ScratchTempDir, cleanup_orphaned_scratch_dirs, cleanup_orphaned_scratch_dirs_in_root,
    default_scratch_root, remove_scratch_dir,
};
pub use scripted::{ScriptChunk, ScriptFileWrite, ScriptRequest, ScriptSpec, ScriptedProvider};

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SandboxMode {
    ReadOnly {
        #[serde(default)]
        network_access: bool,
    },
    WorkspaceWrite {
        writable_roots: Vec<PathBuf>,
        #[serde(default)]
        network_access: bool,
    },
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

#[derive(Debug, Clone, PartialEq)]
pub enum ProviderEvent {
    UsageUpdated(usage::ProviderUsage),
    ProcessStarted {
        process_pid: u32,
        process_start_ms: i64,
    },
    Acknowledged {
        native_conversation_id: String,
        native_turn_id: String,
        cwd: PathBuf,
    },
    TextDelta {
        text: String,
    },
    ToolActivity {
        summary: String,
    },
    CommandCompleted {
        command: String,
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

#[derive(Debug, Clone)]
pub struct DispatchTurnRequest {
    pub attempt_id: String,
    pub conversation_id: String,
    pub provider_instance_id: String,
    pub account: ProfileAccountConfig,
    pub cwd: PathBuf,
    pub temp_dir: Option<PathBuf>,
    pub sandbox: SandboxMode,
    pub approval_policy: ApprovalPolicy,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub prompt: String,
    pub launch_context: MaterializedLaunchContext,
    pub resume_session: Option<NativeSessionRecord>,
    pub mcp_servers: Vec<McpServerSpec>,
    pub options_json: String,
    pub ephemeral: bool,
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
