use std::time::Duration;

use super::*;
use crate::bridge::call_host_with_timeout;

// The host clones sequentially before publishing the workspace. Dropping the
// RPC does not stop Git, so budget for every clone as well as normal host work.
fn clone_timeout(repo_count: usize) -> Duration {
    devcroft_client::DEFAULT_RPC_TIMEOUT + Duration::from_secs(15 * 60 * repo_count as u64)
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
pub struct WorkspaceRemoveRepoInput {
    pub workspace_id: String,
    pub workspace_repo_id: String,
}

#[derive(JsObject)]
pub struct WorkspaceRefreshRepoIndexInput {
    pub workspace_id: String,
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

#[derive(JsObject)]
pub struct WorkspaceUpdateCleanupPolicyInput {
    pub workspace_id: String,
    pub auto_archive_merged_prs: bool,
    pub merged_pr_grace_hours: i32,
    pub auto_archive_idle_enabled: bool,
    pub idle_days: i32,
    pub prune_stale_pr_checkouts_enabled: bool,
    pub pr_checkout_idle_days: i32,
}

#[derive(JsObject)]
pub struct WorkspaceBulkCleanupInput {
    pub workspace_id: String,
    pub action: String,
    pub session_ids: Vec<String>,
    pub idle_days: i32,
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

    /// Lists sessions with staged, unstaged, or untracked changes in their checkouts.
    pub async fn list_dirty_sessions(workspace_id: String) -> Result<Vec<String>, String> {
        call_host(move |client| async move {
            client
                .workspace_service()
                .list_dirty_sessions(GetWorkspaceRequest { workspace_id })
                .await
                .map(|r| r.into_inner().session_ids)
                .map_err(|e| e.message().to_owned())
        })
        .await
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
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        workspace_dto(ws)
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
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        workspace_dto(ws)
    }

    /// Deletes a workspace and its local repositories, tasks, and database.
    pub async fn delete(input: WorkspaceDeleteInput) -> Result<bool, String> {
        let WorkspaceDeleteInput { workspace_id } = input;
        let resp = call_host(move |client| async move {
            client
                .workspace_service()
                .delete_workspace(DeleteWorkspaceRequest { workspace_id })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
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
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        workspace_dto(ws)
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
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        workspace_dto(ws)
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
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        workspace_dto(ws)
    }

    /// Creates a session and admits the draft's first prompt in a single host operation.
    pub async fn create_session(input: WorkspaceCreateSessionInput) -> Result<SessionDto, String> {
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
                .map(|r| r.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        session_dto(session)
    }

    /// Materializes selected repository checkouts for an existing session.
    pub async fn checkout_session_repos(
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
                .map(|r| r.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        session_dto(session)
    }

    /// Updates the tracked base branch/ref for a checked-out session repository.
    pub async fn update_session_repo_base(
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
                .map(|r| r.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        session_dto(session)
    }

    /// Fetches full session state including repository checkouts, lock holders, and conversations.
    pub async fn get_session(input: WorkspaceGetSessionInput) -> Result<SessionDto, String> {
        let WorkspaceGetSessionInput {
            workspace_id,
            session_id,
        } = input;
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
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        session_dto(session)
    }

    /// Pins or unpins an active session without changing its last activity time.
    pub async fn set_session_pinned(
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
                .map(|r| session_summary(r.into_inner()))
                .map_err(|e| e.message().to_owned())
        })
        .await
    }

    /// Renames an active session.
    pub async fn rename_session(input: WorkspaceRenameSessionInput) -> Result<SessionDto, String> {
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
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        session_dto(session)
    }

    /// Archives a session.
    pub async fn archive_session(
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
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(cleanup_dto(resp))
    }

    /// Permanently deletes a session.
    pub async fn delete_session(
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
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(cleanup_dto(resp))
    }

    /// Inspects local changes and generated artifacts without changing the session.
    pub async fn inspect_session_cleanup(
        input: WorkspaceInspectSessionCleanupInput,
    ) -> Result<CleanupSessionResultDto, String> {
        let WorkspaceInspectSessionCleanupInput {
            workspace_id,
            session_id,
        } = input;
        let session = call_host(move |client| async move {
            client
                .workspace_service()
                .inspect_session_cleanup(GetSessionRequest {
                    workspace_id,
                    session_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(cleanup_dto(session))
    }

    /// Computes grouped unified diffs for a session (`against_base`, `uncommitted`, or `attempt_checkpoint`).
    pub async fn get_session_diff(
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
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(resp.reverted)
    }

    /// Inspects disk usage, cleanliness, PR state, and cleanup policy for a workspace.
    pub async fn inspect_workspace_storage(
        workspace_id: String,
    ) -> Result<WorkspaceStorageReportDto, String> {
        let resp = call_host(move |client| async move {
            client
                .workspace_service()
                .inspect_workspace_storage(InspectWorkspaceStorageRequest { workspace_id })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(workspace_storage_report_dto(resp))
    }

    /// Updates the automatic checkout cleanup retention policy for a workspace.
    pub async fn update_workspace_cleanup_policy(
        input: WorkspaceUpdateCleanupPolicyInput,
    ) -> Result<WorkspaceCleanupPolicyDto, String> {
        let WorkspaceUpdateCleanupPolicyInput {
            workspace_id,
            auto_archive_merged_prs,
            merged_pr_grace_hours,
            auto_archive_idle_enabled,
            idle_days,
            prune_stale_pr_checkouts_enabled,
            pr_checkout_idle_days,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .workspace_service()
                .update_workspace_cleanup_policy(UpdateWorkspaceCleanupPolicyRequest {
                    workspace_id,
                    policy: Some(WorkspaceCleanupPolicy {
                        auto_archive_merged_prs,
                        merged_pr_grace_hours,
                        auto_archive_idle_enabled,
                        idle_days,
                        prune_stale_pr_checkouts_enabled,
                        pr_checkout_idle_days,
                        updated_at_ms: 0,
                    }),
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(cleanup_policy_dto(resp))
    }

    /// Runs a bulk checkout cleanup or retention sweep action for a workspace.
    pub async fn bulk_cleanup_workspace(
        input: WorkspaceBulkCleanupInput,
    ) -> Result<BulkCleanupWorkspaceResultDto, String> {
        let WorkspaceBulkCleanupInput {
            workspace_id,
            action,
            session_ids,
            idle_days,
        } = input;
        let action_code = parse_bulk_cleanup_action(&action);
        let resp = call_host(move |client| async move {
            client
                .workspace_service()
                .bulk_cleanup_workspace(BulkCleanupWorkspaceRequest {
                    workspace_id,
                    action: action_code,
                    session_ids,
                    idle_days,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(bulk_cleanup_dto(resp))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clone_deadline_covers_slow_single_and_sequential_clones() {
        let base = devcroft_client::DEFAULT_RPC_TIMEOUT;
        let single = clone_timeout(1);
        assert!(single > Duration::from_secs(10 * 60));
        assert_eq!(clone_timeout(6), base + (single - base) * 6);
    }
}
