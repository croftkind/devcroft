use devcroft_protocol::v1::{
    AddTaskCommentRequest, AddWorkspaceRepoRequest, ArchiveTaskRequest, BulkCleanupAction,
    BulkCleanupWorkspaceRequest, BulkCleanupWorkspaceResponse, CheckoutRepoSpec,
    CheckoutSessionReposRequest, CleanupArtifact, CleanupDirtyRepoWarning, CleanupSessionRequest,
    CleanupSessionResponse, CreateSessionRequest, CreateTaskRequest, CreateWorkspaceRequest,
    DeleteTaskRequest, DeleteWorkspaceRequest, DiscardSessionChangesRequest, GetSessionDiffRequest,
    GetSessionDiffResponse, GetSessionRequest, GetTaskRequest, GetWorkspaceRequest,
    InspectWorkspaceStorageRequest, LinkSessionTaskRequest, LinkTaskArtifactRequest,
    LinkTaskPullRequestRequest, ListTasksRequest, ListWorkspacesRequest, RefreshRepoIndexRequest,
    RemoveWorkspaceRepoRequest, RenameSessionRequest, RepoDiff, Session, SessionDiffMode,
    SessionLinkedTask, SessionRepo, SessionStorageEntry, SessionSummary, SetSessionPinnedRequest,
    TaskArtifactLink, TaskComment, TaskDetail, TaskProgress, TaskPullRequestLink, TaskSessionLink,
    TaskSummary, UnlinkSessionTaskRequest, UnlinkTaskArtifactRequest, UnlinkTaskPullRequestRequest,
    UpdateSessionRepoBaseRequest, UpdateTaskRequest, UpdateWorkspaceCleanupPolicyRequest,
    UpdateWorkspaceRequest, Workspace, WorkspaceCleanupPolicy, WorkspaceRepo,
    WorkspaceStorageReport, WorkspaceSummary,
};
use nsh_core::prelude::*;

use crate::bridge::{ConversationSummaryDto, call_host, conversation_summary_to_dto};

#[derive(JsObject)]
pub struct WorkspaceSummaryDto {
    pub idle_compaction: bool,
    pub warm_compaction_tokens: i32,
    pub workspace_id: String,
    pub profile_id: String,
    pub name: String,
    pub repo_count: i32,
    pub active_session_count: i32,
    pub open_task_count: i32,
    pub attention_count: i32,
    pub running_thread_count: i32,
    pub accent_color: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(JsObject)]
pub struct WorkspaceRepoDto {
    pub workspace_repo_id: String,
    pub repo_name: String,
    pub clone_url: String,
    pub discovery_rel_path: String,
    pub default_branch: String,
    pub indexed_commit_sha: String,
    pub removed_at_ms: i64,
    pub created_at_ms: i64,
}

#[derive(JsObject)]
pub struct SessionLinkedTaskDto {
    pub implementation: bool,
    pub parent_task_id: String,
    pub task_id: String,
    pub task_number: i64,
    pub title: String,
    pub status: String,
}

