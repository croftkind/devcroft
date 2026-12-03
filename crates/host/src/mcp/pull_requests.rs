use devcroft_next_protocol::v1::{
    GetPullRequestDiffRequest, ListPrDraftCommentsRequest, ListPullRequestCommentsRequest,
    MaterializePrCheckoutRequest, UpsertPrDraftCommentRequest,
};
use serde_json::{Value, json};

use super::McpAttemptContext;
use crate::{error::HostError, pull_requests::PullRequestManager};

pub(super) const READ_DIFF: &str = "read_pr_diff";
pub(super) const READ_COMMENTS: &str = "read_pr_comments";
pub(super) const DRAFT_COMMENT: &str = "draft_pr_comment";
pub(super) const MATERIALIZE_CHECKOUT: &str = "materialize_pr_checkout";

pub(super) fn tool_schema(name: &str) -> Value {
    let (description, properties, required) = match name {
        READ_DIFF => (
            "Read the current pull request unified diff and per-file patches.",
            json!({}),
            json!([]),
        ),
        READ_COMMENTS => (
            "Read existing GitHub pull request comments, reviews, and local draft review comments.",
            json!({}),
            json!([]),
        ),
        DRAFT_COMMENT => (
            "Create or update a local PR review comment draft pinned to the current PR head commit. Drafts are never auto-posted to GitHub; the user must confirm posting.",
            json!({
                "draft_id": { "type": "string", "description": "Optional existing draft ID to update." },
                "file_path": { "type": "string", "description": "Repository-relative file path from the PR diff." },
                "line_start": { "type": "integer", "minimum": 1, "description": "Starting 1-based line number." },
                "line_end": { "type": "integer", "minimum": 1, "description": "Optional ending 1-based line number (defaults to line_start)." },
                "side": { "type": "string", "enum": ["LEFT", "RIGHT"], "default": "RIGHT" },
                "body": { "type": "string", "description": "Markdown review comment body." },
                "tool_call_id": { "type": "string", "description": "Optional stable idempotency key within the attempt." }
            }),
            json!(["file_path", "line_start", "body"]),
        ),
        MATERIALIZE_CHECKOUT => (
            "Lazily materialize or update the read-only local Git checkout of the PR head commit in your current working directory.",
            json!({
                "tool_call_id": { "type": "string", "description": "Optional stable idempotency key within the attempt." }
            }),
            json!([]),
        ),
        _ => unreachable!("unknown PR review tool"),
    };
    json!({
        "name": name,
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false
        },
        "annotations": {
            "readOnlyHint": matches!(name, READ_DIFF | READ_COMMENTS | MATERIALIZE_CHECKOUT),
            "destructiveHint": false,
            "idempotentHint": true,
            "openWorldHint": false
        }
    })
}

pub(super) async fn execute(
    pull_requests: &PullRequestManager,
    ctx: &McpAttemptContext,
    name: &str,
    args: &Value,
    command_id: String,
) -> Result<Value, HostError> {
    let pr_id = ctx
        .pull_request_id
        .as_deref()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            HostError::FailedPrecondition(
                "PR review tool requires a pr_review attempt bound to a pull_request_id".into(),
            )
        })?;

    match name {
        READ_DIFF => {
            let diff = pull_requests
                .get_diff(GetPullRequestDiffRequest {
                    workspace_id: ctx.workspace_id.clone(),
                    pull_request_id: pr_id.to_owned(),
                })
                .await?;
            Ok(json!({
                "pull_request_id": diff.pull_request_id,
                "base_oid": diff.base_oid,
                "head_oid": diff.head_oid,
                "diff_text": diff.diff_text,
                "files": diff.files.into_iter().map(|f| json!({
                    "path": f.path,
                    "old_path": f.old_path,
                    "status": f.status,
                    "additions": f.additions,
                    "deletions": f.deletions,
                    "patch": f.patch,
                })).collect::<Vec<_>>(),
            }))
        }
        READ_COMMENTS => {
            let comments = pull_requests
                .list_comments(ListPullRequestCommentsRequest {
                    workspace_id: ctx.workspace_id.clone(),
                    pull_request_id: pr_id.to_owned(),
                })
                .await?;
            let drafts = pull_requests.list_draft_comments(ListPrDraftCommentsRequest {
                workspace_id: ctx.workspace_id.clone(),
                pull_request_id: pr_id.to_owned(),
            })?;
            Ok(json!({
                "github_comments": comments.comments.into_iter().map(|c| json!({
                    "comment_id": c.comment_id,
                    "review_id": c.review_id,
                    "author": c.author,
                    "kind": c.kind,
                    "state": c.state,
                    "file_path": c.file_path,
                    "line": c.line,
                    "side": c.side,
                    "body": c.body,
                    "created_at_ms": c.created_at_ms,
                    "url": c.url,
                })).collect::<Vec<_>>(),
                "local_drafts": drafts.drafts.into_iter().map(|d| json!({
                    "draft_id": d.draft_id,
                    "author_kind": d.author_kind,
                    "head_oid": d.head_oid,
                    "file_path": d.file_path,
                    "line_start": d.line_start,
                    "line_end": d.line_end,
                    "side": d.side,
                    "body": d.body,
                    "status": d.status,
                })).collect::<Vec<_>>(),
            }))
        }
        DRAFT_COMMENT => {
            let file_path = args
                .get("file_path")
                .and_then(Value::as_str)
                .ok_or_else(|| HostError::InvalidArgument("file_path must be a string".into()))?
                .to_owned();
            let line_start = args
                .get("line_start")
                .and_then(Value::as_i64)
                .ok_or_else(|| HostError::InvalidArgument("line_start must be an integer".into()))?
                as i32;
            let line_end = args
                .get("line_end")
                .and_then(Value::as_i64)
                .map(|v| v as i32)
                .unwrap_or(line_start);
            let side = args
                .get("side")
                .and_then(Value::as_str)
                .unwrap_or("RIGHT")
                .to_owned();
            let body = args
                .get("body")
                .and_then(Value::as_str)
                .ok_or_else(|| HostError::InvalidArgument("body must be a string".into()))?
                .to_owned();
            let draft_id = args
                .get("draft_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let draft = pull_requests.upsert_draft_comment(UpsertPrDraftCommentRequest {
                command_id,
                workspace_id: ctx.workspace_id.clone(),
                pull_request_id: pr_id.to_owned(),
                draft_id,
                author_kind: "agent".to_owned(),
                head_oid: String::new(),
                file_path,
                line_start,
                line_end,
                side,
                body,
            })?;
            Ok(json!({
                "draft_id": draft.draft_id,
                "pull_request_id": draft.pull_request_id,
                "author_kind": draft.author_kind,
                "head_oid": draft.head_oid,
                "file_path": draft.file_path,
                "line_start": draft.line_start,
                "line_end": draft.line_end,
                "side": draft.side,
                "body": draft.body,
                "status": draft.status,
            }))
        }
        MATERIALIZE_CHECKOUT => {
            let resp = pull_requests
                .materialize_checkout(MaterializePrCheckoutRequest {
                    command_id,
                    workspace_id: ctx.workspace_id.clone(),
                    pull_request_id: pr_id.to_owned(),
                })
                .await?;
            Ok(json!({
                "checkout_path": resp.checkout_path,
                "head_oid": resp.head_oid,
                "already_materialized": resp.already_materialized,
            }))
        }
        _ => unreachable!("unknown PR review tool"),
    }
}
