use std::{
    env,
    future::Future,
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use devcroft_next_client::{HostClient, Paths};
use devcroft_next_protocol::v1::GetUsageSummaryRequest;
use devcroft_next_protocol::{
    HostInfo,
    v1::{
        AgentRole, AgentRoleBinding, AnswerRequestRequest, ArtifactRecord, AttemptRecord,
        AttemptStatus, CancelAttemptRequest, CloseTerminalRequest, ConversationKind,
        ConversationSnapshot, ConversationSummary, CreateConversationRequest, CreateEntryRequest,
        DataDirectoryInfo, DelegateChildRequest, DelegationRecord, DelegationStatus,
        DeleteEntryRequest, DeleteGeneralChatRequest, DeleteProfileRequest, EnqueueWorkRequest,
        EventEnvelope, FileEntry, FileScope, FileSearchMatch, GetArtifactAssetRequest,
        GetArtifactRequest, GetConversationRequest, GetDataDirectoryRequest,
        GetGitHubAccountRequest, ListArtifactRevisionsRequest, ListArtifactsRequest,
        ListConversationsRequest, ListFilesRequest, ListProfilesRequest, ListProviderModelsRequest,
        ListProviderModelsResponse, ListTerminalsRequest, OpenGitHubLoginRequest,
        OpenProviderLoginRequest, OpenTerminalRequest, Profile, ProviderAvailability,
        ProviderEffortOption, ProviderInstance, ProviderInstanceInput, ProviderKind,
        ProviderModelInfo, ReadFileRequest, RenameConversationRequest, RenameEntryRequest,
        ResolveUncertainAttemptRequest, RetryAttemptRequest, RuntimeRequestKind,
        RuntimeRequestRecord, RuntimeRequestStatus, SaveFileRequest, SearchFilesRequest,
        SetDataDirectoryRequest, StartReviewRequest, StopBackgroundWorkRequest,
        SubscribeEventsRequest, TerminalInfo, TerminalScope, TimelineItem, UpsertProfileRequest,
        WorkRequestRecord, WorkRequestSource, WorkRequestStatus, WorkspaceFileRef,
    },
};
use nsh_core::prelude::*;
use tokio_stream::StreamExt;

use devcroft_next_protocol::v1::{
    AddPullRequestRequest, CreatePullRequestRequest, DeletePrWatchRuleRequest,
    DiscardPrDraftCommentRequest, DiscoverOpenPullRequestsRequest, DiscoveredPullRequest,
    GetPullRequestDiffRequest, GetPullRequestRequest, InboxItem, InboxPageCursor,
    ListAgentSessionsRequest, ListInboxRequest, ListPrDraftCommentsRequest,
    ListPrWatchRulesRequest, ListPullRequestCommentsRequest, ListPullRequestsRequest,
    MarkInboxReadRequest, MaterializePrCheckoutRequest, MergePullRequestRequest, PrDiffFile,
    PrDraftCommentRecord, PrGitHubComment, PrWatchRuleRecord, PullRequestRecord,
    ReplyToPrCommentRequest, RerunPrChecksRequest, SetPrThreadResolvedRequest,
    SetPullRequestWatchedRequest, SubmitPrReviewRequest, SubscribeInboxRequest,
    SyncPrWatchRulesRequest, SyncPullRequestsRequest, UpsertPrDraftCommentRequest,
    UpsertPrWatchRuleRequest,
};

struct CachedHostClient<C = HostClient> {
    socket: PathBuf,
    client: C,
    generation: u64,
}

struct HostClientCache<C = HostClient> {
    next_generation: u64,
    current: Option<CachedHostClient<C>>,
}

impl<C> Default for HostClientCache<C> {
    fn default() -> Self {
        Self {
            next_generation: 0,
            current: None,
        }
    }
}

impl<C: Clone> HostClientCache<C> {
    fn get(&self, socket: &Path) -> Option<(C, u64)> {
        self.current
            .as_ref()
            .filter(|cached| cached.socket == socket)
            .map(|cached| (cached.client.clone(), cached.generation))
    }

    fn store(&mut self, socket: PathBuf, client: C) -> u64 {
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        let generation = self.next_generation;
        self.current = Some(CachedHostClient {
            socket,
            client,
            generation,
        });
        generation
    }

    fn invalidate(&mut self) {
        self.current = None;
    }

    fn invalidate_if_generation(&mut self, generation: u64) {
        if self
            .current
            .as_ref()
            .is_some_and(|cached| cached.generation == generation)
        {
            self.current = None;
        }
    }
}

static SHARED_HOST_CLIENT: OnceLock<tokio::sync::Mutex<HostClientCache>> = OnceLock::new();

fn shared_client_slot() -> &'static tokio::sync::Mutex<HostClientCache> {
    SHARED_HOST_CLIENT.get_or_init(|| tokio::sync::Mutex::new(HostClientCache::default()))
}

pub async fn invalidate_cached_client() {
    shared_client_slot().lock().await.invalidate();
}

pub async fn invalidate_cached_client_if_generation(generation: u64) {
    shared_client_slot()
        .lock()
        .await
        .invalidate_if_generation(generation);
}

fn is_transport_error(err: &str) -> bool {
    err.contains("transport error")
        || err.contains("broken pipe")
        || err.contains("connection reset")
        || err.contains("h2 protocol error")
        || err.contains("channel closed")
        || err.contains("Unavailable")
}

pub async fn connect_client_async() -> Result<(HostClient, HostInfo), String> {
    let paths = Paths::from_environment().map_err(|error| format!("{error:#}"))?;
    let (client, info) = devcroft_next_client::connect_or_start_async(&paths)
        .await
        .map_err(|error| format!("{error:#}"))?;
    shared_client_slot()
        .lock()
        .await
        .store(paths.socket, client.clone());
    Ok((client, info))
}

pub async fn connect_existing_async() -> Result<Option<HostClient>, String> {
    let paths = Paths::from_environment().map_err(|error| format!("{error:#}"))?;
    let mut slot = shared_client_slot().lock().await;
    if let Some((client, _)) = slot.get(&paths.socket) {
        return Ok(Some(client));
    }
    let client = HostClient::connect_existing(&paths)
        .await
        .map_err(|error| format!("{error:#}"))?;
    if let Some(client) = &client {
        client.hello().await.map_err(|error| format!("{error:#}"))?;
        slot.store(paths.socket, client.clone());
    }
    Ok(client)
}

pub async fn client_with_generation_async() -> Result<(HostClient, u64), String> {
    let paths = Paths::from_environment().map_err(|error| format!("{error:#}"))?;
    let mut slot = shared_client_slot().lock().await;
    if let Some(cached) = slot.get(&paths.socket) {
        return Ok(cached);
    }
    let (client, _) = devcroft_next_client::connect_or_start_async(&paths)
        .await
        .map_err(|error| format!("{error:#}"))?;
    let generation = slot.store(paths.socket, client.clone());
    Ok((client, generation))
}

#[allow(dead_code)]
pub async fn client_async() -> Result<HostClient, String> {
    let (client, _) = client_with_generation_async().await?;
    Ok(client)
}

pub async fn call_host<T, F>(
    request: impl FnOnce(HostClient) -> F + Send + 'static,
) -> Result<T, String>
where
    T: Send + 'static,
    F: Future<Output = Result<T, String>> + Send + 'static,
{
    background(async move {
        let (client, generation) = client_with_generation_async().await?;
        let result = request(client).await;
        if let Err(ref err) = result
            && is_transport_error(err)
        {
            invalidate_cached_client_if_generation(generation).await;
        }
        result
    })
    .await
    .map_err(|error| format!("host worker: {error}"))?
}

#[derive(JsObject)]
pub struct ConnectionDto {
    pub host_id: String,
    pub channel: String,
    pub protocol_major: u32,
    pub checkout_strategy: String,
    pub data_dir: String,
    pub data_dir_overridden_by_env: bool,
    pub host_update_available: bool,
    pub dev_mode: bool,
    pub host_log_path: String,
}

#[derive(JsObject)]
pub struct DataDirectoryInfoDto {
    pub active_dir: String,
    pub saved_dir: String,
    pub default_dir: String,
    pub overridden_by_env: bool,
    pub restart_required: bool,
}

#[derive(JsObject)]
pub struct EnvironmentInfoDto {
    pub git_user_name: String,
    pub git_user_email: String,
    pub codex_available: bool,
    pub claude_available: bool,
    pub antigravity_available: bool,
    pub default_codex_home: String,
    pub default_claude_dir: String,
    pub default_gh_config_dir: String,
}

#[derive(JsObject)]
pub struct AgentRoleDto {
    pub name: String,
    pub description: String,
}

#[derive(JsObject)]
pub struct AgentRoleBindingDto {
    pub role: String,
    pub model: String,
    pub effort: String,
}

#[derive(JsObject)]
pub struct ProviderInstanceDto {
    pub provider_instance_id: String,
    pub profile_id: String,
    pub provider: String,
    pub display_name: String,
    pub default_model: String,
    pub default_effort: String,
    pub config_json: String,
    pub role_bindings: Vec<AgentRoleBindingDto>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(JsObject)]
pub struct ProviderUsageEntryDto {
    pub provider_instance_id: String,
    pub status: String,
    pub summary_json: String,
    pub updated_at_ms: i64,
}

#[derive(JsObject)]
pub struct ProviderInstanceInputDto {
    pub provider_instance_id: String,
    pub provider: String,
    pub display_name: String,
    pub default_model: String,
    pub default_effort: String,
    pub config_json: String,
    pub role_bindings: Vec<AgentRoleBindingDto>,
}

#[derive(JsObject)]
pub struct ProviderEffortOptionDto {
    pub value: String,
    pub description: String,
}

#[derive(JsObject)]
pub struct ProviderModelInfoDto {
    pub slug: String,
    pub display_name: String,
    pub description: String,
    pub is_default: bool,
    pub default_effort: String,
    pub supported_efforts: Vec<ProviderEffortOptionDto>,
}

#[derive(JsObject)]
pub struct ProviderModelsResultDto {
    pub provider: String,
    pub models: Vec<ProviderModelInfoDto>,
    pub live: bool,
    pub note: String,
    pub availability: String,
    pub availability_detail: String,
}

#[derive(JsObject)]
pub struct ProfileDto {
    pub profile_id: String,
    pub name: String,
    pub gh_config_dir: String,
    pub use_managed_github_config: bool,
    pub github_host: String,
    pub git_author_name: String,
    pub git_author_email: String,
    pub ssh_command: String,
    pub git_signing_format: String,
    pub git_signing_key: String,
    pub mcp_servers_json: String,
    pub instructions_md: String,
    pub skills_dir: String,
    pub agent_roles: Vec<AgentRoleDto>,
    pub routing_rules_md: String,
    pub provider_instances: Vec<ProviderInstanceDto>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(JsObject)]
pub struct ConversationSummaryDto {
    pub conversation_id: String,
    pub workspace_id: String,
    pub profile_id: String,
    pub session_id: String,
    pub parent_conversation_id: String,
    pub pull_request_id: String,
    pub kind: String,
    pub title: String,
    pub provider_instance_id: String,
    pub pinned_refs_json: String,
    pub active_background_task_count: i32,
    pub active_attempt_status: String,
    pub queued_count: i32,
    pub pending_request_count: i32,
    pub blocked: bool,
    pub revision: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(JsObject)]
pub struct TimelineItemDto {
    pub item_id: String,
    pub conversation_id: String,
    pub item_seq: i64,
    pub role: String,
    pub kind: String,
    pub content: String,
    pub anchors_json: String,
    pub attempt_id: String,
    pub metadata_json: String,
    pub created_at_ms: i64,
}

#[derive(JsObject)]
pub struct WorkRequestDto {
    pub owner_attempt_id: String,
    pub request_id: String,
    pub command_id: String,
    pub conversation_id: String,
    pub source_kind: String,
    pub provider_instance_id: String,
    pub model: String,
    pub effort: String,
    pub options_json: String,
    pub target_repos: Vec<String>,
    pub anchors_json: String,
    pub prompt: String,
    pub wake_depth: i32,
    pub status: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(JsObject)]
pub struct AttemptDto {
    pub attempt_id: String,
    pub request_id: String,
    pub attempt_no: i32,
    pub status: String,
    pub cwd: String,
    pub locked_repos: Vec<String>,
    pub process_pid: i64,
    pub process_start_ms: i64,
    pub native_conversation_id: String,
    pub native_turn_id: String,
    pub summary: String,
    pub error_message: String,
    pub created_at_ms: i64,
    pub acknowledged_at_ms: i64,
    pub completed_at_ms: i64,
    pub usage_json: Option<String>,
}

#[derive(JsObject)]
pub struct DelegationDto {
    pub delegation_id: String,
    pub session_id: String,
    pub parent_conversation_id: String,
    pub parent_attempt_id: String,
    pub child_conversation_id: String,
    pub child_request_id: String,
    pub batch_id: String,
    pub wake_parent: bool,
    pub status: String,
    pub result_summary: String,
    pub created_at_ms: i64,
    pub settled_at_ms: i64,
}

#[derive(JsObject)]
pub struct RuntimeRequestDto {
    pub runtime_request_id: String,
    pub attempt_id: String,
    pub conversation_id: String,
    pub native_request_id: String,
    pub kind: String,
    pub status: String,
    pub title: String,
    pub detail: String,
    pub options: Vec<String>,
    pub decision: String,
    pub answer_json: String,
    pub created_at_ms: i64,
    pub resolved_at_ms: i64,
}

#[derive(JsObject)]
pub struct ArtifactPublicationDto {
    pub artifact_id: String,
    pub rev: i32,
    pub title: String,
    pub mime_type: String,
    pub summary: String,
    pub created_at_ms: i64,
}

#[derive(JsObject)]
pub struct BackgroundTaskDto {
    pub task_id: String,
    pub kind: String,
    pub title: String,
    pub status: String,
    pub detail: String,
    pub started_at_ms: i64,
}

