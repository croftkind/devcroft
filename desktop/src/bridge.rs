use std::{
    env,
    future::Future,
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use devcroft_client::{HostClient, Paths};
use devcroft_protocol::v1::GetUsageSummaryRequest;
use devcroft_protocol::{
    HostInfo,
    v1::{
        AnswerRequestRequest, ArtifactRecord, AttemptRecord, AttemptStatus, CancelAttemptRequest,
        CloseTerminalRequest, ConversationKind, ConversationSnapshot, ConversationSummary,
        CreateConversationRequest, CreateEntryRequest, DataDirectoryInfo, DelegateChildRequest,
        DelegationRecord, DelegationStatus, DeleteEntryRequest, DeleteGeneralChatRequest,
        DeleteProfileRequest, EnqueueWorkRequest, EventEnvelope, FileEntry, FileScope,
        FileSearchMatch, GetArtifactAssetRequest, GetArtifactRequest, GetConversationRequest,
        GetDataDirectoryRequest, GetGitHubAccountRequest, ListArtifactRevisionsRequest,
        ListArtifactsRequest, ListConversationsRequest, ListFilesRequest, ListProfilesRequest,
        ListProviderModelsRequest, ListProviderModelsResponse, ListTerminalsRequest,
        OpenGitHubLoginRequest, OpenProviderLoginRequest, OpenTerminalRequest, Profile,
        ProviderAvailability, ProviderEffortOption, ProviderInstance, ProviderInstanceInput,
        ProviderKind, ProviderModelInfo, ReadFileRequest, RenameConversationRequest,
        RenameEntryRequest, ResolveUncertainAttemptRequest, RetryAttemptRequest,
        RuntimeRequestKind, RuntimeRequestRecord, RuntimeRequestStatus, SaveFileRequest,
        SearchFilesRequest, SetDataDirectoryRequest, StartReviewRequest, StopBackgroundWorkRequest,
        SubscribeEventsRequest, TerminalInfo, TerminalScope, TimelineItem, UpsertProfileRequest,
        WorkRequestRecord, WorkRequestSource, WorkRequestStatus, WorkspaceFileRef,
    },
};
use nsh_core::prelude::*;
use tokio_stream::StreamExt;

use devcroft_protocol::v1::{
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

static SHARED_HOST_CLIENT: OnceLock<std::sync::Mutex<HostClientCache>> = OnceLock::new();
static CONNECT_FLIGHT: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
static CACHED_PATHS: OnceLock<std::sync::Mutex<Option<Paths>>> = OnceLock::new();

fn shared_client_slot() -> &'static std::sync::Mutex<HostClientCache> {
    SHARED_HOST_CLIENT.get_or_init(|| std::sync::Mutex::new(HostClientCache::default()))
}

fn connect_flight_lock() -> &'static tokio::sync::Mutex<()> {
    CONNECT_FLIGHT.get_or_init(|| tokio::sync::Mutex::new(()))
}

fn cached_paths() -> Result<Paths, String> {
    let slot = CACHED_PATHS.get_or_init(|| std::sync::Mutex::new(None));
    if let Some(paths) = slot.lock().expect("paths cache lock").clone() {
        return Ok(paths);
    }
    let paths = Paths::from_environment().map_err(|error| format!("{error:#}"))?;
    *slot.lock().expect("paths cache lock") = Some(paths.clone());
    Ok(paths)
}

pub fn invalidate_cached_paths() {
    if let Some(slot) = CACHED_PATHS.get() {
        *slot.lock().expect("paths cache lock") = None;
    }
}

pub async fn invalidate_cached_client() {
    shared_client_slot()
        .lock()
        .expect("host client cache lock")
        .invalidate();
}

pub async fn invalidate_cached_client_if_generation(generation: u64) {
    shared_client_slot()
        .lock()
        .expect("host client cache lock")
        .invalidate_if_generation(generation);
}

fn is_transport_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("transport error")
        || lower.contains("broken pipe")
        || lower.contains("connection reset")
        || lower.contains("connection refused")
        || lower.contains("h2 protocol error")
        || lower.contains("channel closed")
        || lower.contains("error trying to connect")
        || lower.contains("unavailable")
}

pub async fn connect_client_async() -> Result<(HostClient, HostInfo), String> {
    let paths = cached_paths()?;
    let _flight = connect_flight_lock().lock().await;
    let (client, info) = devcroft_client::connect_or_start_async(&paths)
        .await
        .map_err(|error| format!("{error:#}"))?;
    shared_client_slot()
        .lock()
        .expect("host client cache lock")
        .store(paths.socket, client.clone());
    Ok((client, info))
}

pub async fn connect_existing_async() -> Result<Option<HostClient>, String> {
    let paths = cached_paths()?;
    if let Some((client, _)) = shared_client_slot()
        .lock()
        .expect("host client cache lock")
        .get(&paths.socket)
    {
        return Ok(Some(client));
    }
    let _flight = connect_flight_lock().lock().await;
    if let Some((client, _)) = shared_client_slot()
        .lock()
        .expect("host client cache lock")
        .get(&paths.socket)
    {
        return Ok(Some(client));
    }
    let client = HostClient::connect_existing(&paths)
        .await
        .map_err(|error| format!("{error:#}"))?;
    if let Some(client) = &client {
        client.hello().await.map_err(|error| format!("{error:#}"))?;
        shared_client_slot()
            .lock()
            .expect("host client cache lock")
            .store(paths.socket, client.clone());
    }
    Ok(client)
}

