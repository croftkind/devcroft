use super::task::TaskPullRequestLinkDto;
use crate::bridge::{ConversationSummaryDto, call_host, call_host_retryable};
use devcroft_protocol::v1::{
    CheckoutRepoSpec, CheckoutSessionReposRequest, CleanupArtifact, CleanupDirtyRepoWarning,
    CleanupSessionRequest, CleanupSessionResponse, CreateSessionRequest,
    DiscardSessionChangesRequest, GetSessionDiffRequest, GetSessionDiffResponse, GetSessionRequest,
    RenameSessionRequest, RepoDiff, Session, SessionDiffMode, SessionLinkedTask, SessionRepo,
    SessionSummary, SetSessionPinnedRequest, SwitchSessionPrBranchRequest,
    UpdateSessionRepoBaseRequest,
};
use nsh_core::prelude::*;

#[derive(JsObject)]
pub struct SessionLinkedTaskDto {
    pub implementation: bool,
    pub parent_task_id: String,
    pub task_id: String,
    pub task_number: i64,
    pub title: String,
    pub status: String,
}

impl From<SessionLinkedTask> for SessionLinkedTaskDto {
    fn from(task: SessionLinkedTask) -> Self {
        Self {
            implementation: task.implementation,
            parent_task_id: task.parent_task_id,
            task_id: task.task_id,
            task_number: task.task_number,
            title: task.title,
            status: task.status,
        }
    }
}

#[derive(JsObject)]
pub struct SessionSummaryDto {
    pub pinned: bool,
    pub open_pr_status: String,
    pub latest_attempt_status: String,
    pub session_id: String,
    pub workspace_id: String,
    pub title: String,
    pub linked_tasks: Vec<SessionLinkedTaskDto>,
    pub cleanup_op: String,
    pub cleanup_phase: String,
    pub checkout_ready_count: i32,
    pub checkout_total_count: i32,
    pub checkout_failed_count: i32,
    pub running_thread_count: i32,
    pub pending_approval_count: i32,
    pub blocker_count: i32,
    pub uncertain_count: i32,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(JsObject)]
pub struct SessionRepoDto {
    pub upstream: String,
    pub source_repo_id: String,
    pub workspace_repo_id: String,
    pub repo_name: String,
    pub strategy: String,
    pub canonical_rel_path: String,
    pub branch_name: String,
    pub base_ref: String,
    pub base_oid: String,
    pub checkout_phase: String,
    pub checkout_error: String,
    pub write_lock_attempt_id: String,
    pub latest_checkpoint_oid: String,
    pub modified: bool,
    pub lines_added: i32,
    pub lines_deleted: i32,
    pub updated_at_ms: i64,
    pub local_branches: Vec<String>,
    pub diff_base_ref: Option<String>,
}

#[derive(JsObject)]
pub struct SessionDto {
    pub summary: SessionSummaryDto,
    pub session_rel_path: String,
    pub main_conversation_id: String,
    pub child_conversations: Vec<ConversationSummaryDto>,
    pub review_conversations: Vec<ConversationSummaryDto>,
    pub repos: Vec<SessionRepoDto>,
    pub linked_tasks: Vec<SessionLinkedTaskDto>,
    pub pull_requests: Vec<TaskPullRequestLinkDto>,
}

#[derive(JsObject)]
pub struct CheckoutRepoInputDto {
    pub pr_number: Option<i64>,
    pub continue_branch: Option<bool>,
    pub source_session_id: Option<String>,
    pub workspace_repo_id: String,
    pub base_ref: String,
    pub branch_name: String,
}

#[derive(JsObject)]
pub struct CleanupDirtyRepoWarningDto {
    pub workspace_repo_id: String,
    pub repo_name: String,
    pub local_only_commit_count: i32,
    pub uncommitted_file_count: i32,
}

impl From<CleanupDirtyRepoWarning> for CleanupDirtyRepoWarningDto {
    fn from(w: CleanupDirtyRepoWarning) -> Self {
        Self {
            workspace_repo_id: w.workspace_repo_id,
            repo_name: w.repo_name,
            local_only_commit_count: w.local_only_commit_count,
            uncommitted_file_count: w.uncommitted_file_count,
        }
    }
}

#[derive(JsObject)]
pub struct CleanupArtifactDto {
    pub artifact_id: String,
    pub title: String,
}

