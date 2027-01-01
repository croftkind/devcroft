use nsh_core::prelude::*;

use super::{
    artifacts::{self, *},
    files::{self, *},
    media::{self, *},
    pull_requests::{self, *},
};

/// Pull requests, workspace artifacts and lock-aware repository files.
#[module]
pub struct ContentHost;

#[module]
impl ContentHost {
    /// Fetch a scoped chat thumbnail or original.
    pub async fn get_conversation_media(
        input: ConversationMediaInput,
    ) -> Result<MediaImageDto, String> {
        media::get(input).await
    }
    /// Fetch a historical attachment by its owning message.
    pub async fn get_legacy_attachment_image(
        input: LegacyImageInput,
    ) -> Result<MediaImageDto, String> {
        media::legacy(input).await
    }

    /// Lists pull requests in a workspace with optional filters.
    pub async fn list_pull_requests(
        input: ContentListPullRequestsInput,
    ) -> Result<Vec<PullRequestDto>, String> {
        pull_requests::list_pull_requests(input).await
    }

    /// Loads a single pull request record.
    pub async fn get_pull_request(
        input: ContentGetPullRequestInput,
    ) -> Result<PullRequestDto, String> {
        pull_requests::get_pull_request(input).await
    }

    /// Discovers and refreshes pull requests across the workspace (or a single session).
    pub async fn sync_pull_requests(
        input: ContentSyncPullRequestsInput,
    ) -> Result<Vec<PullRequestDto>, String> {
        pull_requests::sync_pull_requests(input).await
    }

    /// Toggles watch notifications for a pull request.
    pub async fn set_pull_request_watched(
        input: ContentSetPullRequestWatchedInput,
    ) -> Result<PullRequestDto, String> {
        pull_requests::set_pull_request_watched(input).await
    }

    /// Adds a pull request by URL, repo#number, or repo + number and optionally watches it.
    pub async fn add_pull_request(
        input: ContentAddPullRequestInput,
    ) -> Result<PullRequestDto, String> {
        pull_requests::add_pull_request(input).await
    }

    /// Discovers open pull requests across workspace repositories without mutating storage.
    pub async fn discover_open_pull_requests(
        input: ContentDiscoverOpenPullRequestsInput,
    ) -> Result<DiscoverOpenPullRequestsDto, String> {
        pull_requests::discover_open_pull_requests(input).await
    }

    /// Lists configured PR watch rules for a workspace.
    pub async fn list_pr_watch_rules(workspace_id: String) -> Result<Vec<PrWatchRuleDto>, String> {
        pull_requests::list_pr_watch_rules(workspace_id).await
    }

    /// Creates or updates a PR watch rule for a workspace.
    pub async fn upsert_pr_watch_rule(
        input: ContentUpsertPrWatchRuleInput,
    ) -> Result<PrWatchRuleDto, String> {
        pull_requests::upsert_pr_watch_rule(input).await
    }

    /// Deletes a PR watch rule from a workspace.
    pub async fn delete_pr_watch_rule(
        input: ContentDeletePrWatchRuleInput,
    ) -> Result<bool, String> {
        pull_requests::delete_pr_watch_rule(input).await
    }

    /// Evaluates enabled PR watch rules and adds/watches matching open PRs.
    pub async fn sync_pr_watch_rules(
        input: ContentSyncPrWatchRulesInput,
    ) -> Result<SyncPrWatchRulesDto, String> {
        pull_requests::sync_pr_watch_rules(input).await
    }

    /// Fetches the unified diff and per-file patches for a pull request.
    pub async fn get_pull_request_diff(
        input: ContentGetPullRequestDiffInput,
    ) -> Result<PullRequestDiffDto, String> {
        pull_requests::get_pull_request_diff(input).await
    }

    /// Lists GitHub comments and reviews on a pull request.
    pub async fn list_pull_request_comments(
        input: ContentListPullRequestCommentsInput,
    ) -> Result<Vec<PrGitHubCommentDto>, String> {
        pull_requests::list_pull_request_comments(input).await
    }

    /// Lists local user and agent draft comments for a pull request.
    pub async fn list_pr_draft_comments(
        input: ContentListPrDraftCommentsInput,
    ) -> Result<Vec<PrDraftCommentDto>, String> {
        pull_requests::list_pr_draft_comments(input).await
    }

    /// Creates or updates a local pull request draft comment.
    pub async fn upsert_pr_draft_comment(
        input: ContentUpsertPrDraftCommentInput,
    ) -> Result<PrDraftCommentDto, String> {
        pull_requests::upsert_pr_draft_comment(input).await
    }

    /// Discards a local pull request draft comment.
    pub async fn discard_pr_draft_comment(
        input: ContentDiscardPrDraftCommentInput,
    ) -> Result<PrDraftCommentDto, String> {
        pull_requests::discard_pr_draft_comment(input).await
    }

    /// Submits a single comment, direct review, or pending review to GitHub.
    pub async fn submit_pr_review(
        input: ContentSubmitPrReviewInput,
    ) -> Result<SubmitPrReviewResultDto, String> {
        pull_requests::submit_pr_review(input).await
    }