#[derive(JsObject)]
pub struct ConversationSnapshotDto {
    pub background_tasks: Vec<BackgroundTaskDto>,
    pub summary: ConversationSummaryDto,
    pub high_water_seq: i64,
    pub items: Vec<TimelineItemDto>,
    pub work_requests: Vec<WorkRequestDto>,
    pub attempts: Vec<AttemptDto>,
    pub pending_requests: Vec<RuntimeRequestDto>,
    pub pending_child_request_ids: Vec<String>,
    pub delegations: Vec<DelegationDto>,
    pub artifact_publications: Vec<ArtifactPublicationDto>,
}

#[derive(JsObject)]
pub struct EnqueueWorkResultDto {
    pub work_request: Option<WorkRequestDto>,
    pub attempt: Option<AttemptDto>,
    pub user_item: Option<TimelineItemDto>,
    pub conversation_revision: i64,
    pub deduplicated: bool,
}

#[derive(JsObject)]
pub struct CancelAttemptResultDto {
    pub attempt: Option<AttemptDto>,
    pub deduplicated: bool,
}

#[derive(JsObject)]
pub struct RetryAttemptResultDto {
    pub work_request: Option<WorkRequestDto>,
    pub attempt: Option<AttemptDto>,
    pub deduplicated: bool,
}

#[derive(JsObject)]
pub struct ResolveUncertainResultDto {
    pub attempt: Option<AttemptDto>,
    pub released_repos: Vec<String>,
    pub deduplicated: bool,
}

#[derive(JsObject)]
pub struct DelegateChildResultDto {
    pub conversation: Option<ConversationSnapshotDto>,
    pub work_request: Option<WorkRequestDto>,
    pub delegation: Option<DelegationDto>,
    pub deduplicated: bool,
}

#[derive(JsObject)]
pub struct StartReviewResultDto {
    pub conversation: Option<ConversationSnapshotDto>,
    pub work_request: Option<WorkRequestDto>,
    pub deduplicated: bool,
}

#[derive(JsObject)]
pub struct EventEnvelopeDto {
    pub seq: i64,
    pub scope: String,
    pub kind: String,
    pub payload_json: String,
    pub resnapshot_required: bool,
}

#[derive(JsObject)]
pub struct FileEntryDto {
    pub rel_path: String,
    pub is_dir: bool,
    pub size_bytes: i64,
}

#[derive(JsObject)]
pub struct ListFilesResultDto {
    pub entries: Vec<FileEntryDto>,
    pub truncated: bool,
    pub read_only: bool,
    pub locked_by_attempt_id: String,
    pub locked_by_conversation_id: String,
}

#[derive(JsObject)]
pub struct FileSearchMatchDto {
    pub workspace_repo_id: String,
    pub repo_name: String,
    pub rel_path: String,
    pub line_number: i32,
    pub line_text: String,
}

#[derive(JsObject)]
pub struct SearchFilesResultDto {
    pub matches: Vec<FileSearchMatchDto>,
    pub truncated: bool,
}

#[derive(JsObject)]
pub struct CreateEntryResultDto {
    pub rel_path: String,
    pub is_dir: bool,
}

#[derive(JsObject)]
pub struct RenameEntryResultDto {
    pub rel_path: String,
}

#[derive(JsObject)]
pub struct DeleteEntryResultDto {
    pub rel_path: String,
    pub deleted: bool,
}

#[derive(JsObject)]
pub struct ReadFileResultDto {
    pub rel_path: String,
    pub content: String,
    pub content_sha256: String,
    pub read_only: bool,
    pub locked_by_attempt_id: String,
    pub locked_by_conversation_id: String,
}

#[derive(JsObject)]
pub struct SaveFileResultDto {
    pub rel_path: String,
    pub content_sha256: String,
    pub deduplicated: bool,
}

#[derive(JsObject)]
pub struct ArtifactSummaryDto {
    pub artifact_id: String,
    pub title: String,
    pub mime_type: String,
    pub latest_rev: i32,
    pub updated_at_ms: i64,
    pub created_by_conversation_id: String,
    pub archived: bool,
}

impl From<ArtifactRecord> for ArtifactSummaryDto {
    fn from(artifact: ArtifactRecord) -> Self {
        Self {
            artifact_id: artifact.artifact_id,
            title: artifact.title,
            mime_type: artifact.mime_type,
            latest_rev: artifact.latest_rev,
            updated_at_ms: artifact.updated_at_ms,
            created_by_conversation_id: artifact.created_by_conversation_id,
            archived: artifact.archived_at_ms.is_some(),
        }
    }
}

#[derive(JsObject)]
pub struct ArtifactBodyDto {
    pub artifact: ArtifactSummaryDto,
    pub rev: i32,
    pub content: String,
    pub asset_paths: Vec<String>,
}

#[derive(JsObject)]
pub struct ArtifactPreviewAssetDto {
    pub path: String,
    pub mime_type: String,
    pub content_base64: String,
}

#[derive(JsObject)]
pub struct ArtifactRevisionDto {
    pub rev: i32,
    pub summary: String,
    pub created_at_ms: i64,
    pub author_kind: String,
}

#[derive(JsObject)]
pub struct PullRequestDto {
    pub pull_request_id: String,
    pub workspace_id: String,
    pub workspace_repo_id: String,
    pub pr_number: i64,
    pub title: String,
    pub author: String,
    pub state: String,
    pub base_ref: String,
    pub head_ref: String,
    pub base_oid: String,
    pub head_oid: String,
    pub watched: bool,
    pub session_id: String,
    pub task_ids: Vec<String>,
    pub checks_json: String,
    pub synced_at_ms: i64,
    pub url: String,
    pub refresh_error: String,
    pub body: String,
    pub is_draft: bool,
    pub review_decision: String,
    pub participating: bool,
    pub authored_by_me: bool,
    pub review_requested: bool,
    pub labels: Vec<String>,
    pub additions: i64,
    pub deletions: i64,
    pub unresolved_threads: i64,
    pub repo_name: String,
    pub updated_at_ms: i64,
}

impl From<PullRequestRecord> for PullRequestDto {
    fn from(pr: PullRequestRecord) -> Self {
        Self {
            pull_request_id: pr.pull_request_id,
            workspace_id: pr.workspace_id,
            workspace_repo_id: pr.workspace_repo_id,
            pr_number: pr.pr_number,
            title: pr.title,
            author: pr.author,
            state: pr.state,
            base_ref: pr.base_ref,
            head_ref: pr.head_ref,
            base_oid: pr.base_oid,
            head_oid: pr.head_oid,
            watched: pr.watched,
            session_id: pr.session_id,
            task_ids: pr.task_ids,
            checks_json: pr.checks_json,
            synced_at_ms: pr.synced_at_ms,
            url: pr.url,
            refresh_error: pr.refresh_error,
            body: pr.body,
            is_draft: pr.is_draft,
            review_decision: pr.review_decision,
            participating: pr.participating,
            authored_by_me: pr.authored_by_me,
            review_requested: pr.review_requested,
            labels: pr.labels,
            additions: pr.additions,
            deletions: pr.deletions,
            unresolved_threads: pr.unresolved_threads,
            repo_name: pr.repo_name,
            updated_at_ms: pr.updated_at_ms,
        }
    }
}

#[derive(JsObject)]
pub struct DiscoveredPullRequestDto {
    pub workspace_repo_id: String,
    pub repo_name: String,
    pub pr_number: i64,
    pub title: String,
    pub author: String,
    pub url: String,
    pub is_draft: bool,
    pub review_requested: bool,
    pub labels: Vec<String>,
    pub already_tracked: bool,
    pub already_watched: bool,
    pub pull_request_id: String,
}

impl From<DiscoveredPullRequest> for DiscoveredPullRequestDto {
    fn from(pr: DiscoveredPullRequest) -> Self {
        Self {
            workspace_repo_id: pr.workspace_repo_id,
            repo_name: pr.repo_name,
            pr_number: pr.pr_number,
            title: pr.title,
            author: pr.author,
            url: pr.url,
            is_draft: pr.is_draft,
            review_requested: pr.review_requested,
            labels: pr.labels,
            already_tracked: pr.already_tracked,
            already_watched: pr.already_watched,
            pull_request_id: pr.pull_request_id,
        }
    }
}

#[derive(JsObject)]
pub struct DiscoverOpenPullRequestsDto {
    pub pull_requests: Vec<DiscoveredPullRequestDto>,
    pub viewer_login: String,
}

#[derive(JsObject)]
pub struct PrWatchRuleDto {
    pub rule_id: String,
    pub workspace_id: String,
    pub rule_kind: String,
    pub workspace_repo_id: String,
    pub match_value: String,
    pub auto_watch: bool,
    pub include_drafts: bool,
    pub enabled: bool,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl From<PrWatchRuleRecord> for PrWatchRuleDto {
    fn from(rule: PrWatchRuleRecord) -> Self {
        Self {
            rule_id: rule.rule_id,
            workspace_id: rule.workspace_id,
            rule_kind: rule.rule_kind,
            workspace_repo_id: rule.workspace_repo_id,
            match_value: rule.match_value,
            auto_watch: rule.auto_watch,
            include_drafts: rule.include_drafts,
            enabled: rule.enabled,
            created_at_ms: rule.created_at_ms,
            updated_at_ms: rule.updated_at_ms,
        }
    }
}

#[derive(JsObject)]
pub struct SyncPrWatchRulesDto {
    pub pull_requests: Vec<PullRequestDto>,
    pub added_count: i32,
    pub watched_count: i32,
}

#[derive(JsObject)]
pub struct PrDiffFileDto {
    pub path: String,
    pub old_path: String,
    pub status: String,
    pub additions: i32,
    pub deletions: i32,
    pub patch: String,
}

impl From<PrDiffFile> for PrDiffFileDto {
    fn from(file: PrDiffFile) -> Self {
        Self {
            path: file.path,
            old_path: file.old_path,
            status: file.status,
            additions: file.additions,
            deletions: file.deletions,
            patch: file.patch,
        }
    }
}

#[derive(JsObject)]
pub struct PullRequestDiffDto {
    pub pull_request_id: String,
    pub base_oid: String,
    pub head_oid: String,
    pub diff_text: String,
    pub files: Vec<PrDiffFileDto>,
}

#[derive(JsObject)]
pub struct PrGitHubCommentDto {
    pub comment_id: String,
    pub review_id: String,
    pub thread_id: String,
    pub author: String,
    pub kind: String,
    pub state: String,
    pub file_path: String,
    pub line: i32,
    pub side: String,
    pub body: String,
    pub created_at_ms: i64,
    pub url: String,
    pub outdated: bool,
    pub resolved: bool,
}

impl From<PrGitHubComment> for PrGitHubCommentDto {
    fn from(comment: PrGitHubComment) -> Self {
        Self {
            comment_id: comment.comment_id,
            review_id: comment.review_id,
            thread_id: comment.thread_id,
            author: comment.author,
            kind: comment.kind,
            state: comment.state,
            file_path: comment.file_path,
            line: comment.line,
            side: comment.side,
            body: comment.body,
            created_at_ms: comment.created_at_ms,
            url: comment.url,
            outdated: comment.outdated,
            resolved: comment.resolved,
        }
    }
}

#[derive(JsObject)]
pub struct PrDraftCommentDto {
    pub draft_id: String,
    pub pull_request_id: String,
    pub author_kind: String,
    pub head_oid: String,
    pub file_path: String,
    pub line_start: i32,
    pub line_end: i32,
    pub side: String,
    pub body: String,
    pub status: String,
    pub created_at_ms: i64,
    pub submit_command_id: String,
    pub github_comment_id: String,
    pub github_review_id: String,
    pub submit_error: String,
    pub updated_at_ms: i64,
}

impl From<PrDraftCommentRecord> for PrDraftCommentDto {
    fn from(draft: PrDraftCommentRecord) -> Self {
        Self {
            draft_id: draft.draft_id,
            pull_request_id: draft.pull_request_id,
            author_kind: draft.author_kind,
            head_oid: draft.head_oid,
            file_path: draft.file_path,
            line_start: draft.line_start,
            line_end: draft.line_end,
            side: draft.side,
            body: draft.body,
            status: draft.status,
            created_at_ms: draft.created_at_ms,
            submit_command_id: draft.submit_command_id,
            github_comment_id: draft.github_comment_id,
            github_review_id: draft.github_review_id,
            submit_error: draft.submit_error,
            updated_at_ms: draft.updated_at_ms,
        }
    }
}

#[derive(JsObject)]
pub struct MaterializePrCheckoutDto {
    pub checkout_path: String,
    pub head_oid: String,
    pub already_materialized: bool,
}

#[derive(JsObject)]
pub struct SubmitPrReviewResultDto {
    pub drafts: Vec<PrDraftCommentDto>,
    pub github_review_id: String,
    pub deduplicated: bool,
}

#[derive(JsObject)]
pub struct RerunPrChecksResultDto {
    pub rerun_count: u32,
    pub pull_request: Option<PullRequestDto>,
}

#[derive(JsObject)]
pub struct TerminalInfoDto {
    pub terminal_id: String,
    pub scope: String,
    pub workspace_id: String,
    pub session_id: String,
    pub repo_name: String,
    pub cwd: String,
    pub cols: u32,
    pub rows: u32,
    pub label: String,
    pub alive: bool,
}

/// Active event stream subscription. Call `close()` to cancel.
#[class(interface)]
pub struct EventSubscription {
    task: Option<Spawned<()>>,
}

impl EventSubscription {
    pub(crate) fn from_stream(
        mut stream: impl tokio_stream::Stream<Item = Result<EventEnvelope, String>>
        + Unpin
        + Send
        + 'static,
        on_event: Callback<EventEnvelopeDto>,
        on_error: Callback<String>,
    ) -> Self {
        let task = spawn(async move {
            while let Some(item) = stream.next().await {
                match item {
                    Ok(env) => on_event.post(event_to_dto(env)),
                    Err(error) => {
                        on_error.post(error);
                        return;
                    }
                }
            }
            on_error.post("stream_closed".to_owned());
        });
        Self { task: Some(task) }
    }
}

#[class]
impl EventSubscription {
    /// Cancels the active host event stream subscription.
    pub fn close(&mut self) {
        if let Some(task) = self.task.take() {
            task.cancel();
        }
    }
}

#[derive(JsObject)]
pub struct InboxItemDto {
    pub inbox_item_id: String,
    pub workspace_id: String,
    pub session_id: String,
    pub conversation_id: String,
    pub source_kind: String,
    pub source_id: String,
    pub severity: String,
    pub title: String,
    pub body: String,
    pub read_at_ms: i64,
    pub resolved_at_ms: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl From<InboxItem> for InboxItemDto {
    fn from(item: InboxItem) -> Self {
        Self {
            inbox_item_id: item.inbox_item_id,
            workspace_id: item.workspace_id,
            session_id: item.session_id,
            conversation_id: item.conversation_id,
            source_kind: item.source_kind,
            source_id: item.source_id,
            severity: item.severity,
            title: item.title,
            body: item.body,
            read_at_ms: item.read_at_ms,
            resolved_at_ms: item.resolved_at_ms,
            created_at_ms: item.created_at_ms,
            updated_at_ms: item.updated_at_ms,
        }
    }
}

#[derive(JsObject)]
pub struct InboxCursorDto {
    pub created_at_ms: i64,
    pub inbox_item_id: String,
}

#[derive(JsObject)]
pub struct InboxPageDto {
    pub latest_completions: Vec<InboxItemDto>,
    pub items: Vec<InboxItemDto>,
    pub unread_count: i64,
    pub high_water_seq: i64,
    pub next_page: Option<InboxCursorDto>,
}

#[derive(JsObject)]
pub struct AgentSessionDto {
    pub workspace_id: String,
    pub session_id: String,
    pub conversation_id: String,
    pub title: String,
    pub attempt_id: String,
    pub status: String,
    pub provider_instance_id: String,
    pub model: String,
    pub locked_repos: Vec<String>,
    pub created_at_ms: i64,
}

#[derive(JsObject)]
pub struct AgentSessionsDto {
    pub sessions: Vec<AgentSessionDto>,
    pub attention: Vec<InboxItemDto>,
}

fn inbox_rpc_error(error: tonic::Status) -> String {
    if error.code() == tonic::Code::Unimplemented {
        return "This Devcroft Next host is out of date. Restart the host and reopen the app."
            .to_owned();
    }
    if error.message().is_empty() {
        return error.code().description().to_owned();
    }
    error.message().to_owned()
}

/// Global notifications and workspace-independent agent activity.
#[module]
pub struct InboxHost;

#[module]
impl InboxHost {
    /// Reads a page of Inbox history together with the unread count and replay cursor.
    pub async fn list(
        global_notifications: bool,
        before: Option<InboxCursorDto>,
    ) -> Result<InboxPageDto, String> {
        let response = call_host(move |client| async move {
            client
                .inbox_service()
                .list_inbox_feed(ListInboxRequest {
                    include_resolved: true,
                    limit: 40,
                    global_notifications,
                    before: before.map(|cursor| InboxPageCursor {
                        created_at_ms: cursor.created_at_ms,
                        inbox_item_id: cursor.inbox_item_id,
                    }),
                    ..Default::default()
                })
                .await
                .map(|r| r.into_inner())
                .map_err(inbox_rpc_error)
        })
        .await?;
        Ok(InboxPageDto {
            latest_completions: response
                .latest_completions
                .into_iter()
                .map(Into::into)
                .collect(),
            items: response.items.into_iter().map(InboxItemDto::from).collect(),
            unread_count: response.unread_count,
            high_water_seq: response.high_water_seq,
            next_page: response.next_page.map(|cursor| InboxCursorDto {
                created_at_ms: cursor.created_at_ms,
                inbox_item_id: cursor.inbox_item_id,
            }),
        })
    }

