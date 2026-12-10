use devcroft_next_protocol::v1::{
    AddWorkspaceRepoRequest, CheckoutRepoSpec, CheckoutSessionReposRequest, CleanupArtifact,
    CleanupDirtyRepoWarning, CleanupSessionRequest, CleanupSessionResponse, CreateSessionRequest,
    CreateTaskRequest, CreateWorkspaceRequest, DeleteWorkspaceRequest,
    DiscardSessionChangesRequest, GetSessionDiffRequest, GetSessionDiffResponse, GetSessionRequest,
    GetWorkspaceRequest, LinkSessionTaskRequest, ListTasksRequest, ListWorkspacesRequest,
    RefreshRepoIndexRequest, RemoveWorkspaceRepoRequest, RenameSessionRequest, RepoDiff, Session,
    SessionDiffMode, SessionLinkedTask, SessionRepo, SessionSummary, TaskPullRequestLink,
    TaskSummary, UnlinkSessionTaskRequest, UpdateWorkspaceRequest, Workspace, WorkspaceRepo,
    WorkspaceSummary,
};
use nsh_core::prelude::*;

use crate::bridge::{ConversationSummaryDto, call_host, conversation_summary_to_dto};

#[derive(JsObject)]
pub struct WorkspaceSummaryDto {
    pub workspace_id: String,
    pub profile_id: String,
    pub name: String,
    pub repo_count: i32,
    pub active_session_count: i32,
    pub open_task_count: i32,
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
pub struct SessionLinkedTaskDto {
    pub task_id: String,
    pub task_number: i64,
    pub title: String,
    pub status: String,
}

fn linked_task_dto(task: SessionLinkedTask) -> SessionLinkedTaskDto {
    SessionLinkedTaskDto {
        task_id: task.task_id,
        task_number: task.task_number,
        title: task.title,
        status: task.status,
    }
}

#[derive(JsObject)]
pub struct SessionSummaryDto {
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
    pub routing_rules_json: String,
    pub repo_index_md: String,
    pub repo_index_updated_at_ms: i64,
    pub repos: Vec<WorkspaceRepoDto>,
    pub sessions: Vec<SessionSummaryDto>,
}

#[derive(JsObject)]
pub struct SessionRepoDto {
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
}

#[derive(JsObject)]
pub struct SessionDiffResultDto {
    pub session_id: String,
    pub mode: String,
    pub repos: Vec<RepoDiffDto>,
}

/// Manages workspaces, sessions, and their repository checkouts.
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

    /// Fetches full workspace details including repositories and sessions.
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

