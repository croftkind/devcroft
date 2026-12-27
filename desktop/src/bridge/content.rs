use super::*;

#[derive(JsObject)]
pub struct ContentListPullRequestsInput {
    pub workspace_id: String,
    pub state: String,
    pub watched_only: bool,
    pub session_id: String,
    pub author: String,
    pub participating_only: bool,
    pub workspace_repo_id: String,
}

#[derive(JsObject)]
pub struct ContentGetPullRequestInput {
    pub workspace_id: String,
    pub pull_request_id: String,
}

#[derive(JsObject)]
pub struct ContentSyncPullRequestsInput {
    pub workspace_id: String,
    pub session_id: String,
}

#[derive(JsObject)]
pub struct ContentSetPullRequestWatchedInput {
    pub workspace_id: String,
    pub pull_request_id: String,
    pub watched: bool,
}

#[derive(JsObject)]
pub struct ContentAddPullRequestInput {
    pub workspace_id: String,
    pub workspace_repo_id: String,
    pub pull_request: String,
    pub watched: bool,
}

#[derive(JsObject)]
pub struct ContentDiscoverOpenPullRequestsInput {
    pub workspace_id: String,
    pub workspace_repo_id: String,
}

#[derive(JsObject)]
pub struct ContentUpsertPrWatchRuleInput {
    pub workspace_id: String,
    pub rule_id: String,
    pub rule_kind: String,
    pub workspace_repo_id: String,
    pub match_value: String,
    pub auto_watch: bool,
    pub include_drafts: bool,
    pub enabled: bool,
}

#[derive(JsObject)]
pub struct ContentDeletePrWatchRuleInput {
    pub workspace_id: String,
    pub rule_id: String,
}

#[derive(JsObject)]
pub struct ContentSyncPrWatchRulesInput {
    pub workspace_id: String,
}

#[derive(JsObject)]
pub struct ContentGetPullRequestDiffInput {
    pub workspace_id: String,
    pub pull_request_id: String,
}

#[derive(JsObject)]
pub struct ContentListPullRequestCommentsInput {
    pub workspace_id: String,
    pub pull_request_id: String,
}

#[derive(JsObject)]
pub struct ContentListPrDraftCommentsInput {
    pub workspace_id: String,
    pub pull_request_id: String,
}

#[derive(JsObject)]
pub struct ContentUpsertPrDraftCommentInput {
    pub workspace_id: String,
    pub pull_request_id: String,
    pub draft_id: String,
    pub author_kind: String,
    pub head_oid: String,
    pub file_path: String,
    pub line_start: i32,
    pub line_end: i32,
    pub side: String,
    pub body: String,
}

#[derive(JsObject)]
pub struct ContentDiscardPrDraftCommentInput {
    pub workspace_id: String,
    pub pull_request_id: String,
    pub draft_id: String,
}

#[derive(JsObject)]
pub struct ContentSubmitPrReviewInput {
    pub command_id: String,
    pub workspace_id: String,
    pub pull_request_id: String,
    pub draft_ids: Vec<String>,
    pub event: String,
    pub body: String,
    pub mode: String,
}

#[derive(JsObject)]
pub struct ContentMaterializePrCheckoutInput {
    pub workspace_id: String,
    pub pull_request_id: String,
}

#[derive(JsObject)]
pub struct ContentReplyToPrCommentInput {
    pub workspace_id: String,
    pub pull_request_id: String,
    pub thread_id: String,
    pub comment_id: String,
    pub body: String,
}

#[derive(JsObject)]
pub struct ContentSetPrThreadResolvedInput {
    pub workspace_id: String,
    pub pull_request_id: String,
    pub thread_id: String,
    pub resolved: bool,
}

#[derive(JsObject)]
pub struct ContentCreatePullRequestInput {
    pub workspace_id: String,
    pub session_id: String,
    pub workspace_repo_id: String,
    pub title: String,
    pub body: String,
    pub base_ref: String,
    pub draft: bool,
    pub task_ids: Vec<String>,
}

#[derive(JsObject)]
pub struct ContentMergePullRequestInput {
    pub workspace_id: String,
    pub pull_request_id: String,
    pub method: String,
    pub delete_branch: bool,
}

#[derive(JsObject)]
pub struct ContentRerunPrChecksInput {
    pub workspace_id: String,
    pub pull_request_id: String,
    pub failed_only: bool,
}