pub async fn client_with_generation_async() -> Result<(HostClient, u64), String> {
    let paths = cached_paths()?;
    if let Some(cached) = shared_client_slot()
        .lock()
        .expect("host client cache lock")
        .get(&paths.socket)
    {
        return Ok(cached);
    }
    let _flight = connect_flight_lock().lock().await;
    if let Some(cached) = shared_client_slot()
        .lock()
        .expect("host client cache lock")
        .get(&paths.socket)
    {
        return Ok(cached);
    }
    let (client, _) = devcroft_client::connect_or_start_async(&paths)
        .await
        .map_err(|error| format!("{error:#}"))?;
    let generation = shared_client_slot()
        .lock()
        .expect("host client cache lock")
        .store(paths.socket, client.clone());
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
    call_host_with_timeout(devcroft_client::DEFAULT_RPC_TIMEOUT, request).await
}

pub(crate) async fn call_host_with_timeout<T, F>(
    timeout: std::time::Duration,
    request: impl FnOnce(HostClient) -> F + Send + 'static,
) -> Result<T, String>
where
    T: Send + 'static,
    F: Future<Output = Result<T, String>> + Send + 'static,
{
    background(async move {
        let (client, generation) = client_with_generation_async().await?;
        let result = match tokio::time::timeout(timeout, request(client)).await {
            Ok(res) => res,
            Err(_) => {
                invalidate_cached_client_if_generation(generation).await;
                Err("Host request timed out".to_owned())
            }
        };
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

pub async fn call_host_retryable<T, F>(
    request: impl Fn(HostClient) -> F + Send + 'static,
) -> Result<T, String>
where
    T: Send + 'static,
    F: Future<Output = Result<T, String>> + Send + 'static,
{
    background(async move {
        for attempt in 0..2 {
            let (client, generation) = client_with_generation_async().await?;
            let result =
                match tokio::time::timeout(devcroft_client::DEFAULT_RPC_TIMEOUT, request(client))
                    .await
                {
                    Ok(res) => res,
                    Err(_) => {
                        invalidate_cached_client_if_generation(generation).await;
                        Err("Host request timed out".to_owned())
                    }
                };
            match result {
                Ok(val) => return Ok(val),
                Err(err) if is_transport_error(&err) => {
                    invalidate_cached_client_if_generation(generation).await;
                    if attempt == 0 {
                        continue;
                    }
                    return Err(err);
                }
                Err(err) => return Err(err),
            }
        }
        unreachable!()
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
    pub opencode_available: bool,
    pub default_codex_home: String,
    pub default_claude_dir: String,
    pub default_gh_config_dir: String,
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
pub struct ColdWakeDto {
    pub last_activity_at_ms: i64,
    pub last_context_used_tokens: i64,
    pub last_context_capacity_tokens: i64,
    pub cache_ttl_ms: i64,
    pub cache_likely_expired: bool,
}

#[derive(JsObject)]
pub struct ConversationSnapshotDto {
    pub warm_compaction_milestone: String,
    pub cold_wake: Option<ColdWakeDto>,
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
    pub live_trace_json: String,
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
pub struct CancelQueuedWorkResultDto {
    pub work_request: Option<WorkRequestDto>,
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
pub struct SaveFileInput {
    pub workspace_id: String,
    pub scope: String,
    pub session_id: String,
    pub workspace_repo_id: String,
    pub rel_path: String,
    pub content: String,
    pub expected_content_sha256: String,
}

#[derive(JsObject)]
pub struct SaveFileResultDto {
    pub rel_path: String,
    pub content_sha256: String,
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
    pub assets: Vec<ArtifactManifestEntryDto>,
    pub size_bytes: u32,
    pub title: String,
}

#[derive(JsObject)]
pub struct ArtifactManifestEntryDto {
    pub path: String,
    pub mime_type: String,
    pub size_bytes: u32,
    pub sha256: String,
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

impl Drop for EventSubscription {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.cancel();
        }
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
        return "This Devcroft host is out of date. Restart the host and reopen the app."
            .to_owned();
    }
    if error.message().is_empty() {
        return error.code().description().to_owned();
    }
    error.message().to_owned()
}

mod inbox;
pub use inbox::InboxHost;

mod host;
pub use host::HostBridge;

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

mod thread;
pub use thread::ThreadHost;

mod content;
pub use content::ContentHost;

mod terminal;
pub use terminal::TerminalHost;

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
        ProviderKind::Opencode => "opencode".into(),
        ProviderKind::Scripted => "scripted".into(),
        ProviderKind::Unspecified => "unspecified".into(),
    }
}

fn parse_provider_kind(kind: &str) -> i32 {
    match kind {
        "codex" => ProviderKind::Codex as i32,
        "claude" => ProviderKind::Claude as i32,
        "antigravity" => ProviderKind::Antigravity as i32,
        "opencode" => ProviderKind::Opencode as i32,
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
        warm_compaction_milestone: snap.warm_compaction_milestone,
        cold_wake: snap.cold_wake.map(|wake| ColdWakeDto {
            last_activity_at_ms: wake.last_activity_at_ms,
            last_context_used_tokens: wake.last_context_used_tokens as i64,
            last_context_capacity_tokens: wake.last_context_capacity_tokens as i64,
            cache_ttl_ms: wake.cache_ttl_ms,
            cache_likely_expired: wake.cache_likely_expired,
        }),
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
        live_trace_json: snap.live_trace_json,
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
