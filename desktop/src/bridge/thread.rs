use crate::bridge::{EventEnvelopeDto, EventSubscription, call_host, call_host_retryable};
use devcroft_protocol::v1::{
    AnswerRequestRequest, ArtifactPublication, AttemptRecord, AttemptStatus, BackgroundTaskRecord,
    CancelAttemptRequest, ColdWake, ConversationKind, ConversationSnapshot, ConversationSummary,
    CreateConversationRequest, DelegateChildRequest, DelegationRecord, DelegationStatus,
    DeleteGeneralChatRequest, EnqueueWorkRequest, GetConversationRequest, ListConversationsRequest,
    RenameConversationRequest, ResolveUncertainAttemptRequest, RetryAttemptRequest,
    RuntimeRequestKind, RuntimeRequestRecord, RuntimeRequestStatus, StartReviewRequest,
    StopBackgroundWorkRequest, SubscribeEventsRequest, TimelineItem, WorkRequestRecord,
    WorkRequestSource, WorkRequestStatus,
};
use nsh_core::prelude::*;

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
    pub cancelled_while_queued: bool,
    pub retryable: bool,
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

impl From<ArtifactPublication> for ArtifactPublicationDto {
    fn from(publication: ArtifactPublication) -> Self {
        Self {
            artifact_id: publication.artifact_id,
            rev: publication.rev,
            title: publication.title,
            mime_type: publication.mime_type,
            summary: publication.summary,
            created_at_ms: publication.created_at_ms,
        }
    }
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

impl From<BackgroundTaskRecord> for BackgroundTaskDto {
    fn from(task: BackgroundTaskRecord) -> Self {
        Self {
            task_id: task.task_id,
            kind: task.kind,
            title: task.title,
            status: task.status,
            detail: task.detail,
            started_at_ms: task.started_at_ms,
        }
    }
}

#[derive(JsObject)]
pub struct ColdWakeDto {
    pub last_activity_at_ms: i64,
    pub last_context_used_tokens: i64,
    pub last_context_capacity_tokens: i64,
    pub cache_ttl_ms: i64,
    pub cache_likely_expired: bool,
}

impl From<ColdWake> for ColdWakeDto {
    fn from(wake: ColdWake) -> Self {
        Self {
            last_activity_at_ms: wake.last_activity_at_ms,
            last_context_used_tokens: wake.last_context_used_tokens as i64,
            last_context_capacity_tokens: wake.last_context_capacity_tokens as i64,
            cache_ttl_ms: wake.cache_ttl_ms,
            cache_likely_expired: wake.cache_likely_expired,
        }
    }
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

impl From<ConversationSummary> for ConversationSummaryDto {
    fn from(summary: ConversationSummary) -> Self {
        Self {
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
}

impl From<TimelineItem> for TimelineItemDto {
    fn from(item: TimelineItem) -> Self {
        Self {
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
}

impl From<WorkRequestRecord> for WorkRequestDto {
    fn from(req: WorkRequestRecord) -> Self {
        Self {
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
            cancelled_while_queued: req.cancelled_while_queued,
            retryable: req.retryable,
        }
    }
}

impl From<AttemptRecord> for AttemptDto {
    fn from(att: AttemptRecord) -> Self {
        Self {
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
}

impl From<DelegationRecord> for DelegationDto {
    fn from(del: DelegationRecord) -> Self {
        Self {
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
}

impl From<RuntimeRequestRecord> for RuntimeRequestDto {
    fn from(req: RuntimeRequestRecord) -> Self {
        Self {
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
}

impl TryFrom<ConversationSnapshot> for ConversationSnapshotDto {
    type Error = String;
    fn try_from(snap: ConversationSnapshot) -> Result<Self, Self::Error> {
        let summary = snap
            .summary
            .map(ConversationSummaryDto::from)
            .ok_or_else(|| "host omitted conversation summary".to_owned())?;
        Ok(Self {
            warm_compaction_milestone: snap.warm_compaction_milestone,
            cold_wake: snap.cold_wake.map(ColdWakeDto::from),
            background_tasks: snap
                .background_tasks
                .into_iter()
                .map(BackgroundTaskDto::from)
                .collect(),
            summary,
            high_water_seq: snap.high_water_seq,
            items: snap.items.into_iter().map(TimelineItemDto::from).collect(),
            work_requests: snap
                .work_requests
                .into_iter()
                .map(WorkRequestDto::from)
                .collect(),
            attempts: snap.attempts.into_iter().map(AttemptDto::from).collect(),
            pending_requests: snap
                .pending_requests
                .into_iter()
                .map(RuntimeRequestDto::from)
                .collect(),
            pending_child_request_ids: snap.pending_child_request_ids,
            delegations: snap
                .delegations
                .into_iter()
                .map(DelegationDto::from)
                .collect(),
            artifact_publications: snap
                .artifact_publications
                .into_iter()
                .map(ArtifactPublicationDto::from)
                .collect(),
            live_trace_json: snap.live_trace_json,
        })
    }
}

#[derive(JsObject)]
pub struct ThreadListConversationsInput {
    pub workspace_id: String,
    pub profile_id: String,
    pub session_id: String,
    pub kind: String,
}

#[derive(JsObject)]
pub struct ThreadGetConversationInput {
    pub workspace_id: String,
    pub profile_id: String,
    pub conversation_id: String,
    pub limit: Option<i32>,
    pub before_item_seq: Option<i64>,
}

#[derive(JsObject)]
pub struct ThreadCreateConversationInput {
    pub workspace_id: String,
    pub profile_id: String,
    pub session_id: String,
    pub parent_conversation_id: String,
    pub pull_request_id: String,
    pub kind: String,
    pub title: String,
    pub provider_instance_id: String,
}

#[derive(JsObject)]
pub struct ThreadDeleteGeneralChatInput {
    pub profile_id: String,
    pub conversation_id: String,
}

#[derive(JsObject)]
pub struct ThreadRolloverInput {
    pub workspace_id: String,
    pub conversation_id: String,
}

#[derive(JsObject)]
pub struct ThreadRenameConversationInput {
    pub workspace_id: String,
    pub profile_id: String,
    pub conversation_id: String,
    pub title: String,
}

#[derive(JsObject)]
pub struct ThreadEnqueueWorkInput {
    pub command_id: String,
    pub workspace_id: String,
    pub profile_id: String,
    pub conversation_id: String,
    pub provider_instance_id: String,
    pub model: String,
    pub effort: String,
    pub options_json: String,
    pub prompt: String,
    pub target_repos: Vec<String>,
    pub anchors_json: String,
    pub expected_revision: Option<i64>,
}

#[derive(JsObject)]
pub struct ThreadCancelAttemptInput {
    pub workspace_id: String,
    pub profile_id: String,
    pub attempt_id: String,
}

#[derive(JsObject)]
pub struct ThreadCancelQueuedWorkInput {
    pub workspace_id: String,
    pub profile_id: String,
    pub request_id: String,
}

#[derive(JsObject)]
pub struct ThreadStopBackgroundWorkInput {
    pub workspace_id: String,
    pub profile_id: String,
    pub owner_attempt_id: String,
}

#[derive(JsObject)]
pub struct ThreadRetryAttemptInput {
    pub workspace_id: String,
    pub profile_id: String,
    pub request_id: String,
}

#[derive(JsObject)]
pub struct ThreadResolveUncertainAttemptInput {
    pub workspace_id: String,
    pub profile_id: String,
    pub attempt_id: String,
    pub resolution: String,
    pub note: String,
}

#[derive(JsObject)]
pub struct BriefSourceDto {
    pub source_id: String,
    pub excerpt: String,
}

#[derive(JsObject)]
pub struct BriefSourcesInput {
    pub workspace_id: String,
    pub session_id: String,
}

#[derive(JsObject)]
pub struct ThreadDelegateChildInput {
    pub brief_source_ids: Vec<String>,
    pub command_id: String,
    pub workspace_id: String,
    pub session_id: String,
    pub title: String,
    pub prompt: String,
    pub provider_instance_id: String,
    pub model: String,
    pub effort: String,
    pub options_json: String,
    pub target_repos: Vec<String>,
}

#[derive(JsObject)]
pub struct ThreadStartReviewInput {
    pub command_id: String,
    pub workspace_id: String,
    pub session_id: String,
    pub prompt: String,
    pub provider_instance_id: String,
    pub model: String,
    pub effort: String,
    pub target_repos: Vec<String>,
}

#[derive(JsObject)]
pub struct ThreadAnswerRequestInput {
    pub workspace_id: String,
    pub profile_id: String,
    pub runtime_request_id: String,
    pub decision: String,
    pub answer_json: String,
}

#[derive(JsObject)]
pub struct ThreadSubscribeEventsInput {
    pub workspace_id: String,
    pub profile_id: String,
    pub scope: String,
    pub after_seq: i64,
}

/// Conversation, execution, approval, and live event stream operations.
#[module]
pub struct ThreadHost;

#[module]
impl ThreadHost {
    /// Lists conversations in a workspace or profile scope.
    pub async fn list_conversations(
        input: ThreadListConversationsInput,
    ) -> Result<Vec<ConversationSummaryDto>, String> {
        let ThreadListConversationsInput {
            workspace_id,
            profile_id,
            session_id,
            kind,
        } = input;
        let kind_val = parse_conversation_kind(&kind);
        let resp = call_host_retryable(move |client| async move {
            client
                .thread_service()
                .list_conversations(ListConversationsRequest {
                    workspace_id,
                    profile_id,
                    session_id,
                    kind: kind_val,
                })
                .await
        })
        .await?;
        Ok(resp
            .conversations
            .into_iter()
            .map(ConversationSummaryDto::from)
            .collect())
    }

    /// Fetches a conversation snapshot including timeline items, work requests, attempts, and pending approvals.
    pub async fn get_conversation(
        input: ThreadGetConversationInput,
    ) -> Result<ConversationSnapshotDto, String> {
        let ThreadGetConversationInput {
            workspace_id,
            profile_id,
            conversation_id,
            limit,
            before_item_seq,
        } = input;
        let snap = call_host_retryable(move |client| async move {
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
        })
        .await?;
        ConversationSnapshotDto::try_from(snap)
    }

    /// Creates a new conversation (such as a general chat or PR review).
    pub async fn create_conversation(
        input: ThreadCreateConversationInput,
    ) -> Result<ConversationSnapshotDto, String> {
        let ThreadCreateConversationInput {
            workspace_id,
            profile_id,
            session_id,
            parent_conversation_id,
            pull_request_id,
            kind,
            title,
            provider_instance_id,
        } = input;
        let kind_val = parse_conversation_kind(&kind);
        let snap = call_host(move |client| async move {
            client
                .thread_service()
                .create_conversation(CreateConversationRequest {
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
        })
        .await?;
        ConversationSnapshotDto::try_from(snap)
    }

    /// Permanently deletes a standalone general chat when no attempt is active or uncertain.
    pub async fn delete_general_chat(input: ThreadDeleteGeneralChatInput) -> Result<bool, String> {
        let ThreadDeleteGeneralChatInput {
            profile_id,
            conversation_id,
        } = input;
        let response = call_host(move |client| async move {
            client
                .thread_service()
                .delete_general_chat(DeleteGeneralChatRequest {
                    profile_id,
                    conversation_id,
                })
                .await
        })
        .await?;
        Ok(response.deleted)
    }

    /// Saves a handoff and starts the next turn in a fresh provider session.
    pub async fn rollover_conversation_context(input: ThreadRolloverInput) -> Result<(), String> {
        call_host(move |client| async move {
            client
                .thread_service()
                .rollover_conversation_context(
                    devcroft_protocol::v1::RolloverConversationContextRequest {
                        workspace_id: input.workspace_id,
                        conversation_id: input.conversation_id,
                    },
                )
                .await
        })
        .await
        .map(|_| ())
    }

    /// Renames a conversation (general chat when `workspace_id` is empty).
    pub async fn rename_conversation(
        input: ThreadRenameConversationInput,
    ) -> Result<ConversationSummaryDto, String> {
        let ThreadRenameConversationInput {
            workspace_id,
            profile_id,
            conversation_id,
            title,
        } = input;
        let summary = call_host(move |client| async move {
            client
                .thread_service()
                .rename_conversation(RenameConversationRequest {
                    workspace_id,
                    profile_id,
                    conversation_id,
                    title,
                })
                .await
        })
        .await?;
        Ok(ConversationSummaryDto::from(summary))
    }

    /// Enqueues a user prompt on a conversation and dispatches a provider turn.
    pub async fn enqueue_work(
        input: ThreadEnqueueWorkInput,
    ) -> Result<EnqueueWorkResultDto, String> {
        let ThreadEnqueueWorkInput {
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
            expected_revision,
        } = input;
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
        })
        .await?;
        Ok(EnqueueWorkResultDto {
            work_request: resp.work_request.map(WorkRequestDto::from),
            attempt: resp.attempt.map(AttemptDto::from),
            user_item: resp.user_item.map(TimelineItemDto::from),
            conversation_revision: resp.conversation_revision,
            deduplicated: resp.deduplicated,
        })
    }

    /// Cancels an attempt in a workspace or general conversation.
    pub async fn cancel_attempt(
        input: ThreadCancelAttemptInput,
    ) -> Result<CancelAttemptResultDto, String> {
        let ThreadCancelAttemptInput {
            workspace_id,
            profile_id,
            attempt_id,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .thread_service()
                .cancel_attempt(CancelAttemptRequest {
                    workspace_id,
                    profile_id,
                    attempt_id,
                })
                .await
        })
        .await?;
        Ok(CancelAttemptResultDto {
            attempt: resp.attempt.map(AttemptDto::from),
            deduplicated: resp.deduplicated,
        })
    }

    /// Cancels a queued work request before it starts running and removes its pending user item.
    pub async fn cancel_queued_work(
        input: ThreadCancelQueuedWorkInput,
    ) -> Result<CancelQueuedWorkResultDto, String> {
        let ThreadCancelQueuedWorkInput {
            workspace_id,
            profile_id,
            request_id,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .thread_service()
                .cancel_queued_work(devcroft_protocol::v1::CancelQueuedWorkRequest {
                    workspace_id,
                    profile_id,
                    request_id,
                })
                .await
        })
        .await?;
        Ok(CancelQueuedWorkResultDto {
            work_request: resp.work_request.map(WorkRequestDto::from),
            deduplicated: resp.deduplicated,
        })
    }

    /// Stops all work sharing this execution owner.
    pub async fn stop_background_work(
        input: ThreadStopBackgroundWorkInput,
    ) -> Result<CancelAttemptResultDto, String> {
        let ThreadStopBackgroundWorkInput {
            workspace_id,
            profile_id,
            owner_attempt_id,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .thread_service()
                .stop_background_work(StopBackgroundWorkRequest {
                    workspace_id,
                    profile_id,
                    owner_attempt_id,
                })
                .await
        })
        .await?;
        Ok(CancelAttemptResultDto {
            attempt: resp.attempt.map(AttemptDto::from),
            deduplicated: resp.deduplicated,
        })
    }

    /// Retries a failed, interrupted, or cancelled work request.
    pub async fn retry_attempt(
        input: ThreadRetryAttemptInput,
    ) -> Result<RetryAttemptResultDto, String> {
        let ThreadRetryAttemptInput {
            workspace_id,
            profile_id,
            request_id,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .thread_service()
                .retry_attempt(RetryAttemptRequest {
                    workspace_id,
                    profile_id,
                    request_id,
                })
                .await
        })
        .await?;
        Ok(RetryAttemptResultDto {
            work_request: resp.work_request.map(WorkRequestDto::from),
            attempt: resp.attempt.map(AttemptDto::from),
            deduplicated: resp.deduplicated,
        })
    }

    /// Resolves an uncertain write attempt and releases its retained repository write locks.
    pub async fn resolve_uncertain_attempt(
        input: ThreadResolveUncertainAttemptInput,
    ) -> Result<ResolveUncertainResultDto, String> {
        let ThreadResolveUncertainAttemptInput {
            workspace_id,
            profile_id,
            attempt_id,
            resolution,
            note,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .thread_service()
                .resolve_uncertain_attempt(ResolveUncertainAttemptRequest {
                    workspace_id,
                    profile_id,
                    attempt_id,
                    resolution,
                    note,
                })
                .await
        })
        .await?;
        Ok(ResolveUncertainResultDto {
            attempt: resp.attempt.map(AttemptDto::from),
            released_repos: resp.released_repos,
            deduplicated: resp.deduplicated,
        })
    }

    /// Lists eligible parent excerpts and individually selectable references.
    pub async fn list_brief_sources(
        input: BriefSourcesInput,
    ) -> Result<Vec<BriefSourceDto>, String> {
        let resp = call_host_retryable(move |client| async move {
            client
                .thread_service()
                .list_brief_sources(devcroft_protocol::v1::ListBriefSourcesRequest {
                    workspace_id: input.workspace_id,
                    session_id: input.session_id,
                })
                .await
        })
        .await?;
        Ok(resp
            .sources
            .into_iter()
            .map(|s| BriefSourceDto {
                source_id: s.source_id,
                excerpt: s.excerpt,
            })
            .collect())
    }

    /// Atomically creates a developer-initiated child thread, records a delegation with
    /// `wake_parent = false`, posts its coordination card to Main, and admits the initial request.
    pub async fn delegate_child(
        input: ThreadDelegateChildInput,
    ) -> Result<DelegateChildResultDto, String> {
        let ThreadDelegateChildInput {
            brief_source_ids,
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
        } = input;
        let resp = call_host(move |client| async move {
            client
                .thread_service()
                .delegate_child(DelegateChildRequest {
                    brief_source_ids,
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
        })
        .await?;
        let conversation = resp
            .conversation
            .map(ConversationSnapshotDto::try_from)
            .transpose()?;
        Ok(DelegateChildResultDto {
            conversation,
            work_request: resp.work_request.map(WorkRequestDto::from),
            delegation: resp.delegation.map(DelegationDto::from),
            deduplicated: resp.deduplicated,
        })
    }

    /// Starts an independent fresh-context code review in a disposable snapshot.
    pub async fn start_review(
        input: ThreadStartReviewInput,
    ) -> Result<StartReviewResultDto, String> {
        let ThreadStartReviewInput {
            command_id,
            workspace_id,
            session_id,
            prompt,
            provider_instance_id,
            model,
            effort,
            target_repos,
        } = input;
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
        })
        .await?;
        let conversation = resp
            .conversation
            .map(ConversationSnapshotDto::try_from)
            .transpose()?;
        Ok(StartReviewResultDto {
            conversation,
            work_request: resp.work_request.map(WorkRequestDto::from),
            deduplicated: resp.deduplicated,
        })
    }

    /// Answers a pending runtime permission or question request from a provider turn.
    pub async fn answer_request(
        input: ThreadAnswerRequestInput,
    ) -> Result<RuntimeRequestDto, String> {
        let ThreadAnswerRequestInput {
            workspace_id,
            profile_id,
            runtime_request_id,
            decision,
            answer_json,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .thread_service()
                .answer_request(AnswerRequestRequest {
                    workspace_id,
                    profile_id,
                    runtime_request_id,
                    decision,
                    answer_json,
                })
                .await
        })
        .await?;
        resp.request
            .map(RuntimeRequestDto::from)
            .ok_or_else(|| "host omitted runtime request record".to_owned())
    }

    /// Subscribes to live host events for a workspace or conversation scope.
    pub async fn subscribe_events(
        input: ThreadSubscribeEventsInput,
        on_event: Callback<EventEnvelopeDto>,
        on_error: Callback<String>,
    ) -> Result<EventSubscription, String> {
        let ThreadSubscribeEventsInput {
            workspace_id,
            profile_id,
            scope,
            after_seq,
        } = input;
        EventSubscription::subscribe(
            move |client| async move {
                client
                    .thread_service()
                    .subscribe_events(SubscribeEventsRequest {
                        workspace_id,
                        profile_id,
                        scope,
                        after_seq,
                    })
                    .await
            },
            on_event,
            on_error,
        )
        .await
    }
}