#[derive(JsObject)]
pub struct ContentListArtifactsInput {
    pub workspace_id: String,
    pub session_id: Option<String>,
}

#[derive(JsObject)]
pub struct ContentRestoreArtifactInput {
    pub workspace_id: String,
    pub artifact_id: String,
    pub rev: i32,
    pub expected_rev: i32,
    pub command_id: String,
}

#[derive(JsObject)]
pub struct ContentGetArtifactInput {
    pub workspace_id: String,
    pub artifact_id: String,
    pub rev: i32,
}

#[derive(JsObject)]
pub struct ContentGetArtifactAssetsInput {
    pub rasterize_svg: bool,
    pub workspace_id: String,
    pub artifact_id: String,
    pub rev: i32,
    pub paths: Vec<String>,
}

#[derive(JsObject)]
pub struct ContentListArtifactRevisionsInput {
    pub workspace_id: String,
    pub artifact_id: String,
}

#[derive(JsObject)]
pub struct ContentListFilesInput {
    pub workspace_id: String,
    pub scope: String,
    pub session_id: String,
    pub workspace_repo_id: String,
    pub rel_prefix: String,
    pub max_entries: Option<i32>,
    pub query: Option<String>,
}

#[derive(JsObject)]
pub struct ContentSearchFilesInput {
    pub workspace_id: String,
    pub scope: String,
    pub session_id: String,
    pub workspace_repo_id: String,
    pub query: String,
    pub case_sensitive: Option<bool>,
    pub max_matches: Option<i32>,
}

#[derive(JsObject)]
pub struct ContentCreateEntryInput {
    pub workspace_id: String,
    pub scope: String,
    pub session_id: String,
    pub workspace_repo_id: String,
    pub rel_path: String,
    pub is_dir: bool,
    pub initial_content: Option<String>,
}

#[derive(JsObject)]
pub struct ContentRenameEntryInput {
    pub workspace_id: String,
    pub scope: String,
    pub session_id: String,
    pub workspace_repo_id: String,
    pub from_rel_path: String,
    pub new_rel_path: String,
}

#[derive(JsObject)]
pub struct ContentDeleteEntryInput {
    pub workspace_id: String,
    pub scope: String,
    pub session_id: String,
    pub workspace_repo_id: String,
    pub rel_path: String,
    pub recursive: bool,
}

#[derive(JsObject)]
pub struct ContentReadFileInput {
    pub workspace_id: String,
    pub scope: String,
    pub session_id: String,
    pub workspace_repo_id: String,
    pub rel_path: String,
}

/// Workspace artifacts and lock-aware repository files.
#[module]
pub struct ContentHost;

