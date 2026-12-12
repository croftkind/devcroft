use std::{fs, path::Path, sync::Arc};

use anyhow::{Context, Result};
use devcroft_next_client::{HostClient, Paths};
use devcroft_next_protocol::v1::{
    LinkTaskPullRequestRequest, PrGitHubComment, PullRequestRecord, UpsertPrDraftCommentRequest,
    UpsertPrWatchRuleRequest,
};
use rusqlite::params;

use crate::{
    db::{EventBus, HostDb, WorkspaceRegistry},
    error::now_ms,
    inbox::InboxManager,
};

use super::{UPDATED_ROUTES_RS, cmd_id, run_git};

const ID: &str = "pr-demo-health-check";
const URL: &str = "https://github.invalid/devcroft-fixtures/api/pull/42";
const TITLE: &str = "Keep health checks out of the rate limiter";
const FILE: &str = "src/routes.rs";
const REMOTE: &str = "sample-remotes/api";

pub(crate) fn matches(pr: &PullRequestRecord) -> bool {
    pr.pull_request_id == ID && pr.url == URL
}

pub(crate) async fn diff(data_root: &Path, pr: &PullRequestRecord) -> Result<String> {
    let repo = data_root.join(REMOTE);
    let (base, head) = (pr.base_oid.clone(), pr.head_oid.clone());
    tokio::task::spawn_blocking(move || {
        run_git(
            &repo,
            &[
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--end-of-options",
                &base,
                &head,
                "--",
            ],
        )
    })
    .await
    .context("read sample pull request diff")?
}

pub(crate) fn comments(pr: &PullRequestRecord) -> Vec<PrGitHubComment> {
    vec![PrGitHubComment {
        comment_id: "42-review-comment".to_owned(),
        review_id: "42-review".to_owned(),
        thread_id: "42-review-thread".to_owned(),
        author: "sample-reviewer".to_owned(),
        kind: "review_comment".to_owned(),
        file_path: FILE.to_owned(),
        line: 2,
        side: "RIGHT".to_owned(),
        body: "Could we add a regression test that `/healthz` skips the rate limiter?".to_owned(),
        created_at_ms: pr.synced_at_ms,
        ..Default::default()
    }]
}

pub(super) fn seed_dashboard(paths: &Paths, workspace_id: &str) -> Result<()> {
    let host_db = Arc::new(HostDb::open(&paths.root)?);
    let db = WorkspaceRegistry::new(paths.root.clone(), host_db).open(workspace_id)?;
    db.with_tx(|tx| {
        tx.execute(
            "UPDATE pull_requests SET unresolved_threads=1, additions=1, deletions=1,
                 labels_json='[\"health\",\"api\"]', review_requested=1
             WHERE pull_request_id=?1 AND url=?2 AND unresolved_threads IS NULL",
            params![ID, URL],
        )?;
        Ok(())
    })?;
    Ok(())
}

pub(super) async fn seed(
    client: &HostClient,
    paths: &Paths,
    workspace_id: &str,
    repo_id: &str,
    session_id: &str,
    task_id: &str,
) -> Result<()> {
    // The sample repositories are local. Populate the same records a GitHub sync
    // would produce so the preview can be used without a GitHub account.
    let host_db = Arc::new(HostDb::open(&paths.root)?);
    let registry = Arc::new(WorkspaceRegistry::new(paths.root.clone(), host_db.clone()));
    let db = registry.open(workspace_id)?;
    let (base_oid, head_oid) = seed_refs(&paths.root.join(REMOTE))?;
    db.with_tx(|tx| {
        tx.execute(
            "INSERT INTO pull_requests (
                 pull_request_id, workspace_repo_id, pr_number, title, author, state,
                 base_ref, head_ref, base_oid, head_oid, watched, checks_json, synced_at_ms,
                 url, body, review_decision, participating, repo_name, updated_at_ms, session_id
             ) VALUES (
                 ?1, ?2, 42, ?3, 'sample-author', 'open', 'main', 'health-check', ?4, ?5,
                 1, ?6, ?7, ?8, ?9, 'REVIEW_REQUIRED', 1, 'api', ?7, ?10
             )",
            params![
                ID, repo_id, TITLE, base_oid, head_oid,
                r#"[{"name":"Unit tests","status":"passed"},{"name":"Integration tests","status":"failed"},{"name":"Package","status":"pending"}]"#,
                now_ms(), URL, "Exclude health probes from per-account rate limiting.", session_id,
            ],
        )?;
        Ok(())
    })
    .context("seed offline pull request")?;

    client
        .task_service()
        .link_task_pull_request(LinkTaskPullRequestRequest {
            command_id: cmd_id("seed-task-link-pr"),
            workspace_id: workspace_id.to_owned(),
            task_id: task_id.to_owned(),
            pull_request_id: ID.to_owned(),
            ..Default::default()
        })
        .await
        .context("link sample pull request to task")?;
    client
        .content_service()
        .upsert_pr_draft_comment(UpsertPrDraftCommentRequest {
            command_id: cmd_id("seed-pr-draft"),
            workspace_id: workspace_id.to_owned(),
            pull_request_id: ID.to_owned(),
            head_oid,
            file_path: FILE.to_owned(),
            line_start: 2,
            body: "Record why probes are exempt in the rollout notes.".to_owned(),
            ..Default::default()
        })
        .await
        .context("seed pull request review draft")?;
    client
        .content_service()
        .upsert_pr_watch_rule(UpsertPrWatchRuleRequest {
            command_id: cmd_id("seed-pr-watch-rule"),
            workspace_id: workspace_id.to_owned(),
            workspace_repo_id: repo_id.to_owned(),
            rule_kind: "all_in_repo".to_owned(),
            auto_watch: true,
            enabled: true,
            ..Default::default()
        })
        .await
        .context("seed pull request watch rule")?;
    InboxManager::new(host_db, registry, EventBus::new()).upsert_live_item(
        workspace_id,
        session_id,
        "",
        "pull_request_update",
        ID,
        "info",
        TITLE,
        "A review comment and updated checks are available on sample PR #42.",
    )?;
    Ok(())
}

fn seed_refs(remote: &Path) -> Result<(String, String)> {
    let checkout = tempfile::tempdir()?;
    run_git(
        checkout.path(),
        &["clone", "--quiet", &remote.to_string_lossy(), "."],
    )?;
    let base = run_git(checkout.path(), &["rev-parse", "HEAD"])?;
    fs::write(checkout.path().join(FILE), UPDATED_ROUTES_RS)?;
    run_git(checkout.path(), &["add", "--", FILE])?;
    run_git(
        checkout.path(),
        &[
            "-c",
            "user.name=Devcroft Seed",
            "-c",
            "user.email=seed@devcroft.local",
            "commit",
            "-qm",
            "Exempt health checks from rate limiting",
        ],
    )?;
    let head = run_git(checkout.path(), &["rev-parse", "HEAD"])?;
    run_git(
        checkout.path(),
        &["push", "--quiet", "origin", "HEAD:refs/pull/42/head"],
    )?;
    Ok((base.trim().to_owned(), head.trim().to_owned()))
}