fn linked_task_dto(task: SessionLinkedTask) -> SessionLinkedTaskDto {
    SessionLinkedTaskDto {
        implementation: task.implementation,
        parent_task_id: task.parent_task_id,
        task_id: task.task_id,
        task_number: task.task_number,
        title: task.title,
        status: task.status,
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
pub struct WorkspaceDto {
    pub summary: WorkspaceSummaryDto,
    pub repo_index_md: String,
    pub repo_index_updated_at_ms: i64,
    pub repos: Vec<WorkspaceRepoDto>,
    pub sessions: Vec<SessionSummaryDto>,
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
}

#[derive(JsObject)]
pub struct TaskPullRequestLinkDto {
    pub pull_request_id: String,
    pub workspace_repo_id: String,
    pub repo_name: String,
    pub pr_number: i64,
    pub title: String,
    pub author: String,
    pub state: String,
    pub base_ref: String,
    pub head_ref: String,
    pub watched: bool,
    pub is_draft: bool,
    pub checks_json: String,
    pub synced_at_ms: i64,
    pub url: String,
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

#[derive(JsObject)]
pub struct SessionDiffResultDto {
    pub session_id: String,
    pub mode: String,
    pub repos: Vec<RepoDiffDto>,
}

#[derive(JsObject)]
pub struct WorkspaceCleanupPolicyDto {
    pub auto_archive_merged_prs: bool,
    pub merged_pr_grace_hours: i32,
    pub auto_archive_idle_enabled: bool,
    pub idle_days: i32,
    pub prune_stale_pr_checkouts_enabled: bool,
    pub pr_checkout_idle_days: i32,
    pub updated_at_ms: i64,
}

#[derive(JsObject)]
pub struct SessionStorageEntryDto {
    pub session_id: String,
    pub title: String,
    pub cleanup_phase: String,
    pub checkout_bytes: i64,
    pub build_artifact_bytes: i64,
    pub checkout_repo_count: i32,
    pub uncommitted_file_count: i32,
    pub local_only_commit_count: i32,
    pub has_active_attempts: bool,
    pub has_open_terminals: bool,
    pub pr_status: String,
    pub last_activity_ms: i64,
    pub safe_to_archive: bool,
    pub build_artifact_dirs: Vec<String>,
}

#[derive(JsObject)]
pub struct WorkspaceStorageReportDto {
    pub workspace_id: String,
    pub total_session_bytes: i64,
    pub total_build_artifact_bytes: i64,
    pub pr_checkouts_bytes: i64,
    pub discovery_repos_bytes: i64,
    pub pr_checkout_count: i32,
    pub orphaned_session_dir_count: i32,
    pub sessions: Vec<SessionStorageEntryDto>,
    pub policy: WorkspaceCleanupPolicyDto,
}

#[derive(JsObject)]
pub struct BulkCleanupWorkspaceResultDto {
    pub archived_session_count: i32,
    pub cleaned_build_dir_count: i32,
    pub pruned_pr_checkout_count: i32,
    pub skipped_session_count: i32,
    pub reclaimed_bytes: i64,
    pub archived_session_ids: Vec<String>,
    pub skipped_reasons: Vec<String>,
}

fn cleanup_policy_dto(policy: WorkspaceCleanupPolicy) -> WorkspaceCleanupPolicyDto {
    WorkspaceCleanupPolicyDto {
        auto_archive_merged_prs: policy.auto_archive_merged_prs,
        merged_pr_grace_hours: policy.merged_pr_grace_hours,
        auto_archive_idle_enabled: policy.auto_archive_idle_enabled,
        idle_days: policy.idle_days,
        prune_stale_pr_checkouts_enabled: policy.prune_stale_pr_checkouts_enabled,
        pr_checkout_idle_days: policy.pr_checkout_idle_days,
        updated_at_ms: policy.updated_at_ms,
    }
}

fn session_storage_dto(entry: SessionStorageEntry) -> SessionStorageEntryDto {
    SessionStorageEntryDto {
        session_id: entry.session_id,
        title: entry.title,
        cleanup_phase: entry.cleanup_phase,
        checkout_bytes: entry.checkout_bytes,
        build_artifact_bytes: entry.build_artifact_bytes,
        checkout_repo_count: entry.checkout_repo_count,
        uncommitted_file_count: entry.uncommitted_file_count,
        local_only_commit_count: entry.local_only_commit_count,
        has_active_attempts: entry.has_active_attempts,
        has_open_terminals: entry.has_open_terminals,
        pr_status: entry.pr_status,
        last_activity_ms: entry.last_activity_ms,
        safe_to_archive: entry.safe_to_archive,
        build_artifact_dirs: entry.build_artifact_dirs,
    }
}

fn workspace_storage_report_dto(report: WorkspaceStorageReport) -> WorkspaceStorageReportDto {
    WorkspaceStorageReportDto {
        workspace_id: report.workspace_id,
        total_session_bytes: report.total_session_bytes,
        total_build_artifact_bytes: report.total_build_artifact_bytes,
        pr_checkouts_bytes: report.pr_checkouts_bytes,
        discovery_repos_bytes: report.discovery_repos_bytes,
        pr_checkout_count: report.pr_checkout_count,
        orphaned_session_dir_count: report.orphaned_session_dir_count,
        sessions: report
            .sessions
            .into_iter()
            .map(session_storage_dto)
            .collect(),
        policy: cleanup_policy_dto(report.policy.unwrap_or(WorkspaceCleanupPolicy {
            auto_archive_merged_prs: false,
            merged_pr_grace_hours: 24,
            auto_archive_idle_enabled: false,
            idle_days: 14,
            prune_stale_pr_checkouts_enabled: true,
            pr_checkout_idle_days: 14,
            updated_at_ms: 0,
        })),
    }
}

fn bulk_cleanup_dto(resp: BulkCleanupWorkspaceResponse) -> BulkCleanupWorkspaceResultDto {
    BulkCleanupWorkspaceResultDto {
        archived_session_count: resp.archived_session_count,
        cleaned_build_dir_count: resp.cleaned_build_dir_count,
        pruned_pr_checkout_count: resp.pruned_pr_checkout_count,
        skipped_session_count: resp.skipped_session_count,
        reclaimed_bytes: resp.reclaimed_bytes,
        archived_session_ids: resp.archived_session_ids,
        skipped_reasons: resp.skipped_reasons,
    }
}

fn parse_bulk_cleanup_action(action: &str) -> i32 {
    match action {
        "archive_clean_sessions" => BulkCleanupAction::ArchiveCleanSessions as i32,
        "archive_merged_pr_sessions" => BulkCleanupAction::ArchiveMergedPrSessions as i32,
        "archive_idle_sessions" => BulkCleanupAction::ArchiveIdleSessions as i32,
        "clean_build_artifacts" => BulkCleanupAction::CleanBuildArtifacts as i32,
        "prune_pr_checkouts" => BulkCleanupAction::PrunePrCheckouts as i32,
        "run_retention_sweep" => BulkCleanupAction::RunRetentionSweep as i32,
        _ => BulkCleanupAction::Unspecified as i32,
    }
}

mod workspace;
pub use workspace::WorkspaceHost;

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

fn workspace_summary(summary: WorkspaceSummary) -> WorkspaceSummaryDto {
    WorkspaceSummaryDto {
        workspace_id: summary.workspace_id,
        profile_id: summary.profile_id,
        name: summary.name,
        repo_count: summary.repo_count,
        active_session_count: summary.active_session_count,
        open_task_count: summary.open_task_count,
        attention_count: summary.attention_count,
        running_thread_count: summary.running_thread_count,
        accent_color: summary.accent_color,
        idle_compaction: summary.idle_compaction,
        warm_compaction_tokens: summary.warm_compaction_tokens,
        created_at_ms: summary.created_at_ms,
        updated_at_ms: summary.updated_at_ms,
    }
}

fn workspace_repo(repo: WorkspaceRepo) -> WorkspaceRepoDto {
    WorkspaceRepoDto {
        workspace_repo_id: repo.workspace_repo_id,
        repo_name: repo.repo_name,
        clone_url: repo.clone_url,
        discovery_rel_path: repo.discovery_rel_path,
        default_branch: repo.default_branch,
        indexed_commit_sha: repo.indexed_commit_sha,
        removed_at_ms: repo.removed_at_ms,
        created_at_ms: repo.created_at_ms,
    }
}

fn session_summary(summary: SessionSummary) -> SessionSummaryDto {
    SessionSummaryDto {
        pinned: summary.pinned,
        open_pr_status: summary.open_pr_status,
        latest_attempt_status: summary.latest_attempt_status,
        session_id: summary.session_id,
        workspace_id: summary.workspace_id,
        title: summary.title,
        linked_tasks: summary
            .linked_tasks
            .into_iter()
            .map(linked_task_dto)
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

fn workspace_dto(workspace: Workspace) -> Result<WorkspaceDto, String> {
    Ok(WorkspaceDto {
        summary: workspace_summary(workspace.summary.ok_or("Missing workspace summary")?),
        repo_index_md: workspace.repo_index_md,
        repo_index_updated_at_ms: workspace.repo_index_updated_at_ms,
        repos: workspace.repos.into_iter().map(workspace_repo).collect(),
        sessions: workspace
            .sessions
            .into_iter()
            .map(session_summary)
            .collect(),
    })
}

fn session_repo_dto(repo: SessionRepo) -> SessionRepoDto {
    SessionRepoDto {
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
    }
}

fn task_pr_dto(pr: TaskPullRequestLink) -> TaskPullRequestLinkDto {
    TaskPullRequestLinkDto {
        pull_request_id: pr.pull_request_id,
        workspace_repo_id: pr.workspace_repo_id,
        repo_name: pr.repo_name,
        pr_number: pr.pr_number,
        title: pr.title,
        author: pr.author,
        state: pr.state,
        base_ref: pr.base_ref,
        head_ref: pr.head_ref,
        watched: pr.watched,
        is_draft: pr.is_draft,
        checks_json: pr.checks_json,
        synced_at_ms: pr.synced_at_ms,
        url: pr.url,
    }
}

fn session_dto(session: Session) -> Result<SessionDto, String> {
    Ok(SessionDto {
        summary: session_summary(session.summary.ok_or("Missing session summary")?),
        session_rel_path: session.session_rel_path,
        main_conversation_id: session.main_conversation_id,
        child_conversations: session
            .child_conversations
            .into_iter()
            .map(conversation_summary_to_dto)
            .collect(),
        review_conversations: session
            .review_conversations
            .into_iter()
            .map(conversation_summary_to_dto)
            .collect(),
        repos: session.repos.into_iter().map(session_repo_dto).collect(),
        linked_tasks: session
            .linked_tasks
            .into_iter()
            .map(linked_task_dto)
            .collect(),
        pull_requests: session.pull_requests.into_iter().map(task_pr_dto).collect(),
    })
}

fn cleanup_dto(resp: CleanupSessionResponse) -> CleanupSessionResultDto {
    CleanupSessionResultDto {
        session_id: resp.session_id,
        cleanup_op: resp.cleanup_op,
        cleanup_phase: resp.cleanup_phase,
        deleted: resp.deleted,
        warnings: resp
            .warnings
            .into_iter()
            .map(|w: CleanupDirtyRepoWarning| CleanupDirtyRepoWarningDto {
                workspace_repo_id: w.workspace_repo_id,
                repo_name: w.repo_name,
                local_only_commit_count: w.local_only_commit_count,
                uncommitted_file_count: w.uncommitted_file_count,
            })
            .collect(),
        artifacts: resp.artifacts.into_iter().map(Into::into).collect(),
    }
}

fn session_diff_dto(resp: GetSessionDiffResponse) -> SessionDiffResultDto {
    SessionDiffResultDto {
        session_id: resp.session_id,
        mode: diff_mode_str(resp.mode),
        repos: resp
            .repos
            .into_iter()
            .map(|r: RepoDiff| RepoDiffDto {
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
            })
            .collect(),
    }
}

#[derive(JsObject)]
pub struct TaskSummaryDto {
    pub task_id: String,
    pub task_number: i64,
    pub title: String,
    pub status: String,
    pub parent_task_id: String,
    pub archived_at_ms: i64,
    pub updated_at_ms: i64,
    pub progress: TaskProgressDto,
}

fn task_summary_dto(task: TaskSummary) -> TaskSummaryDto {
    TaskSummaryDto {
        task_id: task.task_id,
        task_number: task.task_number,
        title: task.title,
        status: task.status,
        parent_task_id: task.parent_task_id,
        archived_at_ms: task.archived_at_ms,
        updated_at_ms: task.updated_at_ms,
        progress: task.progress.unwrap_or_default().into(),
    }
}

#[derive(JsObject)]
pub struct TaskProgressDto {
    pub subtask_done: i32,
    pub subtask_total: i32,
    pub checklist_done: i32,
    pub checklist_total: i32,
    pub pr_merged: i32,
    pub pr_total: i32,
    pub active_session_count: i32,
    pub session_count: i32,
}

impl From<TaskProgress> for TaskProgressDto {
    fn from(progress: TaskProgress) -> Self {
        Self {
            subtask_done: progress.subtask_done,
            subtask_total: progress.subtask_total,
            checklist_done: progress.checklist_done,
            checklist_total: progress.checklist_total,
            pr_merged: progress.pr_merged,
            pr_total: progress.pr_total,
            active_session_count: progress.active_session_count,
            session_count: progress.session_count,
        }
    }
}

#[derive(JsObject)]
pub struct TaskCommentDto {
    pub comment_id: String,
    pub author_kind: String,
    pub author_label: String,
    pub session_id: String,
    pub conversation_id: String,
    pub body: String,
    pub created_at_ms: i64,
}

impl From<TaskComment> for TaskCommentDto {
    fn from(comment: TaskComment) -> Self {
        Self {
            comment_id: comment.comment_id,
            author_kind: comment.author_kind,
            author_label: comment.author_label,
            session_id: comment.session_id,
            conversation_id: comment.conversation_id,
            body: comment.body,
            created_at_ms: comment.created_at_ms,
        }
    }
}

#[derive(JsObject)]
pub struct TaskArtifactLinkDto {
    pub artifact_id: String,
    pub title: String,
    pub mime_type: String,
    pub latest_rev: i32,
    pub relation: String,
}

impl From<TaskArtifactLink> for TaskArtifactLinkDto {
    fn from(artifact: TaskArtifactLink) -> Self {
        Self {
            artifact_id: artifact.artifact_id,
            title: artifact.title,
            mime_type: artifact.mime_type,
            latest_rev: artifact.latest_rev,
            relation: artifact.relation,
        }
    }
}

#[derive(JsObject)]
pub struct TaskSessionLinkDto {
    pub implementation: bool,
    pub session_id: String,
    pub title: String,
    pub running_thread_count: i32,
    pub pending_approval_count: i32,
    pub blocker_count: i32,
    pub cleanup_phase: String,
}

impl From<TaskSessionLink> for TaskSessionLinkDto {
    fn from(session: TaskSessionLink) -> Self {
        Self {
            implementation: session.implementation,
            session_id: session.session_id,
            title: session.title,
            running_thread_count: session.running_thread_count,
            pending_approval_count: session.pending_approval_count,
            blocker_count: session.blocker_count,
            cleanup_phase: session.cleanup_phase,
        }
    }
}

#[derive(JsObject)]
pub struct SubtaskDto {
    pub task_id: String,
    pub task_number: i64,
    pub title: String,
    pub status: String,
    pub description: String,
}

#[derive(JsObject)]
pub struct TaskDetailDto {
    pub summary: TaskSummaryDto,
    pub description: String,
    pub subtasks: Vec<SubtaskDto>,
    pub comments: Vec<TaskCommentDto>,
    pub sessions: Vec<TaskSessionLinkDto>,
    pub artifacts: Vec<TaskArtifactLinkDto>,
    pub pull_requests: Vec<TaskPullRequestLinkDto>,
}

fn task_detail_dto(task: TaskDetail) -> Result<TaskDetailDto, String> {
    Ok(TaskDetailDto {
        summary: task_summary_dto(task.summary.ok_or("Missing task summary")?),
        description: task.description,
        subtasks: task
            .subtasks
            .into_iter()
            .map(|subtask| SubtaskDto {
                task_id: subtask.task_id,
                task_number: subtask.task_number,
                title: subtask.title,
                status: subtask.status,
                description: subtask.description,
            })
            .collect(),
        comments: task.comments.into_iter().map(Into::into).collect(),
        sessions: task.sessions.into_iter().map(Into::into).collect(),
        artifacts: task.artifacts.into_iter().map(Into::into).collect(),
        pull_requests: task.pull_requests.into_iter().map(task_pr_dto).collect(),
    })
}

#[derive(JsObject)]
pub struct TaskUpdateDto {
    pub title: Option<String>,
    pub description: Option<String>,
    pub status: Option<String>,
}

mod task;
pub use task::TaskHost;

#[cfg(test)]
mod tests {
    use super::TaskHost;

    #[test]
    fn checklist_updates_nested_items_without_touching_markdown_code() {
        let source = "```md\n- [ ] Example\n```\n\n- [X] Café\n  - [ ] Nested\n";
        assert_eq!(
            TaskHost::set_checklist_item(super::task::TaskSetChecklistItemInput {
                description: source.into(),
                index: 1,
                checked: true
            }),
            source.replace("[ ] Nested", "[x] Nested")
        );
        assert_eq!(
            TaskHost::set_checklist_item(super::task::TaskSetChecklistItemInput {
                description: source.into(),
                index: 2,
                checked: false
            }),
            source
        );
    }

    #[test]
    fn checklist_uses_rendered_footnote_order() {
        let source = "[^a]:\n    - [ ] Alpha\n\n[^b]:\n    - [ ] Beta\n\n[^c]:\n    - [ ] Unused\n\n- [ ] Body\n\nSee [^b] and [^a].\n";
        assert_eq!(
            TaskHost::set_checklist_item(super::task::TaskSetChecklistItemInput {
                description: source.into(),
                index: 0,
                checked: true
            }),
            source.replace("[ ] Body", "[x] Body")
        );
        assert_eq!(
            TaskHost::set_checklist_item(super::task::TaskSetChecklistItemInput {
                description: source.into(),
                index: 1,
                checked: true
            }),
            source.replace("[ ] Beta", "[x] Beta")
        );
        assert_eq!(
            TaskHost::set_checklist_item(super::task::TaskSetChecklistItemInput {
                description: source.into(),
                index: 3,
                checked: true
            }),
            source
        );
    }
}