impl From<CleanupArtifact> for CleanupArtifactDto {
    fn from(value: CleanupArtifact) -> Self {
        Self {
            artifact_id: value.artifact_id,
            title: value.title,
        }
    }
}

#[derive(JsObject)]
pub struct CleanupSessionResultDto {
    pub session_id: String,
    pub cleanup_op: String,
    pub cleanup_phase: String,
    pub deleted: bool,
    pub warnings: Vec<CleanupDirtyRepoWarningDto>,
    pub artifacts: Vec<CleanupArtifactDto>,
}

#[derive(JsObject)]
pub struct RepoDiffDto {
    pub workspace_repo_id: String,
    pub repo_name: String,
    pub base_oid: String,
    pub head_oid: String,
    pub unified_patch: String,
    pub lines_added: i32,
    pub lines_deleted: i32,
    pub dirty: bool,
    pub base_ref: String,
    pub branch_name: String,
}

impl From<RepoDiff> for RepoDiffDto {
    fn from(r: RepoDiff) -> Self {
        Self {
            workspace_repo_id: r.workspace_repo_id,
            repo_name: r.repo_name,
            base_oid: r.base_oid,
            head_oid: r.head_oid,
            unified_patch: r.unified_patch,
            lines_added: r.lines_added,
            lines_deleted: r.lines_deleted,
            dirty: r.dirty,
            base_ref: r.base_ref,
            branch_name: r.branch_name,
        }
    }
}

#[derive(JsObject)]
pub struct SessionDiffResultDto {
    pub session_id: String,
    pub mode: String,
    pub repos: Vec<RepoDiffDto>,
}

fn parse_diff_mode(mode: &str) -> i32 {
    match mode {
        "uncommitted" => SessionDiffMode::Uncommitted as i32,
        "attempt_checkpoint" => SessionDiffMode::AttemptCheckpoint as i32,
        "against_base" => SessionDiffMode::AgainstBase as i32,
        _ => SessionDiffMode::Unspecified as i32,
    }
}

fn diff_mode_str(mode: i32) -> String {
    match SessionDiffMode::try_from(mode).unwrap_or(SessionDiffMode::Unspecified) {
        SessionDiffMode::AgainstBase => "against_base".into(),
        SessionDiffMode::Uncommitted => "uncommitted".into(),
        SessionDiffMode::AttemptCheckpoint => "attempt_checkpoint".into(),
        SessionDiffMode::Unspecified => "unspecified".into(),
    }
}

impl From<SessionSummary> for SessionSummaryDto {
    fn from(summary: SessionSummary) -> Self {
        Self {
            pinned: summary.pinned,
            open_pr_status: summary.open_pr_status,
            latest_attempt_status: summary.latest_attempt_status,
            session_id: summary.session_id,
            workspace_id: summary.workspace_id,
            title: summary.title,
            linked_tasks: summary
                .linked_tasks
                .into_iter()
                .map(SessionLinkedTaskDto::from)
                .collect(),
            cleanup_op: summary.cleanup_op,
            cleanup_phase: summary.cleanup_phase,
            checkout_ready_count: summary.checkout_ready_count,
            checkout_total_count: summary.checkout_total_count,
            checkout_failed_count: summary.checkout_failed_count,
            running_thread_count: summary.running_thread_count,
            pending_approval_count: summary.pending_approval_count,
            blocker_count: summary.blocker_count,
            uncertain_count: summary.uncertain_count,
            created_at_ms: summary.created_at_ms,
            updated_at_ms: summary.updated_at_ms,
        }
    }
}

impl From<SessionRepo> for SessionRepoDto {
    fn from(repo: SessionRepo) -> Self {
        Self {
            upstream: repo.upstream,
            source_repo_id: repo.source_repo_id,
            workspace_repo_id: repo.workspace_repo_id,
            repo_name: repo.repo_name,
            strategy: repo.strategy,
            canonical_rel_path: repo.canonical_rel_path,
            branch_name: repo.branch_name,
            base_ref: repo.base_ref,
            base_oid: repo.base_oid,
            checkout_phase: repo.checkout_phase,
            checkout_error: repo.checkout_error,
            write_lock_attempt_id: repo.write_lock_attempt_id,
            latest_checkpoint_oid: repo.latest_checkpoint_oid,
            modified: repo.modified,
            lines_added: repo.lines_added,
            lines_deleted: repo.lines_deleted,
            updated_at_ms: repo.updated_at_ms,
            local_branches: repo.local_branches,
            diff_base_ref: (!repo.diff_base_ref.is_empty()).then_some(repo.diff_base_ref),
        }
    }
}