    /// Creates a session and admits the draft's first prompt in a single host operation.
    #[allow(clippy::too_many_arguments)]
    pub async fn create_session(
        command_id: String,
        workspace_id: String,
        task_ids: Vec<String>,
        provider_instance_id: String,
        initial_prompt: String,
        model: String,
        effort: String,
        options_json: String,
        anchors_json: String,
    ) -> Result<SessionDto, String> {
        let session = call_host(move |client| async move {
            client
                .workspace_service()
                .create_session(CreateSessionRequest {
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
                .map(|r| r.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        session_dto(session)
    }

    /// Materializes selected repository checkouts for an existing session.
    pub async fn checkout_session_repos(
        command_id: String,
        workspace_id: String,
        session_id: String,
        repos: Vec<CheckoutRepoInputDto>,
    ) -> Result<SessionDto, String> {
        let repos = repos
            .into_iter()
            .map(|repo| CheckoutRepoSpec {
                workspace_repo_id: repo.workspace_repo_id,
                base_ref: repo.base_ref,
                branch_name: repo.branch_name,
            })
            .collect();
        let session = call_host(move |client| async move {
            client
                .workspace_service()
                .checkout_session_repos(CheckoutSessionReposRequest {
                    command_id,
                    workspace_id,
                    session_id,
                    repos,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        session_dto(session)
    }

    /// Fetches full session state including repository checkouts, lock holders, and conversations.
    pub async fn get_session(
        workspace_id: String,
        session_id: String,
    ) -> Result<SessionDto, String> {
        let session = call_host(move |client| async move {
            client
                .workspace_service()
                .get_session(GetSessionRequest {
                    workspace_id,
                    session_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        session_dto(session)
    }

    /// Retries materializing any failed repository checkouts on a session.
    pub async fn retry_session_checkouts(
        workspace_id: String,
        session_id: String,
    ) -> Result<SessionDto, String> {
        let session = call_host(move |client| async move {
            client
                .workspace_service()
                .retry_session_checkouts(GetSessionRequest {
                    workspace_id,
                    session_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        session_dto(session)
    }

    /// Renames an active session.
    pub async fn rename_session(
        command_id: String,
        workspace_id: String,
        session_id: String,
        title: String,
    ) -> Result<SessionDto, String> {
        let session = call_host(move |client| async move {
            client
                .workspace_service()
                .rename_session(RenameSessionRequest {
                    command_id,
                    workspace_id,
                    session_id,
                    title,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        session_dto(session)
    }

    /// Previews dirty-repo warnings or confirms archiving a session.
    pub async fn archive_session(
        command_id: String,
        workspace_id: String,
        session_id: String,
        confirm: bool,
        delete_artifacts: bool,
    ) -> Result<CleanupSessionResultDto, String> {
        let resp = call_host(move |client| async move {
            client
                .workspace_service()
                .archive_session(CleanupSessionRequest {
                    command_id,
                    workspace_id,
                    session_id,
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

    /// Previews dirty-repo warnings or confirms permanently deleting a session.
    pub async fn delete_session(
        command_id: String,
        workspace_id: String,
        session_id: String,
        confirm: bool,
        delete_artifacts: bool,
    ) -> Result<CleanupSessionResultDto, String> {
        let resp = call_host(move |client| async move {
            client
                .workspace_service()
                .delete_session(CleanupSessionRequest {
                    command_id,
                    workspace_id,
                    session_id,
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

    /// Cancels an in-progress archive/delete confirmation and returns the session to the active state.
    pub async fn cancel_session_cleanup(
        workspace_id: String,
        session_id: String,
    ) -> Result<SessionDto, String> {
        let session = call_host(move |client| async move {
            client
                .workspace_service()
                .cancel_session_cleanup(GetSessionRequest {
                    workspace_id,
                    session_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        session_dto(session)
    }

    /// Computes grouped unified diffs for a session (`against_base`, `uncommitted`, or `attempt_checkpoint`).
    pub async fn get_session_diff(
        workspace_id: String,
        session_id: String,
        mode: String,
        attempt_id: String,
        workspace_repo_id: String,
    ) -> Result<SessionDiffResultDto, String> {
        let diff_mode = parse_diff_mode(&mode);
        let resp = call_host(move |client| async move {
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
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(session_diff_dto(resp))
    }

    /// Reverts uncommitted changes for a single file or unified diff hunk in a session repo.
    pub async fn discard_session_changes(
        workspace_id: String,
        session_id: String,
        workspace_repo_id: String,
        file_path: String,
        old_path: String,
        hunk_patch: String,
    ) -> Result<bool, String> {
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
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(resp.reverted)
    }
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
        routing_rules_json: workspace.routing_rules_json,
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
}

fn task_summary_dto(task: TaskSummary) -> TaskSummaryDto {
    TaskSummaryDto {
        task_id: task.task_id,
        task_number: task.task_number,
        title: task.title,
        status: task.status,
    }
}

/// Lists and links workspace tasks for session workflows.
#[module]
pub struct TaskHost;

#[module]
impl TaskHost {
    /// Lists active tasks for the session task picker.
    pub async fn list(workspace_id: String) -> Result<Vec<TaskSummaryDto>, String> {
        let response = call_host(move |client| async move {
            client
                .task_service()
                .list_tasks(ListTasksRequest {
                    workspace_id,
                    ..Default::default()
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(response.tasks.into_iter().map(task_summary_dto).collect())
    }

    /// Creates a task and links it to the supplied sessions.
    pub async fn create(
        command_id: String,
        workspace_id: String,
        title: String,
        session_ids: Vec<String>,
    ) -> Result<TaskSummaryDto, String> {
        let task = call_host(move |client| async move {
            client
                .task_service()
                .create_task(CreateTaskRequest {
                    command_id,
                    workspace_id,
                    title,
                    session_ids,
                    ..Default::default()
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(task_summary_dto(
            task.summary.ok_or("Missing task summary")?,
        ))
    }

    /// Links an existing task to a session in the same workspace.
    pub async fn link_session(
        command_id: String,
        workspace_id: String,
        session_id: String,
        task_id: String,
    ) -> Result<(), String> {
        call_host(move |client| async move {
            client
                .task_service()
                .link_session_task(LinkSessionTaskRequest {
                    command_id,
                    workspace_id,
                    session_id,
                    task_id,
                })
                .await
                .map(|_| ())
                .map_err(|error| error.message().to_owned())
        })
        .await
    }

    /// Removes a task's link to a session.
    pub async fn unlink_session(
        command_id: String,
        workspace_id: String,
        session_id: String,
        task_id: String,
    ) -> Result<(), String> {
        call_host(move |client| async move {
            client
                .task_service()
                .unlink_session_task(UnlinkSessionTaskRequest {
                    command_id,
                    workspace_id,
                    session_id,
                    task_id,
                })
                .await
                .map(|_| ())
                .map_err(|error| error.message().to_owned())
        })
        .await
    }
}