    /// Materializes a read-only checkout of the pull request head commit.
    pub async fn materialize_pr_checkout(
        input: ContentMaterializePrCheckoutInput,
    ) -> Result<MaterializePrCheckoutDto, String> {
        pull_requests::materialize_pr_checkout(input).await
    }

    /// Replies to a GitHub PR review thread or comment.
    pub async fn reply_to_pr_comment(
        input: ContentReplyToPrCommentInput,
    ) -> Result<PrGitHubCommentDto, String> {
        pull_requests::reply_to_pr_comment(input).await
    }

    /// Resolves or unresolves a GitHub PR review thread.
    pub async fn set_pr_thread_resolved(
        input: ContentSetPrThreadResolvedInput,
    ) -> Result<bool, String> {
        pull_requests::set_pr_thread_resolved(input).await
    }

    /// Pushes a session repository branch and creates a GitHub pull request linked to the session.
    pub async fn create_pull_request(
        input: ContentCreatePullRequestInput,
    ) -> Result<PullRequestDto, String> {
        pull_requests::create_pull_request(input).await
    }

    /// Merges a pull request on GitHub (`merge`, `squash`, or `rebase`).
    pub async fn merge_pull_request(
        input: ContentMergePullRequestInput,
    ) -> Result<PullRequestDto, String> {
        pull_requests::merge_pull_request(input).await
    }

    /// Re-runs GitHub Actions checks for a pull request's head commit.
    pub async fn rerun_pr_checks(
        input: ContentRerunPrChecksInput,
    ) -> Result<RerunPrChecksResultDto, String> {
        pull_requests::rerun_pr_checks(input).await
    }

    /// Lists workspace artifact metadata, including records that have been archived.
    pub async fn list_artifacts(
        input: ContentListArtifactsInput,
    ) -> Result<Vec<ArtifactSummaryDto>, String> {
        artifacts::list_artifacts(input).await
    }

    /// Move artifacts or rename, merge or remove a workspace topic.
    pub async fn change_artifact_topic(
        input: ContentChangeArtifactTopicInput,
    ) -> Result<String, String> {
        artifacts::change_artifact_topic(input).await
    }

    /// Copies an immutable revision to the head, guarded by the observed latest revision.
    pub async fn restore_artifact_revision(
        input: ContentRestoreArtifactInput,
    ) -> Result<ArtifactSummaryDto, String> {
        artifacts::restore_artifact_revision(input).await
    }

    /// Reads a revision body, including revisions of archived artifacts.
    pub async fn get_artifact(input: ContentGetArtifactInput) -> Result<ArtifactBodyDto, String> {
        artifacts::get_artifact(input).await
    }

    /// Reads only the requested assets on the exact artifact revision's manifest.
    pub async fn get_artifact_assets(
        input: ContentGetArtifactAssetsInput,
    ) -> Result<Vec<ArtifactPreviewAssetDto>, String> {
        artifacts::get_artifact_assets(input).await
    }

    /// Lists revision metadata newest first without reading the bodies.
    pub async fn list_artifact_revisions(
        input: ContentListArtifactRevisionsInput,
    ) -> Result<Vec<ArtifactRevisionDto>, String> {
        artifacts::list_artifact_revisions(input).await
    }

    /// Lists files inside a session checkout or workspace-root repository, along with lock metadata.
    pub async fn list_files(input: ContentListFilesInput) -> Result<ListFilesResultDto, String> {
        files::list_files(input).await
    }

    /// Searches UTF-8 text files across a session checkout or workspace repositories.
    pub async fn search_files(
        input: ContentSearchFilesInput,
    ) -> Result<SearchFilesResultDto, String> {
        files::search_files(input).await
    }

    /// Creates a new file or folder inside a session checkout or workspace repository.
    pub async fn create_entry(
        input: ContentCreateEntryInput,
    ) -> Result<CreateEntryResultDto, String> {
        files::create_entry(input).await
    }

    /// Renames or moves a file or folder inside a session checkout or workspace repository.
    pub async fn rename_entry(
        input: ContentRenameEntryInput,
    ) -> Result<RenameEntryResultDto, String> {
        files::rename_entry(input).await
    }

    /// Deletes a file or folder inside a session checkout or workspace repository.
    pub async fn delete_entry(
        input: ContentDeleteEntryInput,
    ) -> Result<DeleteEntryResultDto, String> {
        files::delete_entry(input).await
    }

    /// Reads a UTF-8 file with its SHA-256 hash and agent write-lock status.
    pub async fn read_file(input: ContentReadFileInput) -> Result<ReadFileResultDto, String> {
        files::read_file(input).await
    }

    /// Saves a UTF-8 file using optimistic SHA-256 locking while respecting agent repo write locks.
    pub async fn save_file(input: SaveFileInput) -> Result<SaveFileResultDto, String> {
        files::save_file(input).await
    }
}
