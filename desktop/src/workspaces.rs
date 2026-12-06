use devcroft_next_protocol::v1::{
    AddWorkspaceRepoRequest, CleanupArtifact, CleanupDirtyRepoWarning, CleanupTaskRequest,
    CleanupTaskResponse, CreateTaskRequest, CreateWorkspaceRequest, DeleteWorkspaceRequest,
    DiscardTaskChangesRequest, GetTaskDiffRequest, GetTaskDiffResponse, GetTaskRequest, GetWorkspaceChatDriftRequest,
    GetWorkspaceChatDriftResponse, GetWorkspaceRequest, ListWorkspacesRequest,
    RefreshRepoIndexRequest, RemoveWorkspaceRepoRequest, RepoBasePin, RepoDiff,
    RepoDriftDisclosure, Task, TaskArtifactLink, TaskDiffMode, TaskPullRequestSummary, TaskRepo,
    TaskSummary, UpdateTaskDescriptionRequest, UpdateTaskStateRequest, UpdateTaskTitleRequest,
    UpdateWorkspaceRequest, Workspace, WorkspaceChatRepoRef, WorkspaceRepo, WorkspaceSummary,
};
use nsh_core::prelude::*;

use crate::bridge::{ConversationSummaryDto, call_host, conversation_summary_to_dto};