impl TryFrom<Session> for SessionDto {
    type Error = String;
    fn try_from(session: Session) -> Result<Self, Self::Error> {
        Ok(Self {
            summary: SessionSummaryDto::from(session.summary.ok_or("Missing session summary")?),
            session_rel_path: session.session_rel_path,
            main_conversation_id: session.main_conversation_id,
            child_conversations: session
                .child_conversations
                .into_iter()
                .map(ConversationSummaryDto::from)
                .collect(),
            review_conversations: session
                .review_conversations
                .into_iter()
                .map(ConversationSummaryDto::from)
                .collect(),
            repos: session
                .repos
                .into_iter()
                .map(SessionRepoDto::from)
                .collect(),
            linked_tasks: session
                .linked_tasks
                .into_iter()
                .map(SessionLinkedTaskDto::from)
                .collect(),
            pull_requests: session
                .pull_requests
                .into_iter()
                .map(TaskPullRequestLinkDto::from)
                .collect(),
        })
    }
}

impl From<CleanupSessionResponse> for CleanupSessionResultDto {
    fn from(resp: CleanupSessionResponse) -> Self {
        Self {
            session_id: resp.session_id,
            cleanup_op: resp.cleanup_op,
            cleanup_phase: resp.cleanup_phase,
            deleted: resp.deleted,
            warnings: resp
                .warnings
                .into_iter()
                .map(CleanupDirtyRepoWarningDto::from)
                .collect(),
            artifacts: resp.artifacts.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<GetSessionDiffResponse> for SessionDiffResultDto {
    fn from(resp: GetSessionDiffResponse) -> Self {
        Self {
            session_id: resp.session_id,
            mode: diff_mode_str(resp.mode),
            repos: resp.repos.into_iter().map(RepoDiffDto::from).collect(),
        }
    }
}

#[derive(JsObject)]
pub struct WorkspaceCreateSessionInput {
    pub continuation: Option<CheckoutRepoInputDto>,
    pub command_id: String,
    pub workspace_id: String,
    pub task_ids: Vec<String>,
    pub provider_instance_id: String,
    pub initial_prompt: String,
    pub model: String,
    pub effort: String,
    pub options_json: String,
    pub anchors_json: String,
}

impl From<CheckoutRepoInputDto> for CheckoutRepoSpec {
    fn from(repo: CheckoutRepoInputDto) -> Self {
        Self {
            workspace_repo_id: repo.workspace_repo_id,
            base_ref: repo.base_ref,
            branch_name: repo.branch_name,
            pr_number: repo.pr_number.unwrap_or_default(),
            continue_branch: repo.continue_branch.unwrap_or(false),
            source_session_id: repo.source_session_id.unwrap_or_default(),
        }
    }
}

#[derive(JsObject)]
pub struct WorkspaceCheckoutSessionReposInput {
    pub workspace_id: String,
    pub session_id: String,
    pub repos: Vec<CheckoutRepoInputDto>,
}

#[derive(JsObject)]
pub struct WorkspaceSwitchSessionPrBranchInput {
    pub workspace_id: String,
    pub session_id: String,
    pub workspace_repo_id: String,
    pub pull_request_id: String,
    pub expected_branch: String,
}

#[derive(JsObject)]
pub struct WorkspaceUpdateSessionRepoBaseInput {
    pub workspace_id: String,
    pub session_id: String,
    pub workspace_repo_id: String,
    pub base_ref: String,
}

#[derive(JsObject)]
pub struct WorkspaceGetSessionInput {
    pub workspace_id: String,
    pub session_id: String,
}

#[derive(JsObject)]
pub struct WorkspaceRetrySessionCheckoutsInput {
    pub workspace_id: String,
    pub session_id: String,
}

#[derive(JsObject)]
pub struct WorkspaceSetSessionPinnedInput {
    pub workspace_id: String,
    pub session_id: String,
    pub pinned: bool,
}

#[derive(JsObject)]
pub struct WorkspaceRenameSessionInput {
    pub workspace_id: String,
    pub session_id: String,
    pub title: String,
}

#[derive(JsObject)]
pub struct WorkspaceArchiveSessionInput {
    pub workspace_id: String,
    pub session_id: String,
    pub delete_artifacts: bool,
}

#[derive(JsObject)]
pub struct WorkspaceDeleteSessionInput {
    pub workspace_id: String,
    pub session_id: String,
    pub delete_artifacts: bool,
}

#[derive(JsObject)]
pub struct WorkspaceInspectSessionCleanupInput {
    pub workspace_id: String,
    pub session_id: String,
}

#[derive(JsObject)]
pub struct WorkspaceGetSessionDiffInput {
    pub workspace_id: String,
    pub session_id: String,
    pub mode: String,
    pub attempt_id: String,
    pub workspace_repo_id: String,
}

#[derive(JsObject)]
pub struct WorkspaceDiscardSessionChangesInput {
    pub workspace_id: String,
    pub session_id: String,
    pub workspace_repo_id: String,
    pub file_path: String,
    pub old_path: String,
    pub hunk_patch: String,
}

pub(super) async fn create_session(
    input: WorkspaceCreateSessionInput,
) -> Result<SessionDto, String> {
    let WorkspaceCreateSessionInput {
        continuation,
        command_id,
        workspace_id,
        task_ids,
        provider_instance_id,
        initial_prompt,
        model,
        effort,
        options_json,
        anchors_json,
    } = input;
    let session = call_host(move |client| async move {
        client
            .workspace_service()
            .create_session(CreateSessionRequest {
                continuation: continuation.map(Into::into),
                command_id,
                workspace_id,
                title: String::new(),
                task_ids,
                provider_instance_id,
                initial_prompt,
                model,
                effort,
                options_json,
                anchors_json,
            })
            .await
    })
    .await?;
    SessionDto::try_from(session)
}

pub(super) async fn checkout_session_repos(
    input: WorkspaceCheckoutSessionReposInput,
) -> Result<SessionDto, String> {
    let WorkspaceCheckoutSessionReposInput {
        workspace_id,
        session_id,
        repos,
    } = input;
    let repos = repos.into_iter().map(Into::into).collect();
    let session = call_host(move |client| async move {
        client
            .workspace_service()
            .checkout_session_repos(CheckoutSessionReposRequest {
                workspace_id,
                session_id,
                repos,
            })
            .await
    })
    .await?;
    SessionDto::try_from(session)
}

pub(super) async fn switch_session_pr_branch(
    input: WorkspaceSwitchSessionPrBranchInput,
) -> Result<SessionDto, String> {
    let WorkspaceSwitchSessionPrBranchInput {
        workspace_id,
        session_id,
        workspace_repo_id,
        pull_request_id,
        expected_branch,
    } = input;
    let session = call_host(move |client| async move {
        client
            .workspace_service()
            .switch_session_pr_branch(SwitchSessionPrBranchRequest {
                workspace_id,
                session_id,
                workspace_repo_id,
                pull_request_id,
                expected_branch,
            })
            .await
    })
    .await?;
    SessionDto::try_from(session)
}

pub(super) async fn update_session_repo_base(
    input: WorkspaceUpdateSessionRepoBaseInput,
) -> Result<SessionDto, String> {
    let WorkspaceUpdateSessionRepoBaseInput {
        workspace_id,
        session_id,
        workspace_repo_id,
        base_ref,
    } = input;
    let session = call_host(move |client| async move {
        client
            .workspace_service()
            .update_session_repo_base(UpdateSessionRepoBaseRequest {
                workspace_id,
                session_id,
                workspace_repo_id,
                base_ref,
            })
            .await
    })
    .await?;
    SessionDto::try_from(session)
}

pub(super) async fn get_session(input: WorkspaceGetSessionInput) -> Result<SessionDto, String> {
    let WorkspaceGetSessionInput {
        workspace_id,
        session_id,
    } = input;
    let session = call_host_retryable(move |client| async move {
        client
            .workspace_service()
            .get_session(GetSessionRequest {
                workspace_id,
                session_id,
            })
            .await
    })
    .await?;
    SessionDto::try_from(session)
}

pub(super) async fn retry_session_checkouts(
    input: WorkspaceRetrySessionCheckoutsInput,
) -> Result<SessionDto, String> {
    let WorkspaceRetrySessionCheckoutsInput {
        workspace_id,
        session_id,
    } = input;
    let session = call_host(move |client| async move {
        client
            .workspace_service()
            .retry_session_checkouts(GetSessionRequest {
                workspace_id,
                session_id,
            })
            .await
    })
    .await?;
    SessionDto::try_from(session)
}

pub(super) async fn set_session_pinned(
    input: WorkspaceSetSessionPinnedInput,
) -> Result<SessionSummaryDto, String> {
    call_host(move |client| async move {
        client
            .workspace_service()
            .set_session_pinned(SetSessionPinnedRequest {
                workspace_id: input.workspace_id,
                session_id: input.session_id,
                pinned: input.pinned,
            })
            .await
    })
    .await
    .map(SessionSummaryDto::from)
}

pub(super) async fn rename_session(
    input: WorkspaceRenameSessionInput,
) -> Result<SessionDto, String> {
    let WorkspaceRenameSessionInput {
        workspace_id,
        session_id,
        title,
    } = input;
    let session = call_host(move |client| async move {
        client
            .workspace_service()
            .rename_session(RenameSessionRequest {
                workspace_id,
                session_id,
                title,
            })
            .await
    })
    .await?;
    SessionDto::try_from(session)
}

pub(super) async fn archive_session(
    input: WorkspaceArchiveSessionInput,
) -> Result<CleanupSessionResultDto, String> {
    let WorkspaceArchiveSessionInput {
        workspace_id,
        session_id,
        delete_artifacts,
    } = input;
    let resp = call_host(move |client| async move {
        client
            .workspace_service()
            .archive_session(CleanupSessionRequest {
                workspace_id,
                session_id,
                delete_artifacts,
            })
            .await
    })
    .await?;
    Ok(CleanupSessionResultDto::from(resp))
}

pub(super) async fn delete_session(
    input: WorkspaceDeleteSessionInput,
) -> Result<CleanupSessionResultDto, String> {
    let WorkspaceDeleteSessionInput {
        workspace_id,
        session_id,
        delete_artifacts,
    } = input;
    let resp = call_host(move |client| async move {
        client
            .workspace_service()
            .delete_session(CleanupSessionRequest {
                workspace_id,
                session_id,
                delete_artifacts,
            })
            .await
    })
    .await?;
    Ok(CleanupSessionResultDto::from(resp))
}

pub(super) async fn inspect_session_cleanup(
    input: WorkspaceInspectSessionCleanupInput,
) -> Result<CleanupSessionResultDto, String> {
    let WorkspaceInspectSessionCleanupInput {
        workspace_id,
        session_id,
    } = input;
    let session = call_host_retryable(move |client| async move {
        client
            .workspace_service()
            .inspect_session_cleanup(GetSessionRequest {
                workspace_id,
                session_id,
            })
            .await
    })
    .await?;
    Ok(CleanupSessionResultDto::from(session))
}

pub(super) async fn get_session_diff(
    input: WorkspaceGetSessionDiffInput,
) -> Result<SessionDiffResultDto, String> {
    let WorkspaceGetSessionDiffInput {
        workspace_id,
        session_id,
        mode,
        attempt_id,
        workspace_repo_id,
    } = input;
    let diff_mode = parse_diff_mode(&mode);
    let resp = call_host_retryable(move |client| async move {
        client
            .workspace_service()
            .get_session_diff(GetSessionDiffRequest {
                workspace_id,
                session_id,
                mode: diff_mode,
                attempt_id,
                workspace_repo_id,
            })
            .await
    })
    .await?;
    Ok(SessionDiffResultDto::from(resp))
}

pub(super) async fn discard_session_changes(
    input: WorkspaceDiscardSessionChangesInput,
) -> Result<bool, String> {
    let WorkspaceDiscardSessionChangesInput {
        workspace_id,
        session_id,
        workspace_repo_id,
        file_path,
        old_path,
        hunk_patch,
    } = input;
    let resp = call_host(move |client| async move {
        client
            .workspace_service()
            .discard_session_changes(DiscardSessionChangesRequest {
                workspace_id,
                session_id,
                workspace_repo_id,
                file_path,
                old_path,
                hunk_patch,
            })
            .await
    })
    .await?;
    Ok(resp.reverted)
}