    /// Loads in-flight attempts and unresolved attention across all workspaces.
    pub async fn list_agent_sessions() -> Result<AgentSessionsDto, String> {
        let response = call_host(move |client| async move {
            client
                .inbox_service()
                .list_agent_sessions(ListAgentSessionsRequest {})
                .await
                .map(|r| r.into_inner())
                .map_err(inbox_rpc_error)
        })
        .await?;
        Ok(AgentSessionsDto {
            sessions: response
                .sessions
                .into_iter()
                .map(|session| AgentSessionDto {
                    workspace_id: session.workspace_id,
                    session_id: session.session_id,
                    conversation_id: session.conversation_id,
                    title: session.title,
                    attempt_id: session.attempt_id,
                    status: session.status,
                    provider_instance_id: session.provider_instance_id,
                    model: session.model,
                    locked_repos: session.locked_repos,
                    created_at_ms: session.created_at_ms,
                })
                .collect(),
            attention: response
                .attention
                .into_iter()
                .map(InboxItemDto::from)
                .collect(),
        })
    }

    /// Persists the read flag independently of the item's resolution state.
    pub async fn mark_read(
        command_id: String,
        inbox_item_id: String,
        read: bool,
    ) -> Result<InboxItemDto, String> {
        call_host(move |client| async move {
            client
                .inbox_service()
                .mark_inbox_read(MarkInboxReadRequest {
                    command_id,
                    inbox_item_id,
                    read,
                })
                .await
                .map(|r| r.into_inner().into())
                .map_err(inbox_rpc_error)
        })
        .await
    }

