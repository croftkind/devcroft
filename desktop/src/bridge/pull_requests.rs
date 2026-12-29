use crate::bridge::{call_host, call_host_retryable};
use devcroft_protocol::v1::{
    AddPullRequestRequest, CreatePullRequestRequest, DeletePrWatchRuleRequest,
    DiscardPrDraftCommentRequest, DiscoverOpenPullRequestsRequest, DiscoveredPullRequest,
    GetPullRequestDiffRequest, GetPullRequestRequest, ListPrDraftCommentsRequest,
    ListPrWatchRulesRequest, ListPullRequestCommentsRequest, ListPullRequestsRequest,
    MaterializePrCheckoutRequest, MergePullRequestRequest, PrDiffFile, PrDraftCommentRecord,
    PrGitHubComment, PrWatchRuleRecord, PullRequestRecord, ReplyToPrCommentRequest,
    RerunPrChecksRequest, SetPrThreadResolvedRequest, SetPullRequestWatchedRequest,
    SubmitPrReviewRequest, SyncPrWatchRulesRequest, SyncPullRequestsRequest,
    UpsertPrDraftCommentRequest, UpsertPrWatchRuleRequest,
};
use nsh_core::prelude::*;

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

pub(super) async fn list_pull_requests(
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
    let resp = call_host_retryable(move |client| async move {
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
    })
    .await?;
    Ok(resp.pull_requests.into_iter().map(Into::into).collect())
}

pub(super) async fn get_pull_request(
    input: ContentGetPullRequestInput,
) -> Result<PullRequestDto, String> {
    let ContentGetPullRequestInput {
        workspace_id,
        pull_request_id,
    } = input;
    let resp = call_host_retryable(move |client| async move {
        client
            .pull_request_service()
            .get_pull_request(GetPullRequestRequest {
                workspace_id,
                pull_request_id,
            })
            .await
    })
    .await?;
    Ok(resp.into())
}

pub(super) async fn sync_pull_requests(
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
    })
    .await?;
    Ok(resp.pull_requests.into_iter().map(Into::into).collect())
}

pub(super) async fn set_pull_request_watched(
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
    })
    .await?;
    Ok(resp.into())
}

pub(super) async fn add_pull_request(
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
    })
    .await?;
    Ok(resp.into())
}

pub(super) async fn discover_open_pull_requests(
    input: ContentDiscoverOpenPullRequestsInput,
) -> Result<DiscoverOpenPullRequestsDto, String> {
    let ContentDiscoverOpenPullRequestsInput {
        workspace_id,
        workspace_repo_id,
    } = input;
    let resp = call_host_retryable(move |client| async move {
        client
            .pull_request_service()
            .discover_open_pull_requests(DiscoverOpenPullRequestsRequest {
                workspace_id,
                workspace_repo_id,
            })
            .await
    })
    .await?;
    Ok(DiscoverOpenPullRequestsDto {
        pull_requests: resp.pull_requests.into_iter().map(Into::into).collect(),
        viewer_login: resp.viewer_login,
    })
}

pub(super) async fn list_pr_watch_rules(
    workspace_id: String,
) -> Result<Vec<PrWatchRuleDto>, String> {
    let resp = call_host_retryable(move |client| async move {
        client
            .pull_request_service()
            .list_pr_watch_rules(ListPrWatchRulesRequest { workspace_id })
            .await
    })
    .await?;
    Ok(resp.rules.into_iter().map(Into::into).collect())
}

pub(super) async fn upsert_pr_watch_rule(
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
    })
    .await?;
    Ok(resp.into())
}

pub(super) async fn delete_pr_watch_rule(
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
    })
    .await?;
    Ok(resp.deleted)
}

pub(super) async fn sync_pr_watch_rules(
    input: ContentSyncPrWatchRulesInput,
) -> Result<SyncPrWatchRulesDto, String> {
    let ContentSyncPrWatchRulesInput { workspace_id } = input;
    let resp = call_host(move |client| async move {
        client
            .pull_request_service()
            .sync_pr_watch_rules(SyncPrWatchRulesRequest { workspace_id })
            .await
    })
    .await?;
    Ok(SyncPrWatchRulesDto {
        pull_requests: resp.pull_requests.into_iter().map(Into::into).collect(),
        added_count: resp.added_count,
        watched_count: resp.watched_count,
    })
}

pub(super) async fn get_pull_request_diff(
    input: ContentGetPullRequestDiffInput,
) -> Result<PullRequestDiffDto, String> {
    let ContentGetPullRequestDiffInput {
        workspace_id,
        pull_request_id,
    } = input;
    let resp = call_host_retryable(move |client| async move {
        client
            .pull_request_service()
            .get_pull_request_diff(GetPullRequestDiffRequest {
                workspace_id,
                pull_request_id,
            })
            .await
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

pub(super) async fn list_pull_request_comments(
    input: ContentListPullRequestCommentsInput,
) -> Result<Vec<PrGitHubCommentDto>, String> {
    let ContentListPullRequestCommentsInput {
        workspace_id,
        pull_request_id,
    } = input;
    let resp = call_host_retryable(move |client| async move {
        client
            .pull_request_service()
            .list_pull_request_comments(ListPullRequestCommentsRequest {
                workspace_id,
                pull_request_id,
            })
            .await
    })
    .await?;
    Ok(resp.comments.into_iter().map(Into::into).collect())
}

pub(super) async fn list_pr_draft_comments(
    input: ContentListPrDraftCommentsInput,
) -> Result<Vec<PrDraftCommentDto>, String> {
    let ContentListPrDraftCommentsInput {
        workspace_id,
        pull_request_id,
    } = input;
    let resp = call_host_retryable(move |client| async move {
        client
            .pull_request_service()
            .list_pr_draft_comments(ListPrDraftCommentsRequest {
                workspace_id,
                pull_request_id,
            })
            .await
    })
    .await?;
    Ok(resp.drafts.into_iter().map(Into::into).collect())
}

pub(super) async fn upsert_pr_draft_comment(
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
    })
    .await?;
    Ok(resp.into())
}

pub(super) async fn discard_pr_draft_comment(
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
    })
    .await?;
    Ok(resp.into())
}

pub(super) async fn submit_pr_review(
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
    })
    .await?;
    Ok(SubmitPrReviewResultDto {
        drafts: resp.drafts.into_iter().map(Into::into).collect(),
        github_review_id: resp.github_review_id,
        deduplicated: resp.deduplicated,
    })
}

pub(super) async fn materialize_pr_checkout(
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
    })
    .await?;
    Ok(MaterializePrCheckoutDto {
        checkout_path: resp.checkout_path,
        head_oid: resp.head_oid,
        already_materialized: resp.already_materialized,
    })
}

pub(super) async fn reply_to_pr_comment(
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
    })
    .await?;
    let comment = resp
        .comment
        .ok_or_else(|| "Host did not return reply comment".to_owned())?;
    Ok(comment.into())
}

pub(super) async fn set_pr_thread_resolved(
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
    })
    .await?;
    Ok(resp.resolved)
}

pub(super) async fn create_pull_request(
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
    })
    .await?;
    Ok(resp.into())
}

pub(super) async fn merge_pull_request(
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
    })
    .await?;
    Ok(resp.into())
}

pub(super) async fn rerun_pr_checks(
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
    })
    .await?;
    Ok(RerunPrChecksResultDto {
        rerun_count: resp.rerun_count,
        pull_request: resp.pull_request.map(Into::into),
    })
}
