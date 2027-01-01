use crate::bridge::{call_host, call_host_retryable, call_host_with_timeout};
use devcroft_protocol::v1::{
    AddWorkspaceRepoRequest, CreateWorkspaceRequest, DeleteWorkspaceRequest, GetWorkspaceRequest,
    ListWorkspacesRequest, RefreshRepoIndexRequest, RemoveWorkspaceRepoRequest,
    UpdateWorkspaceRequest, Workspace, WorkspaceRepo, WorkspaceSummary,
};
use nsh_core::prelude::*;
use std::time::Duration;

use super::{
    session::{self, *},
    storage::{self, *},
};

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
pub struct WorkspaceDto {
    pub summary: WorkspaceSummaryDto,
    pub repo_index_md: String,
    pub repo_index_updated_at_ms: i64,
    pub repos: Vec<WorkspaceRepoDto>,
    pub sessions: Vec<SessionSummaryDto>,
}

impl From<WorkspaceSummary> for WorkspaceSummaryDto {
    fn from(summary: WorkspaceSummary) -> Self {
        Self {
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
}

impl From<WorkspaceRepo> for WorkspaceRepoDto {
    fn from(repo: WorkspaceRepo) -> Self {
        Self {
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
}

impl TryFrom<Workspace> for WorkspaceDto {
    type Error = String;
    fn try_from(workspace: Workspace) -> Result<Self, Self::Error> {
        Ok(Self {
            summary: WorkspaceSummaryDto::from(
                workspace.summary.ok_or("Missing workspace summary")?,
            ),
            repo_index_md: workspace.repo_index_md,
            repo_index_updated_at_ms: workspace.repo_index_updated_at_ms,
            repos: workspace
                .repos
                .into_iter()
                .map(WorkspaceRepoDto::from)
                .collect(),
            sessions: workspace
                .sessions
                .into_iter()
                .map(SessionSummaryDto::from)
                .collect(),
        })
    }
}

// The host clones sequentially before publishing the workspace. Dropping the
// RPC does not stop Git, so budget for every clone as well as normal host work.
fn clone_timeout(repo_count: usize) -> Duration {
    devcroft_client::DEFAULT_RPC_TIMEOUT.saturating_add(Duration::from_secs(
        (repo_count as u64).saturating_mul(15 * 60),
    ))
}

#[derive(JsObject)]
pub struct WorkspaceCreateInput {
    pub command_id: String,
    pub profile_id: String,
    pub name: String,
    pub clone_urls: Vec<String>,
    pub accent_color: String,
}

#[derive(JsObject)]
pub struct WorkspaceUpdateInput {
    pub idle_compaction: bool,
    pub warm_compaction_tokens: i32,
    pub workspace_id: String,
    pub name: String,
    pub profile_id: String,
    pub accent_color: String,
}

#[derive(JsObject)]
pub struct WorkspaceDeleteInput {
    pub workspace_id: String,
}

#[derive(JsObject)]
pub struct WorkspaceAddRepoInput {
    pub workspace_id: String,
    pub clone_url: String,
}

#[derive(JsObject)]
pub struct WorkspaceRepoUsageDto {
    pub agent_repo_ids: Vec<String>,
    pub terminal_repo_ids: Vec<String>,
}

#[derive(JsObject)]
pub struct WorkspaceRemoveRepoInput {
    pub workspace_id: String,
    pub workspace_repo_id: String,
}

#[derive(JsObject)]
pub struct WorkspaceRefreshRepoIndexInput {
    pub workspace_id: String,
}

/// Manages workspaces, sessions, and their repository checkouts.
#[module]
pub struct WorkspaceHost;

#[module]
impl WorkspaceHost {
    /// Lists workspace summaries (optionally filtered by profile ID).
    pub async fn list(profile_id: String) -> Result<Vec<WorkspaceSummaryDto>, String> {
        let resp = call_host_retryable(move |client| async move {
            client
                .workspace_service()
                .list_workspaces(ListWorkspacesRequest { profile_id })
                .await
        })
        .await?;
        Ok(resp
            .workspaces
            .into_iter()
            .map(WorkspaceSummaryDto::from)
            .collect())
    }

    /// Fetches full workspace details including repositories and sessions.
    pub async fn get(workspace_id: String) -> Result<WorkspaceDto, String> {
        let ws = call_host_retryable(move |client| async move {
            client
                .workspace_service()
                .get_workspace(GetWorkspaceRequest { workspace_id })
                .await
        })
        .await?;
        WorkspaceDto::try_from(ws)
    }

    /// Lists sessions with staged, unstaged, or untracked changes in their checkouts.
    pub async fn list_dirty_sessions(workspace_id: String) -> Result<Vec<String>, String> {
        call_host_retryable(move |client| async move {
            client
                .workspace_service()
                .list_dirty_sessions(GetWorkspaceRequest { workspace_id })
                .await
        })
        .await
        .map(|r| r.session_ids)
    }

    /// Creates a workspace under a profile and clones its initial repositories.
    pub async fn create(input: WorkspaceCreateInput) -> Result<WorkspaceDto, String> {
        let WorkspaceCreateInput {
            command_id,
            profile_id,
            name,
            clone_urls,
            accent_color,
        } = input;
        let timeout = clone_timeout(clone_urls.len());
        let ws = call_host_with_timeout(timeout, move |client| async move {
            client
                .workspace_service()
                .create_workspace(CreateWorkspaceRequest {
                    command_id,
                    profile_id,
                    name,
                    clone_urls,
                    accent_color,
                })
                .await
        })
        .await?;
        WorkspaceDto::try_from(ws)
    }

    /// Updates a workspace's name, bound profile, and accent color.
    pub async fn update(input: WorkspaceUpdateInput) -> Result<WorkspaceDto, String> {
        let WorkspaceUpdateInput {
            idle_compaction,
            warm_compaction_tokens,
            workspace_id,
            name,
            profile_id,
            accent_color,
        } = input;
        let ws = call_host(move |client| async move {
            client
                .workspace_service()
                .update_workspace(UpdateWorkspaceRequest {
                    idle_compaction: Some(idle_compaction),
                    warm_compaction_tokens: Some(warm_compaction_tokens),
                    workspace_id,
                    name,
                    profile_id,
                    accent_color,
                })
                .await
        })
        .await?;
        WorkspaceDto::try_from(ws)
    }

    /// Deletes a workspace and its local repositories, tasks, and database.
    pub async fn delete(input: WorkspaceDeleteInput) -> Result<bool, String> {
        let WorkspaceDeleteInput { workspace_id } = input;
        let resp = call_host(move |client| async move {
            client
                .workspace_service()
                .delete_workspace(DeleteWorkspaceRequest { workspace_id })
                .await
        })
        .await?;
        Ok(resp.deleted)
    }

    /// Clones and attaches an additional repository to an existing workspace.
    pub async fn add_repo(input: WorkspaceAddRepoInput) -> Result<WorkspaceDto, String> {
        let WorkspaceAddRepoInput {
            workspace_id,
            clone_url,
        } = input;
        let ws = call_host_with_timeout(clone_timeout(1), move |client| async move {
            client
                .workspace_service()
                .add_workspace_repo(AddWorkspaceRepoRequest {
                    workspace_id,
                    clone_url,
                })
                .await
        })
        .await?;
        WorkspaceDto::try_from(ws)
    }

    /// Lists attached repositories in use by agents or terminals.
    pub async fn repo_usage(workspace_id: String) -> Result<WorkspaceRepoUsageDto, String> {
        let usage = call_host_retryable(move |client| async move {
            client
                .workspace_service()
                .get_workspace_repo_usage(GetWorkspaceRequest { workspace_id })
                .await
        })
        .await?;
        Ok(WorkspaceRepoUsageDto {
            agent_repo_ids: usage.agent_repo_ids,
            terminal_repo_ids: usage.terminal_repo_ids,
        })
    }

    /// Detaches a repository from a workspace.
    pub async fn remove_repo(input: WorkspaceRemoveRepoInput) -> Result<WorkspaceDto, String> {
        let WorkspaceRemoveRepoInput {
            workspace_id,
            workspace_repo_id,
        } = input;
        let ws = call_host(move |client| async move {
            client
                .workspace_service()
                .remove_workspace_repo(RemoveWorkspaceRepoRequest {
                    workspace_id,
                    workspace_repo_id,
                })
                .await
        })
        .await?;
        WorkspaceDto::try_from(ws)
    }

    /// Rebuilds the workspace repository index (`repo_index.md`).
    pub async fn refresh_repo_index(
        input: WorkspaceRefreshRepoIndexInput,
    ) -> Result<WorkspaceDto, String> {
        let WorkspaceRefreshRepoIndexInput { workspace_id } = input;
        let ws = call_host(move |client| async move {
            client
                .workspace_service()
                .refresh_repo_index(RefreshRepoIndexRequest { workspace_id })
                .await
        })
        .await?;
        WorkspaceDto::try_from(ws)
    }

    /// Creates a session and admits the draft's first prompt in a single host operation.
    pub async fn create_session(input: WorkspaceCreateSessionInput) -> Result<SessionDto, String> {
        session::create_session(input).await
    }

    /// Materializes selected repository checkouts for an existing session.
    pub async fn checkout_session_repos(
        input: WorkspaceCheckoutSessionReposInput,
    ) -> Result<SessionDto, String> {
        session::checkout_session_repos(input).await
    }

    /// Switches a session checkout to a linked PR branch in place.
    pub async fn switch_session_pr_branch(
        input: WorkspaceSwitchSessionPrBranchInput,
    ) -> Result<SessionDto, String> {
        session::switch_session_pr_branch(input).await
    }

    /// Updates the tracked base branch/ref for a checked-out session repository.
    pub async fn update_session_repo_base(
        input: WorkspaceUpdateSessionRepoBaseInput,
    ) -> Result<SessionDto, String> {
        session::update_session_repo_base(input).await
    }

    /// Fetches full session state including repository checkouts, lock holders, and conversations.
    pub async fn get_session(input: WorkspaceGetSessionInput) -> Result<SessionDto, String> {
        session::get_session(input).await
    }

    /// Retries materializing any failed repository checkouts on a session.
    pub async fn retry_session_checkouts(
        input: WorkspaceRetrySessionCheckoutsInput,
    ) -> Result<SessionDto, String> {
        session::retry_session_checkouts(input).await
    }

    /// Pins or unpins an active session without changing its last activity time.
    pub async fn set_session_pinned(
        input: WorkspaceSetSessionPinnedInput,
    ) -> Result<SessionSummaryDto, String> {
        session::set_session_pinned(input).await
    }

    /// Renames an active session.
    pub async fn rename_session(input: WorkspaceRenameSessionInput) -> Result<SessionDto, String> {
        session::rename_session(input).await
    }

    /// Archives a session.
    pub async fn archive_session(
        input: WorkspaceArchiveSessionInput,
    ) -> Result<CleanupSessionResultDto, String> {
        session::archive_session(input).await
    }

    /// Permanently deletes a session.
    pub async fn delete_session(
        input: WorkspaceDeleteSessionInput,
    ) -> Result<CleanupSessionResultDto, String> {
        session::delete_session(input).await
    }

    /// Inspects local changes and generated artifacts without changing the session.
    pub async fn inspect_session_cleanup(
        input: WorkspaceInspectSessionCleanupInput,
    ) -> Result<CleanupSessionResultDto, String> {
        session::inspect_session_cleanup(input).await
    }

    /// Computes grouped unified diffs for a session (`against_base`, `uncommitted`, or `attempt_checkpoint`).
    pub async fn get_session_diff(
        input: WorkspaceGetSessionDiffInput,
    ) -> Result<SessionDiffResultDto, String> {
        session::get_session_diff(input).await
    }

    /// Reverts uncommitted changes for a single file or unified diff hunk in a session repo.
    pub async fn discard_session_changes(
        input: WorkspaceDiscardSessionChangesInput,
    ) -> Result<bool, String> {
        session::discard_session_changes(input).await
    }

    /// Inspects disk usage, cleanliness, PR state, and cleanup policy for a workspace.
    pub async fn inspect_workspace_storage(
        workspace_id: String,
    ) -> Result<WorkspaceStorageReportDto, String> {
        storage::inspect_workspace_storage(workspace_id).await
    }

    /// Updates the automatic checkout cleanup retention policy for a workspace.
    pub async fn update_workspace_cleanup_policy(
        input: WorkspaceUpdateCleanupPolicyInput,
    ) -> Result<WorkspaceCleanupPolicyDto, String> {
        storage::update_workspace_cleanup_policy(input).await
    }

    /// Runs a bulk checkout cleanup or retention sweep action for a workspace.
    pub async fn bulk_cleanup_workspace(
        input: WorkspaceBulkCleanupInput,
    ) -> Result<BulkCleanupWorkspaceResultDto, String> {
        storage::bulk_cleanup_workspace(input).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clone_deadline_covers_slow_single_and_sequential_clones() {
        let base = devcroft_client::DEFAULT_RPC_TIMEOUT;
        let single = clone_timeout(1);
        assert!(clone_timeout(usize::MAX) >= single);
        assert!(single > Duration::from_secs(10 * 60));
        assert_eq!(clone_timeout(6), base + (single - base) * 6);
    }
}