    /// Replays changes after the snapshot cursor and continues streaming live updates.
    pub async fn subscribe(
        global_notifications: bool,
        after_seq: i64,
        on_event: Callback<EventEnvelopeDto>,
        on_error: Callback<String>,
    ) -> Result<EventSubscription, String> {
        let stream = call_host(move |client| async move {
            client
                .inbox_service()
                .subscribe_inbox_feed(SubscribeInboxRequest {
                    global_notifications,
                    after_seq,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(inbox_rpc_error)
        })
        .await?;
        Ok(EventSubscription::from_stream(
            stream.map(|event| event.map_err(inbox_rpc_error)),
            on_event,
            on_error,
        ))
    }
}

/// Host lifecycle, data directory, profile management, and native desktop helpers.
#[module]
pub struct HostBridge;

#[module]
impl HostBridge {
    /// Connects to the local host daemon, starting it if needed.
    pub async fn connect() -> Result<ConnectionDto, String> {
        let (info, expected_sha) = background(async {
            let (_client, info) = connect_client_async().await?;
            let expected_sha = devcroft_next_client::expected_host_binary_sha256();
            Ok::<_, String>((info, expected_sha))
        })
        .await
        .map_err(|error| format!("connection worker: {error}"))??;
        let version = info.version.unwrap_or_default();
        let host_update_available = match expected_sha.as_deref() {
            Some(expected) if !expected.is_empty() && !info.host_binary_sha256.is_empty() => {
                expected != info.host_binary_sha256
            }
            _ => false,
        };
        let dev_mode = env::var_os("DEVCROFT_NEXT_DEV")
            .filter(|v| !v.is_empty())
            .is_some()
            || info.data_dir_overridden_by_env;
        let host_log_path = if info.data_dir.is_empty() {
            String::new()
        } else {
            PathBuf::from(&info.data_dir)
                .join("logs")
                .join("host.log")
                .to_string_lossy()
                .into_owned()
        };
        Ok(ConnectionDto {
            host_id: info.host_id,
            channel: version.channel,
            protocol_major: version.protocol_major,
            checkout_strategy: info.checkout_strategy,
            data_dir: info.data_dir,
            data_dir_overridden_by_env: info.data_dir_overridden_by_env,
            host_update_available,
            dev_mode,
            host_log_path,
        })
    }

    /// Reads the host's active, saved, and default data directory state.
    pub async fn get_data_directory() -> Result<DataDirectoryInfoDto, String> {
        let info = call_host(move |client| async move {
            client
                .host_service()
                .get_data_directory(GetDataDirectoryRequest {})
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(data_dir_to_dto(info))
    }

    /// Saves a custom data directory (or resets to default when empty).
    pub async fn set_data_directory(data_dir: String) -> Result<DataDirectoryInfoDto, String> {
        let info = call_host(move |client| async move {
            client
                .host_service()
                .set_data_directory(SetDataDirectoryRequest { data_dir })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(data_dir_to_dto(info))
    }

    /// Stops the running host daemon (used when applying a data directory change).
    pub async fn stop_host() -> Result<bool, String> {
        background(async {
            invalidate_cached_client().await;
            let paths = Paths::from_environment().map_err(|error| format!("{error:#}"))?;
            let stopped = devcroft_next_client::stop_async(&paths)
                .await
                .map_err(|error| format!("{error:#}"))?;
            Ok::<_, String>(stopped.is_some())
        })
        .await
        .map_err(|error| format!("stop worker: {error}"))?
    }

    /// Lists all configured profiles and their provider instances.
    pub async fn list_profiles() -> Result<Vec<ProfileDto>, String> {
        let resp = call_host(move |client| async move {
            client
                .profile_service()
                .list_profiles(ListProfilesRequest {})
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(resp.profiles.into_iter().map(profile_to_dto).collect())
    }

    /// Reads the latest provider-reported usage for each account in a profile.
    pub async fn get_usage_summary(
        profile_id: String,
        refresh_codex: bool,
    ) -> Result<Vec<ProviderUsageEntryDto>, String> {
        let response = call_host(move |client| async move {
            client
                .profile_service()
                .get_usage_summary(GetUsageSummaryRequest {
                    profile_id,
                    refresh_codex,
                })
                .await
                .map(|response| response.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(response
            .entries
            .into_iter()
            .map(|entry| ProviderUsageEntryDto {
                provider_instance_id: entry.provider_instance_id,
                status: entry.status,
                summary_json: entry.summary_json,
                updated_at_ms: entry.updated_at_ms,
            })
            .collect())
    }

    /// Creates or updates a profile and its provider instances.
    #[allow(clippy::too_many_arguments)]
    pub async fn upsert_profile(
        command_id: String,
        profile_id: String,
        name: String,
        gh_config_dir: String,
        git_author_name: String,
        git_author_email: String,
        ssh_command: String,
        instructions_md: String,
        skills_dir: String,
        provider_instances: Vec<ProviderInstanceInputDto>,
        use_managed_github_config: bool,
        agent_roles: Vec<AgentRoleDto>,
        routing_rules_md: String,
        github_host: String,
        git_signing_format: String,
        git_signing_key: String,
        mcp_servers_json: String,
    ) -> Result<ProfileDto, String> {
        let instances: Vec<ProviderInstanceInput> = provider_instances
            .into_iter()
            .map(|inst| ProviderInstanceInput {
                provider_instance_id: inst.provider_instance_id,
                provider: parse_provider_kind(&inst.provider),
                display_name: inst.display_name,
                default_model: inst.default_model,
                default_effort: inst.default_effort,
                config_json: inst.config_json,
                role_bindings: inst
                    .role_bindings
                    .into_iter()
                    .map(|b| AgentRoleBinding {
                        role: b.role,
                        model: b.model,
                        effort: b.effort,
                    })
                    .collect(),
            })
            .collect();
        let roles: Vec<AgentRole> = agent_roles
            .into_iter()
            .map(|r| AgentRole {
                name: r.name,
                description: r.description,
            })
            .collect();
        let profile = call_host(move |client| async move {
            client
                .profile_service()
                .upsert_profile(UpsertProfileRequest {
                    command_id,
                    profile_id,
                    name,
                    gh_config_dir,
                    git_author_name,
                    git_author_email,
                    ssh_command,
                    instructions_md,
                    skills_dir,
                    provider_instances: instances,
                    use_managed_github_config,
                    agent_roles: roles,
                    routing_rules_md,
                    github_host,
                    git_signing_format,
                    git_signing_key,
                    mcp_servers_json,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(profile_to_dto(profile))
    }

    /// Returns the active GitHub login for a saved profile.
    pub async fn get_git_hub_account(profile_id: String) -> Result<String, String> {
        call_host(move |client| async move {
            client
                .profile_service()
                .get_git_hub_account(GetGitHubAccountRequest { profile_id })
                .await
                .map(|response| response.into_inner().login)
                .map_err(|error| error.message().to_owned())
        })
        .await
    }

    /// Deletes a profile (rejected by the host if any workspace still references it).
    pub async fn delete_profile(command_id: String, profile_id: String) -> Result<bool, String> {
        let resp = call_host(move |client| async move {
            client
                .profile_service()
                .delete_profile(DeleteProfileRequest {
                    command_id,
                    profile_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(resp.deleted)
    }

    /// Queries the live models served for a configured provider instance or inline provider account.
    pub async fn list_provider_models(
        provider_instance_id: String,
        provider: String,
        force_refresh: bool,
    ) -> Result<ProviderModelsResultDto, String> {
        let provider_val = parse_provider_kind(&provider);
        let resp = call_host(move |client| async move {
            client
                .profile_service()
                .list_provider_models(ListProviderModelsRequest {
                    provider_instance_id,
                    provider: provider_val,
                    force_refresh,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(provider_models_to_dto(resp))
    }

    /// Opens a workspace or session directory in an allowlisted external editor.
    pub async fn open_external_editor(
        editor: String,
        workspace_id: String,
        rel_path: String,
    ) -> Result<bool, String> {
        background(async move {
            let paths = Paths::from_environment().map_err(|error| format!("{error:#}"))?;
            let ws_root = paths.root.join("workspaces").join(&workspace_id);
            let target = if rel_path.trim().is_empty() {
                ws_root
            } else {
                let candidate = ws_root.join(&rel_path);
                if !candidate.starts_with(&ws_root) {
                    return Err("target path escapes workspace".to_owned());
                }
                candidate
            };
            if !Path::new(&target).exists() {
                return Err(format!("path '{}' does not exist", target.display()));
            }
            #[cfg(target_os = "macos")]
            {
                let trimmed = editor.trim();
                let preset_app = match trimmed {
                    "Cursor" => Some("Cursor"),
                    "Zed" => Some("Zed"),
                    "" | "VS Code" => Some("Visual Studio Code"),
                    _ => None,
                };
                if let Some(app_name) = preset_app {
                    let status = Command::new("open")
                        .arg("-a")
                        .arg(app_name)
                        .arg(&target)
                        .status()
                        .map_err(|e| format!("launch {app_name}: {e}"))?;
                    Ok::<_, String>(status.success())
                } else if trimmed.starts_with('/') || trimmed.starts_with('~') {
                    let expanded = if let Some(rest) = trimmed.strip_prefix("~/") {
                        env::home_dir()
                            .map(|h| h.join(rest))
                            .unwrap_or_else(|| PathBuf::from(trimmed))
                    } else {
                        PathBuf::from(trimmed)
                    };
                    let status = Command::new(&expanded)
                        .arg(&target)
                        .status()
                        .map_err(|e| format!("launch {}: {e}", expanded.display()))?;
                    Ok::<_, String>(status.success())
                } else {
                    // Try spawning as a CLI executable in PATH first, then fall back to `open -a`.
                    match Command::new(trimmed).arg(&target).status() {
                        Ok(status) => Ok::<_, String>(status.success()),
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                            let status = Command::new("open")
                                .arg("-a")
                                .arg(trimmed)
                                .arg(&target)
                                .status()
                                .map_err(|e| format!("launch {trimmed}: {e}"))?;
                            Ok::<_, String>(status.success())
                        }
                        Err(err) => Err(format!("launch {trimmed}: {err}")),
                    }
                }
            }
            #[cfg(not(target_os = "macos"))]
            {
                let trimmed = editor.trim();
                let bin = match trimmed {
                    "Cursor" => "cursor",
                    "Zed" => "zed",
                    "" | "VS Code" => "code",
                    custom => custom,
                };
                let status = Command::new(bin)
                    .arg(&target)
                    .status()
                    .map_err(|e| format!("launch {bin}: {e}"))?;
                Ok::<_, String>(status.success())
            }
        })
        .await
        .map_err(|error| format!("editor launcher: {error}"))?
    }

    /// Opens the native OS folder chooser dialog and returns the selected directory path, or null if cancelled.
    pub async fn pick_directory(
        title: String,
        initial_dir: String,
    ) -> Result<Option<String>, String> {
        background(async move {
            let prompt = if title.trim().is_empty() {
                "Choose Folder".to_owned()
            } else {
                title
            };
            let existing_dir = initial_dir
                .trim()
                .strip_suffix('/')
                .unwrap_or(initial_dir.trim())
                .to_owned();
            let has_initial = !existing_dir.is_empty() && Path::new(&existing_dir).is_dir();

            #[cfg(target_os = "macos")]
            {
                let script = if has_initial {
                    "on run argv\nreturn POSIX path of (choose folder with prompt (item 1 of argv) default location (POSIX file (item 2 of argv)))\nend run"
                } else {
                    "on run argv\nreturn POSIX path of (choose folder with prompt (item 1 of argv))\nend run"
                };
                let mut cmd = Command::new("osascript");
                cmd.arg("-e").arg(script).arg("--").arg(&prompt);
                if has_initial {
                    cmd.arg(&existing_dir);
                }
                let output = cmd
                    .output()
                    .map_err(|e| format!("open folder chooser: {e}"))?;
                if !output.status.success() {
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    if stderr.contains("-128") || stderr.contains("User canceled") {
                        return Ok(None);
                    }
                    return Err(format!("folder chooser failed: {}", stderr.trim()));
                }
                let raw = String::from_utf8_lossy(&output.stdout).trim().to_owned();
                if raw.is_empty() {
                    return Ok(None);
                }
                let normalized = if raw.len() > 1 {
                    raw.trim_end_matches('/').to_owned()
                } else {
                    raw
                };
                Ok(Some(normalized))
            }

            #[cfg(not(target_os = "macos"))]
            {
                let mut cmd = Command::new("zenity");
                cmd.arg("--file-selection")
                    .arg("--directory")
                    .arg("--title")
                    .arg(&prompt);
                if has_initial {
                    cmd.arg("--filename").arg(format!("{existing_dir}/"));
                }
                let output = cmd.output();
                let output = match output {
                    Ok(out) => out,
                    Err(_) => {
                        let mut kcmd = Command::new("kdialog");
                        kcmd.arg("--getexistingdirectory")
                            .arg(if has_initial { &existing_dir } else { "." })
                            .arg("--title")
                            .arg(&prompt);
                        kcmd.output()
                            .map_err(|e| format!("open folder chooser (zenity/kdialog): {e}"))?
                    }
                };
                if !output.status.success() {
                    return Ok(None);
                }
                let raw = String::from_utf8_lossy(&output.stdout).trim().to_owned();
                if raw.is_empty() {
                    return Ok(None);
                }
                let normalized = if raw.len() > 1 {
                    raw.trim_end_matches('/').to_owned()
                } else {
                    raw
                };
                Ok(Some(normalized))
            }
        })
        .await
        .map_err(|error| format!("folder chooser worker: {error}"))?
    }

    /// Opens the native OS file chooser dialog (multi-select) and returns selected file paths.
    pub async fn pick_files(title: String, initial_dir: String) -> Result<Vec<String>, String> {
        background(async move {
            let prompt = if title.trim().is_empty() {
                "Attach Files or Images".to_owned()
            } else {
                title
            };
            let existing_dir = initial_dir
                .trim()
                .strip_suffix('/')
                .unwrap_or(initial_dir.trim())
                .to_owned();
            let has_initial = !existing_dir.is_empty() && Path::new(&existing_dir).is_dir();

            #[cfg(target_os = "macos")]
            {
                let script = if has_initial {
                    "on run argv\nset picked to choose file with prompt (item 1 of argv) default location (POSIX file (item 2 of argv)) with multiple selections allowed\nset out to \"\"\nrepeat with f in picked\nset out to out & (POSIX path of f) & linefeed\nend repeat\nreturn out\nend run"
                } else {
                    "on run argv\nset picked to choose file with prompt (item 1 of argv) with multiple selections allowed\nset out to \"\"\nrepeat with f in picked\nset out to out & (POSIX path of f) & linefeed\nend repeat\nreturn out\nend run"
                };
                let mut cmd = Command::new("osascript");
                cmd.arg("-e").arg(script).arg("--").arg(&prompt);
                if has_initial {
                    cmd.arg(&existing_dir);
                }
                let output = cmd
                    .output()
                    .map_err(|e| format!("open file chooser: {e}"))?;
                if !output.status.success() {
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    if stderr.contains("-128") || stderr.contains("User canceled") {
                        return Ok(Vec::new());
                    }
                    return Err(format!("file chooser failed: {}", stderr.trim()));
                }
                let paths = String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect();
                Ok(paths)
            }

            #[cfg(not(target_os = "macos"))]
            {
                let mut cmd = Command::new("zenity");
                cmd.arg("--file-selection")
                    .arg("--multiple")
                    .arg("--separator=\n")
                    .arg("--title")
                    .arg(&prompt);
                if has_initial {
                    cmd.arg("--filename").arg(format!("{existing_dir}/"));
                }
                let output = cmd
                    .output()
                    .map_err(|e| format!("open file chooser: {e}"))?;
                if !output.status.success() {
                    return Ok(Vec::new());
                }
                let paths = String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect();
                Ok(paths)
            }
        })
        .await
        .map_err(|error| format!("file chooser worker: {error}"))?
    }

    /// Saves image bytes from an input paste event and returns the local attachment path.
    pub async fn save_pasted_image(mime: String, data: String) -> Result<String, String> {
        background(async move {
            let extension = match mime.as_str() {
                "image/png" => "png",
                "image/jpeg" => "jpg",
                "image/gif" => "gif",
                "image/webp" => "webp",
                _ => return Err(format!("Unsupported pasted image format: {mime}")),
            };
            let bytes = STANDARD
                .decode(data)
                .map_err(|e| format!("decode image: {e}"))?;
            let dir = std::env::temp_dir().join("devcroft-next-attachments");
            std::fs::create_dir_all(&dir).map_err(|e| format!("create attachment dir: {e}"))?;
            let path = dir.join(format!("clipboard-{}.{extension}", uuid::Uuid::new_v4()));
            std::fs::write(&path, bytes).map_err(|e| format!("save pasted image: {e}"))?;
            Ok(path.to_string_lossy().into_owned())
        })
        .await
        .map_err(|error| format!("image attachment worker: {error}"))?
    }

    /// Reads an image from the OS clipboard, saves it as a PNG under the Devcroft temp attachments
    /// folder, and returns its absolute path (or null if the clipboard has no image).
    pub async fn paste_clipboard_image() -> Result<Option<String>, String> {
        background(async move {
            let dir = std::env::temp_dir().join("devcroft-next-attachments");
            std::fs::create_dir_all(&dir)
                .map_err(|e| format!("create attachment dir: {e}"))?;
            let filename = format!(
                "clipboard-{}.png",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0)
            );
            let target = dir.join(filename);
            let target_str = target.to_string_lossy().into_owned();

            #[cfg(target_os = "macos")]
            {
                let script = "on run argv\nset targetPath to (item 1 of argv)\ntry\nset imgData to (the clipboard as «class PNGf»)\nset outFile to open for access (POSIX file targetPath) with write permission\nset eof outFile to 0\nwrite imgData to outFile\nclose access outFile\nreturn targetPath\non error\ntry\nclose access (POSIX file targetPath)\nend try\nreturn \"\"\nend try\nend run";
                let output = Command::new("osascript")
                    .arg("-e")
                    .arg(script)
                    .arg("--")
                    .arg(&target_str)
                    .output()
                    .map_err(|e| format!("read clipboard image: {e}"))?;
                if !output.status.success() {
                    return Ok(None);
                }
                let saved = String::from_utf8_lossy(&output.stdout).trim().to_owned();
                if saved.is_empty() || !target.is_file() {
                    return Ok(None);
                }
                Ok(Some(saved))
            }

            #[cfg(target_os = "linux")]
            {
                let prefer_wayland = env::var_os("WAYLAND_DISPLAY").is_some();
                let candidates: &[(&str, &[&str])] = if prefer_wayland {
                    &[
                        ("wl-paste", &["--no-newline", "--type", "image/png"]),
                        ("xclip", &["-selection", "clipboard", "-t", "image/png", "-o"]),
                    ]
                } else {
                    &[
                        ("xclip", &["-selection", "clipboard", "-t", "image/png", "-o"]),
                        ("wl-paste", &["--no-newline", "--type", "image/png"]),
                    ]
                };
                let mut found_tool = false;
                for (bin, args) in candidates {
                    match Command::new(bin).args(*args).output() {
                        Ok(output) => {
                            found_tool = true;
                            if output.status.success() && !output.stdout.is_empty() {
                                std::fs::write(&target, &output.stdout)
                                    .map_err(|e| format!("write clipboard image: {e}"))?;
                                return Ok(Some(target_str));
                            }
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                        Err(err) => return Err(format!("read clipboard image via {bin}: {err}")),
                    }
                }
                if !found_tool {
                    return Err(
                        "Clipboard image paste on Linux requires 'wl-paste' (Wayland) or 'xclip' (X11)."
                            .to_owned(),
                    );
                }
                Ok(None)
            }

            #[cfg(not(any(target_os = "macos", target_os = "linux")))]
            {
                let _ = target_str;
                Err("Clipboard image paste is not supported on this platform.".to_owned())
            }
        })
        .await
        .map_err(|error| format!("clipboard image worker: {error}"))?
    }

    /// Detects local Git identity, installed provider CLIs, and existing credential directories for onboarding defaults.
    pub async fn detect_environment() -> Result<EnvironmentInfoDto, String> {
        background(async move {
            let git_user_name = run_git_config("user.name");
            let git_user_email = run_git_config("user.email");
            let home = env::home_dir();

            let default_codex_home = home
                .as_ref()
                .map(|h| h.join(".codex"))
                .filter(|p| p.is_dir())
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            let default_claude_dir = home
                .as_ref()
                .map(|h| h.join(".claude"))
                .filter(|p| p.is_dir())
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            let default_gh_config_dir = home
                .as_ref()
                .map(|h| h.join(".config/gh"))
                .filter(|p| p.is_dir())
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();

            Ok::<_, String>(EnvironmentInfoDto {
                git_user_name,
                git_user_email,
                codex_available: binary_exists("codex", home.as_deref()),
                claude_available: binary_exists("claude", home.as_deref()),
                antigravity_available: binary_exists("agy", home.as_deref())
                    || binary_exists("antigravity", home.as_deref()),
                default_codex_home,
                default_claude_dir,
                default_gh_config_dir,
            })
        })
        .await
        .map_err(|error| format!("environment detection worker: {error}"))?
    }
}

fn run_git_config(key: &str) -> String {
    Command::new("git")
        .args(["config", "--global", "--get", key])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        .unwrap_or_default()
}

fn binary_exists(name: &str, home: Option<&Path>) -> bool {
    let mut dirs: Vec<PathBuf> = env::var_os("PATH")
        .map(|path| env::split_paths(&path).collect())
        .unwrap_or_default();
    if let Some(home) = home {
        dirs.push(home.join(".local/share/mise/shims"));
        dirs.push(home.join(".local/bin"));
        dirs.push(home.join(".cargo/bin"));
        dirs.push(home.join(".bun/bin"));
        dirs.push(home.join(".npm-global/bin"));
    }
    dirs.push(PathBuf::from("/opt/homebrew/bin"));
    dirs.push(PathBuf::from("/usr/local/bin"));
    dirs.into_iter().any(|dir| {
        use std::os::unix::fs::PermissionsExt;
        dir.join(name)
            .metadata()
            .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    })
}

/// Conversation, execution, approval, and live event stream operations.
#[module]
pub struct ThreadHost;

#[module]
impl ThreadHost {
    /// Lists conversations in a workspace or profile scope.
    pub async fn list_conversations(
        workspace_id: String,
        profile_id: String,
        session_id: String,
        kind: String,
    ) -> Result<Vec<ConversationSummaryDto>, String> {
        let kind_val = parse_conversation_kind(&kind);
        let resp = call_host(move |client| async move {
            client
                .thread_service()
                .list_conversations(ListConversationsRequest {
                    workspace_id,
                    profile_id,
                    session_id,
                    kind: kind_val,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(resp
            .conversations
            .into_iter()
            .map(conversation_summary_to_dto)
            .collect())
    }

    /// Fetches a conversation snapshot including timeline items, work requests, attempts, and pending approvals.
    pub async fn get_conversation(
        workspace_id: String,
        profile_id: String,
        conversation_id: String,
        limit: Option<i32>,
        before_item_seq: Option<i64>,
    ) -> Result<ConversationSnapshotDto, String> {
        let snap = call_host(move |client| async move {
            client
                .thread_service()
                .get_conversation(GetConversationRequest {
                    workspace_id,
                    profile_id,
                    conversation_id,
                    limit: limit.unwrap_or(100),
                    before_item_seq: before_item_seq.unwrap_or(0),
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        conversation_snapshot_to_dto(snap)
    }

    /// Creates a new conversation (such as a general chat or PR review).
    #[allow(clippy::too_many_arguments)]
    pub async fn create_conversation(
        command_id: String,
        workspace_id: String,
        profile_id: String,
        session_id: String,
        parent_conversation_id: String,
        pull_request_id: String,
        kind: String,
        title: String,
        provider_instance_id: String,
    ) -> Result<ConversationSnapshotDto, String> {
        let kind_val = parse_conversation_kind(&kind);
        let snap = call_host(move |client| async move {
            client
                .thread_service()
                .create_conversation(CreateConversationRequest {
                    command_id,
                    workspace_id,
                    profile_id,
                    session_id,
                    parent_conversation_id,
                    pull_request_id,
                    kind: kind_val,
                    title,
                    provider_instance_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        conversation_snapshot_to_dto(snap)
    }

    /// Permanently deletes a standalone general chat when no attempt is active or uncertain.
    pub async fn delete_general_chat(
        command_id: String,
        profile_id: String,
        conversation_id: String,
    ) -> Result<bool, String> {
        let response = call_host(move |client| async move {
            client
                .thread_service()
                .delete_general_chat(DeleteGeneralChatRequest {
                    command_id,
                    profile_id,
                    conversation_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| {
                    let message = e.message().trim();
                    if message.is_empty() {
                        e.code().description().to_owned()
                    } else {
                        message.to_owned()
                    }
                })
        })
        .await?;
        Ok(response.deleted)
    }

    /// Renames a conversation (general chat when `workspace_id` is empty).
    pub async fn rename_conversation(
        command_id: String,
        workspace_id: String,
        profile_id: String,
        conversation_id: String,
        title: String,
    ) -> Result<ConversationSummaryDto, String> {
        let summary = call_host(move |client| async move {
            client
                .thread_service()
                .rename_conversation(RenameConversationRequest {
                    command_id,
                    workspace_id,
                    profile_id,
                    conversation_id,
                    title,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| {
                    let message = e.message().trim();
                    if message.is_empty() {
                        e.code().description().to_owned()
                    } else {
                        message.to_owned()
                    }
                })
        })
        .await?;
        Ok(conversation_summary_to_dto(summary))
    }

    /// Enqueues a user prompt on a conversation and dispatches a provider turn.
    #[allow(clippy::too_many_arguments)]
    pub async fn enqueue_work(
        command_id: String,
        workspace_id: String,
        profile_id: String,
        conversation_id: String,
        provider_instance_id: String,
        model: String,
        effort: String,
        options_json: String,
        prompt: String,
        target_repos: Vec<String>,
        anchors_json: String,
        expected_revision: Option<i64>,
    ) -> Result<EnqueueWorkResultDto, String> {
        let resp = call_host(move |client| async move {
            client
                .thread_service()
                .enqueue_work(EnqueueWorkRequest {
                    command_id,
                    workspace_id,
                    profile_id,
                    conversation_id,
                    provider_instance_id,
                    model,
                    effort,
                    options_json,
                    prompt,
                    target_repos,
                    anchors_json,
                    expected_revision: expected_revision.unwrap_or(0),
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(EnqueueWorkResultDto {
            work_request: resp.work_request.map(work_request_to_dto),
            attempt: resp.attempt.map(attempt_to_dto),
            user_item: resp.user_item.map(timeline_to_dto),
            conversation_revision: resp.conversation_revision,
            deduplicated: resp.deduplicated,
        })
    }

    /// Cancels an attempt in a workspace or general conversation.
    pub async fn cancel_attempt(
        command_id: String,
        workspace_id: String,
        profile_id: String,
        attempt_id: String,
    ) -> Result<CancelAttemptResultDto, String> {
        let resp = call_host(move |client| async move {
            client
                .thread_service()
                .cancel_attempt(CancelAttemptRequest {
                    command_id,
                    workspace_id,
                    profile_id,
                    attempt_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(CancelAttemptResultDto {
            attempt: resp.attempt.map(attempt_to_dto),
            deduplicated: resp.deduplicated,
        })
    }

    /// Stops all work sharing this execution owner.
    pub async fn stop_background_work(
        command_id: String,
        workspace_id: String,
        profile_id: String,
        owner_attempt_id: String,
    ) -> Result<CancelAttemptResultDto, String> {
        let resp = call_host(move |client| async move {
            client
                .thread_service()
                .stop_background_work(StopBackgroundWorkRequest {
                    command_id,
                    workspace_id,
                    profile_id,
                    owner_attempt_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(CancelAttemptResultDto {
            attempt: resp.attempt.map(attempt_to_dto),
            deduplicated: resp.deduplicated,
        })
    }

    /// Retries a failed, interrupted, or cancelled work request.
    pub async fn retry_attempt(
        command_id: String,
        workspace_id: String,
        profile_id: String,
        request_id: String,
    ) -> Result<RetryAttemptResultDto, String> {
        let resp = call_host(move |client| async move {
            client
                .thread_service()
                .retry_attempt(RetryAttemptRequest {
                    command_id,
                    workspace_id,
                    profile_id,
                    request_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(RetryAttemptResultDto {
            work_request: resp.work_request.map(work_request_to_dto),
            attempt: resp.attempt.map(attempt_to_dto),
            deduplicated: resp.deduplicated,
        })
    }

    /// Resolves an uncertain write attempt and releases its retained repository write locks.
    pub async fn resolve_uncertain_attempt(
        command_id: String,
        workspace_id: String,
        profile_id: String,
        attempt_id: String,
        resolution: String,
        note: String,
    ) -> Result<ResolveUncertainResultDto, String> {
        let resp = call_host(move |client| async move {
            client
                .thread_service()
                .resolve_uncertain_attempt(ResolveUncertainAttemptRequest {
                    command_id,
                    workspace_id,
                    profile_id,
                    attempt_id,
                    resolution,
                    note,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(ResolveUncertainResultDto {
            attempt: resp.attempt.map(attempt_to_dto),
            released_repos: resp.released_repos,
            deduplicated: resp.deduplicated,
        })
    }

    /// Atomically creates a developer-initiated child thread, records a delegation with
    /// `wake_parent = false`, posts its coordination card to Main, and admits the initial request.
    #[allow(clippy::too_many_arguments)]
    pub async fn delegate_child(
        command_id: String,
        workspace_id: String,
        session_id: String,
        title: String,
        prompt: String,
        provider_instance_id: String,
        model: String,
        effort: String,
        options_json: String,
        target_repos: Vec<String>,
    ) -> Result<DelegateChildResultDto, String> {
        let resp = call_host(move |client| async move {
            client
                .thread_service()
                .delegate_child(DelegateChildRequest {
                    command_id,
                    workspace_id,
                    session_id,
                    title,
                    prompt,
                    provider_instance_id,
                    model,
                    effort,
                    options_json,
                    target_repos,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        let conversation = resp
            .conversation
            .map(conversation_snapshot_to_dto)
            .transpose()?;
        Ok(DelegateChildResultDto {
            conversation,
            work_request: resp.work_request.map(work_request_to_dto),
            delegation: resp.delegation.map(delegation_to_dto),
            deduplicated: resp.deduplicated,
        })
    }

    /// Starts an independent fresh-context code review in a disposable snapshot.
    #[allow(clippy::too_many_arguments)]
    pub async fn start_review(
        command_id: String,
        workspace_id: String,
        session_id: String,
        prompt: String,
        provider_instance_id: String,
        model: String,
        effort: String,
        target_repos: Vec<String>,
    ) -> Result<StartReviewResultDto, String> {
        let resp = call_host(move |client| async move {
            client
                .thread_service()
                .start_review(StartReviewRequest {
                    command_id,
                    workspace_id,
                    session_id,
                    prompt,
                    provider_instance_id,
                    model,
                    effort,
                    target_repos,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        let conversation = resp
            .conversation
            .map(conversation_snapshot_to_dto)
            .transpose()?;
        Ok(StartReviewResultDto {
            conversation,
            work_request: resp.work_request.map(work_request_to_dto),
            deduplicated: resp.deduplicated,
        })
    }

    /// Answers a pending runtime permission or question request from a provider turn.
    pub async fn answer_request(
        command_id: String,
        workspace_id: String,
        profile_id: String,
        runtime_request_id: String,
        decision: String,
        answer_json: String,
    ) -> Result<RuntimeRequestDto, String> {
        let resp = call_host(move |client| async move {
            client
                .thread_service()
                .answer_request(AnswerRequestRequest {
                    command_id,
                    workspace_id,
                    profile_id,
                    runtime_request_id,
                    decision,
                    answer_json,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        resp.request
            .map(runtime_request_to_dto)
            .ok_or_else(|| "host omitted runtime request record".to_owned())
    }

    /// Subscribes to live host events for a workspace or conversation scope.
    pub async fn subscribe_events(
        workspace_id: String,
        profile_id: String,
        scope: String,
        after_seq: i64,
        on_event: Callback<EventEnvelopeDto>,
        on_error: Callback<String>,
    ) -> Result<EventSubscription, String> {
        let stream = background(async move {
            let (client, generation) = client_with_generation_async().await?;
            match client
                .thread_service()
                .subscribe_events(SubscribeEventsRequest {
                    workspace_id,
                    profile_id,
                    scope,
                    after_seq,
                })
                .await
            {
                Ok(response) => Ok(response.into_inner()),
                Err(error) => {
                    invalidate_cached_client_if_generation(generation).await;
                    Err(error.message().to_owned())
                }
            }
        })
        .await
        .map_err(|e| format!("worker: {e}"))??;

        Ok(EventSubscription::from_stream(
            stream.map(|event| event.map_err(|e| e.message().to_owned())),
            on_event,
            on_error,
        ))
    }
}

/// Workspace artifacts and lock-aware repository files.
#[module]
pub struct ContentHost;

#[module]
impl ContentHost {
    /// Lists pull requests in a workspace with optional filters.
    #[allow(clippy::too_many_arguments)]
    pub async fn list_pull_requests(
        workspace_id: String,
        state: String,
        watched_only: bool,
        session_id: String,
        author: String,
        participating_only: bool,
        workspace_repo_id: String,
    ) -> Result<Vec<PullRequestDto>, String> {
        let resp = call_host(move |client| async move {
            client
                .content_service()
                .list_pull_requests(ListPullRequestsRequest {
                    workspace_id,
                    state,
                    watched_only,
                    session_id,
                    author,
                    participating_only,
                    workspace_repo_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(resp.pull_requests.into_iter().map(Into::into).collect())
    }

    /// Loads a single pull request record.
    pub async fn get_pull_request(
        workspace_id: String,
        pull_request_id: String,
    ) -> Result<PullRequestDto, String> {
        let resp = call_host(move |client| async move {
            client
                .content_service()
                .get_pull_request(GetPullRequestRequest {
                    workspace_id,
                    pull_request_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(resp.into())
    }

    /// Discovers and refreshes pull requests across the workspace (or a single session).
    pub async fn sync_pull_requests(
        command_id: String,
        workspace_id: String,
        session_id: String,
    ) -> Result<Vec<PullRequestDto>, String> {
        let resp = call_host(move |client| async move {
            client
                .content_service()
                .sync_pull_requests(SyncPullRequestsRequest {
                    command_id,
                    workspace_id,
                    session_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(resp.pull_requests.into_iter().map(Into::into).collect())
    }

    /// Toggles watch notifications for a pull request.
    pub async fn set_pull_request_watched(
        command_id: String,
        workspace_id: String,
        pull_request_id: String,
        watched: bool,
    ) -> Result<PullRequestDto, String> {
        let resp = call_host(move |client| async move {
            client
                .content_service()
                .set_pull_request_watched(SetPullRequestWatchedRequest {
                    command_id,
                    workspace_id,
                    pull_request_id,
                    watched,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(resp.into())
    }

    /// Adds a pull request by URL, repo#number, or repo + number and optionally watches it.
    pub async fn add_pull_request(
        command_id: String,
        workspace_id: String,
        workspace_repo_id: String,
        pull_request: String,
        watched: bool,
    ) -> Result<PullRequestDto, String> {
        let resp = call_host(move |client| async move {
            client
                .content_service()
                .add_pull_request(AddPullRequestRequest {
                    command_id,
                    workspace_id,
                    workspace_repo_id,
                    pull_request,
                    watched,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(resp.into())
    }

    /// Discovers open pull requests across workspace repositories without mutating storage.
    pub async fn discover_open_pull_requests(
        workspace_id: String,
        workspace_repo_id: String,
    ) -> Result<DiscoverOpenPullRequestsDto, String> {
        let resp = call_host(move |client| async move {
            client
                .content_service()
                .discover_open_pull_requests(DiscoverOpenPullRequestsRequest {
                    workspace_id,
                    workspace_repo_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(DiscoverOpenPullRequestsDto {
            pull_requests: resp.pull_requests.into_iter().map(Into::into).collect(),
            viewer_login: resp.viewer_login,
        })
    }

    /// Lists configured PR watch rules for a workspace.
    pub async fn list_pr_watch_rules(workspace_id: String) -> Result<Vec<PrWatchRuleDto>, String> {
        let resp = call_host(move |client| async move {
            client
                .content_service()
                .list_pr_watch_rules(ListPrWatchRulesRequest { workspace_id })
                .await
                .map(|r| r.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(resp.rules.into_iter().map(Into::into).collect())
    }

    /// Creates or updates a PR watch rule for a workspace.
    #[allow(clippy::too_many_arguments)]
    pub async fn upsert_pr_watch_rule(
        command_id: String,
        workspace_id: String,
        rule_id: String,
        rule_kind: String,
        workspace_repo_id: String,
        match_value: String,
        auto_watch: bool,
        include_drafts: bool,
        enabled: bool,
    ) -> Result<PrWatchRuleDto, String> {
        let resp = call_host(move |client| async move {
            client
                .content_service()
                .upsert_pr_watch_rule(UpsertPrWatchRuleRequest {
                    command_id,
                    workspace_id,
                    rule_id,
                    rule_kind,
                    workspace_repo_id,
                    match_value,
                    auto_watch,
                    include_drafts,
                    enabled,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(resp.into())
    }

    /// Deletes a PR watch rule from a workspace.
    pub async fn delete_pr_watch_rule(
        command_id: String,
        workspace_id: String,
        rule_id: String,
    ) -> Result<bool, String> {
        let resp = call_host(move |client| async move {
            client
                .content_service()
                .delete_pr_watch_rule(DeletePrWatchRuleRequest {
                    command_id,
                    workspace_id,
                    rule_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(resp.deleted)
    }

    /// Evaluates enabled PR watch rules and adds/watches matching open PRs.
    pub async fn sync_pr_watch_rules(
        command_id: String,
        workspace_id: String,
    ) -> Result<SyncPrWatchRulesDto, String> {
        let resp = call_host(move |client| async move {
            client
                .content_service()
                .sync_pr_watch_rules(SyncPrWatchRulesRequest {
                    command_id,
                    workspace_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(SyncPrWatchRulesDto {
            pull_requests: resp.pull_requests.into_iter().map(Into::into).collect(),
            added_count: resp.added_count,
            watched_count: resp.watched_count,
        })
    }

    /// Fetches the unified diff and per-file patches for a pull request.
    pub async fn get_pull_request_diff(
        workspace_id: String,
        pull_request_id: String,
    ) -> Result<PullRequestDiffDto, String> {
        let resp = call_host(move |client| async move {
            client
                .content_service()
                .get_pull_request_diff(GetPullRequestDiffRequest {
                    workspace_id,
                    pull_request_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(PullRequestDiffDto {
            pull_request_id: resp.pull_request_id,
            base_oid: resp.base_oid,
            head_oid: resp.head_oid,
            diff_text: resp.diff_text,
            files: resp.files.into_iter().map(Into::into).collect(),
        })
    }

    /// Lists GitHub comments and reviews on a pull request.
    pub async fn list_pull_request_comments(
        workspace_id: String,
        pull_request_id: String,
    ) -> Result<Vec<PrGitHubCommentDto>, String> {
        let resp = call_host(move |client| async move {
            client
                .content_service()
                .list_pull_request_comments(ListPullRequestCommentsRequest {
                    workspace_id,
                    pull_request_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(resp.comments.into_iter().map(Into::into).collect())
    }

    /// Lists local user and agent draft comments for a pull request.
    pub async fn list_pr_draft_comments(
        workspace_id: String,
        pull_request_id: String,
    ) -> Result<Vec<PrDraftCommentDto>, String> {
        let resp = call_host(move |client| async move {
            client
                .content_service()
                .list_pr_draft_comments(ListPrDraftCommentsRequest {
                    workspace_id,
                    pull_request_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(resp.drafts.into_iter().map(Into::into).collect())
    }

    /// Creates or updates a local pull request draft comment.
    #[allow(clippy::too_many_arguments)]
    pub async fn upsert_pr_draft_comment(
        command_id: String,
        workspace_id: String,
        pull_request_id: String,
        draft_id: String,
        author_kind: String,
        head_oid: String,
        file_path: String,
        line_start: i32,
        line_end: i32,
        side: String,
        body: String,
    ) -> Result<PrDraftCommentDto, String> {
        let resp = call_host(move |client| async move {
            client
                .content_service()
                .upsert_pr_draft_comment(UpsertPrDraftCommentRequest {
                    command_id,
                    workspace_id,
                    pull_request_id,
                    draft_id,
                    author_kind,
                    head_oid,
                    file_path,
                    line_start,
                    line_end,
                    side,
                    body,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(resp.into())
    }

    /// Discards a local pull request draft comment.
    pub async fn discard_pr_draft_comment(
        command_id: String,
        workspace_id: String,
        pull_request_id: String,
        draft_id: String,
    ) -> Result<PrDraftCommentDto, String> {
        let resp = call_host(move |client| async move {
            client
                .content_service()
                .discard_pr_draft_comment(DiscardPrDraftCommentRequest {
                    command_id,
                    workspace_id,
                    pull_request_id,
                    draft_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(resp.into())
    }

    /// Submits a single comment, direct review, or pending review to GitHub.
    #[allow(clippy::too_many_arguments)]
    pub async fn submit_pr_review(
        command_id: String,
        workspace_id: String,
        pull_request_id: String,
        draft_ids: Vec<String>,
        event: String,
        body: String,
        mode: String,
    ) -> Result<SubmitPrReviewResultDto, String> {
        let resp = call_host(move |client| async move {
            client
                .content_service()
                .submit_pr_review(SubmitPrReviewRequest {
                    command_id,
                    workspace_id,
                    pull_request_id,
                    draft_ids,
                    event,
                    body,
                    mode,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(SubmitPrReviewResultDto {
            drafts: resp.drafts.into_iter().map(Into::into).collect(),
            github_review_id: resp.github_review_id,
            deduplicated: resp.deduplicated,
        })
    }

    /// Materializes a read-only checkout of the pull request head commit.
    pub async fn materialize_pr_checkout(
        command_id: String,
        workspace_id: String,
        pull_request_id: String,
    ) -> Result<MaterializePrCheckoutDto, String> {
        let resp = call_host(move |client| async move {
            client
                .content_service()
                .materialize_pr_checkout(MaterializePrCheckoutRequest {
                    command_id,
                    workspace_id,
                    pull_request_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(MaterializePrCheckoutDto {
            checkout_path: resp.checkout_path,
            head_oid: resp.head_oid,
            already_materialized: resp.already_materialized,
        })
    }

    /// Replies to a GitHub PR review thread or comment.
    pub async fn reply_to_pr_comment(
        workspace_id: String,
        pull_request_id: String,
        thread_id: String,
        comment_id: String,
        body: String,
    ) -> Result<PrGitHubCommentDto, String> {
        let resp = call_host(move |client| async move {
            client
                .content_service()
                .reply_to_pr_comment(ReplyToPrCommentRequest {
                    workspace_id,
                    pull_request_id,
                    thread_id,
                    comment_id,
                    body,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        let comment = resp
            .comment
            .ok_or_else(|| "Host did not return reply comment".to_owned())?;
        Ok(comment.into())
    }

    /// Resolves or unresolves a GitHub PR review thread.
    pub async fn set_pr_thread_resolved(
        workspace_id: String,
        pull_request_id: String,
        thread_id: String,
        resolved: bool,
    ) -> Result<bool, String> {
        let resp = call_host(move |client| async move {
            client
                .content_service()
                .set_pr_thread_resolved(SetPrThreadResolvedRequest {
                    workspace_id,
                    pull_request_id,
                    thread_id,
                    resolved,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(resp.resolved)
    }

    /// Pushes a session repository branch and creates a GitHub pull request linked to the session.
    pub async fn create_pull_request(
        workspace_id: String,
        session_id: String,
        workspace_repo_id: String,
        title: String,
        body: String,
        base_ref: String,
        draft: bool,
        task_ids: Vec<String>,
    ) -> Result<PullRequestDto, String> {
        let resp = call_host(move |client| async move {
            client
                .content_service()
                .create_pull_request(CreatePullRequestRequest {
                    workspace_id,
                    session_id,
                    workspace_repo_id,
                    title,
                    body,
                    base_ref,
                    draft,
                    task_ids,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(resp.into())
    }

    /// Merges a pull request on GitHub (`merge`, `squash`, or `rebase`).
    pub async fn merge_pull_request(
        workspace_id: String,
        pull_request_id: String,
        method: String,
        delete_branch: bool,
    ) -> Result<PullRequestDto, String> {
        let resp = call_host(move |client| async move {
            client
                .content_service()
                .merge_pull_request(MergePullRequestRequest {
                    workspace_id,
                    pull_request_id,
                    method,
                    delete_branch,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(resp.into())
    }

    /// Re-runs GitHub Actions checks for a pull request's head commit.
    pub async fn rerun_pr_checks(
        workspace_id: String,
        pull_request_id: String,
        failed_only: bool,
    ) -> Result<RerunPrChecksResultDto, String> {
        let resp = call_host(move |client| async move {
            client
                .content_service()
                .rerun_pr_checks(RerunPrChecksRequest {
                    workspace_id,
                    pull_request_id,
                    failed_only,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(RerunPrChecksResultDto {
            rerun_count: resp.rerun_count,
            pull_request: resp.pull_request.map(Into::into),
        })
    }

    /// Lists workspace artifact metadata, including records that have been archived.
    pub async fn list_artifacts(
        workspace_id: String,
        session_id: Option<String>,
    ) -> Result<Vec<ArtifactSummaryDto>, String> {
        let resp = call_host(move |client| async move {
            client
                .content_service()
                .list_artifacts(ListArtifactsRequest {
                    workspace_id,
                    session_id: session_id.unwrap_or_default(),
                    include_archived: true,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(resp.artifacts.into_iter().map(Into::into).collect())
    }

    /// Reads a revision body, including revisions of archived artifacts.
    pub async fn get_artifact(
        workspace_id: String,
        artifact_id: String,
        rev: i32,
    ) -> Result<ArtifactBodyDto, String> {
        let resp = call_host(move |client| async move {
            client
                .content_service()
                .get_artifact(GetArtifactRequest {
                    workspace_id,
                    artifact_id,
                    rev,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        let artifact = resp.artifact.ok_or("missing artifact metadata")?;
        let revision = resp.revision.ok_or("missing artifact revision")?;
        Ok(ArtifactBodyDto {
            artifact: artifact.into(),
            rev: revision.rev,
            content: String::from_utf8(revision.content)
                .map_err(|_| "artifact contains non-UTF-8 content".to_owned())?,
            asset_paths: revision
                .assets
                .into_iter()
                .map(|asset| asset.logical_path)
                .collect(),
        })
    }

    /// Reads only the requested assets on the exact artifact revision's manifest.
    pub async fn get_artifact_assets(
        workspace_id: String,
        artifact_id: String,
        rev: i32,
        paths: Vec<String>,
    ) -> Result<Vec<ArtifactPreviewAssetDto>, String> {
        if paths.len() > 16 || rev < 1 {
            return Err("Artifact assets require a bounded list and an exact revision".to_owned());
        }
        call_host(move |client| async move {
            let mut content = client.content_service();
            let mut assets = Vec::with_capacity(paths.len());
            for logical_path in paths {
                let response = content
                    .get_artifact_asset(GetArtifactAssetRequest {
                        workspace_id: workspace_id.clone(),
                        artifact_id: artifact_id.clone(),
                        rev,
                        logical_path,
                    })
                    .await
                    .map_err(|error| error.message().to_owned())?
                    .into_inner();
                let asset = response.asset.ok_or("Missing artifact asset metadata")?;
                assets.push(ArtifactPreviewAssetDto {
                    path: asset.logical_path,
                    mime_type: asset.mime_type,
                    content_base64: STANDARD.encode(response.content),
                });
            }
            Ok(assets)
        })
        .await
    }

    /// Lists revision metadata newest first without reading the bodies.
    pub async fn list_artifact_revisions(
        workspace_id: String,
        artifact_id: String,
    ) -> Result<Vec<ArtifactRevisionDto>, String> {
        let resp = call_host(move |client| async move {
            client
                .content_service()
                .list_artifact_revisions(ListArtifactRevisionsRequest {
                    workspace_id,
                    artifact_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(resp
            .revisions
            .into_iter()
            .map(|revision| ArtifactRevisionDto {
                rev: revision.rev,
                summary: revision.summary,
                created_at_ms: revision.created_at_ms,
                author_kind: revision.author.map_or_else(|| "unknown".into(), |a| a.kind),
            })
            .collect())
    }

    /// Lists files inside a session checkout or workspace-root repository, along with lock metadata.
    pub async fn list_files(
        workspace_id: String,
        scope: String,
        session_id: String,
        workspace_repo_id: String,
        rel_prefix: String,
        max_entries: Option<i32>,
        query: Option<String>,
    ) -> Result<ListFilesResultDto, String> {
        let scope_val = parse_file_scope(&scope);
        let resp = call_host(move |client| async move {
            client
                .content_service()
                .list_files(ListFilesRequest {
                    workspace_id,
                    scope: scope_val,
                    session_id,
                    workspace_repo_id,
                    rel_prefix,
                    max_entries: max_entries.unwrap_or(1000),
                    query: query.unwrap_or_default(),
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(ListFilesResultDto {
            entries: resp
                .entries
                .into_iter()
                .map(|entry: FileEntry| FileEntryDto {
                    rel_path: entry.rel_path,
                    is_dir: entry.is_dir,
                    size_bytes: entry.size_bytes,
                })
                .collect(),
            truncated: resp.truncated,
            read_only: resp.read_only,
            locked_by_attempt_id: resp.locked_by_attempt_id,
            locked_by_conversation_id: resp.locked_by_conversation_id,
        })
    }

    /// Searches UTF-8 text files across a session checkout or workspace repositories.
    pub async fn search_files(
        workspace_id: String,
        scope: String,
        session_id: String,
        workspace_repo_id: String,
        query: String,
        case_sensitive: Option<bool>,
        max_matches: Option<i32>,
    ) -> Result<SearchFilesResultDto, String> {
        let scope_val = parse_file_scope(&scope);
        let resp = call_host(move |client| async move {
            client
                .content_service()
                .search_files(SearchFilesRequest {
                    workspace_id,
                    scope: scope_val,
                    session_id,
                    workspace_repo_id,
                    query,
                    case_sensitive: case_sensitive.unwrap_or(false),
                    max_matches: max_matches.unwrap_or(200),
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(SearchFilesResultDto {
            matches: resp
                .matches
                .into_iter()
                .map(|m: FileSearchMatch| FileSearchMatchDto {
                    workspace_repo_id: m.workspace_repo_id,
                    repo_name: m.repo_name,
                    rel_path: m.rel_path,
                    line_number: m.line_number,
                    line_text: m.line_text,
                })
                .collect(),
            truncated: resp.truncated,
        })
    }

    /// Creates a new file or folder inside a session checkout or workspace repository.
    pub async fn create_entry(
        command_id: String,
        workspace_id: String,
        scope: String,
        session_id: String,
        workspace_repo_id: String,
        rel_path: String,
        is_dir: bool,
        initial_content: Option<String>,
    ) -> Result<CreateEntryResultDto, String> {
        let scope_val = parse_file_scope(&scope);
        let resp = call_host(move |client| async move {
            client
                .content_service()
                .create_entry(CreateEntryRequest {
                    command_id,
                    file_ref: Some(WorkspaceFileRef {
                        workspace_id,
                        scope: scope_val,
                        session_id,
                        workspace_repo_id,
                        rel_path,
                    }),
                    is_dir,
                    initial_content: initial_content.unwrap_or_default().into_bytes(),
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(CreateEntryResultDto {
            rel_path: resp.file_ref.map(|r| r.rel_path).unwrap_or_default(),
            is_dir: resp.is_dir,
        })
    }

    /// Renames or moves a file or folder inside a session checkout or workspace repository.
    pub async fn rename_entry(
        command_id: String,
        workspace_id: String,
        scope: String,
        session_id: String,
        workspace_repo_id: String,
        from_rel_path: String,
        new_rel_path: String,
    ) -> Result<RenameEntryResultDto, String> {
        let scope_val = parse_file_scope(&scope);
        let resp = call_host(move |client| async move {
            client
                .content_service()
                .rename_entry(RenameEntryRequest {
                    command_id,
                    from_ref: Some(WorkspaceFileRef {
                        workspace_id,
                        scope: scope_val,
                        session_id,
                        workspace_repo_id,
                        rel_path: from_rel_path,
                    }),
                    new_rel_path,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(RenameEntryResultDto {
            rel_path: resp.file_ref.map(|r| r.rel_path).unwrap_or_default(),
        })
    }

    /// Deletes a file or folder inside a session checkout or workspace repository.
    pub async fn delete_entry(
        command_id: String,
        workspace_id: String,
        scope: String,
        session_id: String,
        workspace_repo_id: String,
        rel_path: String,
        recursive: bool,
    ) -> Result<DeleteEntryResultDto, String> {
        let scope_val = parse_file_scope(&scope);
        let resp = call_host(move |client| async move {
            client
                .content_service()
                .delete_entry(DeleteEntryRequest {
                    command_id,
                    file_ref: Some(WorkspaceFileRef {
                        workspace_id,
                        scope: scope_val,
                        session_id,
                        workspace_repo_id,
                        rel_path,
                    }),
                    recursive,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(DeleteEntryResultDto {
            rel_path: resp.file_ref.map(|r| r.rel_path).unwrap_or_default(),
            deleted: resp.deleted,
        })
    }

    /// Reads a UTF-8 file with its SHA-256 hash and agent write-lock status.
    pub async fn read_file(
        workspace_id: String,
        scope: String,
        session_id: String,
        workspace_repo_id: String,
        rel_path: String,
    ) -> Result<ReadFileResultDto, String> {
        let scope_val = parse_file_scope(&scope);
        let resp = call_host(move |client| async move {
            client
                .content_service()
                .read_file(ReadFileRequest {
                    file_ref: Some(WorkspaceFileRef {
                        workspace_id,
                        scope: scope_val,
                        session_id,
                        workspace_repo_id,
                        rel_path,
                    }),
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        let text = String::from_utf8(resp.content)
            .map_err(|_| "file contains non-UTF-8 binary data".to_owned())?;
        Ok(ReadFileResultDto {
            rel_path: resp.file_ref.map(|r| r.rel_path).unwrap_or_default(),
            content: text,
            content_sha256: resp.content_sha256,
            read_only: resp.read_only,
            locked_by_attempt_id: resp.locked_by_attempt_id,
            locked_by_conversation_id: resp.locked_by_conversation_id,
        })
    }

    /// Saves a UTF-8 file using optimistic SHA-256 locking while respecting agent repo write locks.
    #[allow(clippy::too_many_arguments)]
    pub async fn save_file(
        command_id: String,
        workspace_id: String,
        scope: String,
        session_id: String,
        workspace_repo_id: String,
        rel_path: String,
        content: String,
        expected_content_sha256: String,
    ) -> Result<SaveFileResultDto, String> {
        let scope_val = parse_file_scope(&scope);
        let resp = call_host(move |client| async move {
            client
                .content_service()
                .save_file(SaveFileRequest {
                    command_id,
                    file_ref: Some(WorkspaceFileRef {
                        workspace_id,
                        scope: scope_val,
                        session_id,
                        workspace_repo_id,
                        rel_path,
                    }),
                    content: content.into_bytes(),
                    expected_content_sha256,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(SaveFileResultDto {
            rel_path: resp.file_ref.map(|r| r.rel_path).unwrap_or_default(),
            content_sha256: resp.content_sha256,
            deduplicated: resp.deduplicated,
        })
    }
}

/// Dual-scope persistent PTY sessions (`session_scoped` and `workspace_root`).
#[module]
pub struct TerminalHost;

#[module]
impl TerminalHost {
    /// Opens a persistent host PTY session scoped to a session checkout or workspace root.
    #[allow(clippy::too_many_arguments)]
    pub async fn open(
        scope: String,
        workspace_id: String,
        session_id: String,
        repo_name: String,
        cwd: String,
        cols: Option<u32>,
        rows: Option<u32>,
        label: String,
    ) -> Result<TerminalInfoDto, String> {
        let scope_val = parse_terminal_scope(&scope);
        let info = call_host(move |client| async move {
            client
                .terminal_service()
                .open_terminal(OpenTerminalRequest {
                    scope: scope_val,
                    workspace_id,
                    session_id,
                    repo_name,
                    cwd,
                    cols: cols.unwrap_or(100),
                    rows: rows.unwrap_or(28),
                    command: Vec::new(),
                    label,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(terminal_to_dto(info))
    }

    /// Opens the provider sign-in dialog’s PTY using the host-managed account.
    pub async fn open_provider_login(
        profile_id: String,
        provider_instance_id: String,
    ) -> Result<TerminalInfoDto, String> {
        let info = call_host(move |client| async move {
            client
                .terminal_service()
                .open_provider_login(OpenProviderLoginRequest {
                    profile_id,
                    provider_instance_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(terminal_to_dto(info))
    }

    /// Opens a GitHub CLI sign-in terminal for the profile's private config.
    pub async fn open_git_hub_login(profile_id: String) -> Result<TerminalInfoDto, String> {
        let info = call_host(move |client| async move {
            client
                .terminal_service()
                .open_git_hub_login(OpenGitHubLoginRequest { profile_id })
                .await
                .map(|response| response.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(terminal_to_dto(info))
    }

    /// Lists persistent PTY sessions for a workspace or session.
    pub async fn list(
        workspace_id: String,
        session_id: String,
    ) -> Result<Vec<TerminalInfoDto>, String> {
        let resp = call_host(move |client| async move {
            client
                .terminal_service()
                .list_terminals(ListTerminalsRequest {
                    workspace_id,
                    session_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(resp.terminals.into_iter().map(terminal_to_dto).collect())
    }

    /// Closes a host PTY session by ID.
    pub async fn close(terminal_id: String) -> Result<bool, String> {
        let resp = call_host(move |client| async move {
            client
                .terminal_service()
                .close_terminal(CloseTerminalRequest { terminal_id })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(resp.closed)
    }
}

fn data_dir_to_dto(info: DataDirectoryInfo) -> DataDirectoryInfoDto {
    DataDirectoryInfoDto {
        active_dir: info.active_dir,
        saved_dir: info.saved_dir,
        default_dir: info.default_dir,
        overridden_by_env: info.overridden_by_env,
        restart_required: info.restart_required,
    }
}

fn provider_kind_str(kind: i32) -> String {
    match ProviderKind::try_from(kind).unwrap_or(ProviderKind::Unspecified) {
        ProviderKind::Codex => "codex".into(),
        ProviderKind::Claude => "claude".into(),
        ProviderKind::Antigravity => "antigravity".into(),
        ProviderKind::Scripted => "scripted".into(),
        ProviderKind::Unspecified => "unspecified".into(),
    }
}

fn parse_provider_kind(kind: &str) -> i32 {
    match kind {
        "codex" => ProviderKind::Codex as i32,
        "claude" => ProviderKind::Claude as i32,
        "antigravity" => ProviderKind::Antigravity as i32,
        "scripted" => ProviderKind::Scripted as i32,
        _ => ProviderKind::Unspecified as i32,
    }
}

fn provider_instance_to_dto(inst: ProviderInstance) -> ProviderInstanceDto {
    ProviderInstanceDto {
        provider_instance_id: inst.provider_instance_id,
        profile_id: inst.profile_id,
        provider: provider_kind_str(inst.provider),
        display_name: inst.display_name,
        default_model: inst.default_model,
        default_effort: inst.default_effort,
        config_json: inst.config_json,
        role_bindings: inst
            .role_bindings
            .into_iter()
            .map(|b| AgentRoleBindingDto {
                role: b.role,
                model: b.model,
                effort: b.effort,
            })
            .collect(),
        created_at_ms: inst.created_at_ms,
        updated_at_ms: inst.updated_at_ms,
    }
}

fn provider_effort_to_dto(opt: ProviderEffortOption) -> ProviderEffortOptionDto {
    ProviderEffortOptionDto {
        value: opt.value,
        description: opt.description,
    }
}

fn provider_model_to_dto(model: ProviderModelInfo) -> ProviderModelInfoDto {
    ProviderModelInfoDto {
        slug: model.slug,
        display_name: model.display_name,
        description: model.description,
        is_default: model.is_default,
        default_effort: model.default_effort,
        supported_efforts: model
            .supported_efforts
            .into_iter()
            .map(provider_effort_to_dto)
            .collect(),
    }
}

fn provider_availability_str(v: i32) -> String {
    match ProviderAvailability::try_from(v).unwrap_or(ProviderAvailability::Unspecified) {
        ProviderAvailability::Authenticated => "authenticated",
        ProviderAvailability::SignedOut => "signed_out",
        ProviderAvailability::MissingBinary => "missing_binary",
        ProviderAvailability::UnsupportedMode => "unsupported_mode",
        ProviderAvailability::Unavailable => "unavailable",
        ProviderAvailability::Unspecified => "unspecified",
    }
    .to_owned()
}

fn provider_models_to_dto(resp: ListProviderModelsResponse) -> ProviderModelsResultDto {
    ProviderModelsResultDto {
        provider: provider_kind_str(resp.provider),
        models: resp.models.into_iter().map(provider_model_to_dto).collect(),
        live: resp.live,
        note: resp.note,
        availability: provider_availability_str(resp.availability),
        availability_detail: resp.availability_detail,
    }
}

fn profile_to_dto(profile: Profile) -> ProfileDto {
    ProfileDto {
        profile_id: profile.profile_id,
        name: profile.name,
        gh_config_dir: profile.gh_config_dir,
        use_managed_github_config: profile.use_managed_github_config,
        github_host: profile.github_host,
        git_author_name: profile.git_author_name,
        git_author_email: profile.git_author_email,
        ssh_command: profile.ssh_command,
        git_signing_format: profile.git_signing_format,
        git_signing_key: profile.git_signing_key,
        mcp_servers_json: profile.mcp_servers_json,
        instructions_md: profile.instructions_md,
        skills_dir: profile.skills_dir,
        agent_roles: profile
            .agent_roles
            .into_iter()
            .map(|r| AgentRoleDto {
                name: r.name,
                description: r.description,
            })
            .collect(),
        routing_rules_md: profile.routing_rules_md,
        provider_instances: profile
            .provider_instances
            .into_iter()
            .map(provider_instance_to_dto)
            .collect(),
        created_at_ms: profile.created_at_ms,
        updated_at_ms: profile.updated_at_ms,
    }
}

pub fn conversation_kind_str(kind: i32) -> String {
    match ConversationKind::try_from(kind).unwrap_or(ConversationKind::Unspecified) {
        ConversationKind::SessionMain => "session_main".into(),
        ConversationKind::SessionChild => "session_child".into(),
        ConversationKind::SessionReview => "session_review".into(),
        ConversationKind::PrReview => "pr_review".into(),
        ConversationKind::General => "general".into(),
        ConversationKind::Unspecified => "unspecified".into(),
    }
}

fn parse_conversation_kind(kind: &str) -> i32 {
    match kind {
        "session_main" => ConversationKind::SessionMain as i32,
        "session_child" => ConversationKind::SessionChild as i32,
        "session_review" => ConversationKind::SessionReview as i32,
        "pr_review" => ConversationKind::PrReview as i32,
        "general" => ConversationKind::General as i32,
        _ => ConversationKind::Unspecified as i32,
    }
}

fn attempt_status_str(status: i32) -> String {
    match AttemptStatus::try_from(status).unwrap_or(AttemptStatus::Unspecified) {
        AttemptStatus::Dispatching => "dispatching".into(),
        AttemptStatus::BackgroundRunning => "background_running".into(),
        AttemptStatus::Running => "running".into(),
        AttemptStatus::WaitingForInput => "waiting_for_input".into(),
        AttemptStatus::Cancelling => "cancelling".into(),
        AttemptStatus::Completed => "completed".into(),
        AttemptStatus::Failed => "failed".into(),
        AttemptStatus::Cancelled => "cancelled".into(),
        AttemptStatus::Interrupted => "interrupted".into(),
        AttemptStatus::Uncertain => "uncertain".into(),
        AttemptStatus::Unspecified => "unspecified".into(),
    }
}

fn work_request_source_str(source: i32) -> String {
    match WorkRequestSource::try_from(source).unwrap_or(WorkRequestSource::Unspecified) {
        WorkRequestSource::ProviderProactive => "provider_proactive".into(),
        WorkRequestSource::User => "user".into(),
        WorkRequestSource::ParentDelegation => "parent_delegation".into(),
        WorkRequestSource::ChildCompletionWake => "child_completion_wake".into(),
        WorkRequestSource::Unspecified => "unspecified".into(),
    }
}

fn work_request_status_str(status: i32) -> String {
    match WorkRequestStatus::try_from(status).unwrap_or(WorkRequestStatus::Unspecified) {
        WorkRequestStatus::Queued => "queued".into(),
        WorkRequestStatus::Running => "running".into(),
        WorkRequestStatus::Completed => "completed".into(),
        WorkRequestStatus::Failed => "failed".into(),
        WorkRequestStatus::Cancelled => "cancelled".into(),
        WorkRequestStatus::Interrupted => "interrupted".into(),
        WorkRequestStatus::Uncertain => "uncertain".into(),
        WorkRequestStatus::Unspecified => "unspecified".into(),
    }
}

fn delegation_status_str(status: i32) -> String {
    match DelegationStatus::try_from(status).unwrap_or(DelegationStatus::Unspecified) {
        DelegationStatus::Active => "active".into(),
        DelegationStatus::Completed => "completed".into(),
        DelegationStatus::Blocked => "blocked".into(),
        DelegationStatus::Failed => "failed".into(),
        DelegationStatus::Cancelled => "cancelled".into(),
        DelegationStatus::Unspecified => "unspecified".into(),
    }
}

fn request_kind_str(kind: i32) -> String {
    match RuntimeRequestKind::try_from(kind).unwrap_or(RuntimeRequestKind::Unspecified) {
        RuntimeRequestKind::Permission => "permission".into(),
        RuntimeRequestKind::Question => "question".into(),
        RuntimeRequestKind::Unspecified => "unspecified".into(),
    }
}

fn request_status_str(status: i32) -> String {
    match RuntimeRequestStatus::try_from(status).unwrap_or(RuntimeRequestStatus::Unspecified) {
        RuntimeRequestStatus::Pending => "pending".into(),
        RuntimeRequestStatus::Answered => "answered".into(),
        RuntimeRequestStatus::Expired => "expired".into(),
        RuntimeRequestStatus::Cancelled => "cancelled".into(),
        RuntimeRequestStatus::Unspecified => "unspecified".into(),
    }
}

fn parse_file_scope(scope: &str) -> i32 {
    match scope {
        "session_repo" => FileScope::SessionRepo as i32,
        "workspace_root" => FileScope::WorkspaceRoot as i32,
        _ => FileScope::Unspecified as i32,
    }
}

fn parse_terminal_scope(scope: &str) -> i32 {
    match scope {
        "session_scoped" => TerminalScope::SessionScoped as i32,
        "workspace_root" => TerminalScope::WorkspaceRoot as i32,
        _ => TerminalScope::Unspecified as i32,
    }
}

fn terminal_scope_str(scope: i32) -> String {
    match TerminalScope::try_from(scope).unwrap_or(TerminalScope::Unspecified) {
        TerminalScope::SessionScoped => "session_scoped".into(),
        TerminalScope::WorkspaceRoot => "workspace_root".into(),
        TerminalScope::Unspecified => "unspecified".into(),
    }
}

pub fn conversation_summary_to_dto(summary: ConversationSummary) -> ConversationSummaryDto {
    ConversationSummaryDto {
        conversation_id: summary.conversation_id,
        workspace_id: summary.workspace_id,
        profile_id: summary.profile_id,
        session_id: summary.session_id,
        parent_conversation_id: summary.parent_conversation_id,
        pull_request_id: summary.pull_request_id,
        kind: conversation_kind_str(summary.kind),
        title: summary.title,
        provider_instance_id: summary.provider_instance_id,
        pinned_refs_json: summary.pinned_refs_json,
        active_background_task_count: summary.active_background_task_count,
        active_attempt_status: attempt_status_str(summary.active_attempt_status),
        queued_count: summary.queued_count,
        pending_request_count: summary.pending_request_count,
        blocked: summary.blocked,
        revision: summary.revision,
        created_at_ms: summary.created_at_ms,
        updated_at_ms: summary.updated_at_ms,
    }
}

fn timeline_to_dto(item: TimelineItem) -> TimelineItemDto {
    TimelineItemDto {
        item_id: item.item_id,
        conversation_id: item.conversation_id,
        item_seq: item.item_seq,
        role: item.role,
        kind: item.kind,
        content: item.content,
        anchors_json: item.anchors_json,
        attempt_id: item.attempt_id,
        metadata_json: item.metadata_json,
        created_at_ms: item.created_at_ms,
    }
}

fn work_request_to_dto(req: WorkRequestRecord) -> WorkRequestDto {
    WorkRequestDto {
        owner_attempt_id: req.owner_attempt_id,
        request_id: req.request_id,
        command_id: req.command_id,
        conversation_id: req.conversation_id,
        source_kind: work_request_source_str(req.source_kind),
        provider_instance_id: req.provider_instance_id,
        model: req.model,
        effort: req.effort,
        options_json: req.options_json,
        target_repos: req.target_repos,
        anchors_json: req.anchors_json,
        prompt: req.prompt,
        wake_depth: req.wake_depth,
        status: work_request_status_str(req.status),
        created_at_ms: req.created_at_ms,
        updated_at_ms: req.updated_at_ms,
    }
}

fn attempt_to_dto(att: AttemptRecord) -> AttemptDto {
    AttemptDto {
        attempt_id: att.attempt_id,
        request_id: att.request_id,
        attempt_no: att.attempt_no,
        status: attempt_status_str(att.status),
        cwd: att.cwd,
        locked_repos: att.locked_repos,
        process_pid: att.process_pid,
        process_start_ms: att.process_start_ms,
        native_conversation_id: att.native_conversation_id,
        native_turn_id: att.native_turn_id,
        summary: att.summary,
        error_message: att.error_message,
        created_at_ms: att.created_at_ms,
        acknowledged_at_ms: att.acknowledged_at_ms,
        completed_at_ms: att.completed_at_ms,
        usage_json: att.usage_json,
    }
}

fn delegation_to_dto(del: DelegationRecord) -> DelegationDto {
    DelegationDto {
        delegation_id: del.delegation_id,
        session_id: del.session_id,
        parent_conversation_id: del.parent_conversation_id,
        parent_attempt_id: del.parent_attempt_id,
        child_conversation_id: del.child_conversation_id,
        child_request_id: del.child_request_id,
        batch_id: del.batch_id,
        wake_parent: del.wake_parent,
        status: delegation_status_str(del.status),
        result_summary: del.result_summary,
        created_at_ms: del.created_at_ms,
        settled_at_ms: del.settled_at_ms,
    }
}

fn runtime_request_to_dto(req: RuntimeRequestRecord) -> RuntimeRequestDto {
    RuntimeRequestDto {
        runtime_request_id: req.runtime_request_id,
        attempt_id: req.attempt_id,
        conversation_id: req.conversation_id,
        native_request_id: req.native_request_id,
        kind: request_kind_str(req.kind),
        status: request_status_str(req.status),
        title: req.title,
        detail: req.detail,
        options: req.options,
        decision: req.decision,
        answer_json: req.answer_json,
        created_at_ms: req.created_at_ms,
        resolved_at_ms: req.resolved_at_ms,
    }
}

fn conversation_snapshot_to_dto(
    snap: ConversationSnapshot,
) -> Result<ConversationSnapshotDto, String> {
    let summary = snap
        .summary
        .map(conversation_summary_to_dto)
        .ok_or_else(|| "host omitted conversation summary".to_owned())?;
    Ok(ConversationSnapshotDto {
        background_tasks: snap
            .background_tasks
            .into_iter()
            .map(|task| BackgroundTaskDto {
                task_id: task.task_id,
                kind: task.kind,
                title: task.title,
                status: task.status,
                detail: task.detail,
                started_at_ms: task.started_at_ms,
            })
            .collect(),
        summary,
        high_water_seq: snap.high_water_seq,
        items: snap.items.into_iter().map(timeline_to_dto).collect(),
        work_requests: snap
            .work_requests
            .into_iter()
            .map(work_request_to_dto)
            .collect(),
        attempts: snap.attempts.into_iter().map(attempt_to_dto).collect(),
        pending_requests: snap
            .pending_requests
            .into_iter()
            .map(runtime_request_to_dto)
            .collect(),
        pending_child_request_ids: snap.pending_child_request_ids,
        delegations: snap
            .delegations
            .into_iter()
            .map(delegation_to_dto)
            .collect(),
        artifact_publications: snap
            .artifact_publications
            .into_iter()
            .map(|publication| ArtifactPublicationDto {
                artifact_id: publication.artifact_id,
                rev: publication.rev,
                title: publication.title,
                mime_type: publication.mime_type,
                summary: publication.summary,
                created_at_ms: publication.created_at_ms,
            })
            .collect(),
    })
}

fn event_to_dto(env: EventEnvelope) -> EventEnvelopeDto {
    EventEnvelopeDto {
        seq: env.seq,
        scope: env.scope,
        kind: env.kind,
        payload_json: env.payload_json,
        resnapshot_required: env.resnapshot_required,
    }
}

fn terminal_to_dto(info: TerminalInfo) -> TerminalInfoDto {
    TerminalInfoDto {
        terminal_id: info.terminal_id,
        scope: terminal_scope_str(info.scope),
        workspace_id: info.workspace_id,
        session_id: info.session_id,
        repo_name: info.repo_name,
        cwd: info.cwd,
        cols: info.cols,
        rows: info.rows,
        label: info.label,
        alive: info.alive,
    }
}

#[cfg(test)]
mod tests {
    use super::{HostClientCache, is_transport_error};
    use std::path::PathBuf;

    #[test]
    fn cache_hits_for_matching_socket_and_misses_when_socket_changes() {
        let mut cache = HostClientCache::<&'static str>::default();
        let socket_a = PathBuf::from("/tmp/devcroft-a.sock");
        let socket_b = PathBuf::from("/tmp/devcroft-b.sock");

        let gen1 = cache.store(socket_a.clone(), "client-a");
        assert_eq!(cache.get(&socket_a), Some(("client-a", gen1)));
        assert_eq!(cache.get(&socket_a), Some(("client-a", gen1)));
        assert_eq!(cache.get(&socket_b), None);

        let gen2 = cache.store(socket_b.clone(), "client-b");
        assert!(gen2 > gen1);
        assert_eq!(cache.get(&socket_a), None);
        assert_eq!(cache.get(&socket_b), Some(("client-b", gen2)));
    }

    #[test]
    fn generation_guarded_invalidation_ignores_stale_generation_and_clears_matching() {
        let mut cache = HostClientCache::<&'static str>::default();
        let socket = PathBuf::from("/tmp/devcroft.sock");

        let old_gen = cache.store(socket.clone(), "client-1");
        let new_gen = cache.store(socket.clone(), "client-2");
        assert!(new_gen > old_gen);

        cache.invalidate_if_generation(old_gen);
        assert_eq!(cache.get(&socket), Some(("client-2", new_gen)));

        cache.invalidate_if_generation(new_gen);
        assert_eq!(cache.get(&socket), None);
    }

    #[test]
    fn unconditional_invalidation_clears_slot_and_preserves_monotonic_generation() {
        let mut cache = HostClientCache::<&'static str>::default();
        let socket = PathBuf::from("/tmp/devcroft.sock");

        let gen1 = cache.store(socket.clone(), "client-1");
        cache.invalidate();
        assert_eq!(cache.get(&socket), None);

        let gen2 = cache.store(socket.clone(), "client-2");
        assert!(gen2 > gen1);
        assert_eq!(cache.get(&socket), Some(("client-2", gen2)));
    }

    #[test]
    fn transport_error_detection_matches_connection_failures_only() {
        assert!(is_transport_error("transport error"));
        assert!(is_transport_error("broken pipe"));
        assert!(is_transport_error("connection reset by peer"));
        assert!(is_transport_error("h2 protocol error: stream closed"));
        assert!(is_transport_error("channel closed"));
        assert!(is_transport_error("status: Unavailable"));
        assert!(!is_transport_error("workspace not found"));
        assert!(!is_transport_error("invalid argument: empty title"));
    }
}