#[module]
impl ContentHost {
    /// Lists pull requests in a workspace with optional filters.
    pub async fn list_pull_requests(
        input: ContentListPullRequestsInput,
    ) -> Result<Vec<PullRequestDto>, String> {
        let ContentListPullRequestsInput {
            workspace_id,
            state,
            watched_only,
            session_id,
            author,
            participating_only,
            workspace_repo_id,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .pull_request_service()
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
        input: ContentGetPullRequestInput,
    ) -> Result<PullRequestDto, String> {
        let ContentGetPullRequestInput {
            workspace_id,
            pull_request_id,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .pull_request_service()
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
        input: ContentSyncPullRequestsInput,
    ) -> Result<Vec<PullRequestDto>, String> {
        let ContentSyncPullRequestsInput {
            workspace_id,
            session_id,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .pull_request_service()
                .sync_pull_requests(SyncPullRequestsRequest {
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
        input: ContentSetPullRequestWatchedInput,
    ) -> Result<PullRequestDto, String> {
        let ContentSetPullRequestWatchedInput {
            workspace_id,
            pull_request_id,
            watched,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .pull_request_service()
                .set_pull_request_watched(SetPullRequestWatchedRequest {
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
        input: ContentAddPullRequestInput,
    ) -> Result<PullRequestDto, String> {
        let ContentAddPullRequestInput {
            workspace_id,
            workspace_repo_id,
            pull_request,
            watched,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .pull_request_service()
                .add_pull_request(AddPullRequestRequest {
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
        input: ContentDiscoverOpenPullRequestsInput,
    ) -> Result<DiscoverOpenPullRequestsDto, String> {
        let ContentDiscoverOpenPullRequestsInput {
            workspace_id,
            workspace_repo_id,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .pull_request_service()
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
                .pull_request_service()
                .list_pr_watch_rules(ListPrWatchRulesRequest { workspace_id })
                .await
                .map(|r| r.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(resp.rules.into_iter().map(Into::into).collect())
    }

    /// Creates or updates a PR watch rule for a workspace.
    pub async fn upsert_pr_watch_rule(
        input: ContentUpsertPrWatchRuleInput,
    ) -> Result<PrWatchRuleDto, String> {
        let ContentUpsertPrWatchRuleInput {
            workspace_id,
            rule_id,
            rule_kind,
            workspace_repo_id,
            match_value,
            auto_watch,
            include_drafts,
            enabled,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .pull_request_service()
                .upsert_pr_watch_rule(UpsertPrWatchRuleRequest {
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
        input: ContentDeletePrWatchRuleInput,
    ) -> Result<bool, String> {
        let ContentDeletePrWatchRuleInput {
            workspace_id,
            rule_id,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .pull_request_service()
                .delete_pr_watch_rule(DeletePrWatchRuleRequest {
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
        input: ContentSyncPrWatchRulesInput,
    ) -> Result<SyncPrWatchRulesDto, String> {
        let ContentSyncPrWatchRulesInput { workspace_id } = input;
        let resp = call_host(move |client| async move {
            client
                .pull_request_service()
                .sync_pr_watch_rules(SyncPrWatchRulesRequest { workspace_id })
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
        input: ContentGetPullRequestDiffInput,
    ) -> Result<PullRequestDiffDto, String> {
        let ContentGetPullRequestDiffInput {
            workspace_id,
            pull_request_id,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .pull_request_service()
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
        input: ContentListPullRequestCommentsInput,
    ) -> Result<Vec<PrGitHubCommentDto>, String> {
        let ContentListPullRequestCommentsInput {
            workspace_id,
            pull_request_id,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .pull_request_service()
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
        input: ContentListPrDraftCommentsInput,
    ) -> Result<Vec<PrDraftCommentDto>, String> {
        let ContentListPrDraftCommentsInput {
            workspace_id,
            pull_request_id,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .pull_request_service()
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
    pub async fn upsert_pr_draft_comment(
        input: ContentUpsertPrDraftCommentInput,
    ) -> Result<PrDraftCommentDto, String> {
        let ContentUpsertPrDraftCommentInput {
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
        } = input;
        let resp = call_host(move |client| async move {
            client
                .pull_request_service()
                .upsert_pr_draft_comment(UpsertPrDraftCommentRequest {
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
        input: ContentDiscardPrDraftCommentInput,
    ) -> Result<PrDraftCommentDto, String> {
        let ContentDiscardPrDraftCommentInput {
            workspace_id,
            pull_request_id,
            draft_id,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .pull_request_service()
                .discard_pr_draft_comment(DiscardPrDraftCommentRequest {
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
    pub async fn submit_pr_review(
        input: ContentSubmitPrReviewInput,
    ) -> Result<SubmitPrReviewResultDto, String> {
        let ContentSubmitPrReviewInput {
            command_id,
            workspace_id,
            pull_request_id,
            draft_ids,
            event,
            body,
            mode,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .pull_request_service()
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
        input: ContentMaterializePrCheckoutInput,
    ) -> Result<MaterializePrCheckoutDto, String> {
        let ContentMaterializePrCheckoutInput {
            workspace_id,
            pull_request_id,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .pull_request_service()
                .materialize_pr_checkout(MaterializePrCheckoutRequest {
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
        input: ContentReplyToPrCommentInput,
    ) -> Result<PrGitHubCommentDto, String> {
        let ContentReplyToPrCommentInput {
            workspace_id,
            pull_request_id,
            thread_id,
            comment_id,
            body,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .pull_request_service()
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
        input: ContentSetPrThreadResolvedInput,
    ) -> Result<bool, String> {
        let ContentSetPrThreadResolvedInput {
            workspace_id,
            pull_request_id,
            thread_id,
            resolved,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .pull_request_service()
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
        input: ContentCreatePullRequestInput,
    ) -> Result<PullRequestDto, String> {
        let ContentCreatePullRequestInput {
            workspace_id,
            session_id,
            workspace_repo_id,
            title,
            body,
            base_ref,
            draft,
            task_ids,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .pull_request_service()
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
        input: ContentMergePullRequestInput,
    ) -> Result<PullRequestDto, String> {
        let ContentMergePullRequestInput {
            workspace_id,
            pull_request_id,
            method,
            delete_branch,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .pull_request_service()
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
        input: ContentRerunPrChecksInput,
    ) -> Result<RerunPrChecksResultDto, String> {
        let ContentRerunPrChecksInput {
            workspace_id,
            pull_request_id,
            failed_only,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .pull_request_service()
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
        input: ContentListArtifactsInput,
    ) -> Result<Vec<ArtifactSummaryDto>, String> {
        let ContentListArtifactsInput {
            workspace_id,
            session_id,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .artifact_service()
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

    /// Copies an immutable revision to the head, guarded by the observed latest revision.
    pub async fn restore_artifact_revision(
        input: ContentRestoreArtifactInput,
    ) -> Result<ArtifactSummaryDto, String> {
        call_host(move |client| async move {
            let result = client
                .artifact_service()
                .restore_artifact_revision(devcroft_protocol::v1::RestoreArtifactRevisionRequest {
                    workspace_id: input.workspace_id,
                    artifact_id: input.artifact_id,
                    rev: input.rev,
                    expected_rev: input.expected_rev,
                    command_id: input.command_id,
                })
                .await
                .map_err(|e| e.message().to_owned())?
                .into_inner();
            Ok(result.artifact.ok_or("missing restored artifact")?.into())
        })
        .await
    }

    /// Reads a revision body, including revisions of archived artifacts.
    pub async fn get_artifact(input: ContentGetArtifactInput) -> Result<ArtifactBodyDto, String> {
        let ContentGetArtifactInput {
            workspace_id,
            artifact_id,
            rev,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .artifact_service()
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
        let size_bytes = revision.content.len() as u32;
        let content = if artifact.mime_type == "image/svg+xml" {
            let png = background(async move { crate::mermaid::rasterize_svg(&revision.content) })
                .await
                .map_err(|e| e.to_string())?
                .ok_or("Invalid SVG image")?;
            format!("data:image/png;base64,{png}")
        } else if artifact.mime_type.starts_with("image/") {
            format!(
                "data:{};base64,{}",
                artifact.mime_type,
                STANDARD.encode(revision.content)
            )
        } else {
            String::from_utf8(revision.content)
                .map_err(|_| "artifact contains non-UTF-8 content".to_owned())?
        };
        Ok(ArtifactBodyDto {
            artifact: artifact.into(),
            rev: revision.rev,
            content,
            size_bytes,
            title: revision.title,
            assets: revision
                .assets
                .into_iter()
                .map(|asset| ArtifactManifestEntryDto {
                    sha256: revision
                        .asset_sha256
                        .get(&asset.logical_path)
                        .cloned()
                        .unwrap_or_default(),
                    path: asset.logical_path,
                    mime_type: asset.mime_type,
                    size_bytes: asset.size_bytes,
                })
                .collect(),
        })
    }

    /// Reads only the requested assets on the exact artifact revision's manifest.
    pub async fn get_artifact_assets(
        input: ContentGetArtifactAssetsInput,
    ) -> Result<Vec<ArtifactPreviewAssetDto>, String> {
        let ContentGetArtifactAssetsInput {
            workspace_id,
            artifact_id,
            rev,
            paths,
            rasterize_svg,
        } = input;
        if paths.len() > devcroft_protocol::artifact_limits::MAX_ASSETS || rev < 1 {
            return Err("Artifact assets require a bounded list and an exact revision".to_owned());
        }
        call_host_retryable(move |client| {
            let workspace_id = workspace_id.clone();
            let artifact_id = artifact_id.clone();
            let paths = paths.clone();
            async move {
                let mut handles = Vec::with_capacity(paths.len());
                for logical_path in paths {
                    let mut content = client.artifact_service();
                    let workspace_id = workspace_id.clone();
                    let artifact_id = artifact_id.clone();
                    handles.push(tokio::spawn(async move {
                        let response = content
                            .get_artifact_asset(GetArtifactAssetRequest {
                                workspace_id,
                                artifact_id,
                                rev,
                                logical_path,
                            })
                            .await
                            .map_err(|error| error.message().to_owned())?
                            .into_inner();
                        let asset = response.asset.ok_or("Missing artifact asset metadata")?;
                        if rasterize_svg && asset.mime_type == "image/svg+xml" {
                            return Ok(ArtifactPreviewAssetDto {
                                path: asset.logical_path,
                                mime_type: "image/png".into(),
                                content_base64: crate::mermaid::rasterize_svg(&response.content)
                                    .ok_or("Invalid SVG image")?,
                            });
                        }
                        Ok::<_, String>(ArtifactPreviewAssetDto {
                            path: asset.logical_path,
                            mime_type: asset.mime_type,
                            content_base64: STANDARD.encode(response.content),
                        })
                    }));
                }
                let mut assets = Vec::with_capacity(handles.len());
                for handle in handles {
                    let asset = handle
                        .await
                        .map_err(|e| format!("artifact asset task: {e}"))??;
                    assets.push(asset);
                }
                Ok(assets)
            }
        })
        .await
    }

    /// Lists revision metadata newest first without reading the bodies.
    pub async fn list_artifact_revisions(
        input: ContentListArtifactRevisionsInput,
    ) -> Result<Vec<ArtifactRevisionDto>, String> {
        let ContentListArtifactRevisionsInput {
            workspace_id,
            artifact_id,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .artifact_service()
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
    pub async fn list_files(input: ContentListFilesInput) -> Result<ListFilesResultDto, String> {
        let ContentListFilesInput {
            workspace_id,
            scope,
            session_id,
            workspace_repo_id,
            rel_prefix,
            max_entries,
            query,
        } = input;
        let scope_val = parse_file_scope(&scope);
        let resp = call_host(move |client| async move {
            client
                .file_service()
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
        input: ContentSearchFilesInput,
    ) -> Result<SearchFilesResultDto, String> {
        let ContentSearchFilesInput {
            workspace_id,
            scope,
            session_id,
            workspace_repo_id,
            query,
            case_sensitive,
            max_matches,
        } = input;
        let scope_val = parse_file_scope(&scope);
        let resp = call_host(move |client| async move {
            client
                .file_service()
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
        input: ContentCreateEntryInput,
    ) -> Result<CreateEntryResultDto, String> {
        let ContentCreateEntryInput {
            workspace_id,
            scope,
            session_id,
            workspace_repo_id,
            rel_path,
            is_dir,
            initial_content,
        } = input;
        let scope_val = parse_file_scope(&scope);
        let resp = call_host(move |client| async move {
            client
                .file_service()
                .create_entry(CreateEntryRequest {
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
        input: ContentRenameEntryInput,
    ) -> Result<RenameEntryResultDto, String> {
        let ContentRenameEntryInput {
            workspace_id,
            scope,
            session_id,
            workspace_repo_id,
            from_rel_path,
            new_rel_path,
        } = input;
        let scope_val = parse_file_scope(&scope);
        let resp = call_host(move |client| async move {
            client
                .file_service()
                .rename_entry(RenameEntryRequest {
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
        input: ContentDeleteEntryInput,
    ) -> Result<DeleteEntryResultDto, String> {
        let ContentDeleteEntryInput {
            workspace_id,
            scope,
            session_id,
            workspace_repo_id,
            rel_path,
            recursive,
        } = input;
        let scope_val = parse_file_scope(&scope);
        let resp = call_host(move |client| async move {
            client
                .file_service()
                .delete_entry(DeleteEntryRequest {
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
    pub async fn read_file(input: ContentReadFileInput) -> Result<ReadFileResultDto, String> {
        let ContentReadFileInput {
            workspace_id,
            scope,
            session_id,
            workspace_repo_id,
            rel_path,
        } = input;
        let scope_val = parse_file_scope(&scope);
        let resp = call_host(move |client| async move {
            client
                .file_service()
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
    pub async fn save_file(input: SaveFileInput) -> Result<SaveFileResultDto, String> {
        let SaveFileInput {
            workspace_id,
            scope,
            session_id,
            workspace_repo_id,
            rel_path,
            content,
            expected_content_sha256,
        } = input;
        let scope_val = parse_file_scope(&scope);
        let resp = call_host(move |client| async move {
            client
                .file_service()
                .save_file(SaveFileRequest {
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
        })
    }
}