#[derive(JsObject)]
pub struct WorkspaceSummaryDto {
    pub workspace_id: String,
    pub profile_id: String,
    pub name: String,
    pub repo_count: i32,
    pub active_task_count: i32,
    pub attention_count: i32,
    pub running_thread_count: i32,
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
pub struct TaskSummaryDto {
    pub task_id: String,
    pub workspace_id: String,
    pub title: String,
    pub user_state: String,
    pub source_chat_id: String,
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
    pub routing_rules_json: String,
    pub repo_index_md: String,
    pub repo_index_updated_at_ms: i64,
    pub repos: Vec<WorkspaceRepoDto>,
    pub tasks: Vec<TaskSummaryDto>,
    pub workspace_chats: Vec<ConversationSummaryDto>,
}

#[derive(JsObject)]
pub struct TaskRepoDto {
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
}

#[derive(JsObject)]
pub struct TaskArtifactLinkDto {
    pub artifact_id: String,
    pub title: String,
    pub mime_type: String,
    pub latest_rev: i32,
    pub relation: String,
}

#[derive(JsObject)]
pub struct TaskPullRequestSummaryDto {
    pub pull_request_id: String,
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
    pub checks_json: String,
    pub synced_at_ms: i64,
    pub url: String,
    pub refresh_error: String,
}

#[derive(JsObject)]
pub struct RepoDriftDisclosureDto {
    pub workspace_repo_id: String,
    pub repo_name: String,
    pub discussed_ref_name: String,
    pub discussed_oid: String,
    pub live_ref_name: String,
    pub live_oid: String,
    pub head_moved: bool,
    pub has_uncommitted_changes: bool,
    pub summary: String,
}

#[derive(JsObject)]
pub struct TaskDto {
    pub summary: TaskSummaryDto,
    pub description: String,
    pub task_rel_path: String,
    pub main_conversation_id: String,
    pub child_conversations: Vec<ConversationSummaryDto>,
    pub review_conversations: Vec<ConversationSummaryDto>,
    pub repos: Vec<TaskRepoDto>,
    pub artifacts: Vec<TaskArtifactLinkDto>,
    pub pull_requests: Vec<TaskPullRequestSummaryDto>,
    pub drift_disclosures: Vec<RepoDriftDisclosureDto>,
}

#[derive(JsObject)]
pub struct RepoBasePinInputDto {
    pub workspace_repo_id: String,
    pub base_ref: String,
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
pub struct CleanupTaskResultDto {
    pub task_id: String,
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
}

#[derive(JsObject)]
pub struct TaskDiffResultDto {
    pub task_id: String,
    pub mode: String,
    pub repos: Vec<RepoDiffDto>,
}

#[derive(JsObject)]
pub struct WorkspaceChatRepoRefDto {
    pub workspace_repo_id: String,
    pub repo_name: String,
    pub turn_start_oid: String,
    pub discussed_ref_name: String,
    pub discussed_oid: String,
    pub live_ref_name: String,
    pub live_oid: String,
    pub head_moved: bool,
    pub has_uncommitted_changes: bool,
    pub summary: String,
}

#[derive(JsObject)]
pub struct WorkspaceChatDriftResultDto {
    pub conversation_id: String,
    pub attempt_id: String,
    pub repos: Vec<WorkspaceChatRepoRefDto>,
}

/// Workspace, repository, task, diff, and chat-drift operations backed by the local host.
#[module]
pub struct WorkspaceHost;

#[module]
impl WorkspaceHost {
    /// Lists workspace summaries (optionally filtered by profile ID).
    pub async fn list(profile_id: String) -> Result<Vec<WorkspaceSummaryDto>, String> {
        let resp = call_host(move |client| async move {
            client
                .workspace_service()
                .list_workspaces(ListWorkspacesRequest { profile_id })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(resp.workspaces.into_iter().map(workspace_summary).collect())
    }

    /// Fetches full workspace details including repositories, tasks, and workspace chats.
    pub async fn get(workspace_id: String) -> Result<WorkspaceDto, String> {
        let ws = call_host(move |client| async move {
            client
                .workspace_service()
                .get_workspace(GetWorkspaceRequest { workspace_id })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        workspace_dto(ws)
    }

    /// Creates a workspace under a profile and clones its initial repositories.
    pub async fn create(
        command_id: String,
        profile_id: String,
        name: String,
        clone_urls: Vec<String>,
        routing_rules_json: String,
    ) -> Result<WorkspaceDto, String> {
        let ws = call_host(move |client| async move {
            client
                .workspace_service()
                .create_workspace(CreateWorkspaceRequest {
                    command_id,
                    profile_id,
                    name,
                    clone_urls,
                    routing_rules_json,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        workspace_dto(ws)
    }

    /// Updates a workspace's name, bound profile, and routing rules JSON.
    pub async fn update(
        command_id: String,
        workspace_id: String,
        name: String,
        profile_id: String,
        routing_rules_json: String,
    ) -> Result<WorkspaceDto, String> {
        let ws = call_host(move |client| async move {
            client
                .workspace_service()
                .update_workspace(UpdateWorkspaceRequest {
                    command_id,
                    workspace_id,
                    name,
                    profile_id,
                    routing_rules_json,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        workspace_dto(ws)
    }

    /// Deletes a workspace and its local repositories, tasks, and database.
    pub async fn delete(command_id: String, workspace_id: String) -> Result<bool, String> {
        let resp = call_host(move |client| async move {
            client
                .workspace_service()
                .delete_workspace(DeleteWorkspaceRequest {
                    command_id,
                    workspace_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(resp.deleted)
    }

    /// Clones and attaches an additional repository to an existing workspace.
    pub async fn add_repo(
        command_id: String,
        workspace_id: String,
        clone_url: String,
    ) -> Result<WorkspaceDto, String> {
        let ws = call_host(move |client| async move {
            client
                .workspace_service()
                .add_workspace_repo(AddWorkspaceRepoRequest {
                    command_id,
                    workspace_id,
                    clone_url,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        workspace_dto(ws)
    }

    /// Detaches a repository from a workspace.
    pub async fn remove_repo(
        command_id: String,
        workspace_id: String,
        workspace_repo_id: String,
    ) -> Result<WorkspaceDto, String> {
        let ws = call_host(move |client| async move {
            client
                .workspace_service()
                .remove_workspace_repo(RemoveWorkspaceRepoRequest {
                    command_id,
                    workspace_id,
                    workspace_repo_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        workspace_dto(ws)
    }

    /// Rebuilds the workspace repository index (`repo_index.md`).
    pub async fn refresh_repo_index(
        command_id: String,
        workspace_id: String,
    ) -> Result<WorkspaceDto, String> {
        let ws = call_host(move |client| async move {
            client
                .workspace_service()
                .refresh_repo_index(RefreshRepoIndexRequest {
                    command_id,
                    workspace_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        workspace_dto(ws)
    }

    /// Creates a task with isolated per-repo checkouts and optional base ref pins or chat provenance.
    #[allow(clippy::too_many_arguments)]
    pub async fn create_task(
        command_id: String,
        workspace_id: String,
        title: String,
        source_chat_id: String,
        source_attempt_id: String,
        base_pins: Vec<RepoBasePinInputDto>,
        artifact_ids: Vec<String>,
        description: String,
    ) -> Result<TaskDto, String> {
        let pins: Vec<RepoBasePin> = base_pins
            .into_iter()
            .map(|pin| RepoBasePin {
                workspace_repo_id: pin.workspace_repo_id,
                base_ref: pin.base_ref,
            })
            .collect();
        let task = call_host(move |client| async move {
            client
                .workspace_service()
                .create_task(CreateTaskRequest {
                    command_id,
                    workspace_id,
                    title,
                    source_chat_id,
                    source_attempt_id,
                    base_pins: pins,
                    artifact_ids,
                    description,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        task_dto(task)
    }

    /// Fetches full task state including repository checkouts, lock holders, and conversations.
    pub async fn get_task(workspace_id: String, task_id: String) -> Result<TaskDto, String> {
        let task = call_host(move |client| async move {
            client
                .workspace_service()
                .get_task(GetTaskRequest {
                    workspace_id,
                    task_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        task_dto(task)
    }

    /// Retries materializing any failed repository checkouts on a task.
    pub async fn retry_task_checkouts(
        workspace_id: String,
        task_id: String,
    ) -> Result<TaskDto, String> {
        let task = call_host(move |client| async move {
            client
                .workspace_service()
                .retry_task_checkouts(GetTaskRequest {
                    workspace_id,
                    task_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        task_dto(task)
    }

    /// Updates a task's user workflow state (`todo`, `in_progress`, `done`).
    pub async fn update_task_state(
        command_id: String,
        workspace_id: String,
        task_id: String,
        user_state: String,
    ) -> Result<TaskDto, String> {
        let task = call_host(move |client| async move {
            client
                .workspace_service()
                .update_task_state(UpdateTaskStateRequest {
                    command_id,
                    workspace_id,
                    task_id,
                    user_state,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        task_dto(task)
    }

    /// Saves the task brief shown on the Main thread.
    pub async fn update_task_description(
        command_id: String,
        workspace_id: String,
        task_id: String,
        description: String,
    ) -> Result<TaskDto, String> {
        let task = call_host(move |client| async move {
            client
                .workspace_service()
                .update_task_description(UpdateTaskDescriptionRequest {
                    command_id,
                    workspace_id,
                    task_id,
                    description,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        task_dto(task)
    }

    /// Renames an active task.
    pub async fn update_task_title(
        command_id: String,
        workspace_id: String,
        task_id: String,
        title: String,
    ) -> Result<TaskDto, String> {
        let task = call_host(move |client| async move {
            client
                .workspace_service()
                .update_task_title(UpdateTaskTitleRequest {
                    command_id,
                    workspace_id,
                    task_id,
                    title,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        task_dto(task)
    }

    /// Previews dirty-repo warnings or confirms archiving a task.
    pub async fn archive_task(
        command_id: String,
        workspace_id: String,
        task_id: String,
        confirm: bool,
    ) -> Result<CleanupTaskResultDto, String> {
        let resp = call_host(move |client| async move {
            client
                .workspace_service()
                .archive_task(CleanupTaskRequest {
                    command_id,
                    workspace_id,
                    task_id,
                    confirm,
                    delete_artifacts: false,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(cleanup_dto(resp))
    }

    /// Previews dirty-repo warnings or confirms permanently deleting a task.
    pub async fn delete_task(
        command_id: String,
        workspace_id: String,
        task_id: String,
        confirm: bool,
        delete_artifacts: bool,
    ) -> Result<CleanupTaskResultDto, String> {
        let resp = call_host(move |client| async move {
            client
                .workspace_service()
                .delete_task(CleanupTaskRequest {
                    command_id,
                    workspace_id,
                    task_id,
                    confirm,
                    delete_artifacts,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(cleanup_dto(resp))
    }

    /// Cancels an in-progress archive/delete confirmation and returns the task to the active state.
    pub async fn cancel_task_cleanup(
        workspace_id: String,
        task_id: String,
    ) -> Result<TaskDto, String> {
        let task = call_host(move |client| async move {
            client
                .workspace_service()
                .cancel_task_cleanup(GetTaskRequest {
                    workspace_id,
                    task_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        task_dto(task)
    }

    /// Computes grouped unified diffs for a task (`against_base`, `uncommitted`, or `attempt_checkpoint`).
    pub async fn get_task_diff(
        workspace_id: String,
        task_id: String,
        mode: String,
        attempt_id: String,
        workspace_repo_id: String,
    ) -> Result<TaskDiffResultDto, String> {
        let diff_mode = parse_diff_mode(&mode);
        let resp = call_host(move |client| async move {
            client
                .workspace_service()
                .get_task_diff(GetTaskDiffRequest {
                    workspace_id,
                    task_id,
                    mode: diff_mode,
                    attempt_id,
                    workspace_repo_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(task_diff_dto(resp))
    }

    /// Reverts uncommitted changes for a single file or unified diff hunk in a task repo.
    pub async fn discard_task_changes(
        workspace_id: String,
        task_id: String,
        workspace_repo_id: String,
        file_path: String,
        old_path: String,
        hunk_patch: String,
    ) -> Result<bool, String> {
        let resp = call_host(move |client| async move {
            client
                .workspace_service()
                .discard_task_changes(DiscardTaskChangesRequest {
                    workspace_id,
                    task_id,
                    workspace_repo_id,
                    file_path,
                    old_path,
                    hunk_patch,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(resp.reverted)
    }

    /// Reports live workspace repository drift relative to a workspace chat's discussed commit refs.
    pub async fn get_workspace_chat_drift(
        workspace_id: String,
        conversation_id: String,
        attempt_id: String,
    ) -> Result<WorkspaceChatDriftResultDto, String> {
        let resp = call_host(move |client| async move {
            client
                .workspace_service()
                .get_workspace_chat_drift(GetWorkspaceChatDriftRequest {
                    workspace_id,
                    conversation_id,
                    attempt_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(chat_drift_dto(resp))
    }
}

fn parse_diff_mode(mode: &str) -> i32 {
    match mode {
        "uncommitted" => TaskDiffMode::Uncommitted as i32,
        "attempt_checkpoint" => TaskDiffMode::AttemptCheckpoint as i32,
        "against_base" => TaskDiffMode::AgainstBase as i32,
        _ => TaskDiffMode::Unspecified as i32,
    }
}

fn diff_mode_str(mode: i32) -> String {
    match TaskDiffMode::try_from(mode).unwrap_or(TaskDiffMode::Unspecified) {
        TaskDiffMode::AgainstBase => "against_base".into(),
        TaskDiffMode::Uncommitted => "uncommitted".into(),
        TaskDiffMode::AttemptCheckpoint => "attempt_checkpoint".into(),
        TaskDiffMode::Unspecified => "unspecified".into(),
    }
}

fn workspace_summary(summary: WorkspaceSummary) -> WorkspaceSummaryDto {
    WorkspaceSummaryDto {
        workspace_id: summary.workspace_id,
        profile_id: summary.profile_id,
        name: summary.name,
        repo_count: summary.repo_count,
        active_task_count: summary.active_task_count,
        attention_count: summary.attention_count,
        running_thread_count: summary.running_thread_count,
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

fn task_summary(summary: TaskSummary) -> TaskSummaryDto {
    TaskSummaryDto {
        task_id: summary.task_id,
        workspace_id: summary.workspace_id,
        title: summary.title,
        user_state: summary.user_state,
        source_chat_id: summary.source_chat_id,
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
        routing_rules_json: workspace.routing_rules_json,
        repo_index_md: workspace.repo_index_md,
        repo_index_updated_at_ms: workspace.repo_index_updated_at_ms,
        repos: workspace.repos.into_iter().map(workspace_repo).collect(),
        tasks: workspace.tasks.into_iter().map(task_summary).collect(),
        workspace_chats: workspace
            .workspace_chats
            .into_iter()
            .map(conversation_summary_to_dto)
            .collect(),
    })
}

fn task_repo_dto(repo: TaskRepo) -> TaskRepoDto {
    TaskRepoDto {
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
    }
}

fn task_artifact_dto(art: TaskArtifactLink) -> TaskArtifactLinkDto {
    TaskArtifactLinkDto {
        artifact_id: art.artifact_id,
        title: art.title,
        mime_type: art.mime_type,
        latest_rev: art.latest_rev,
        relation: art.relation,
    }
}

fn task_pr_dto(pr: TaskPullRequestSummary) -> TaskPullRequestSummaryDto {
    TaskPullRequestSummaryDto {
        pull_request_id: pr.pull_request_id,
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
        checks_json: pr.checks_json,
        synced_at_ms: pr.synced_at_ms,
        url: pr.url,
        refresh_error: pr.refresh_error,
    }
}

fn drift_disclosure_dto(d: RepoDriftDisclosure) -> RepoDriftDisclosureDto {
    RepoDriftDisclosureDto {
        workspace_repo_id: d.workspace_repo_id,
        repo_name: d.repo_name,
        discussed_ref_name: d.discussed_ref_name,
        discussed_oid: d.discussed_oid,
        live_ref_name: d.live_ref_name,
        live_oid: d.live_oid,
        head_moved: d.head_moved,
        has_uncommitted_changes: d.has_uncommitted_changes,
        summary: d.summary,
    }
}

fn task_dto(task: Task) -> Result<TaskDto, String> {
    Ok(TaskDto {
        summary: task_summary(task.summary.ok_or("Missing task summary")?),
        description: task.description,
        task_rel_path: task.task_rel_path,
        main_conversation_id: task.main_conversation_id,
        child_conversations: task
            .child_conversations
            .into_iter()
            .map(conversation_summary_to_dto)
            .collect(),
        review_conversations: task
            .review_conversations
            .into_iter()
            .map(conversation_summary_to_dto)
            .collect(),
        repos: task.repos.into_iter().map(task_repo_dto).collect(),
        artifacts: task.artifacts.into_iter().map(task_artifact_dto).collect(),
        pull_requests: task.pull_requests.into_iter().map(task_pr_dto).collect(),
        drift_disclosures: task
            .drift_disclosures
            .into_iter()
            .map(drift_disclosure_dto)
            .collect(),
    })
}

fn cleanup_dto(resp: CleanupTaskResponse) -> CleanupTaskResultDto {
    CleanupTaskResultDto {
        task_id: resp.task_id,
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

fn task_diff_dto(resp: GetTaskDiffResponse) -> TaskDiffResultDto {
    TaskDiffResultDto {
        task_id: resp.task_id,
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
            })
            .collect(),
    }
}

fn chat_drift_dto(resp: GetWorkspaceChatDriftResponse) -> WorkspaceChatDriftResultDto {
    WorkspaceChatDriftResultDto {
        conversation_id: resp.conversation_id,
        attempt_id: resp.attempt_id,
        repos: resp
            .repos
            .into_iter()
            .map(|r: WorkspaceChatRepoRef| WorkspaceChatRepoRefDto {
                workspace_repo_id: r.workspace_repo_id,
                repo_name: r.repo_name,
                turn_start_oid: r.turn_start_oid,
                discussed_ref_name: r.discussed_ref_name,
                discussed_oid: r.discussed_oid,
                live_ref_name: r.live_ref_name,
                live_oid: r.live_oid,
                head_moved: r.head_moved,
                has_uncommitted_changes: r.has_uncommitted_changes,
                summary: r.summary,
            })
            .collect(),
    }
}
