use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    process::Command as StdCommand,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

use devcroft_next_protocol::v1::{
    AddPullRequestRequest, CreatePullRequestRequest, DeletePrWatchRuleRequest,
    DeletePrWatchRuleResponse, DiscardPrDraftCommentRequest, DiscoverOpenPullRequestsRequest,
    DiscoverOpenPullRequestsResponse, DiscoveredPullRequest, EventEnvelope,
    GetPullRequestDiffRequest, GetPullRequestDiffResponse, GetPullRequestRequest,
    ListPrDraftCommentsRequest, ListPrDraftCommentsResponse, ListPrWatchRulesRequest,
    ListPrWatchRulesResponse, ListPullRequestCommentsRequest, ListPullRequestCommentsResponse,
    ListPullRequestsRequest, ListPullRequestsResponse, MaterializePrCheckoutRequest,
    MaterializePrCheckoutResponse, MergePullRequestRequest, PrDiffFile, PrDraftCommentRecord,
    PrGitHubComment, PrWatchRuleRecord, PullRequestRecord, ReplyToPrCommentRequest,
    ReplyToPrCommentResponse, RerunPrChecksRequest, RerunPrChecksResponse,
    SetPrThreadResolvedRequest, SetPrThreadResolvedResponse, SetPullRequestWatchedRequest,
    SubmitPrReviewRequest, SubmitPrReviewResponse, SyncPrWatchRulesRequest,
    SyncPrWatchRulesResponse, SyncPullRequestsRequest, SyncPullRequestsResponse,
    UpsertPrDraftCommentRequest, UpsertPrWatchRuleRequest,
};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    sync::{Notify, OwnedMutexGuard},
    time::timeout,
};
use uuid::Uuid;

use crate::{
    db::{
        EventBus, WorkspaceDb, WorkspaceRegistry, append_stream_event, insert_receipt,
        lookup_receipt,
    },
    error::{HostError, hash_payload, now_ms, require_text},
    github::{DEFAULT_GITHUB_HOST, GitHubCli, profile_github_host},
    inbox::InboxManager,
    profiles::{ProfileGitIdentity, ProfileManager},
};

const PR_FIELDS: &str = "number,url,title,body,author,state,isDraft,reviewDecision,baseRefName,headRefName,isCrossRepository,baseRefOid,headRefOid,statusCheckRollup,assignees,reviewRequests,reviews,comments,labels,additions,deletions";
const PR_COLUMNS: &str = "pull_request_id, workspace_repo_id, pr_number, title, author, state,
                         base_ref, head_ref, base_oid, head_oid, watched, session_id, checks_json,
                         synced_at_ms, url, refresh_error, body, is_draft, review_decision,
                         participating, repo_name, updated_at_ms,
                         (SELECT json_group_array(task_id)
                          FROM (SELECT task_id FROM task_pull_requests l
                                WHERE l.pull_request_id = pull_requests.pull_request_id
                                ORDER BY task_id)), authored_by_me, review_requested, labels_json,
                         additions, deletions, unresolved_threads";
const DRAFT_COLUMNS: &str = "draft_id, pull_request_id, author_kind, head_oid, file_path,
                             line_start, line_end, side, body, status, created_at_ms,
                             submit_command_id, github_comment_id, github_review_id,
                             submit_error, updated_at_ms";
const MAX_GH_OUTPUT: usize = 4 * 1024 * 1024;
const MAX_GH_DIFF_OUTPUT: usize = 8 * 1024 * 1024;
const SET_WATCHED: &str = "set_pull_request_watched";
const ADD_PR: &str = "add_pull_request";
const UPSERT_WATCH_RULE: &str = "upsert_pr_watch_rule";
const DELETE_WATCH_RULE: &str = "delete_pr_watch_rule";
const UPSERT_DRAFT: &str = "upsert_pr_draft_comment";
const DISCARD_DRAFT: &str = "discard_pr_draft_comment";
const SUBMIT_REVIEW: &str = "submit_pr_review";
const PR_UPDATE_SOURCE: &str = "pull_request_update";
const WATCH_RULE_COLUMNS: &str = "rule_id, rule_kind, workspace_repo_id, match_value, auto_watch,
                                  include_drafts, enabled, created_at_ms, updated_at_ms";

type PullRequestKey = (String, String, i64);

#[doc(hidden)]
#[derive(Default)]
pub struct PullRequestTestHooks {
    /// Invoked right after GitHub accepts a `SubmitPrReview` POST and before SQLite transitions
    /// the `'submitting'` drafts to `'submitted'`. Returning `Err(...)` simulates a host crash.
    pub after_github_submit_before_commit:
        Option<Arc<dyn Fn(&str, &str) -> Result<(), HostError> + Send + Sync>>,
}

pub struct PullRequestManager {
    registry: Arc<WorkspaceRegistry>,
    profiles: Arc<ProfileManager>,
    inbox: Arc<InboxManager>,
    events: Arc<EventBus>,
    locks: Mutex<HashMap<PullRequestKey, Weak<tokio::sync::Mutex<()>>>>,
    test_hooks: Mutex<Option<Arc<PullRequestTestHooks>>>,
}

impl PullRequestManager {
    pub fn new(
        registry: Arc<WorkspaceRegistry>,
        profiles: Arc<ProfileManager>,
        inbox: Arc<InboxManager>,
        events: Arc<EventBus>,
    ) -> Self {
        Self {
            registry,
            profiles,
            inbox,
            events,
            locks: Mutex::default(),
            test_hooks: Mutex::default(),
        }
    }

    #[doc(hidden)]
    pub fn set_test_hooks(&self, hooks: Option<Arc<PullRequestTestHooks>>) {
        *self.test_hooks.lock().expect("pr test hooks") = hooks;
    }

    fn test_hooks(&self) -> Option<Arc<PullRequestTestHooks>> {
        self.test_hooks.lock().expect("pr test hooks").clone()
    }

    pub fn list(
        &self,
        req: ListPullRequestsRequest,
    ) -> Result<ListPullRequestsResponse, HostError> {
        let db = self.registry.open(&req.workspace_id)?;
        let state = req.state.trim();
        if !matches!(state, "" | "open" | "closed" | "merged") {
            return Err(HostError::InvalidArgument(
                "Invalid pull request state".into(),
            ));
        }
        let session_id = req.session_id.trim();
        let author = req.author.trim();
        let repo_id = req.workspace_repo_id.trim();
        let pull_requests = list_filtered(
            &db,
            session_id,
            state,
            req.watched_only,
            author,
            req.participating_only,
            repo_id,
        )?;
        Ok(ListPullRequestsResponse { pull_requests })
    }

    pub fn get(&self, req: GetPullRequestRequest) -> Result<PullRequestRecord, HostError> {
        let db = self.registry.open(&req.workspace_id)?;
        let id = require_text(&req.pull_request_id, "pull_request_id is required")?;
        db.with_conn(|conn| find_pr_by_id(conn, db.workspace_id(), id))?
            .ok_or_else(|| HostError::NotFound(format!("Pull request '{id}' not found")))
    }

    pub fn set_watched(
        &self,
        req: SetPullRequestWatchedRequest,
    ) -> Result<PullRequestRecord, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?;
        let id = require_text(&req.pull_request_id, "pull_request_id is required")?;
        let db = self.registry.open(&req.workspace_id)?;
        let payload_hash = hash_payload(&json!([id, req.watched]));
        let (pr, _) = db.with_tx_post_commit(
            |tx| {
                if lookup_receipt(tx, command_id, SET_WATCHED, &payload_hash)?.is_some() {
                    let pr = find_pr_by_id(tx, db.workspace_id(), id)?
                        .ok_or_else(|| HostError::NotFound("Pull request not found".into()))?;
                    return Ok((pr, None));
                }
                let updated = tx.execute(
                    "UPDATE pull_requests SET watched = ?1, updated_at_ms = ?2 WHERE pull_request_id = ?3",
                    params![req.watched, now_ms(), id],
                )?;
                if updated == 0 {
                    return Err(HostError::NotFound("Pull request not found".into()));
                }
                let pr = find_pr_by_id(tx, db.workspace_id(), id)?
                    .ok_or_else(|| HostError::NotFound("Pull request not found".into()))?;
                insert_receipt(tx, command_id, SET_WATCHED, &payload_hash, "{}")?;
                let evt = pr_event(
                    tx,
                    db.workspace_id(),
                    &pr.session_id,
                    &pr.pull_request_id,
                    "pull_request_watched_changed",
                )?;
                Ok((pr, Some(evt)))
            },
            |(_, evt)| self.publish(db.workspace_id(), evt.as_ref()),
        )?;
        Ok(pr)
    }

    pub async fn add_pull_request(
        &self,
        req: AddPullRequestRequest,
    ) -> Result<PullRequestRecord, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?;
        let input = require_text(
            &req.pull_request,
            "Enter a GitHub PR URL, repo#number, or PR number",
        )?;
        let requested_repo_id = req.workspace_repo_id.trim();
        let db = self.registry.open(&req.workspace_id)?;
        let payload_hash = hash_payload(&json!([requested_repo_id, input, req.watched]));
        if let Some(id_json) =
            db.with_conn(|conn| lookup_receipt(conn, command_id, ADD_PR, &payload_hash))?
        {
            let id: String = serde_json::from_str(&id_json)?;
            if let Some(pr) = db.with_conn(|conn| find_pr_by_id(conn, db.workspace_id(), &id))? {
                return Ok(pr);
            }
        }

        let active_repos = list_active_workspace_repos(&db)?;
        let host = self.github_host_for_workspace(&db);
        let (repo_id, repo_name, gh_repo, number) =
            resolve_pr_input(&active_repos, requested_repo_id, input, &host)?;
        let _guard = self.lock(&req.workspace_id, &repo_id, number).await;

        let viewer = self.viewer_login(&db).await.ok().filter(|v| !v.is_empty());
        let snapshot = self
            .fetch(&db, &gh_repo, number, viewer.as_deref())
            .await
            .map_err(HostError::FailedPrecondition)?;
        let new_fp = snapshot.fingerprint();

        let (pr, _) = db.with_tx_post_commit(
            |tx| {
                if let Some(id_json) = lookup_receipt(tx, command_id, ADD_PR, &payload_hash)? {
                    let id: String = serde_json::from_str(&id_json)?;
                    if let Some(pr) = find_pr_by_id(tx, db.workspace_id(), &id)? {
                        return Ok((pr, None));
                    }
                }
                let existing = find_pr(tx, db.workspace_id(), &repo_id, number)?;
                let id = existing
                    .as_ref()
                    .map(|pr| pr.pull_request_id.clone())
                    .unwrap_or_else(|| format!("pr-{}", Uuid::new_v4()));
                let now = now_ms();
                tx.execute(
                    "INSERT INTO pull_requests (
                         pull_request_id, workspace_repo_id, pr_number, title, author, state,
                         base_ref, head_ref, base_oid, head_oid, watched, checks_json, synced_at_ms,
                         url, refresh_error, body, is_draft, review_decision, participating,
                         repo_name, updated_at_ms, notification_fingerprint
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, '', ?15, ?16, ?17, ?18, ?19, ?13, ?20)
                     ON CONFLICT(workspace_repo_id, pr_number) DO UPDATE SET
                         title = excluded.title, author = excluded.author, state = excluded.state,
                         base_ref = excluded.base_ref, head_ref = excluded.head_ref,
                         base_oid = excluded.base_oid, head_oid = excluded.head_oid,
                         watched = excluded.watched, checks_json = excluded.checks_json,
                         synced_at_ms = excluded.synced_at_ms, url = excluded.url, refresh_error = '',
                         body = excluded.body, is_draft = excluded.is_draft,
                         review_decision = excluded.review_decision,
                         participating = excluded.participating, repo_name = excluded.repo_name,
                         updated_at_ms = excluded.updated_at_ms,
                         notification_fingerprint = excluded.notification_fingerprint",
                    params![
                        id,
                        repo_id,
                        number,
                        snapshot.title,
                        snapshot.author,
                        snapshot.state,
                        snapshot.base_ref,
                        snapshot.head_ref,
                        snapshot.base_oid,
                        snapshot.head_oid,
                        req.watched,
                        snapshot.checks_json,
                        now,
                        snapshot.url,
                        snapshot.body,
                        snapshot.is_draft,
                        snapshot.review_decision,
                        snapshot.participating,
                        repo_name,
                        new_fp,
                    ],
                )?;
                snapshot.save_dashboard(tx, &repo_id)?;
                let pr = find_pr_by_id(tx, db.workspace_id(), &id)?
                    .ok_or_else(|| HostError::Internal(anyhow::anyhow!("Added PR disappeared")))?;
                insert_receipt(tx, command_id, ADD_PR, &payload_hash, &serde_json::to_string(&id)?)?;
                let evt = pr_event(tx, db.workspace_id(), &pr.session_id, &pr.pull_request_id, "pull_request_added")?;
                Ok((pr, Some(evt)))
            },
            |(_, evt)| self.publish(db.workspace_id(), evt.as_ref()),
        )?;
        Ok(pr)
    }

    pub async fn discover_open_pull_requests(
        &self,
        req: DiscoverOpenPullRequestsRequest,
    ) -> Result<DiscoverOpenPullRequestsResponse, HostError> {
        let db = self.registry.open(&req.workspace_id)?;
        let filter_repo_id = req.workspace_repo_id.trim();
        let viewer = self.viewer_login(&db).await.ok().filter(|v| !v.is_empty());
        let active_repos = list_active_workspace_repos(&db)?;
        let existing_map: HashMap<(String, i64), (String, bool)> = db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT workspace_repo_id, pr_number, pull_request_id, watched FROM pull_requests",
            )?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        (r.get::<_, String>(0)?, r.get::<_, i64>(1)?),
                        (r.get::<_, String>(2)?, r.get::<_, bool>(3)?),
                    ))
                })?
                .collect::<Result<HashMap<_, _>, _>>()?;
            Ok(rows)
        })?;

        let mut discovered = Vec::new();
        let mut github_repo_count = 0usize;
        let mut first_error: Option<String> = None;

        let host = self.github_host_for_workspace(&db);
        for (repo_id, repo_name, clone_url) in &active_repos {
            if !filter_repo_id.is_empty() && repo_id != filter_repo_id {
                continue;
            }
            let Ok(gh_repo) = GitHubRepo::from_origin(clone_url, &host) else {
                continue;
            };
            github_repo_count += 1;
            match self
                .list_repo_prs(&db, &gh_repo, viewer.as_deref(), None)
                .await
            {
                Ok(snapshots) => {
                    for snap in snapshots {
                        let existing = existing_map.get(&(repo_id.clone(), snap.number));
                        discovered.push(DiscoveredPullRequest {
                            workspace_repo_id: repo_id.clone(),
                            repo_name: repo_name.clone(),
                            pr_number: snap.number,
                            title: snap.title,
                            author: snap.author,
                            url: snap.url,
                            is_draft: snap.is_draft,
                            review_requested: snap.review_requested,
                            labels: snap.labels,
                            already_tracked: existing.is_some(),
                            already_watched: existing.is_some_and(|(_, w)| *w),
                            pull_request_id: existing.map(|(id, _)| id.clone()).unwrap_or_default(),
                        });
                    }
                }
                Err(err) => {
                    if first_error.is_none() {
                        first_error = Some(err);
                    }
                }
            }
        }

        if github_repo_count > 0
            && discovered.is_empty()
            && let Some(err) = first_error
        {
            return Err(HostError::FailedPrecondition(err));
        }

        Ok(DiscoverOpenPullRequestsResponse {
            pull_requests: discovered,
            viewer_login: viewer.unwrap_or_default(),
        })
    }

    pub fn list_watch_rules(
        &self,
        req: ListPrWatchRulesRequest,
    ) -> Result<ListPrWatchRulesResponse, HostError> {
        let db = self.registry.open(&req.workspace_id)?;
        let rules = list_watch_rules_db(&db)?;
        Ok(ListPrWatchRulesResponse { rules })
    }

    pub fn upsert_watch_rule(
        &self,
        req: UpsertPrWatchRuleRequest,
    ) -> Result<PrWatchRuleRecord, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?;
        let rule_kind = req.rule_kind.trim();
        if !matches!(
            rule_kind,
            "authored_by_me" | "review_requested" | "all_in_repo" | "author" | "label"
        ) {
            return Err(HostError::InvalidArgument(format!(
                "Invalid watch rule kind '{rule_kind}'"
            )));
        }
        let repo_id = req.workspace_repo_id.trim();
        let match_value = match rule_kind {
            "author" => {
                let value = req.match_value.trim().trim_start_matches('@').trim();
                if value.is_empty() {
                    return Err(HostError::InvalidArgument(
                        "Enter a GitHub author username".into(),
                    ));
                }
                value.to_owned()
            }
            "label" => {
                let value = req.match_value.trim();
                if value.is_empty() {
                    return Err(HostError::InvalidArgument("Enter a label name".into()));
                }
                value.to_owned()
            }
            _ => String::new(),
        };
        let requested_rule_id = req.rule_id.trim();
        let db = self.registry.open(&req.workspace_id)?;
        let payload_hash = hash_payload(&json!([
            requested_rule_id,
            rule_kind,
            repo_id,
            match_value,
            req.auto_watch,
            req.include_drafts,
            req.enabled
        ]));

        let (rule, _) = db.with_tx_post_commit(
            |tx| {
                if let Some(id_json) =
                    lookup_receipt(tx, command_id, UPSERT_WATCH_RULE, &payload_hash)?
                {
                    let id: String = serde_json::from_str(&id_json)?;
                    if let Some(rule) = find_watch_rule_by_id(tx, db.workspace_id(), &id)? {
                        return Ok((rule, None));
                    }
                }
                if !repo_id.is_empty() && registered_origin(tx, repo_id)?.is_none() {
                    return Err(HostError::InvalidArgument(
                        "Selected repository is not active in this workspace".into(),
                    ));
                }
                let now = now_ms();
                let rule_id = if requested_rule_id.is_empty() {
                    format!("rule-{}", Uuid::new_v4())
                } else {
                    if find_watch_rule_by_id(tx, db.workspace_id(), requested_rule_id)?.is_none() {
                        return Err(HostError::NotFound(format!(
                            "Watch rule '{requested_rule_id}' not found"
                        )));
                    }
                    requested_rule_id.to_owned()
                };
                if requested_rule_id.is_empty() {
                    tx.execute(
                        "INSERT INTO pr_watch_rules (
                             rule_id, rule_kind, workspace_repo_id, match_value,
                             auto_watch, include_drafts, enabled, created_at_ms, updated_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
                        params![
                            rule_id,
                            rule_kind,
                            repo_id,
                            match_value,
                            req.auto_watch,
                            req.include_drafts,
                            req.enabled,
                            now,
                        ],
                    )?;
                } else {
                    tx.execute(
                        "UPDATE pr_watch_rules
                         SET rule_kind = ?1, workspace_repo_id = ?2, match_value = ?3,
                             auto_watch = ?4, include_drafts = ?5, enabled = ?6, updated_at_ms = ?7
                         WHERE rule_id = ?8",
                        params![
                            rule_kind,
                            repo_id,
                            match_value,
                            req.auto_watch,
                            req.include_drafts,
                            req.enabled,
                            now,
                            rule_id,
                        ],
                    )?;
                }
                let rule =
                    find_watch_rule_by_id(tx, db.workspace_id(), &rule_id)?.ok_or_else(|| {
                        HostError::Internal(anyhow::anyhow!("Watch rule disappeared"))
                    })?;
                insert_receipt(
                    tx,
                    command_id,
                    UPSERT_WATCH_RULE,
                    &payload_hash,
                    &serde_json::to_string(&rule_id)?,
                )?;
                let evt = append_stream_event(
                    tx,
                    &format!("workspace:{}", db.workspace_id()),
                    "pr_watch_rule_updated",
                    &json!({ "rule_id": rule_id }),
                )?;
                Ok((rule, Some(evt)))
            },
            |(_, evt)| self.publish(db.workspace_id(), evt.as_ref()),
        )?;
        Ok(rule)
    }

    pub fn delete_watch_rule(
        &self,
        req: DeletePrWatchRuleRequest,
    ) -> Result<DeletePrWatchRuleResponse, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?;
        let rule_id = require_text(&req.rule_id, "rule_id is required")?;
        let db = self.registry.open(&req.workspace_id)?;
        let payload_hash = hash_payload(&json!([rule_id]));
        let (deleted, _) = db.with_tx_post_commit(
            |tx| {
                if let Some(res) = lookup_receipt(tx, command_id, DELETE_WATCH_RULE, &payload_hash)?
                {
                    return Ok((res == "true", None));
                }
                let deleted =
                    tx.execute("DELETE FROM pr_watch_rules WHERE rule_id = ?1", [rule_id])? != 0;
                insert_receipt(
                    tx,
                    command_id,
                    DELETE_WATCH_RULE,
                    &payload_hash,
                    if deleted { "true" } else { "false" },
                )?;
                let evt = if deleted {
                    Some(append_stream_event(
                        tx,
                        &format!("workspace:{}", db.workspace_id()),
                        "pr_watch_rule_deleted",
                        &json!({ "rule_id": rule_id }),
                    )?)
                } else {
                    None
                };
                Ok((deleted, evt))
            },
            |(_, evt)| self.publish(db.workspace_id(), evt.as_ref()),
        )?;
        Ok(DeletePrWatchRuleResponse { deleted })
    }

    pub async fn sync_watch_rules(
        &self,
        req: SyncPrWatchRulesRequest,
    ) -> Result<SyncPrWatchRulesResponse, HostError> {
        let db = self.registry.open(&req.workspace_id)?;
        let (added_count, watched_count) = self.sync_watch_rules_for_db(&db).await?;
        let pull_requests = list_filtered(&db, "", "", false, "", false, "")?;
        Ok(SyncPrWatchRulesResponse {
            pull_requests,
            added_count: added_count as i32,
            watched_count: watched_count as i32,
        })
    }

    async fn sync_watch_rules_for_db(&self, db: &WorkspaceDb) -> Result<(usize, usize), HostError> {
        let rules: Vec<PrWatchRuleRecord> = list_watch_rules_db(db)?
            .into_iter()
            .filter(|r| r.enabled)
            .collect();
        if rules.is_empty() {
            return Ok((0, 0));
        }

        let viewer = self.viewer_login(db).await.ok().filter(|v| !v.is_empty());
        let active_repos = list_active_workspace_repos(db)?;
        let covers_all = rules.iter().any(|r| r.workspace_repo_id.is_empty());
        let targeted_repos: HashSet<&str> = rules
            .iter()
            .filter(|r| !r.workspace_repo_id.is_empty())
            .map(|r| r.workspace_repo_id.as_str())
            .collect();

        let mut added_count = 0usize;
        let mut watched_count = 0usize;

        let host = self.github_host_for_workspace(db);
        for (repo_id, repo_name, clone_url) in &active_repos {
            if !covers_all && !targeted_repos.contains(repo_id.as_str()) {
                continue;
            }
            let Ok(gh_repo) = GitHubRepo::from_origin(clone_url, &host) else {
                continue;
            };
            let Ok(discovered) = self
                .list_repo_prs(db, &gh_repo, viewer.as_deref(), None)
                .await
            else {
                continue;
            };
            for snapshot in discovered {
                let matching: Vec<&PrWatchRuleRecord> = rules
                    .iter()
                    .filter(|rule| {
                        rule_matches_snapshot(rule, repo_id, &snapshot, viewer.as_deref())
                    })
                    .collect();
                if matching.is_empty() {
                    continue;
                }
                let auto_watch = matching.iter().any(|r| r.auto_watch);
                let (added, newly_watched) = self
                    .upsert_discovered_pr(db, repo_id, repo_name, snapshot, auto_watch)
                    .await?;
                if added {
                    added_count += 1;
                }
                if newly_watched {
                    watched_count += 1;
                }
            }
        }

        Ok((added_count, watched_count))
    }

    pub async fn sync(
        &self,
        req: SyncPullRequestsRequest,
    ) -> Result<SyncPullRequestsResponse, HostError> {
        let db = self.registry.open(&req.workspace_id)?;
        let session_id = req.session_id.trim();

        let branches: HashMap<_, _> = db
            .list_session_repos(session_id)?
            .into_iter()
            .filter(|repo| repo.checkout_phase == "ready" && !repo.branch_name.is_empty())
            .map(|repo| (repo.workspace_repo_id, repo.branch_name))
            .collect();

        let viewer = if session_id.is_empty() || !branches.is_empty() {
            self.viewer_login(&db).await.ok().filter(|v| !v.is_empty())
        } else {
            None
        };
        let enabled_rules: Vec<PrWatchRuleRecord> = list_watch_rules_db(&db)?
            .into_iter()
            .filter(|r| r.enabled)
            .collect();

        // Session sync also discovers PRs created outside the desktop, including via gh.
        let active_repos = list_active_workspace_repos(&db)?;

        let host = self.github_host_for_workspace(&db);
        let mut seen_keys: HashSet<(String, i64)> = HashSet::new();
        for (repo_id, repo_name, clone_url) in &active_repos {
            let head = branches.get(repo_id).map(String::as_str);
            if !session_id.is_empty() && head.is_none() {
                continue;
            }
            let Ok(gh_repo) = GitHubRepo::from_origin(clone_url, &host) else {
                continue;
            };
            let Ok(discovered) = self
                .list_repo_prs(&db, &gh_repo, viewer.as_deref(), head)
                .await
            else {
                continue;
            };
            for snapshot in discovered {
                seen_keys.insert((repo_id.clone(), snapshot.number));
                let auto_watch = enabled_rules.iter().any(|rule| {
                    rule.auto_watch
                        && rule_matches_snapshot(rule, repo_id, &snapshot, viewer.as_deref())
                });
                self.upsert_discovered_pr(&db, repo_id, repo_name, snapshot, auto_watch)
                    .await?;
            }
        }

        // Refresh any already-tracked PRs (watched, session-linked, or previously open) that were not
        // returned in the open list (e.g. closed or merged since last sync).
        let existing = list_filtered(&db, session_id, "", false, "", false, "")?;
        for pr in existing {
            if !seen_keys.contains(&(pr.workspace_repo_id.clone(), pr.pr_number))
                && (pr.watched || !pr.session_id.is_empty() || pr.state == "open")
            {
                self.refresh(&db, pr, viewer.as_deref()).await?;
            }
        }

        Ok(SyncPullRequestsResponse {
            pull_requests: list_filtered(&db, session_id, "", false, "", false, "")?,
        })
    }

    /// Polls all watched PRs across all readable workspaces and emits `pull_request_update`
    /// items into Global Inbox when meaningful changes occur.
    pub async fn poll_watched_prs_once(&self) -> Result<usize, HostError> {
        let scan = self.registry.scan_workspaces()?;
        let mut refreshed = 0usize;
        for ws_db in scan.opened {
            if let Ok((added, _)) = self.sync_watch_rules_for_db(&ws_db).await {
                refreshed += added;
            }
            let watched = list_filtered(&ws_db, "", "", true, "", false, "")?;
            if watched.is_empty() {
                continue;
            }
            let viewer = self
                .viewer_login(&ws_db)
                .await
                .ok()
                .filter(|v| !v.is_empty());
            for pr in watched {
                if self.refresh(&ws_db, pr, viewer.as_deref()).await.is_ok() {
                    refreshed += 1;
                }
            }
        }
        Ok(refreshed)
    }

    pub fn spawn_watched_pr_poller(self: &Arc<Self>, shutdown: Arc<Notify>) {
        let manager = Arc::clone(self);
        let interval_secs = std::env::var("DEVCROFT_NEXT_PR_POLL_SECS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|&v| v >= 5)
            .unwrap_or(60);
        tokio::spawn(async move {
            let mut backoff_mult = 1u64;
            loop {
                let wait = Duration::from_secs(interval_secs.saturating_mul(backoff_mult));
                tokio::select! {
                    _ = shutdown.notified() => break,
                    _ = tokio::time::sleep(wait) => {
                        match manager.poll_watched_prs_once().await {
                            Ok(_) => backoff_mult = 1,
                            Err(_) => backoff_mult = (backoff_mult * 2).min(8),
                        }
                    }
                }
            }
        });
    }

    pub async fn get_diff(
        &self,
        req: GetPullRequestDiffRequest,
    ) -> Result<GetPullRequestDiffResponse, HostError> {
        let db = self.registry.open(&req.workspace_id)?;
        let id = require_text(&req.pull_request_id, "pull_request_id is required")?;
        let pr = db
            .with_conn(|conn| find_pr_by_id(conn, db.workspace_id(), id))?
            .ok_or_else(|| HostError::NotFound(format!("Pull request '{id}' not found")))?;
        let diff_text = if crate::seed::pull_request::matches(&pr) {
            crate::seed::pull_request::diff(self.registry.data_root(), &pr).await?
        } else {
            let origin = db
                .with_conn(|conn| registered_origin(conn, &pr.workspace_repo_id))?
                .ok_or_else(|| {
                    HostError::FailedPrecondition(
                        "The repository is no longer registered in this workspace".into(),
                    )
                })?;
            let gh = self.gh_for_workspace(&db)?;
            let repo = GitHubRepo::from_origin(&origin, gh.host())?;
            let repo_arg = repo.repo_arg();
            let output = run_gh_read(
                self.registry.data_root(),
                &gh,
                &["pr", "diff", &pr.pr_number.to_string(), "--repo", &repo_arg],
                MAX_GH_DIFF_OUTPUT,
            )
            .await
            .map_err(HostError::FailedPrecondition)?;
            String::from_utf8_lossy(&output).into_owned()
        };
        let files = parse_unified_diff(&diff_text);
        Ok(GetPullRequestDiffResponse {
            pull_request_id: pr.pull_request_id,
            base_oid: pr.base_oid,
            head_oid: pr.head_oid,
            diff_text,
            files,
        })
    }

    pub async fn list_comments(
        &self,
        req: ListPullRequestCommentsRequest,
    ) -> Result<ListPullRequestCommentsResponse, HostError> {
        let db = self.registry.open(&req.workspace_id)?;
        let id = require_text(&req.pull_request_id, "pull_request_id is required")?;
        let pr = db
            .with_conn(|conn| find_pr_by_id(conn, db.workspace_id(), id))?
            .ok_or_else(|| HostError::NotFound(format!("Pull request '{id}' not found")))?;
        if crate::seed::pull_request::matches(&pr) {
            return Ok(ListPullRequestCommentsResponse {
                comments: crate::seed::pull_request::comments(&pr),
            });
        }
        let origin = db
            .with_conn(|conn| registered_origin(conn, &pr.workspace_repo_id))?
            .ok_or_else(|| {
                HostError::FailedPrecondition(
                    "The repository is no longer registered in this workspace".into(),
                )
            })?;
        let gh = self.gh_for_workspace(&db)?;
        let repo = GitHubRepo::from_origin(&origin, gh.host())?;
        let comments = fetch_pr_comments(self.registry.data_root(), &gh, &repo, pr.pr_number)
            .await
            .map_err(HostError::FailedPrecondition)?;
        Ok(ListPullRequestCommentsResponse { comments })
    }

    pub async fn reply_to_comment(
        &self,
        req: ReplyToPrCommentRequest,
    ) -> Result<ReplyToPrCommentResponse, HostError> {
        let db = self.registry.open(&req.workspace_id)?;
        let pr_id = require_text(&req.pull_request_id, "pull_request_id is required")?;
        let body = require_text(&req.body, "Reply body is required")?;
        let thread_id = req.thread_id.trim().to_owned();
        let comment_id = req.comment_id.trim().to_owned();
        if thread_id.is_empty() && comment_id.is_empty() {
            return Err(HostError::InvalidArgument(
                "thread_id or comment_id is required".into(),
            ));
        }

        let pr = db
            .with_conn(|conn| find_pr_by_id(conn, db.workspace_id(), pr_id))?
            .ok_or_else(|| HostError::NotFound(format!("Pull request '{pr_id}' not found")))?;
        let origin = db
            .with_conn(|conn| registered_origin(conn, &pr.workspace_repo_id))?
            .ok_or_else(|| {
                HostError::FailedPrecondition(
                    "The repository is no longer registered in this workspace".into(),
                )
            })?;
        let gh = self.gh_for_workspace(&db)?;
        let repo = GitHubRepo::from_origin(&origin, gh.host())?;

        let comment = if !thread_id.is_empty() {
            let query = "mutation($threadId: ID!, $body: String!) {
                addPullRequestReviewThreadReply(input: { pullRequestReviewThreadId: $threadId, body: $body }) {
                    comment {
                        databaseId
                        body
                        createdAt
                        url
                        author { login }
                        path
                        line
                        originalLine
                        pullRequestReview { databaseId }
                    }
                }
            }";
            let resp = run_gh_write_json(
                self.registry.data_root(),
                &gh,
                "graphql",
                &json!({
                    "query": query,
                    "variables": { "threadId": thread_id, "body": body }
                }),
            )
            .await
            .map_err(HostError::FailedPrecondition)?;
            if let Some(msg) = graphql_error_message(&resp) {
                return Err(HostError::FailedPrecondition(msg));
            }
            let c = resp
                .pointer("/data/addPullRequestReviewThreadReply/comment")
                .ok_or_else(|| {
                    HostError::FailedPrecondition("GitHub did not return the reply comment".into())
                })?;
            PrGitHubComment {
                comment_id: json_id(&c["databaseId"]),
                review_id: json_id(&c["pullRequestReview"]["databaseId"]),
                thread_id,
                author: c
                    .pointer("/author/login")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                kind: "review_comment".to_owned(),
                state: String::new(),
                file_path: c["path"].as_str().unwrap_or_default().to_owned(),
                line: c["line"]
                    .as_i64()
                    .or_else(|| c["originalLine"].as_i64())
                    .unwrap_or(0) as i32,
                side: "RIGHT".to_owned(),
                body: c["body"].as_str().unwrap_or(body).to_owned(),
                created_at_ms: parse_iso_ms(c["createdAt"].as_str()),
                url: c["url"].as_str().unwrap_or_default().to_owned(),
                outdated: false,
                resolved: false,
            }
        } else {
            let endpoint = format!(
                "repos/{}/pulls/{}/comments/{}/replies",
                repo.slug, pr.pr_number, comment_id
            );
            let v = run_gh_write_json(
                self.registry.data_root(),
                &gh,
                &endpoint,
                &json!({ "body": body }),
            )
            .await
            .map_err(HostError::FailedPrecondition)?;
            PrGitHubComment {
                comment_id: json_id(&v["id"]),
                review_id: json_id(&v["pull_request_review_id"]),
                thread_id: String::new(),
                author: v
                    .pointer("/user/login")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                kind: "review_comment".to_owned(),
                state: String::new(),
                file_path: v["path"].as_str().unwrap_or_default().to_owned(),
                line: v["line"]
                    .as_i64()
                    .or_else(|| v["original_line"].as_i64())
                    .unwrap_or(0) as i32,
                side: v["side"].as_str().unwrap_or("RIGHT").to_owned(),
                body: v["body"].as_str().unwrap_or(body).to_owned(),
                created_at_ms: parse_iso_ms(v["created_at"].as_str()),
                url: v["html_url"].as_str().unwrap_or_default().to_owned(),
                outdated: false,
                resolved: false,
            }
        };

        Ok(ReplyToPrCommentResponse {
            comment: Some(comment),
        })
    }

    pub async fn set_thread_resolved(
        &self,
        req: SetPrThreadResolvedRequest,
    ) -> Result<SetPrThreadResolvedResponse, HostError> {
        let db = self.registry.open(&req.workspace_id)?;
        let pr_id = require_text(&req.pull_request_id, "pull_request_id is required")?;
        let thread_id = require_text(&req.thread_id, "thread_id is required")?;
        let _pr = db
            .with_conn(|conn| find_pr_by_id(conn, db.workspace_id(), pr_id))?
            .ok_or_else(|| HostError::NotFound(format!("Pull request '{pr_id}' not found")))?;
        let gh = self.gh_for_workspace(&db)?;

        let (mutation_name, query) = if req.resolved {
            (
                "resolveReviewThread",
                "mutation($threadId: ID!) { resolveReviewThread(input: { threadId: $threadId }) { thread { id isResolved } } }",
            )
        } else {
            (
                "unresolveReviewThread",
                "mutation($threadId: ID!) { unresolveReviewThread(input: { threadId: $threadId }) { thread { id isResolved } } }",
            )
        };
        let resp = run_gh_write_json(
            self.registry.data_root(),
            &gh,
            "graphql",
            &json!({
                "query": query,
                "variables": { "threadId": thread_id }
            }),
        )
        .await
        .map_err(HostError::FailedPrecondition)?;
        if let Some(msg) = graphql_error_message(&resp) {
            return Err(HostError::FailedPrecondition(msg));
        }
        let resolved = resp
            .pointer(&format!("/data/{mutation_name}/thread/isResolved"))
            .and_then(Value::as_bool)
            .unwrap_or(req.resolved);
        Ok(SetPrThreadResolvedResponse {
            thread_id: thread_id.to_owned(),
            resolved,
        })
    }

    pub async fn create_pull_request(
        &self,
        req: CreatePullRequestRequest,
    ) -> Result<PullRequestRecord, HostError> {
        let session_id = require_text(&req.session_id, "session_id is required")?;
        let repo_id = require_text(&req.workspace_repo_id, "workspace_repo_id is required")?;
        let title = require_text(&req.title, "Pull request title is required")?;
        let body = req.body.trim().to_owned();
        let db = self.registry.open(&req.workspace_id)?;

        let (origin, repo_name, canonical_rel, session_base_ref, default_branch) =
            db.with_conn(|conn| {
                conn.query_row(
                    "SELECT wr.clone_url, wr.repo_name, tr.canonical_rel_path,
                            tr.base_ref, wr.default_branch
                     FROM session_repos tr
                     JOIN workspace_repos wr ON wr.workspace_repo_id = tr.workspace_repo_id
                     WHERE tr.session_id = ?1 AND tr.workspace_repo_id = ?2",
                    params![session_id, repo_id],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, String>(3)?,
                            row.get::<_, String>(4)?,
                        ))
                    },
                )
                .optional()?
                .ok_or_else(|| {
                    HostError::NotFound(format!(
                        "Repository '{repo_id}' was not found in session '{session_id}'"
                    ))
                })
            })?;

        let ws_dir = self.registry.workspace_dir(&req.workspace_id)?;
        let repo_path = ws_dir.join(&canonical_rel);
        let inspect_path = repo_path.clone();
        let branch_state = tokio::task::spawn_blocking(move || {
            crate::checkouts::inspect_repo_current_branch(&inspect_path)
        })
        .await
        .map_err(|err| HostError::Internal(anyhow::anyhow!("branch inspect worker: {err}")))?;
        let head = match branch_state {
            Ok(crate::checkouts::RepoBranchState::Branch(branch)) => branch,
            Ok(crate::checkouts::RepoBranchState::Detached) => {
                return Err(HostError::FailedPrecondition(
                    "Cannot create pull request while repository is in detached HEAD state; check out a branch first".into(),
                ));
            }
            Err(err) => {
                return Err(HostError::FailedPrecondition(format!(
                    "Unable to determine current branch for repository checkout: {err}"
                )));
            }
        };
        let raw_base = [
            req.base_ref.trim(),
            session_base_ref.trim(),
            default_branch.trim(),
        ]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or("main");
        let base = raw_base
            .strip_prefix("refs/remotes/origin/")
            .or_else(|| raw_base.strip_prefix("origin/"))
            .or_else(|| raw_base.strip_prefix("refs/heads/"))
            .unwrap_or(raw_base)
            .to_owned();

        let gh = self.gh_for_workspace(&db)?;
        let repo = GitHubRepo::from_origin(&origin, gh.host())?;
        let git_identity = ProfileGitIdentity::from_profile(&self.workspace_profile(&db)?);

        // Push current HEAD to the remote branch before creating the PR.
        let push_head = head.clone();
        let ssh_cmd = git_identity.ssh_command().map(str::to_owned);
        tokio::task::spawn_blocking(move || {
            run_git(
                &repo_path,
                &["push", "-u", "origin", &format!("HEAD:{push_head}")],
                ssh_cmd.as_deref(),
            )
        })
        .await
        .map_err(|err| HostError::Internal(anyhow::anyhow!("git push session failed: {err}")))??;

        let endpoint = format!("repos/{}/pulls", repo.slug);
        let created = match run_gh_write_json(
            self.registry.data_root(),
            &gh,
            &endpoint,
            &json!({
                "title": title,
                "body": body,
                "head": head,
                "base": base,
                "draft": req.draft,
            }),
        )
        .await
        {
            Ok(v) => v,
            Err(create_err) => {
                // Reconcile if a previous attempt already created an open PR for this exact
                // head + base pair.
                let existing = find_open_pr_for_head_and_base(
                    self.registry.data_root(),
                    &gh,
                    &repo,
                    &head,
                    &base,
                )
                .await;
                match existing {
                    Some(v) => v,
                    None => return Err(HostError::FailedPrecondition(create_err)),
                }
            }
        };
        let number = created["number"].as_i64().ok_or_else(|| {
            HostError::FailedPrecondition("GitHub did not return a pull request number".into())
        })?;

        let _guard = self.lock(&req.workspace_id, repo_id, number).await;
        let fallback_snapshot =
            snapshot_from_rest_pr(&created, number, title, &body, &head, &base, req.draft);
        let mut snapshot = self
            .fetch(&db, &repo, number, None)
            .await
            .unwrap_or(fallback_snapshot);
        snapshot.authored_by_me = Some(true);
        let pr_id = format!("pr-{}", Uuid::new_v4());
        let now = now_ms();
        let record = db
            .with_tx_post_commit(
                |tx| {
                    let existing = find_pr(tx, &req.workspace_id, repo_id, number)?;
                    validate_link_owner(existing.as_ref(), session_id)?;
                    tx.execute(
                        "INSERT INTO pull_requests (
                            pull_request_id, workspace_repo_id, pr_number, session_id, title, author, state,
                            base_ref, head_ref, base_oid, head_oid, checks_json, synced_at_ms, url,
                            body, is_draft, review_decision, participating, repo_name, updated_at_ms,
                            notification_fingerprint
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?13, ?20)
                         ON CONFLICT(workspace_repo_id, pr_number) DO UPDATE SET
                            session_id = excluded.session_id, title = excluded.title, author = excluded.author,
                            state = excluded.state, base_ref = excluded.base_ref, head_ref = excluded.head_ref,
                            base_oid = excluded.base_oid, head_oid = excluded.head_oid, checks_json = excluded.checks_json,
                            synced_at_ms = excluded.synced_at_ms, url = excluded.url, refresh_error = '',
                            body = excluded.body, is_draft = excluded.is_draft, review_decision = excluded.review_decision,
                            participating = excluded.participating, repo_name = excluded.repo_name,
                            updated_at_ms = excluded.updated_at_ms",
                        params![
                            pr_id,
                            repo_id,
                            number,
                            session_id,
                            snapshot.title,
                            snapshot.author,
                            snapshot.state,
                            snapshot.base_ref,
                            snapshot.head_ref,
                            snapshot.base_oid,
                            snapshot.head_oid,
                            snapshot.checks_json,
                            now,
                            snapshot.url,
                            snapshot.body,
                            snapshot.is_draft,
                            snapshot.review_decision,
                            snapshot.participating,
                            repo_name,
                            snapshot.fingerprint(),
                        ],
                    )?;
                    snapshot.save_dashboard(tx, repo_id)?;
                    let saved = find_pr(tx, &req.workspace_id, repo_id, number)?.ok_or_else(|| {
                        HostError::Internal(anyhow::anyhow!(
                            "Created PR record disappeared after insert"
                        ))
                    })?;
                    let event = pr_event(
                        tx,
                        &req.workspace_id,
                        session_id,
                        &saved.pull_request_id,
                        "pull_request_linked",
                    )?;
                    Ok((saved, Some(event)))
                },
                |(_, event)| self.publish(&req.workspace_id, event.as_ref()),
            )?
            .0;

        Ok(record)
    }

    pub async fn merge_pull_request(
        &self,
        req: MergePullRequestRequest,
    ) -> Result<PullRequestRecord, HostError> {
        let db = self.registry.open(&req.workspace_id)?;
        let pr_id = require_text(&req.pull_request_id, "pull_request_id is required")?;
        let method = match req.method.trim().to_ascii_lowercase().as_str() {
            "" | "merge" => "merge",
            "squash" => "squash",
            "rebase" => "rebase",
            other => {
                return Err(HostError::InvalidArgument(format!(
                    "Unsupported merge method '{other}'; expected merge, squash, or rebase"
                )));
            }
        };

        let pr = db
            .with_conn(|conn| find_pr_by_id(conn, db.workspace_id(), pr_id))?
            .ok_or_else(|| HostError::NotFound(format!("Pull request '{pr_id}' not found")))?;
        let guard = self
            .lock(db.workspace_id(), &pr.workspace_repo_id, pr.pr_number)
            .await;
        let origin = db
            .with_conn(|conn| registered_origin(conn, &pr.workspace_repo_id))?
            .ok_or_else(|| {
                HostError::FailedPrecondition(
                    "The repository is no longer registered in this workspace".into(),
                )
            })?;
        let gh = self.gh_for_workspace(&db)?;
        let repo = GitHubRepo::from_origin(&origin, gh.host())?;

        // Resolve the actual head repository before merging so fork PRs never target
        // an unrelated branch of the same name in the base repository.
        let delete_target = if req.delete_branch {
            fetch_pr_head_delete_target(self.registry.data_root(), &gh, &repo, pr.pr_number).await
        } else {
            None
        };

        let merge_ep = format!("repos/{}/pulls/{}/merge", repo.slug, pr.pr_number);
        run_gh_api_json(
            self.registry.data_root(),
            &gh,
            "PUT",
            &merge_ep,
            &json!({ "merge_method": method }),
        )
        .await
        .map_err(HostError::FailedPrecondition)?;

        if let Some((head_repo_slug, head_ref)) = delete_target {
            let ref_ep = format!("repos/{head_repo_slug}/git/refs/heads/{head_ref}");
            let _ = run_gh_api_json(
                self.registry.data_root(),
                &gh,
                "DELETE",
                &ref_ep,
                &json!({}),
            )
            .await;
        }

        // Release the per-PR lock before calling `refresh`, which acquires it internally.
        drop(guard);
        self.refresh(&db, pr, None).await?;
        db.with_conn(|conn| find_pr_by_id(conn, db.workspace_id(), pr_id))?
            .ok_or_else(|| HostError::NotFound(format!("Pull request '{pr_id}' not found")))
    }

    pub async fn rerun_pr_checks(
        &self,
        req: RerunPrChecksRequest,
    ) -> Result<RerunPrChecksResponse, HostError> {
        let db = self.registry.open(&req.workspace_id)?;
        let pr_id = require_text(&req.pull_request_id, "pull_request_id is required")?;
        let pr = db
            .with_conn(|conn| find_pr_by_id(conn, db.workspace_id(), pr_id))?
            .ok_or_else(|| HostError::NotFound(format!("Pull request '{pr_id}' not found")))?;
        let guard = self
            .lock(db.workspace_id(), &pr.workspace_repo_id, pr.pr_number)
            .await;
        let origin = db
            .with_conn(|conn| registered_origin(conn, &pr.workspace_repo_id))?
            .ok_or_else(|| {
                HostError::FailedPrecondition(
                    "The repository is no longer registered in this workspace".into(),
                )
            })?;
        let gh = self.gh_for_workspace(&db)?;
        let repo = GitHubRepo::from_origin(&origin, gh.host())?;

        if pr.head_oid.trim().is_empty() {
            return Err(HostError::FailedPrecondition(
                "Pull request head commit SHA is unavailable; sync the PR first.".into(),
            ));
        }

        let runs_ep = format!(
            "repos/{}/actions/runs?head_sha={}&per_page=30",
            repo.slug,
            pr.head_oid.trim()
        );
        let out = run_gh_read(
            self.registry.data_root(),
            &gh,
            &["api", &runs_ep, "--hostname", gh.host()],
            MAX_GH_OUTPUT,
        )
        .await
        .map_err(HostError::FailedPrecondition)?;
        let parsed: Value = serde_json::from_slice(&out).map_err(|_| {
            HostError::FailedPrecondition("GitHub returned invalid workflow runs JSON".into())
        })?;
        let runs = parsed["workflow_runs"]
            .as_array()
            .cloned()
            .unwrap_or_default();

        let mut target_run_ids = Vec::new();
        for run in &runs {
            let status = run["status"].as_str().unwrap_or_default();
            if status != "completed" {
                continue;
            }
            let conclusion = run["conclusion"].as_str().unwrap_or_default();
            if req.failed_only
                && !matches!(
                    conclusion,
                    "failure" | "timed_out" | "cancelled" | "action_required"
                )
            {
                continue;
            }
            if let Some(id) = run["id"].as_i64() {
                target_run_ids.push(id);
            }
        }

        if target_run_ids.is_empty() {
            return Err(HostError::FailedPrecondition(if req.failed_only {
                "No failed GitHub Actions runs found for the current commit.".into()
            } else {
                "No completed GitHub Actions runs found for the current commit.".into()
            }));
        }

        let suffix = if req.failed_only {
            "rerun-failed-jobs"
        } else {
            "rerun"
        };
        let mut rerun_count = 0u32;
        let mut last_err: Option<String> = None;
        for run_id in target_run_ids {
            let ep = format!("repos/{}/actions/runs/{run_id}/{suffix}", repo.slug);
            match run_gh_api_json(self.registry.data_root(), &gh, "POST", &ep, &json!({})).await {
                Ok(_) => rerun_count += 1,
                Err(err) => last_err = Some(err),
            }
        }
        if rerun_count == 0 {
            return Err(HostError::FailedPrecondition(last_err.unwrap_or_else(
                || "Failed to re-run GitHub Actions workflows.".into(),
            )));
        }

        // Release the per-PR lock before calling `refresh`, which acquires it internally.
        drop(guard);
        self.refresh(&db, pr, None).await?;
        let updated = db.with_conn(|conn| find_pr_by_id(conn, db.workspace_id(), pr_id))?;
        Ok(RerunPrChecksResponse {
            rerun_count,
            pull_request: updated,
        })
    }

    pub async fn materialize_checkout(
        &self,
        req: MaterializePrCheckoutRequest,
    ) -> Result<MaterializePrCheckoutResponse, HostError> {
        let db = self.registry.open(&req.workspace_id)?;
        let id = require_text(&req.pull_request_id, "pull_request_id is required")?;
        let pr = db
            .with_conn(|conn| find_pr_by_id(conn, db.workspace_id(), id))?
            .ok_or_else(|| HostError::NotFound(format!("Pull request '{id}' not found")))?;
        let _guard = self
            .lock(db.workspace_id(), &pr.workspace_repo_id, pr.pr_number)
            .await;

        let (repo_name, discovery_rel_path, clone_url): (String, String, String) =
            db.with_conn(|conn| {
                conn.query_row(
                    "SELECT repo_name, discovery_rel_path, clone_url
                     FROM workspace_repos
                     WHERE workspace_repo_id = ?1 AND removed_at_ms IS NULL",
                    [&pr.workspace_repo_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?
                .ok_or_else(|| {
                    HostError::FailedPrecondition(
                        "The repository is no longer registered in this workspace".into(),
                    )
                })
            })?;

        let git_identity = ProfileGitIdentity::from_profile(&self.workspace_profile(&db)?);
        let checkout_dir = pr_checkout_dir(db.workspace_dir(), &repo_name, pr.pr_number);
        let discovery_dir = db.workspace_dir().join(&discovery_rel_path);
        let head_oid = pr.head_oid.clone();
        let pr_number = pr.pr_number;

        let already_materialized = tokio::task::spawn_blocking(move || {
            materialize_pr_checkout_blocking(
                &checkout_dir,
                &discovery_dir,
                &clone_url,
                pr_number,
                &head_oid,
                &git_identity,
            )
        })
        .await
        .map_err(|err| {
            HostError::Internal(anyhow::anyhow!("materialize PR checkout join: {err}"))
        })??;

        let checkout_path = pr_checkout_dir(db.workspace_dir(), &repo_name, pr.pr_number)
            .to_string_lossy()
            .into_owned();
        Ok(MaterializePrCheckoutResponse {
            checkout_path,
            head_oid: pr.head_oid,
            already_materialized,
        })
    }

    pub fn list_draft_comments(
        &self,
        req: ListPrDraftCommentsRequest,
    ) -> Result<ListPrDraftCommentsResponse, HostError> {
        let db = self.registry.open(&req.workspace_id)?;
        let pr_id = require_text(&req.pull_request_id, "pull_request_id is required")?;
        let drafts = db.with_conn(|conn| list_drafts_conn(conn, pr_id))?;
        Ok(ListPrDraftCommentsResponse { drafts })
    }

    pub fn upsert_draft_comment(
        &self,
        req: UpsertPrDraftCommentRequest,
    ) -> Result<PrDraftCommentRecord, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?;
        let pr_id = require_text(&req.pull_request_id, "pull_request_id is required")?;
        let file_path = require_text(&req.file_path, "file_path is required")?;
        let body = require_text(&req.body, "body is required")?;
        let author_kind = match req.author_kind.trim() {
            "" | "user" => "user",
            "agent" => "agent",
            other => {
                return Err(HostError::InvalidArgument(format!(
                    "invalid author_kind '{other}'"
                )));
            }
        };
        let side = match req.side.trim() {
            "" | "RIGHT" => "RIGHT",
            "LEFT" => "LEFT",
            other => {
                return Err(HostError::InvalidArgument(format!(
                    "invalid diff side '{other}'"
                )));
            }
        };
        let line_start = req.line_start;
        let line_end = if req.line_end <= 0 {
            line_start
        } else {
            req.line_end
        };
        if line_start < 1 || line_end < line_start {
            return Err(HostError::InvalidArgument(
                "line_start must be >= 1 and line_end >= line_start".into(),
            ));
        }

        let db = self.registry.open(&req.workspace_id)?;
        let requested_draft_id = req.draft_id.trim();
        let requested_head_oid = req.head_oid.trim();
        let payload_hash = hash_payload(&json!([
            pr_id,
            requested_draft_id,
            author_kind,
            requested_head_oid,
            file_path,
            line_start,
            line_end,
            side,
            body
        ]));

        let (draft, _) = db.with_tx_post_commit(
            |tx| {
                if let Some(receipt) = lookup_receipt(tx, command_id, UPSERT_DRAFT, &payload_hash)?
                {
                    let draft_id: String = serde_json::from_str(&receipt)?;
                    let draft = load_draft_conn(tx, &draft_id)?;
                    return Ok((draft, None));
                }
                let pr = find_pr_by_id(tx, db.workspace_id(), pr_id)?
                    .ok_or_else(|| HostError::NotFound(format!("Pull request '{pr_id}' not found")))?;
                let head_oid = if requested_head_oid.is_empty() {
                    pr.head_oid.as_str()
                } else {
                    requested_head_oid
                };
                let now = now_ms();
                let draft_id = if requested_draft_id.is_empty() {
                    let id = format!("draft-{}", Uuid::new_v4());
                    tx.execute(
                        "INSERT INTO pr_draft_comments (
                             draft_id, pull_request_id, author_kind, head_oid, file_path,
                             line_start, line_end, side, body, status, created_at_ms, updated_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'draft', ?10, ?10)",
                        params![
                            id,
                            pr_id,
                            author_kind,
                            head_oid,
                            file_path,
                            line_start,
                            line_end,
                            side,
                            body,
                            now
                        ],
                    )?;
                    id
                } else {
                    let existing_status: Option<String> = tx
                        .query_row(
                            "SELECT status FROM pr_draft_comments WHERE draft_id = ?1 AND pull_request_id = ?2",
                            params![requested_draft_id, pr_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    match existing_status.as_deref() {
                        None => {
                            return Err(HostError::NotFound(format!(
                                "draft comment '{requested_draft_id}' not found"
                            )));
                        }
                        Some("draft") => {}
                        Some(other) => {
                            return Err(HostError::FailedPrecondition(format!(
                                "draft comment '{requested_draft_id}' in status '{other}' cannot be edited"
                            )));
                        }
                    }
                    tx.execute(
                        "UPDATE pr_draft_comments
                         SET head_oid = ?1, file_path = ?2, line_start = ?3, line_end = ?4,
                             side = ?5, body = ?6, submit_error = '', updated_at_ms = ?7
                         WHERE draft_id = ?8",
                        params![
                            head_oid,
                            file_path,
                            line_start,
                            line_end,
                            side,
                            body,
                            now,
                            requested_draft_id
                        ],
                    )?;
                    requested_draft_id.to_owned()
                };
                insert_receipt(
                    tx,
                    command_id,
                    UPSERT_DRAFT,
                    &payload_hash,
                    &serde_json::to_string(&draft_id)?,
                )?;
                let evt = pr_event(
                    tx,
                    db.workspace_id(),
                    &pr.session_id,
                    pr_id,
                    "pr_draft_comment_updated",
                )?;
                let draft = load_draft_conn(tx, &draft_id)?;
                Ok((draft, Some(evt)))
            },
            |(_, evt)| self.publish(db.workspace_id(), evt.as_ref()),
        )?;
        Ok(draft)
    }

    pub fn discard_draft_comment(
        &self,
        req: DiscardPrDraftCommentRequest,
    ) -> Result<PrDraftCommentRecord, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?;
        let pr_id = require_text(&req.pull_request_id, "pull_request_id is required")?;
        let draft_id = require_text(&req.draft_id, "draft_id is required")?;
        let db = self.registry.open(&req.workspace_id)?;
        let payload_hash = hash_payload(&json!([pr_id, draft_id]));

        let (draft, _) = db.with_tx_post_commit(
            |tx| {
                if lookup_receipt(tx, command_id, DISCARD_DRAFT, &payload_hash)?.is_some() {
                    return Ok((load_draft_conn(tx, draft_id)?, None));
                }
                let status: Option<String> = tx
                    .query_row(
                        "SELECT status FROM pr_draft_comments WHERE draft_id = ?1 AND pull_request_id = ?2",
                        params![draft_id, pr_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                match status.as_deref() {
                    None => {
                        return Err(HostError::NotFound(format!(
                            "draft comment '{draft_id}' not found"
                        )));
                    }
                    Some("draft") | Some("discarded") => {}
                    Some(other) => {
                        return Err(HostError::FailedPrecondition(format!(
                            "draft comment '{draft_id}' in status '{other}' cannot be discarded"
                        )));
                    }
                }
                tx.execute(
                    "UPDATE pr_draft_comments SET status = 'discarded', updated_at_ms = ?1 WHERE draft_id = ?2",
                    params![now_ms(), draft_id],
                )?;
                insert_receipt(tx, command_id, DISCARD_DRAFT, &payload_hash, "{}")?;
                let evt = pr_event(tx, db.workspace_id(), "", pr_id, "pr_draft_comment_updated")?;
                Ok((load_draft_conn(tx, draft_id)?, Some(evt)))
            },
            |(_, evt)| self.publish(db.workspace_id(), evt.as_ref()),
        )?;
        Ok(draft)
    }

    pub async fn submit_review(
        &self,
        req: SubmitPrReviewRequest,
    ) -> Result<SubmitPrReviewResponse, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?;
        let pr_id = require_text(&req.pull_request_id, "pull_request_id is required")?;
        let db = self.registry.open(&req.workspace_id)?;

        let event = req.event.trim().to_ascii_uppercase();
        let body = req.body.trim().to_owned();
        let mode = req.mode.trim().to_ascii_lowercase();
        let draft_ids: Vec<String> = req
            .draft_ids
            .iter()
            .map(|id| id.trim().to_owned())
            .filter(|id| !id.is_empty())
            .collect();

        let is_single_comment = mode == "single_comment"
            || (mode.is_empty() && draft_ids.len() == 1 && event.is_empty() && body.is_empty());

        if is_single_comment {
            if draft_ids.len() != 1 {
                return Err(HostError::InvalidArgument(
                    "single_comment submission requires exactly one draft_id".into(),
                ));
            }
        } else {
            if !matches!(event.as_str(), "COMMENT" | "APPROVE" | "REQUEST_CHANGES") {
                return Err(HostError::InvalidArgument(
                    "event must be COMMENT, APPROVE, or REQUEST_CHANGES".into(),
                ));
            }
            if event == "COMMENT" && body.is_empty() && draft_ids.is_empty() {
                return Err(HostError::InvalidArgument(
                    "COMMENT review requires a body or at least one draft comment".into(),
                ));
            }
        }

        let payload_hash = hash_payload(&json!([pr_id, draft_ids, event, body, mode]));
        if let Some(receipt_json) =
            db.with_conn(|conn| lookup_receipt(conn, command_id, SUBMIT_REVIEW, &payload_hash))?
        {
            let parsed: Value = serde_json::from_str(&receipt_json)?;
            let github_review_id = parsed["github_review_id"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let drafts = db.with_conn(|conn| list_drafts_conn(conn, pr_id))?;
            return Ok(SubmitPrReviewResponse {
                drafts,
                github_review_id,
                deduplicated: true,
            });
        }

        let pr = db
            .with_conn(|conn| find_pr_by_id(conn, db.workspace_id(), pr_id))?
            .ok_or_else(|| HostError::NotFound(format!("Pull request '{pr_id}' not found")))?;
        let _guard = self
            .lock(db.workspace_id(), &pr.workspace_repo_id, pr.pr_number)
            .await;

        // Reconcile any prior `'submitting'` drafts on this PR before accepting a new submission.
        let _ = self.reconcile_submitting_drafts_for_pr(&db, pr_id).await;

        let origin = db
            .with_conn(|conn| registered_origin(conn, &pr.workspace_repo_id))?
            .ok_or_else(|| {
                HostError::FailedPrecondition(
                    "The repository is no longer registered in this workspace".into(),
                )
            })?;
        let gh = self.gh_for_workspace(&db)?;
        let repo = GitHubRepo::from_origin(&origin, gh.host())?;

        // Durable write-ahead transition: `draft` -> `submitting`.
        let now = now_ms();
        let target_drafts: Vec<PrDraftCommentRecord> = db.with_tx(|tx| {
            let current_pr = find_pr_by_id(tx, db.workspace_id(), pr_id)?
                .ok_or_else(|| HostError::NotFound(format!("Pull request '{pr_id}' not found")))?;
            let mut loaded = Vec::with_capacity(draft_ids.len());
            for draft_id in &draft_ids {
                let d = load_draft_conn(tx, draft_id)?;
                if d.pull_request_id != pr_id {
                    return Err(HostError::InvalidArgument(format!(
                        "draft '{draft_id}' does not belong to pull request '{pr_id}'"
                    )));
                }
                if d.status != "draft" {
                    return Err(HostError::FailedPrecondition(format!(
                        "draft '{draft_id}' is in status '{}', expected 'draft'",
                        d.status
                    )));
                }
                if d.head_oid != current_pr.head_oid {
                    return Err(HostError::FailedPrecondition(format!(
                        "draft '{draft_id}' is outdated (pinned to {}, current head is {})",
                        d.head_oid, current_pr.head_oid
                    )));
                }
                loaded.push(d);
            }
            for d in &loaded {
                tx.execute(
                    "UPDATE pr_draft_comments
                     SET status = 'submitting', submit_command_id = ?1,
                         submit_error = '', submitting_started_at_ms = ?2, updated_at_ms = ?2
                     WHERE draft_id = ?3",
                    params![command_id, now, d.draft_id],
                )?;
            }
            Ok(loaded)
        })?;

        // Call GitHub API outside SQLite transaction.
        let post_result: Result<(String, HashMap<String, String>), String> = if is_single_comment {
            let draft = &target_drafts[0];
            let mut payload = json!({
                "body": draft.body,
                "commit_id": draft.head_oid,
                "path": draft.file_path,
                "line": draft.line_end,
                "side": draft.side,
            });
            if draft.line_start != draft.line_end {
                payload["start_line"] = json!(draft.line_start);
                payload["start_side"] = json!(draft.side);
            }
            let endpoint = format!("repos/{}/pulls/{}/comments", repo.slug, pr.pr_number);
            run_gh_write_json(self.registry.data_root(), &gh, &endpoint, &payload)
                .await
                .map(|val| {
                    let comment_id = val["id"]
                        .as_i64()
                        .map(|n| n.to_string())
                        .or_else(|| val["id"].as_str().map(str::to_owned))
                        .unwrap_or_default();
                    let mut map = HashMap::new();
                    map.insert(draft.draft_id.clone(), comment_id);
                    (String::new(), map)
                })
        } else {
            let comments_json: Vec<Value> = target_drafts
                .iter()
                .map(|d| {
                    let mut item = json!({
                        "path": d.file_path,
                        "line": d.line_end,
                        "side": d.side,
                        "body": d.body,
                    });
                    if d.line_start != d.line_end {
                        item["start_line"] = json!(d.line_start);
                        item["start_side"] = json!(d.side);
                    }
                    item
                })
                .collect();
            let mut payload = json!({
                "commit_id": pr.head_oid,
                "event": event,
                "body": body,
            });
            if !comments_json.is_empty() {
                payload["comments"] = Value::Array(comments_json);
            }
            let endpoint = format!("repos/{}/pulls/{}/reviews", repo.slug, pr.pr_number);
            run_gh_write_json(self.registry.data_root(), &gh, &endpoint, &payload)
                .await
                .map(|val| {
                    let review_id = val["id"]
                        .as_i64()
                        .map(|n| n.to_string())
                        .or_else(|| val["id"].as_str().map(str::to_owned))
                        .unwrap_or_default();
                    (review_id, HashMap::new())
                })
        };

        match post_result {
            Ok((review_id, comment_ids)) => {
                if let Some(hook) = self
                    .test_hooks()
                    .and_then(|h| h.after_github_submit_before_commit.clone())
                {
                    hook(pr_id, command_id)?;
                }

                let (drafts, _) = db.with_tx_post_commit(
                    |tx| {
                        let done_at = now_ms();
                        for d in &target_drafts {
                            let gh_comment_id =
                                comment_ids.get(&d.draft_id).cloned().unwrap_or_default();
                            tx.execute(
                                "UPDATE pr_draft_comments
                                 SET status = 'submitted', github_comment_id = ?1,
                                     github_review_id = ?2, submit_error = '', updated_at_ms = ?3
                                 WHERE draft_id = ?4",
                                params![gh_comment_id, review_id, done_at, d.draft_id],
                            )?;
                        }
                        insert_receipt(
                            tx,
                            command_id,
                            SUBMIT_REVIEW,
                            &payload_hash,
                            &json!({ "github_review_id": review_id }).to_string(),
                        )?;
                        let evt = pr_event(
                            tx,
                            db.workspace_id(),
                            &pr.session_id,
                            pr_id,
                            "pr_review_submitted",
                        )?;
                        let all = list_drafts_conn(tx, pr_id)?;
                        Ok((all, Some(evt)))
                    },
                    |(_, evt)| self.publish(db.workspace_id(), evt.as_ref()),
                )?;
                Ok(SubmitPrReviewResponse {
                    drafts,
                    github_review_id: review_id,
                    deduplicated: false,
                })
            }
            Err(err_msg) => {
                let _ = db.with_tx(|tx| {
                    let failed_at = now_ms();
                    for d in &target_drafts {
                        tx.execute(
                            "UPDATE pr_draft_comments
                             SET status = 'draft', submit_error = ?1, updated_at_ms = ?2
                             WHERE draft_id = ?3 AND status = 'submitting'",
                            params![err_msg, failed_at, d.draft_id],
                        )?;
                    }
                    Ok(())
                });
                Err(HostError::FailedPrecondition(err_msg))
            }
        }
    }

    /// Reconciles any `'submitting'` drafts across all readable workspaces on host startup.
    pub async fn reconcile_submitting_drafts_on_startup(&self) -> Result<usize, HostError> {
        let scan = self.registry.scan_workspaces()?;
        let mut reconciled = 0usize;
        for ws_db in scan.opened {
            let pr_ids: Vec<String> = ws_db.with_conn(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT DISTINCT pull_request_id FROM pr_draft_comments WHERE status = 'submitting'",
                )?;
                let rows = stmt
                    .query_map([], |r| r.get(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(rows)
            })?;
            for pr_id in pr_ids {
                if let Ok(count) = self
                    .reconcile_submitting_drafts_for_pr(&ws_db, &pr_id)
                    .await
                {
                    reconciled += count;
                }
            }
        }
        Ok(reconciled)
    }

    /// Reconciles `'submitting'` drafts on one PR against live GitHub PR review comments.
    pub async fn reconcile_submitting_drafts_for_pr(
        &self,
        db: &WorkspaceDb,
        pr_id: &str,
    ) -> Result<usize, HostError> {
        let submitting: Vec<(PrDraftCommentRecord, i64)> = db.with_conn(|conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT {DRAFT_COLUMNS}, submitting_started_at_ms
                 FROM pr_draft_comments
                 WHERE pull_request_id = ?1 AND status = 'submitting'"
            ))?;
            let rows = stmt
                .query_map([pr_id], |r| Ok((decode_draft(r)?, r.get(16)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })?;
        if submitting.is_empty() {
            return Ok(0);
        }

        let Some(pr) = db.with_conn(|conn| find_pr_by_id(conn, db.workspace_id(), pr_id))? else {
            return Ok(0);
        };
        let Some(origin) = db.with_conn(|conn| registered_origin(conn, &pr.workspace_repo_id))?
        else {
            return Ok(0);
        };
        let gh = self.gh_for_workspace(db)?;
        let repo = GitHubRepo::from_origin(&origin, gh.host())?;
        let viewer = gh.account(self.registry.data_root()).await?;
        let live_comments =
            fetch_pr_review_comments_raw(self.registry.data_root(), &gh, &repo, pr.pr_number)
                .await
                .map_err(HostError::FailedPrecondition)?;

        let count = submitting.len();
        db.with_tx_post_commit(
            |tx| {
                let now = now_ms();
                for (draft, started_at_ms) in &submitting {
                    let matched = live_comments.iter().find(|c| {
                        c.commit_id == draft.head_oid
                            && c.path == draft.file_path
                            && c.line == draft.line_end
                            && c.side.eq_ignore_ascii_case(&draft.side)
                            && c.body.trim() == draft.body.trim()
                            && (viewer.is_empty() || c.author.eq_ignore_ascii_case(&viewer))
                            && (c.created_at_ms == 0
                                || *started_at_ms == 0
                                || c.created_at_ms >= started_at_ms.saturating_sub(60_000))
                    });
                    if let Some(m) = matched {
                        tx.execute(
                            "UPDATE pr_draft_comments
                             SET status = 'submitted', github_comment_id = ?1,
                                 github_review_id = ?2, submit_error = '', updated_at_ms = ?3
                             WHERE draft_id = ?4 AND status = 'submitting'",
                            params![m.comment_id, m.review_id, now, draft.draft_id],
                        )?;
                    } else {
                        tx.execute(
                            "UPDATE pr_draft_comments
                             SET status = 'draft',
                                 submit_error = 'Recovered after interrupted submission; safe to retry',
                                 updated_at_ms = ?1
                             WHERE draft_id = ?2 AND status = 'submitting'",
                            params![now, draft.draft_id],
                        )?;
                    }
                }
                let evt = pr_event(
                    tx,
                    db.workspace_id(),
                    &pr.session_id,
                    pr_id,
                    "pr_draft_comment_updated",
                )?;
                Ok(Some(evt))
            },
            |evt| self.publish(db.workspace_id(), evt.as_ref()),
        )?;
        Ok(count)
    }

    /// Prunes orphaned `<workspace>/pr-checkouts/<repo>/<pr-number>/` directories on startup for
    /// closed/merged/missing PRs or removed repos.
    pub fn reconcile_orphaned_pr_checkouts_on_startup(&self) -> Result<usize, HostError> {
        let scan = self.registry.scan_workspaces()?;
        let mut removed = 0usize;
        for ws_db in scan.opened {
            let root = ws_db.workspace_dir().join("pr-checkouts");
            if !root.is_dir() {
                continue;
            }
            let open_keys: HashSet<(String, i64)> = ws_db
                .with_conn(|conn| {
                    let mut stmt = conn.prepare(
                        "SELECT wr.repo_name, pr.pr_number
                         FROM pull_requests pr
                         JOIN workspace_repos wr ON wr.workspace_repo_id = pr.workspace_repo_id
                         WHERE pr.state = 'open' AND wr.removed_at_ms IS NULL",
                    )?;
                    let rows = stmt
                        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
                        .collect::<Result<HashSet<_>, _>>()?;
                    Ok(rows)
                })
                .unwrap_or_default();

            let Ok(repo_entries) = fs::read_dir(&root) else {
                continue;
            };
            for repo_entry in repo_entries.flatten() {
                let repo_path = repo_entry.path();
                if !repo_path.is_dir() {
                    continue;
                }
                let repo_name = repo_entry.file_name().to_string_lossy().into_owned();
                let Ok(pr_entries) = fs::read_dir(&repo_path) else {
                    continue;
                };
                for pr_entry in pr_entries.flatten() {
                    let pr_path = pr_entry.path();
                    let pr_num = pr_entry
                        .file_name()
                        .to_string_lossy()
                        .parse::<i64>()
                        .unwrap_or(-1);
                    if !open_keys.contains(&(repo_name.clone(), pr_num)) {
                        if fs::remove_dir_all(&pr_path).is_ok() {
                            removed += 1;
                        }
                    }
                }
            }
        }
        Ok(removed)
    }

    async fn upsert_discovered_pr(
        &self,
        db: &WorkspaceDb,
        repo_id: &str,
        repo_name: &str,
        snapshot: Snapshot,
        auto_watch_new: bool,
    ) -> Result<(bool, bool), HostError> {
        let _guard = self.lock(db.workspace_id(), repo_id, snapshot.number).await;
        let new_fp = snapshot.fingerprint();
        let (added, newly_watched, notify): (
            bool,
            bool,
            Option<(String, String, String, PrNotification)>,
        ) = db.with_tx_post_commit(
            |tx| {
                let existing = find_pr(tx, db.workspace_id(), repo_id, snapshot.number)?;
                let now = now_ms();
                let is_new = existing.is_none();
                let (pr_id, mut session_id) = match &existing {
                    Some(pr) => (pr.pull_request_id.clone(), pr.session_id.clone()),
                    None => (format!("pr-{}", Uuid::new_v4()), String::new()),
                };
                    // Preserve explicit links and avoid guessing when branches are shared.
                    if session_id.is_empty() && !snapshot.is_cross_repository && !snapshot.head_ref.is_empty() {
                        session_id = tx.query_row(
                            "SELECT MIN(sr.session_id) FROM session_repos sr JOIN sessions s USING(session_id)
                             WHERE sr.workspace_repo_id = ?1 AND sr.branch_name = ?2
                               AND sr.checkout_phase = 'ready' AND s.cleanup_phase = 'active'
                             HAVING COUNT(*) = 1",
                            params![repo_id, snapshot.head_ref], |row| row.get(0),
                        ).optional()?.unwrap_or_default();
                    }
                    let initial_watched = is_new && auto_watch_new;
                    tx.execute(
                        "INSERT INTO pull_requests (
                             pull_request_id, workspace_repo_id, pr_number, title, author, state,
                             base_ref, head_ref, base_oid, head_oid, watched, checks_json, synced_at_ms, url,
                             refresh_error, body, is_draft, review_decision, participating, repo_name,
                             updated_at_ms, notification_fingerprint, session_id
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, '', ?15, ?16, ?17, ?18, ?19, ?13, ?20, NULLIF(?21, ''))
                         ON CONFLICT(workspace_repo_id, pr_number) DO UPDATE SET
                             title = excluded.title, author = excluded.author, state = excluded.state,
                             base_ref = excluded.base_ref, head_ref = excluded.head_ref,
                             base_oid = excluded.base_oid, head_oid = excluded.head_oid,
                             checks_json = excluded.checks_json, synced_at_ms = excluded.synced_at_ms,
                             url = excluded.url, refresh_error = '', body = excluded.body,
                             is_draft = excluded.is_draft, review_decision = excluded.review_decision,
                             participating = excluded.participating, repo_name = excluded.repo_name,
                             updated_at_ms = excluded.updated_at_ms,
                             session_id = excluded.session_id,
                             notification_fingerprint = excluded.notification_fingerprint",
                        params![
                            pr_id,
                            repo_id,
                            snapshot.number,
                            snapshot.title,
                            snapshot.author,
                            snapshot.state,
                            snapshot.base_ref,
                            snapshot.head_ref,
                            snapshot.base_oid,
                            snapshot.head_oid,
                            initial_watched,
                            snapshot.checks_json,
                            now,
                            snapshot.url,
                            snapshot.body,
                            snapshot.is_draft,
                            snapshot.review_decision,
                            snapshot.participating,
                            repo_name,
                            new_fp,
                            session_id,
                        ],
                    )?;
                    snapshot.save_dashboard(tx, repo_id)?;
                    let evt = pr_event(
                        tx,
                        db.workspace_id(),
                        &session_id,
                        &pr_id,
                        if is_new {
                            "pull_request_added"
                        } else {
                            "pull_request_refreshed"
                        },
                    )?;
                    let pr_conv_id: String = tx
                        .query_row(
                            "SELECT conversation_id FROM conversations WHERE pull_request_id = ?1 AND kind = 'pr_review' LIMIT 1",
                            [&pr_id],
                            |r| r.get(0),
                        )
                        .optional()?
                        .unwrap_or_default();
                    let notification = existing
                        .as_ref()
                        .filter(|old_pr| old_pr.watched)
                        .and_then(|old_pr| {
                            build_important_pr_notification(repo_name, old_pr, &snapshot)
                        })
                        .map(|notif| (pr_id.clone(), session_id.clone(), pr_conv_id, notif));
                    Ok(((is_new, initial_watched, notification), Some(evt)))
                },
                |(_, evt)| self.publish(db.workspace_id(), evt.as_ref()),
            )?
            .0;

        if snapshot.state != "open" {
            prune_pr_checkout(db.workspace_dir(), repo_name, snapshot.number);
        }
        if let Some((pr_id, session_id, conv_id, notif)) = notify {
            let source_id = pr_notification_source_id(&pr_id, &notif.event_key, &snapshot.head_oid);
            let _ = self.inbox.upsert_live_item(
                db.workspace_id(),
                &session_id,
                &conv_id,
                PR_UPDATE_SOURCE,
                &source_id,
                notif.severity,
                &notif.title,
                &notif.body,
            );
        }
        Ok((added, newly_watched))
    }

    async fn refresh(
        &self,
        db: &WorkspaceDb,
        pr: PullRequestRecord,
        viewer: Option<&str>,
    ) -> Result<(), HostError> {
        if crate::seed::pull_request::matches(&pr) {
            return Ok(());
        }
        let _guard = self
            .lock(db.workspace_id(), &pr.workspace_repo_id, pr.pr_number)
            .await;
        let repo_meta = db.with_conn(|conn| {
            let Some(current) =
                find_pr(conn, db.workspace_id(), &pr.workspace_repo_id, pr.pr_number)?
            else {
                return Ok(None);
            };
            if current.pull_request_id != pr.pull_request_id {
                return Ok(None);
            }
            let origin = registered_origin_and_name(conn, &pr.workspace_repo_id)?;
            Ok(Some((current, origin)))
        })?;
        let Some((current_pr, origin_and_name)) = repo_meta else {
            return Ok(());
        };
        let origin = origin_and_name.as_ref().map(|(url, _)| url.clone());
        let repo_name = origin_and_name
            .as_ref()
            .map(|(_, name)| name.clone())
            .unwrap_or_else(|| current_pr.repo_name.clone());

        let host = self.github_host_for_workspace(db);
        let snapshot = match origin
            .as_deref()
            .map(|origin| GitHubRepo::from_origin(origin, &host))
        {
            Some(Ok(repo)) => self.fetch(db, &repo, pr.pr_number, viewer).await,
            Some(Err(error)) => Err(error.to_string()),
            None => Err("The repository is no longer registered in this workspace".into()),
        };

        let mut new_state = current_pr.state.clone();
        let mut notification: Option<(String, String, PrNotification)> = None;
        db.with_tx_post_commit(
            |tx| {
                let active_origin = registered_origin(tx, &pr.workspace_repo_id)?;
                let changed = match &snapshot {
                    Ok(snap) if active_origin == origin => {
                        let new_fp = snap.fingerprint();
                        new_state = snap.state.clone();
                        let now = now_ms();
                        let updated = tx.execute(
                            "UPDATE pull_requests
                             SET title = ?1, author = ?2, state = ?3, base_ref = ?4, head_ref = ?5, base_oid = ?6,
                                 head_oid = ?7, checks_json = ?8, synced_at_ms = ?9, url = ?10, refresh_error = '',
                                 body = ?11, is_draft = ?12, review_decision = ?13, participating = ?14,
                                 repo_name = ?15, updated_at_ms = ?9, notification_fingerprint = ?16
                             WHERE pull_request_id = ?17",
                            params![
                                snap.title,
                                snap.author,
                                snap.state,
                                snap.base_ref,
                                snap.head_ref,
                                snap.base_oid,
                                snap.head_oid,
                                snap.checks_json,
                                now,
                                snap.url,
                                snap.body,
                                snap.is_draft,
                                snap.review_decision,
                                snap.participating,
                                repo_name,
                                new_fp,
                                pr.pull_request_id,
                            ],
                        )?;
                        snap.save_dashboard(tx, &pr.workspace_repo_id)?;
                        if current_pr.watched
                            && let Some(notif) =
                                build_important_pr_notification(&repo_name, &current_pr, snap)
                        {
                            let pr_conv_id: String = tx
                                .query_row(
                                    "SELECT conversation_id FROM conversations WHERE pull_request_id = ?1 AND kind = 'pr_review' LIMIT 1",
                                    [&pr.pull_request_id],
                                    |r| r.get(0),
                                )
                                .optional()?
                                .unwrap_or_default();
                            notification = Some((
                                pr_notification_source_id(
                                    &pr.pull_request_id,
                                    &notif.event_key,
                                    &snap.head_oid,
                                ),
                                pr_conv_id,
                                notif,
                            ));
                        }
                        updated
                    }
                    result => {
                        let message = result
                            .as_ref()
                            .err()
                            .cloned()
                            .unwrap_or_else(|| "The registered repository changed during refresh".into());
                        tx.execute(
                            "UPDATE pull_requests SET refresh_error = ?1
                             WHERE pull_request_id = ?2 AND refresh_error != ?1",
                            params![message, pr.pull_request_id],
                        )?
                    }
                };
                if changed == 0 {
                    return Ok(None);
                }
                Ok(Some(pr_event(
                    tx,
                    db.workspace_id(),
                    &current_pr.session_id,
                    &pr.pull_request_id,
                    "pull_request_refreshed",
                )?))
            },
            |event| self.publish(db.workspace_id(), event.as_ref()),
        )?;

        if new_state != "open" && !repo_name.is_empty() {
            prune_pr_checkout(db.workspace_dir(), &repo_name, pr.pr_number);
        }
        if let Some((source_id, conv_id, notif)) = notification {
            let _ = self.inbox.upsert_live_item(
                db.workspace_id(),
                &current_pr.session_id,
                &conv_id,
                PR_UPDATE_SOURCE,
                &source_id,
                notif.severity,
                &notif.title,
                &notif.body,
            );
        }
        Ok(())
    }

    async fn lock(&self, workspace: &str, repo: &str, number: i64) -> OwnedMutexGuard<()> {
        let lock = {
            let mut locks = self.locks.lock().expect("pull request locks");
            locks.retain(|_, lock| lock.strong_count() != 0);
            let key = (workspace.to_owned(), repo.to_owned(), number);
            if let Some(lock) = locks.get(&key).and_then(Weak::upgrade) {
                lock
            } else {
                let lock = Arc::new(tokio::sync::Mutex::new(()));
                locks.insert(key, Arc::downgrade(&lock));
                lock
            }
        };
        lock.lock_owned().await
    }

    fn workspace_profile(
        &self,
        db: &WorkspaceDb,
    ) -> Result<devcroft_next_protocol::v1::Profile, HostError> {
        let profile_id = db
            .profile_id()?
            .ok_or_else(|| HostError::FailedPrecondition("This workspace has no Profile".into()))?;
        self.profiles.get(&profile_id)
    }

    fn github_host_for_workspace(&self, db: &WorkspaceDb) -> String {
        self.workspace_profile(db)
            .map(|profile| profile_github_host(&profile).to_owned())
            .unwrap_or_else(|_| DEFAULT_GITHUB_HOST.to_owned())
    }

    fn gh_for_workspace(&self, db: &WorkspaceDb) -> Result<GitHubCli, HostError> {
        let profile = self.workspace_profile(db)?;
        GitHubCli::for_profile(self.registry.data_root(), &profile)
    }

    async fn viewer_login(&self, db: &WorkspaceDb) -> Result<String, HostError> {
        let gh = self.gh_for_workspace(db)?;
        gh.account(self.registry.data_root()).await
    }

    async fn fetch(
        &self,
        db: &WorkspaceDb,
        repo: &GitHubRepo,
        number: i64,
        viewer: Option<&str>,
    ) -> Result<Snapshot, String> {
        let gh = self.gh_for_workspace(db).map_err(|e| e.to_string())?;
        fetch_pr(self.registry.data_root(), &gh, repo, number, viewer).await
    }

    async fn list_repo_prs(
        &self,
        db: &WorkspaceDb,
        repo: &GitHubRepo,
        viewer: Option<&str>,
        head: Option<&str>,
    ) -> Result<Vec<Snapshot>, String> {
        let gh = self.gh_for_workspace(db).map_err(|e| e.to_string())?;
        let repo_arg = repo.repo_arg();
        let mut args = vec![
            "pr", "list", "--repo", &repo_arg, "--state", "open", "--limit", "50", "--json",
            PR_FIELDS,
        ];
        if let Some(branch) = head {
            args.extend(["--head", branch]);
        }
        let output = run_gh_read(self.registry.data_root(), &gh, &args, MAX_GH_OUTPUT).await?;
        let prs: Vec<GhPullRequest> = serde_json::from_slice(&output)
            .map_err(|_| "GitHub CLI returned an unexpected PR list response")?;
        let mut snapshots = Vec::with_capacity(prs.len());
        for pr in prs {
            if head.is_some_and(|branch| pr.head_ref_name != branch || pr.is_cross_repository) {
                continue;
            }
            if let Ok(snap) = snapshot_from_gh(repo, pr, viewer) {
                snapshots.push(snap);
            }
        }
        hydrate_thread_counts(self.registry.data_root(), &gh, repo, &mut snapshots).await;
        Ok(snapshots)
    }

    fn publish(&self, workspace: &str, event: Option<&EventEnvelope>) -> Result<(), HostError> {
        if let Some(event) = event {
            self.events.publish_workspace(workspace, event.clone());
        }
        Ok(())
    }
}

pub(crate) fn pr_checkout_dir(workspace_dir: &Path, repo_name: &str, pr_number: i64) -> PathBuf {
    workspace_dir
        .join("pr-checkouts")
        .join(repo_name)
        .join(pr_number.to_string())
}

pub(crate) fn ensure_empty_pr_checkout_dir(
    workspace_dir: &Path,
    repo_name: &str,
    pr_number: i64,
) -> Result<PathBuf, HostError> {
    let dir = pr_checkout_dir(workspace_dir, repo_name, pr_number);
    if !dir.exists() {
        fs::create_dir_all(&dir).map_err(|err| {
            HostError::Internal(anyhow::anyhow!(
                "create PR checkout directory {}: {err}",
                dir.display()
            ))
        })?;
    }
    Ok(dir)
}

fn prune_pr_checkout(workspace_dir: &Path, repo_name: &str, pr_number: i64) {
    let dir = pr_checkout_dir(workspace_dir, repo_name, pr_number);
    if fs::symlink_metadata(&dir).is_ok() {
        let _ = fs::remove_dir_all(&dir);
    }
}

fn materialize_pr_checkout_blocking(
    checkout_dir: &Path,
    discovery_dir: &Path,
    clone_url: &str,
    pr_number: i64,
    head_oid: &str,
    git_identity: &ProfileGitIdentity,
) -> Result<bool, HostError> {
    fs::create_dir_all(checkout_dir).map_err(|err| {
        HostError::Internal(anyhow::anyhow!(
            "create PR checkout dir {}: {err}",
            checkout_dir.display()
        ))
    })?;

    let ssh_command = git_identity.ssh_command();
    let git_dir = checkout_dir.join(".git");
    if git_dir.exists() {
        if let Ok(out) = StdCommand::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(checkout_dir)
            .output()
            && out.status.success()
            && String::from_utf8_lossy(&out.stdout).trim() == head_oid
        {
            git_identity.apply_to_repo(checkout_dir)?;
            return Ok(true);
        }
    } else {
        run_git(checkout_dir, &["init", "-q"], None)?;
        if discovery_dir.join(".git").exists() {
            let objects = discovery_dir.join(".git/objects");
            if objects.is_dir() {
                let alternates = checkout_dir.join(".git/objects/info/alternates");
                if let Some(parent) = alternates.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                let _ = fs::write(&alternates, format!("{}\n", objects.display()));
            }
        }
        run_git(checkout_dir, &["remote", "add", "origin", clone_url], None)?;
    }

    let refspec = format!("+refs/pull/{pr_number}/head:refs/remotes/origin/pr-{pr_number}");
    // Try fetching from origin first; if the test uses a local discovery clone that already has
    // the commit object (e.g. fake GitHub URL), fall back to checking out directly when present.
    let fetch_res = run_git(
        checkout_dir,
        &["fetch", "--no-tags", "origin", &refspec],
        ssh_command,
    );
    if let Err(fetch_err) = fetch_res {
        let has_obj = StdCommand::new("git")
            .args(["cat-file", "-e", &format!("{head_oid}^{{commit}}")])
            .current_dir(checkout_dir)
            .status()
            .is_ok_and(|s| s.success());
        if !has_obj {
            return Err(fetch_err);
        }
    }
    run_git(
        checkout_dir,
        &["checkout", "--detach", "--force", head_oid],
        None,
    )?;
    git_identity.apply_to_repo(checkout_dir)?;
    Ok(false)
}

fn run_git(cwd: &Path, args: &[&str], ssh_command: Option<&str>) -> Result<(), HostError> {
    let mut cmd = StdCommand::new("git");
    cmd.args(args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0");
    if let Some(ssh) = ssh_command.map(str::trim).filter(|s| !s.is_empty()) {
        cmd.env("GIT_SSH_COMMAND", ssh);
    }
    let out = cmd
        .output()
        .map_err(|err| HostError::Internal(anyhow::anyhow!("run git {:?}: {err}", args)))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(HostError::FailedPrecondition(format!(
            "git {} failed: {}",
            args.join(" "),
            stderr.trim()
        )));
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
struct PrNotification {
    event_key: &'static str,
    severity: &'static str,
    title: String,
    body: String,
}

fn pr_notification_source_id(pull_request_id: &str, event_key: &str, head_oid: &str) -> String {
    let short_head = &head_oid[..head_oid.len().min(7)];
    if short_head.is_empty() {
        format!("{pull_request_id}:{event_key}")
    } else {
        format!("{pull_request_id}:{event_key}:{short_head}")
    }
}

/// Returns a notification only for high-signal PR lifecycle and review milestones
/// (merged, closed, reopened, approved, changes requested, review requested, or ready for review).
/// Routine updates such as new commits, check runs, comments, or metadata edits return `None`.
fn build_important_pr_notification(
    repo_name: &str,
    old: &PullRequestRecord,
    new: &Snapshot,
) -> Option<PrNotification> {
    if old.state.is_empty() {
        return None;
    }

    let make = |event_key: &'static str, severity: &'static str, title: String, detail: &str| {
        PrNotification {
            event_key,
            severity,
            title,
            body: format!("{repo_name}#{} ({}): {detail}", new.number, new.title),
        }
    };

    if old.state != new.state {
        match new.state.as_str() {
            "merged" => {
                return Some(make(
                    "merged",
                    "info",
                    format!("PR #{} merged", new.number),
                    "merged",
                ));
            }
            "closed" => {
                return Some(make(
                    "closed",
                    "info",
                    format!("PR #{} closed", new.number),
                    "closed",
                ));
            }
            "open" if old.state == "closed" => {
                return Some(make(
                    "reopened",
                    "info",
                    format!("PR #{} reopened", new.number),
                    "reopened",
                ));
            }
            _ => {}
        }
    }

    if new.state != "open" {
        return None;
    }

    if old.review_decision != new.review_decision {
        match new.review_decision.as_str() {
            "APPROVED" => {
                return Some(make(
                    "approved",
                    "info",
                    format!("PR #{} approved", new.number),
                    "approved",
                ));
            }
            "CHANGES_REQUESTED" => {
                return Some(make(
                    "changes_requested",
                    "attention",
                    format!("Changes requested on PR #{}", new.number),
                    "changes requested",
                ));
            }
            _ => {}
        }
    }

    if new.authored_by_me.is_some() && !old.review_requested && new.review_requested {
        return Some(make(
            "review_requested",
            "attention",
            format!("Review requested on PR #{}", new.number),
            "review requested",
        ));
    }

    if old.is_draft && !new.is_draft {
        return Some(make(
            "ready_for_review",
            "info",
            format!("PR #{} ready for review", new.number),
            "ready for review",
        ));
    }

    None
}

fn pr_event(
    tx: &Transaction<'_>,
    workspace: &str,
    session: &str,
    pr: &str,
    kind: &str,
) -> Result<EventEnvelope, HostError> {
    append_stream_event(
        tx,
        &format!("workspace:{workspace}"),
        kind,
        &json!({
            "session_id": session, "pull_request_id": pr,
        }),
    )
}

fn validate_link_owner(pr: Option<&PullRequestRecord>, session_id: &str) -> Result<(), HostError> {
    if pr.is_some_and(|pr| !pr.session_id.is_empty() && pr.session_id != session_id) {
        return Err(HostError::FailedPrecondition(
            "This PR is linked to another session. Unlink it from that session first.".into(),
        ));
    }
    Ok(())
}

fn registered_origin(conn: &Connection, repo: &str) -> Result<Option<String>, HostError> {
    Ok(conn
        .query_row(
            "SELECT clone_url FROM workspace_repos WHERE workspace_repo_id = ?1 AND removed_at_ms IS NULL",
            [repo],
            |row| row.get(0),
        )
        .optional()?)
}

fn registered_origin_and_name(
    conn: &Connection,
    repo: &str,
) -> Result<Option<(String, String)>, HostError> {
    Ok(conn
        .query_row(
            "SELECT clone_url, repo_name FROM workspace_repos WHERE workspace_repo_id = ?1 AND removed_at_ms IS NULL",
            [repo],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

fn list_active_workspace_repos(
    db: &WorkspaceDb,
) -> Result<Vec<(String, String, String)>, HostError> {
    db.with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT workspace_repo_id, repo_name, clone_url
             FROM workspace_repos
             WHERE removed_at_ms IS NULL
             ORDER BY repo_name ASC",
        )?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    })
}

fn resolve_pr_input(
    active_repos: &[(String, String, String)],
    requested_repo_id: &str,
    input: &str,
    host: &str,
) -> Result<(String, String, GitHubRepo, i64), HostError> {
    let trimmed = input.trim();

    // 1. Full GitHub PR URL: https://<host>/owner/repo/pull/82
    if let Some((parsed_repo, number)) = GitHubRepo::parse_url(trimmed, host) {
        let matched = active_repos.iter().find(|(_, _, clone_url)| {
            GitHubRepo::from_origin(clone_url, host)
                .ok()
                .is_some_and(|r| r == parsed_repo)
        });
        let (repo_id, repo_name, _) = matched.ok_or_else(|| {
            HostError::InvalidArgument(format!(
                "Repository '{}' is not attached to this workspace",
                parsed_repo.slug
            ))
        })?;
        return Ok((repo_id.clone(), repo_name.clone(), parsed_repo, number));
    }

    // 2. Shorthand reference: repo-name#82 or owner/repo#82
    if let Some((repo_ref, num_part)) = trimmed.split_once('#') {
        let repo_ref = repo_ref.trim();
        let num_part = num_part.trim();
        if !repo_ref.is_empty() {
            let number = positive_number(num_part).ok_or_else(|| {
                HostError::InvalidArgument("Enter a valid positive PR number after '#'".into())
            })?;
            let parsed_owner_repo = GitHubRepo::parse_repo(repo_ref, host);
            let matched = active_repos.iter().find(|(_, repo_name, clone_url)| {
                repo_name.eq_ignore_ascii_case(repo_ref)
                    || parsed_owner_repo.as_ref().is_some_and(|target| {
                        GitHubRepo::from_origin(clone_url, host)
                            .ok()
                            .is_some_and(|r| &r == target)
                    })
            });
            let (repo_id, repo_name, clone_url) = matched.ok_or_else(|| {
                HostError::InvalidArgument(format!(
                    "Repository '{repo_ref}' is not attached to this workspace"
                ))
            })?;
            let gh_repo = GitHubRepo::from_origin(clone_url, host)?;
            return Ok((repo_id.clone(), repo_name.clone(), gh_repo, number));
        }
    }

    // 3. Plain number or #number using the selected repository
    let num_str = trimmed.strip_prefix('#').unwrap_or(trimmed).trim();
    let number = positive_number(num_str).ok_or_else(|| {
        HostError::InvalidArgument(
            "Enter a GitHub PR URL, repo#number reference, or positive PR number".into(),
        )
    })?;

    let selected = if !requested_repo_id.is_empty() {
        active_repos
            .iter()
            .find(|(id, _, _)| id == requested_repo_id)
            .ok_or_else(|| {
                HostError::FailedPrecondition(
                    "Selected repository is not active in this workspace".into(),
                )
            })?
    } else if active_repos.len() == 1 {
        &active_repos[0]
    } else {
        return Err(HostError::InvalidArgument(
            "Select a repository for this PR number".into(),
        ));
    };

    let gh_repo = GitHubRepo::from_origin(&selected.2, host)?;
    Ok((selected.0.clone(), selected.1.clone(), gh_repo, number))
}

fn list_watch_rules_db(db: &WorkspaceDb) -> Result<Vec<PrWatchRuleRecord>, HostError> {
    db.with_conn(|conn| {
        let mut stmt = conn.prepare(&format!(
            "SELECT {WATCH_RULE_COLUMNS} FROM pr_watch_rules ORDER BY created_at_ms ASC, rule_id ASC"
        ))?;
        let rows = stmt
            .query_map([], |r| decode_watch_rule(db.workspace_id(), r))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    })
}

fn find_watch_rule_by_id(
    conn: &Connection,
    workspace_id: &str,
    rule_id: &str,
) -> Result<Option<PrWatchRuleRecord>, HostError> {
    Ok(conn
        .query_row(
            &format!("SELECT {WATCH_RULE_COLUMNS} FROM pr_watch_rules WHERE rule_id = ?1"),
            [rule_id],
            |r| decode_watch_rule(workspace_id, r),
        )
        .optional()?)
}

fn decode_watch_rule(workspace_id: &str, row: &Row<'_>) -> rusqlite::Result<PrWatchRuleRecord> {
    Ok(PrWatchRuleRecord {
        rule_id: row.get(0)?,
        workspace_id: workspace_id.to_owned(),
        rule_kind: row.get(1)?,
        workspace_repo_id: row.get(2)?,
        match_value: row.get(3)?,
        auto_watch: row.get(4)?,
        include_drafts: row.get(5)?,
        enabled: row.get(6)?,
        created_at_ms: row.get(7)?,
        updated_at_ms: row.get(8)?,
    })
}

fn rule_matches_snapshot(
    rule: &PrWatchRuleRecord,
    repo_id: &str,
    snapshot: &Snapshot,
    viewer: Option<&str>,
) -> bool {
    if !rule.enabled {
        return false;
    }
    if !rule.workspace_repo_id.is_empty() && rule.workspace_repo_id != repo_id {
        return false;
    }
    if snapshot.is_draft && !rule.include_drafts {
        return false;
    }
    match rule.rule_kind.as_str() {
        "authored_by_me" => viewer.is_some_and(|v| snapshot.author.eq_ignore_ascii_case(v)),
        "review_requested" => snapshot.review_requested,
        "all_in_repo" => true,
        "author" => {
            let target = rule.match_value.trim().trim_start_matches('@');
            !target.is_empty() && snapshot.author.eq_ignore_ascii_case(target)
        }
        "label" => {
            let target = rule.match_value.trim();
            !target.is_empty()
                && snapshot
                    .labels
                    .iter()
                    .any(|label| label.eq_ignore_ascii_case(target))
        }
        _ => false,
    }
}

fn find_pr(
    conn: &Connection,
    workspace: &str,
    repo: &str,
    number: i64,
) -> Result<Option<PullRequestRecord>, HostError> {
    Ok(conn
        .query_row(
            &format!(
                "SELECT {PR_COLUMNS} FROM pull_requests WHERE workspace_repo_id = ?1 AND pr_number = ?2"
            ),
            params![repo, number],
            |row| decode_pr(workspace, row),
        )
        .optional()?)
}

pub(crate) fn find_pr_by_id(
    conn: &Connection,
    workspace: &str,
    pull_request_id: &str,
) -> Result<Option<PullRequestRecord>, HostError> {
    Ok(conn
        .query_row(
            &format!("SELECT {PR_COLUMNS} FROM pull_requests WHERE pull_request_id = ?1"),
            [pull_request_id],
            |row| decode_pr(workspace, row),
        )
        .optional()?)
}

fn list_filtered(
    db: &WorkspaceDb,
    session: &str,
    state: &str,
    watched_only: bool,
    author: &str,
    participating_only: bool,
    repo_id: &str,
) -> Result<Vec<PullRequestRecord>, HostError> {
    db.with_conn(|conn| {
        let mut stmt = conn.prepare(&format!(
            "SELECT {PR_COLUMNS} FROM pull_requests
             WHERE (?1 = '' OR session_id = ?1)
               AND (?2 = '' OR state = ?2)
               AND (?3 = 0 OR watched = 1)
               AND (?4 = '' OR LOWER(author) = LOWER(?4))
               AND (?5 = 0 OR participating = 1)
               AND (?6 = '' OR workspace_repo_id = ?6)
             ORDER BY watched DESC, updated_at_ms DESC, workspace_repo_id, pr_number"
        ))?;
        let records = stmt.query_map(
            params![
                session,
                state,
                watched_only,
                author,
                participating_only,
                repo_id
            ],
            |row| decode_pr(db.workspace_id(), row),
        )?;
        Ok(records.collect::<Result<_, _>>()?)
    })
}

fn decode_pr(workspace: &str, row: &Row<'_>) -> rusqlite::Result<PullRequestRecord> {
    Ok(PullRequestRecord {
        pull_request_id: row.get(0)?,
        task_ids: serde_json::from_str(&row.get::<_, String>(22)?).unwrap_or_default(),
        workspace_id: workspace.to_owned(),
        workspace_repo_id: row.get(1)?,
        pr_number: row.get(2)?,
        title: row.get(3)?,
        author: row.get(4)?,
        state: row.get(5)?,
        base_ref: row.get(6)?,
        head_ref: row.get(7)?,
        base_oid: row.get(8)?,
        head_oid: row.get(9)?,
        watched: row.get(10)?,
        session_id: row.get::<_, Option<String>>(11)?.unwrap_or_default(),
        checks_json: row.get(12)?,
        synced_at_ms: row.get(13)?,
        url: row.get(14)?,
        refresh_error: row.get(15)?,
        body: row.get(16)?,
        is_draft: row.get(17)?,
        review_decision: row.get(18)?,
        participating: row.get(19)?,
        authored_by_me: row.get("authored_by_me")?,
        review_requested: row.get("review_requested")?,
        labels: serde_json::from_str(&row.get::<_, String>("labels_json")?).unwrap_or_default(),
        additions: row.get("additions")?,
        deletions: row.get("deletions")?,
        unresolved_threads: row
            .get::<_, Option<i64>>("unresolved_threads")?
            .unwrap_or_default(),
        repo_name: row.get(20)?,
        updated_at_ms: row.get(21)?,
    })
}

fn list_drafts_conn(
    conn: &Connection,
    pull_request_id: &str,
) -> Result<Vec<PrDraftCommentRecord>, HostError> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {DRAFT_COLUMNS} FROM pr_draft_comments
         WHERE pull_request_id = ?1
         ORDER BY created_at_ms ASC, draft_id ASC"
    ))?;
    let rows = stmt
        .query_map([pull_request_id], decode_draft)?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn load_draft_conn(conn: &Connection, draft_id: &str) -> Result<PrDraftCommentRecord, HostError> {
    conn.query_row(
        &format!("SELECT {DRAFT_COLUMNS} FROM pr_draft_comments WHERE draft_id = ?1"),
        [draft_id],
        decode_draft,
    )
    .optional()?
    .ok_or_else(|| HostError::NotFound(format!("draft comment '{draft_id}' not found")))
}

fn decode_draft(row: &Row<'_>) -> rusqlite::Result<PrDraftCommentRecord> {
    Ok(PrDraftCommentRecord {
        draft_id: row.get(0)?,
        pull_request_id: row.get(1)?,
        author_kind: row.get(2)?,
        head_oid: row.get(3)?,
        file_path: row.get(4)?,
        line_start: row.get(5)?,
        line_end: row.get(6)?,
        side: row.get(7)?,
        body: row.get(8)?,
        status: row.get(9)?,
        created_at_ms: row.get(10)?,
        submit_command_id: row.get(11)?,
        github_comment_id: row.get(12)?,
        github_review_id: row.get(13)?,
        submit_error: row.get(14)?,
        updated_at_ms: row.get(15)?,
    })
}

#[derive(PartialEq, Eq)]
struct GitHubRepo {
    host: String,
    slug: String,
}

impl GitHubRepo {
    fn repo_arg(&self) -> String {
        format!("{}/{}", self.host, self.slug)
    }

    fn pr_url(&self, number: i64) -> String {
        format!("https://{}/{}/pull/{number}", self.host, self.slug)
    }

    fn from_origin(origin: &str, expected_host: &str) -> Result<Self, HostError> {
        let expected_host = expected_host.trim().to_ascii_lowercase();
        let git_at_host = format!("git@{expected_host}");
        let path = if let Some((scheme, rest)) = origin.split_once("://") {
            rest.split_once('/').and_then(|(host, path)| {
                let allowed = match scheme {
                    "https" | "git" => host.eq_ignore_ascii_case(&expected_host),
                    "ssh" => {
                        host.eq_ignore_ascii_case(&git_at_host)
                            || (expected_host == DEFAULT_GITHUB_HOST
                                && host.eq_ignore_ascii_case("git@ssh.github.com:443"))
                    }
                    _ => false,
                };
                allowed.then_some(path)
            })
        } else {
            origin
                .split_once(':')
                .and_then(|(host, path)| host.eq_ignore_ascii_case(&git_at_host).then_some(path))
        };
        path.and_then(|path| {
            let path = path.trim_end_matches('/');
            Self::parse_repo(path.strip_suffix(".git").unwrap_or(path), &expected_host)
        })
        .ok_or_else(|| {
            HostError::FailedPrecondition(format!(
                "This repository needs a {expected_host} origin to link a PR"
            ))
        })
    }

    fn parse_repo(path: &str, host: &str) -> Option<Self> {
        let (owner, repo) = path.split_once('/')?;
        let valid = |name: &str| {
            !name.is_empty()
                && !matches!(name, "." | "..")
                && name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
        };
        (valid(owner) && valid(repo)).then(|| Self {
            host: host.to_ascii_lowercase(),
            slug: path.to_ascii_lowercase(),
        })
    }

    fn parse_url(url: &str, expected_host: &str) -> Option<(Self, i64)> {
        let (host, path) = url.strip_prefix("https://")?.split_once('/')?;
        if !host.eq_ignore_ascii_case(expected_host) {
            return None;
        }
        let path = path.split(['?', '#']).next()?.trim_end_matches('/');
        let (repo, number) = path.split_once("/pull/")?;
        Some((
            Self::parse_repo(repo, expected_host)?,
            positive_number(number)?,
        ))
    }
}

fn positive_number(input: &str) -> Option<i64> {
    input
        .bytes()
        .all(|byte| byte.is_ascii_digit())
        .then(|| input.parse::<i64>().ok())
        .flatten()
        .filter(|number| *number > 0)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhPullRequest {
    number: i64,
    url: String,
    title: String,
    #[serde(default)]
    body: String,
    author: Option<GhAuthor>,
    state: String,
    #[serde(default)]
    is_draft: bool,
    #[serde(default)]
    review_decision: String,
    base_ref_name: String,
    head_ref_name: String,
    #[serde(default)]
    is_cross_repository: bool,
    base_ref_oid: String,
    head_ref_oid: String,
    status_check_rollup: Option<Vec<GhCheck>>,
    #[serde(default)]
    assignees: Vec<GhAuthor>,
    #[serde(default)]
    review_requests: Vec<Value>,
    #[serde(default)]
    reviews: Vec<Value>,
    #[serde(default)]
    comments: Vec<Value>,
    #[serde(default)]
    labels: Vec<GhLabel>,
    #[serde(default)]
    additions: i64,
    #[serde(default)]
    deletions: i64,
}

#[derive(Deserialize)]
struct GhLabel {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct GhAuthor {
    #[serde(default)]
    login: String,
}

#[derive(Deserialize)]
#[serde(tag = "__typename")]
enum GhCheck {
    CheckRun {
        name: String,
        status: String,
        conclusion: String,
        #[serde(rename = "workflowName", default)]
        workflow_name: String,
        #[serde(rename = "startedAt")]
        started_at: Option<String>,
        #[serde(rename = "completedAt")]
        completed_at: Option<String>,
    },
    StatusContext {
        context: String,
        state: String,
    },
}

#[derive(Serialize)]
struct Check {
    name: String,
    status: &'static str,
    #[serde(rename = "durationSeconds", skip_serializing_if = "Option::is_none")]
    duration_seconds: Option<i64>,
}

impl From<GhCheck> for Check {
    fn from(check: GhCheck) -> Self {
        match check {
            GhCheck::CheckRun {
                name,
                status,
                conclusion,
                workflow_name,
                started_at,
                completed_at,
            } => {
                let start = parse_iso_ms(started_at.as_deref());
                let end = parse_iso_ms(completed_at.as_deref());
                let duration_seconds = (status == "COMPLETED" && start > 0 && end >= start)
                    .then_some((end - start) / 1000);
                let status = match (status.as_str(), conclusion.as_str()) {
                    ("COMPLETED", "SUCCESS" | "NEUTRAL" | "SKIPPED") => "passed",
                    ("COMPLETED", _) => "failed",
                    _ => "pending",
                };
                let name = if workflow_name.is_empty() {
                    name
                } else {
                    format!("{workflow_name} / {name}")
                };
                Self {
                    name,
                    status,
                    duration_seconds,
                }
            }
            GhCheck::StatusContext { context, state } => {
                let status = match state.as_str() {
                    "SUCCESS" => "passed",
                    "ERROR" | "FAILURE" => "failed",
                    _ => "pending",
                };
                Self {
                    name: context,
                    status,
                    duration_seconds: None,
                }
            }
        }
    }
}

struct Snapshot {
    is_cross_repository: bool,
    number: i64,
    url: String,
    title: String,
    body: String,
    author: String,
    state: String,
    is_draft: bool,
    review_decision: String,
    participating: bool,
    authored_by_me: Option<bool>,
    additions: i64,
    deletions: i64,
    unresolved_threads: Option<i64>,
    review_requested: bool,
    labels: Vec<String>,
    base_ref: String,
    head_ref: String,
    base_oid: String,
    head_oid: String,
    checks_json: String,
    review_count: usize,
}

impl Snapshot {
    fn save_dashboard(&self, tx: &Connection, repo: &str) -> Result<(), HostError> {
        tx.execute(
            "UPDATE pull_requests SET authored_by_me=COALESCE(?1, authored_by_me),
            review_requested=COALESCE(?2, review_requested),
            labels_json=?3, additions=?4, deletions=?5,
            unresolved_threads=COALESCE(?6, unresolved_threads)
            WHERE workspace_repo_id=?7 AND pr_number=?8",
            params![
                self.authored_by_me,
                self.authored_by_me.map(|_| self.review_requested),
                serde_json::to_string(&self.labels)?,
                self.additions,
                self.deletions,
                self.unresolved_threads,
                repo,
                self.number
            ],
        )?;
        Ok(())
    }

    fn fingerprint(&self) -> String {
        hash_payload(&json!([
            self.state,
            self.review_decision,
            self.is_draft,
            self.review_requested,
        ]))
    }
}

fn snapshot_from_gh(
    repo: &GitHubRepo,
    pr: GhPullRequest,
    viewer: Option<&str>,
) -> Result<Snapshot, String> {
    let state = match pr.state.as_str() {
        "OPEN" => "open",
        "CLOSED" => "closed",
        "MERGED" => "merged",
        _ => return Err("GitHub CLI returned an unexpected PR state".into()),
    };
    if pr.head_ref_oid.is_empty() || pr.base_ref_oid.is_empty() {
        return Err("GitHub CLI returned a PR without its base or head commit".into());
    }
    let author = pr.author.map(|a| a.login).unwrap_or_default();
    let review_requested = viewer.is_some_and(|v| {
        pr.review_requests.iter().any(|r| {
            r.get("login")
                .and_then(Value::as_str)
                .is_some_and(|l| l.eq_ignore_ascii_case(v))
        })
    });
    let participating = viewer.is_some_and(|v| {
        author.eq_ignore_ascii_case(v)
            || pr.assignees.iter().any(|a| a.login.eq_ignore_ascii_case(v))
            || review_requested
            || pr.reviews.iter().any(|r| {
                r.pointer("/author/login")
                    .and_then(Value::as_str)
                    .is_some_and(|l| l.eq_ignore_ascii_case(v))
            })
            || pr.comments.iter().any(|c| {
                c.pointer("/author/login")
                    .and_then(Value::as_str)
                    .is_some_and(|l| l.eq_ignore_ascii_case(v))
            })
    });
    let labels: Vec<String> = pr
        .labels
        .into_iter()
        .map(|l| l.name)
        .filter(|n| !n.is_empty())
        .collect();
    let checks: Vec<_> = pr
        .status_check_rollup
        .unwrap_or_default()
        .into_iter()
        .map(Check::from)
        .collect();
    Ok(Snapshot {
        is_cross_repository: pr.is_cross_repository,
        number: pr.number,
        url: repo.pr_url(pr.number),
        title: pr.title,
        body: pr.body,
        authored_by_me: viewer.map(|v| author.eq_ignore_ascii_case(v)),
        additions: pr.additions,
        deletions: pr.deletions,
        unresolved_threads: None,
        author,
        state: state.into(),
        is_draft: pr.is_draft,
        review_decision: pr.review_decision,
        participating,
        review_requested,
        labels,
        base_ref: pr.base_ref_name,
        head_ref: pr.head_ref_name,
        base_oid: pr.base_ref_oid,
        head_oid: pr.head_ref_oid,
        checks_json: serde_json::to_string(&checks).map_err(|_| "Could not encode PR checks")?,
        review_count: pr.reviews.len(),
    })
}

async fn fetch_pr(
    cwd: &Path,
    gh: &GitHubCli,
    repo: &GitHubRepo,
    number: i64,
    viewer: Option<&str>,
) -> Result<Snapshot, String> {
    let repo_arg = repo.repo_arg();
    let output = run_gh_read(
        cwd,
        gh,
        &[
            "pr",
            "view",
            &number.to_string(),
            "--repo",
            &repo_arg,
            "--json",
            PR_FIELDS,
        ],
        MAX_GH_OUTPUT,
    )
    .await?;
    let pr: GhPullRequest = serde_json::from_slice(&output)
        .map_err(|_| "GitHub CLI returned an unexpected PR response")?;
    if pr.number != number
        || !GitHubRepo::parse_url(&pr.url, &repo.host)
            .is_some_and(|(target, found)| &target == repo && found == number)
    {
        return Err(
            "GitHub CLI returned a PR from a different repository or with a different number"
                .into(),
        );
    }
    let mut snapshot = snapshot_from_gh(repo, pr, viewer)?;
    hydrate_thread_counts(cwd, gh, repo, std::slice::from_mut(&mut snapshot)).await;
    Ok(snapshot)
}

// Batch the first page across the repository. Only unusually long discussions
// need another request. Leave the last successful count intact on API failure.
async fn hydrate_thread_counts(
    cwd: &Path,
    gh: &GitHubCli,
    repo: &GitHubRepo,
    snapshots: &mut [Snapshot],
) {
    let Some((owner, name)) = repo.slug.split_once('/') else {
        return;
    };
    let mut pending = Vec::new();
    for (i, pr) in snapshots.iter_mut().enumerate() {
        if pr.review_count == 0 {
            pr.unresolved_threads = Some(0);
        } else {
            pending.push((i, None::<String>, 0_i64));
        }
    }
    while !pending.is_empty() {
        let mut query = String::from(
            "query($owner:String!, $name:String!) { repository(owner:$owner, name:$name) {",
        );
        for (i, cursor, _) in &pending {
            let number = snapshots[*i].number;
            let after = json!(cursor);
            query.push_str(&format!(
                "p{i}:pullRequest(number:{number}) {{
                reviewThreads(first:100, after:{after}) {{
                    nodes {{ isResolved }} pageInfo {{ hasNextPage endCursor }}
                }}
            }}"
            ));
        }
        query.push_str("}}");
        let Ok(page) = run_gh_write_json(
            cwd,
            gh,
            "graphql",
            &json!({
                "query": query, "variables": {"owner": owner, "name": name}
            }),
        )
        .await
        else {
            return;
        };
        pending.retain_mut(|(i, cursor, count)| {
            let threads = &page["data"]["repository"][format!("p{i}")]["reviewThreads"];
            let Some(nodes) = threads["nodes"].as_array() else {
                return false;
            };
            *count += nodes.iter().filter(|n| n["isResolved"] == false).count() as i64;
            let info = &threads["pageInfo"];
            if info["hasNextPage"] == false {
                snapshots[*i].unresolved_threads = Some(*count);
                return false;
            }
            let Some(next) = info["endCursor"].as_str() else {
                return false;
            };
            if cursor.as_deref() == Some(next) {
                return false;
            }
            *cursor = Some(next.to_owned());
            true
        });
    }
}

async fn run_gh_read(
    cwd: &Path,
    gh: &GitHubCli,
    args: &[&str],
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    let mut command = gh
        .read_command(cwd, args)
        .await
        .map_err(|error| error.to_string())?;
    let mut child = command.spawn().map_err(|_| "Could not start GitHub CLI")?;
    let stdout = child.stdout.take().expect("piped GitHub stdout");
    let stderr = child.stderr.take().expect("piped GitHub stderr");
    let (status, output, diagnostics) = timeout(Duration::from_secs(20), async {
        tokio::try_join!(
            child.wait(),
            read_prefix(stdout, max_bytes + 1),
            read_prefix(stderr, 8192)
        )
    })
    .await
    .map_err(|_| "GitHub did not respond in time")?
    .map_err(|_| "Could not read the GitHub CLI response")?;
    if output.len() > max_bytes {
        return Err("The GitHub response exceeded the supported size".into());
    }
    if !status.success() {
        return Err(gh_error(status.code(), &diagnostics).into());
    }
    Ok(output)
}

async fn run_gh_write_json(
    cwd: &Path,
    gh: &GitHubCli,
    endpoint: &str,
    payload: &Value,
) -> Result<Value, String> {
    run_gh_api_json(cwd, gh, "POST", endpoint, payload).await
}

async fn run_gh_api_json(
    cwd: &Path,
    gh: &GitHubCli,
    method: &str,
    endpoint: &str,
    payload: &Value,
) -> Result<Value, String> {
    let mut command = gh
        .write_command(
            cwd,
            &[
                "api",
                "--hostname",
                gh.host(),
                "--method",
                method,
                endpoint,
                "--input",
                "-",
            ],
        )
        .await
        .map_err(|error| error.to_string())?;
    let mut child = command.spawn().map_err(|_| "Could not start GitHub CLI")?;
    let mut stdin = child.stdin.take().expect("piped GitHub stdin");
    let body_bytes = serde_json::to_vec(payload).map_err(|_| "Could not encode GitHub payload")?;
    stdin
        .write_all(&body_bytes)
        .await
        .map_err(|_| "Could not write payload to GitHub CLI")?;
    drop(stdin);

    let stdout = child.stdout.take().expect("piped GitHub stdout");
    let stderr = child.stderr.take().expect("piped GitHub stderr");
    let (status, output, diagnostics) = timeout(Duration::from_secs(20), async {
        tokio::try_join!(
            child.wait(),
            read_prefix(stdout, MAX_GH_OUTPUT + 1),
            read_prefix(stderr, 8192)
        )
    })
    .await
    .map_err(|_| "GitHub did not respond in time")?
    .map_err(|_| "Could not read the GitHub CLI response")?;
    if !status.success() {
        return Err(gh_error(status.code(), &diagnostics).into());
    }
    if output.iter().all(|b| b.is_ascii_whitespace()) {
        return Ok(json!({}));
    }
    serde_json::from_slice(&output).map_err(|_| "GitHub CLI returned invalid JSON response".into())
}

fn graphql_error_message(resp: &Value) -> Option<String> {
    let errors = resp.get("errors")?.as_array()?;
    let msgs: Vec<&str> = errors
        .iter()
        .filter_map(|e| e.get("message").and_then(Value::as_str))
        .filter(|s| !s.trim().is_empty())
        .collect();
    if msgs.is_empty() {
        None
    } else {
        Some(msgs.join("; "))
    }
}

async fn find_open_pr_for_head_and_base(
    cwd: &Path,
    gh: &GitHubCli,
    repo: &GitHubRepo,
    head: &str,
    base: &str,
) -> Option<Value> {
    let owner = repo.slug.split_once('/').map(|(o, _)| o)?;
    let ep = format!(
        "repos/{}/pulls?head={owner}:{head}&base={base}&state=open",
        repo.slug
    );
    let out = run_gh_read(
        cwd,
        gh,
        &["api", &ep, "--hostname", gh.host()],
        MAX_GH_OUTPUT,
    )
    .await
    .ok()?;
    let arr: Vec<Value> = serde_json::from_slice(&out).ok()?;
    arr.into_iter().find(|v| {
        v.pointer("/head/ref").and_then(Value::as_str) == Some(head)
            && v.pointer("/base/ref").and_then(Value::as_str) == Some(base)
    })
}

fn snapshot_from_rest_pr(
    v: &Value,
    number: i64,
    fallback_title: &str,
    fallback_body: &str,
    fallback_head: &str,
    fallback_base: &str,
    fallback_draft: bool,
) -> Snapshot {
    let state = match v["state"]
        .as_str()
        .unwrap_or("open")
        .to_ascii_lowercase()
        .as_str()
    {
        "merged" => "merged".to_owned(),
        "closed" => {
            if v["merged_at"].as_str().is_some() {
                "merged".to_owned()
            } else {
                "closed".to_owned()
            }
        }
        _ => "open".to_owned(),
    };
    Snapshot {
        is_cross_repository: true,
        number,
        url: v["html_url"].as_str().unwrap_or_default().to_owned(),
        title: v["title"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback_title)
            .to_owned(),
        body: v["body"].as_str().unwrap_or(fallback_body).to_owned(),
        author: v
            .pointer("/user/login")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        state,
        is_draft: v["draft"].as_bool().unwrap_or(fallback_draft),
        review_decision: String::new(),
        participating: true,
        authored_by_me: Some(true),
        additions: v["additions"].as_i64().unwrap_or_default(),
        deletions: v["deletions"].as_i64().unwrap_or_default(),
        unresolved_threads: None,
        review_requested: false,
        labels: Vec::new(),
        base_ref: v
            .pointer("/base/ref")
            .and_then(Value::as_str)
            .unwrap_or(fallback_base)
            .to_owned(),
        head_ref: v
            .pointer("/head/ref")
            .and_then(Value::as_str)
            .unwrap_or(fallback_head)
            .to_owned(),
        base_oid: v
            .pointer("/base/sha")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        head_oid: v
            .pointer("/head/sha")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        checks_json: "[]".to_owned(),
        review_count: 0,
    }
}

async fn fetch_pr_head_delete_target(
    cwd: &Path,
    gh: &GitHubCli,
    repo: &GitHubRepo,
    number: i64,
) -> Option<(String, String)> {
    let ep = format!("repos/{}/pulls/{number}", repo.slug);
    let out = run_gh_read(
        cwd,
        gh,
        &["api", &ep, "--hostname", gh.host()],
        MAX_GH_OUTPUT,
    )
    .await
    .ok()?;
    let v: Value = serde_json::from_slice(&out).ok()?;
    let head_repo = v
        .pointer("/head/repo/full_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_owned();
    let head_ref = v
        .pointer("/head/ref")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_owned();
    Some((head_repo, head_ref))
}

async fn fetch_pr_review_thread_meta(
    cwd: &Path,
    gh: &GitHubCli,
    repo: &GitHubRepo,
    number: i64,
) -> HashMap<String, (String, bool, bool)> {
    let mut map = HashMap::new();
    let Some((owner, name)) = repo.slug.split_once('/') else {
        return map;
    };
    let query = "query($owner: String!, $name: String!, $number: Int!) {
        repository(owner: $owner, name: $name) {
            pullRequest(number: $number) {
                reviewThreads(first: 100) {
                    nodes {
                        id
                        isResolved
                        isOutdated
                        comments(first: 100) {
                            nodes { databaseId }
                        }
                    }
                }
            }
        }
    }";
    let Ok(resp) = run_gh_write_json(
        cwd,
        gh,
        "graphql",
        &json!({
            "query": query,
            "variables": { "owner": owner, "name": name, "number": number }
        }),
    )
    .await
    else {
        return map;
    };
    let Some(nodes) = resp
        .pointer("/data/repository/pullRequest/reviewThreads/nodes")
        .and_then(Value::as_array)
    else {
        return map;
    };
    for thread in nodes {
        let thread_id = thread["id"].as_str().unwrap_or_default().to_owned();
        if thread_id.is_empty() {
            continue;
        }
        let resolved = thread["isResolved"].as_bool().unwrap_or(false);
        let outdated = thread["isOutdated"].as_bool().unwrap_or(false);
        if let Some(comments) = thread.pointer("/comments/nodes").and_then(Value::as_array) {
            for c in comments {
                let cid = json_id(&c["databaseId"]);
                if !cid.is_empty() {
                    map.insert(cid, (thread_id.clone(), resolved, outdated));
                }
            }
        }
    }
    map
}

struct RawReviewComment {
    comment_id: String,
    review_id: String,
    author: String,
    commit_id: String,
    path: String,
    line: i32,
    side: String,
    body: String,
    created_at_ms: i64,
    url: String,
}

async fn fetch_pr_review_comments_raw(
    cwd: &Path,
    gh: &GitHubCli,
    repo: &GitHubRepo,
    number: i64,
) -> Result<Vec<RawReviewComment>, String> {
    let endpoint = format!("repos/{}/pulls/{number}/comments", repo.slug);
    let out = run_gh_read(
        cwd,
        gh,
        &["api", &endpoint, "--hostname", gh.host()],
        MAX_GH_OUTPUT,
    )
    .await?;
    let arr: Vec<Value> = serde_json::from_slice(&out).unwrap_or_default();
    Ok(arr
        .into_iter()
        .map(|v| RawReviewComment {
            comment_id: json_id(&v["id"]),
            review_id: json_id(&v["pull_request_review_id"]),
            author: v
                .pointer("/user/login")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            commit_id: v["commit_id"]
                .as_str()
                .or_else(|| v["original_commit_id"].as_str())
                .unwrap_or_default()
                .to_owned(),
            path: v["path"].as_str().unwrap_or_default().to_owned(),
            line: v["line"]
                .as_i64()
                .or_else(|| v["original_line"].as_i64())
                .unwrap_or(0) as i32,
            side: v["side"].as_str().unwrap_or("RIGHT").to_owned(),
            body: v["body"].as_str().unwrap_or_default().to_owned(),
            created_at_ms: parse_iso_ms(v["created_at"].as_str()),
            url: v["html_url"].as_str().unwrap_or_default().to_owned(),
        })
        .collect())
}

async fn fetch_pr_comments(
    cwd: &Path,
    gh: &GitHubCli,
    repo: &GitHubRepo,
    number: i64,
) -> Result<Vec<PrGitHubComment>, String> {
    let issue_ep = format!("repos/{}/issues/{number}/comments", repo.slug);
    let reviews_ep = format!("repos/{}/pulls/{number}/reviews", repo.slug);
    let issue_args = ["api", &issue_ep, "--hostname", gh.host()];
    let reviews_args = ["api", &reviews_ep, "--hostname", gh.host()];
    let (issue_res, reviews_res, raw_res, thread_meta) = tokio::join!(
        run_gh_read(cwd, gh, &issue_args, MAX_GH_OUTPUT),
        run_gh_read(cwd, gh, &reviews_args, MAX_GH_OUTPUT),
        fetch_pr_review_comments_raw(cwd, gh, repo, number),
        fetch_pr_review_thread_meta(cwd, gh, repo, number),
    );

    let mut all = Vec::new();

    if let Ok(out) = issue_res
        && let Ok(arr) = serde_json::from_slice::<Vec<Value>>(&out)
    {
        for v in arr {
            all.push(PrGitHubComment {
                comment_id: json_id(&v["id"]),
                review_id: String::new(),
                thread_id: String::new(),
                author: v
                    .pointer("/user/login")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                kind: "issue_comment".to_owned(),
                state: String::new(),
                file_path: String::new(),
                line: 0,
                side: String::new(),
                body: v["body"].as_str().unwrap_or_default().to_owned(),
                created_at_ms: parse_iso_ms(v["created_at"].as_str()),
                url: v["html_url"].as_str().unwrap_or_default().to_owned(),
                outdated: false,
                resolved: false,
            });
        }
    }

    if let Ok(out) = reviews_res
        && let Ok(arr) = serde_json::from_slice::<Vec<Value>>(&out)
    {
        for v in arr {
            let body = v["body"].as_str().unwrap_or_default().to_owned();
            let state = v["state"].as_str().unwrap_or_default().to_owned();
            if body.trim().is_empty() && state.is_empty() {
                continue;
            }
            all.push(PrGitHubComment {
                comment_id: json_id(&v["id"]),
                review_id: json_id(&v["id"]),
                thread_id: String::new(),
                author: v
                    .pointer("/user/login")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                kind: "review".to_owned(),
                state,
                file_path: String::new(),
                line: 0,
                side: String::new(),
                body,
                created_at_ms: parse_iso_ms(v["submitted_at"].as_str()),
                url: v["html_url"].as_str().unwrap_or_default().to_owned(),
                outdated: false,
                resolved: false,
            });
        }
    }

    if let Ok(raw) = raw_res {
        for c in raw {
            let (thread_id, resolved, outdated) = thread_meta
                .get(&c.comment_id)
                .cloned()
                .unwrap_or_else(|| (String::new(), false, false));
            all.push(PrGitHubComment {
                comment_id: c.comment_id,
                review_id: c.review_id,
                thread_id,
                author: c.author,
                kind: "review_comment".to_owned(),
                state: String::new(),
                file_path: c.path,
                line: c.line,
                side: c.side,
                body: c.body,
                created_at_ms: c.created_at_ms,
                url: c.url,
                outdated,
                resolved,
            });
        }
    }

    all.sort_by_key(|c| c.created_at_ms);
    Ok(all)
}

fn json_id(v: &Value) -> String {
    v.as_i64()
        .map(|n| n.to_string())
        .or_else(|| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn parse_iso_ms(raw: Option<&str>) -> i64 {
    let Some(s) = raw else { return 0 };
    // Minimal RFC3339 parser (`YYYY-MM-DDTHH:MM:SSZ`) without extra crates.
    let s = s.trim();
    if s.len() < 19 {
        return 0;
    }
    let y: i64 = s.get(0..4).and_then(|v| v.parse().ok()).unwrap_or(0);
    let m: i64 = s.get(5..7).and_then(|v| v.parse().ok()).unwrap_or(1);
    let d: i64 = s.get(8..10).and_then(|v| v.parse().ok()).unwrap_or(1);
    let hh: i64 = s.get(11..13).and_then(|v| v.parse().ok()).unwrap_or(0);
    let mm: i64 = s.get(14..16).and_then(|v| v.parse().ok()).unwrap_or(0);
    let ss: i64 = s.get(17..19).and_then(|v| v.parse().ok()).unwrap_or(0);
    if y < 1970 {
        return 0;
    }
    let days = days_from_civil(y, m, d);
    ((days * 86_400) + (hh * 3600) + (mm * 60) + ss) * 1000
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = y - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn unquote_git_path(raw: &str) -> String {
    let trimmed = raw.trim();
    let Some(inner) = trimmed.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return trimmed.to_owned();
    };
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn parse_diff_git_header(rest: &str) -> (String, String) {
    // Handle quoted paths: diff --git "a/..." "b/..."
    if rest.starts_with('"') {
        let mut tokens = Vec::new();
        let mut current = String::new();
        let mut in_quotes = false;
        let mut escaped = false;
        for c in rest.chars() {
            if escaped {
                current.push(c);
                escaped = false;
            } else if c == '\\' && in_quotes {
                current.push(c);
                escaped = true;
            } else if c == '"' {
                current.push(c);
                in_quotes = !in_quotes;
                if !in_quotes {
                    tokens.push(std::mem::take(&mut current));
                }
            } else if in_quotes {
                current.push(c);
            } else if !c.is_whitespace() {
                current.push(c);
            } else if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
        }
        if !current.is_empty() {
            tokens.push(current);
        }
        let old_path = tokens
            .first()
            .map(|t| unquote_git_path(t))
            .and_then(|p| p.strip_prefix("a/").map(str::to_owned))
            .unwrap_or_default();
        let new_path = tokens
            .get(1)
            .map(|t| unquote_git_path(t))
            .and_then(|p| p.strip_prefix("b/").map(str::to_owned))
            .unwrap_or_default();
        return (old_path, new_path);
    }

    // Unquoted paths: "a/<old> b/<new>". When old == new, splitting at the midpoint
    // is exact even if the path itself contains " b/". Otherwise split on " b/".
    if let Some(after_a) = rest.strip_prefix("a/") {
        if let Some((old_part, new_part)) = after_a.rsplit_once(" b/") {
            return (old_part.to_owned(), new_part.to_owned());
        }
    }

    let mut parts = rest.split_whitespace();
    let old_path = parts
        .next()
        .unwrap_or_default()
        .strip_prefix("a/")
        .unwrap_or_default()
        .to_owned();
    let new_path = parts
        .next()
        .unwrap_or_default()
        .strip_prefix("b/")
        .unwrap_or_default()
        .to_owned();
    (old_path, new_path)
}

fn parse_unified_diff(diff: &str) -> Vec<PrDiffFile> {
    let mut files = Vec::new();
    let mut current: Option<PrDiffFile> = None;
    for line in diff.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            if let Some(file) = current.take() {
                files.push(file);
            }
            let (old_path, new_path) = parse_diff_git_header(rest);
            current = Some(PrDiffFile {
                path: new_path,
                old_path,
                status: "modified".to_owned(),
                additions: 0,
                deletions: 0,
                patch: format!("{line}\n"),
            });
        } else if let Some(file) = current.as_mut() {
            file.patch.push_str(line);
            file.patch.push('\n');
            if line.starts_with("new file mode") {
                file.status = "added".to_owned();
            } else if line.starts_with("deleted file mode") {
                file.status = "deleted".to_owned();
            } else if let Some(from) = line.strip_prefix("rename from ") {
                file.status = "renamed".to_owned();
                file.old_path = unquote_git_path(from);
            } else if let Some(to) = line.strip_prefix("rename to ") {
                file.status = "renamed".to_owned();
                file.path = unquote_git_path(to);
            } else if let Some(old_hdr) = line.strip_prefix("--- ") {
                let cleaned = unquote_git_path(old_hdr);
                if let Some(stripped) = cleaned.strip_prefix("a/") {
                    file.old_path = stripped.to_owned();
                }
            } else if let Some(new_hdr) = line.strip_prefix("+++ ") {
                let cleaned = unquote_git_path(new_hdr);
                if let Some(stripped) = cleaned.strip_prefix("b/") {
                    file.path = stripped.to_owned();
                }
            } else if line.starts_with('+') && !line.starts_with("+++ ") {
                file.additions += 1;
            } else if line.starts_with('-') && !line.starts_with("--- ") {
                file.deletions += 1;
            }
        }
    }
    if let Some(file) = current.take() {
        files.push(file);
    }
    files
}

async fn read_prefix(reader: impl AsyncRead + Unpin, limit: usize) -> std::io::Result<Vec<u8>> {
    let mut output = Vec::new();
    reader.take(limit as u64).read_to_end(&mut output).await?;
    Ok(output)
}

fn gh_error(code: Option<i32>, stderr: &[u8]) -> &'static str {
    let message = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    if message.contains("rate limit") || message.contains("http 429") {
        "GitHub rate limited this request. Try again later."
    } else if code == Some(4) || message.contains("gh auth login") || message.contains("http 401") {
        "Sign in to GitHub for this workspace profile in Profiles & Providers, then try again."
    } else if message.contains("could not resolve to a pullrequest")
        || message.contains("not found")
        || message.contains("http 404")
    {
        "This pull request is unavailable to the workspace Profile. Check the PR number and account access."
    } else {
        "Could not read the pull request from GitHub. Check the connection and the workspace Profile's GitHub access."
    }
}

#[cfg(test)]
mod notification_tests {
    use super::*;

    #[test]
    fn parse_unified_diff_handles_paths_with_spaces() {
        let diff = concat!(
            "diff --git a/my docs/hello world.md b/my docs/hello world.md\n",
            "index 1111111..2222222 100644\n",
            "--- a/my docs/hello world.md\n",
            "+++ b/my docs/hello world.md\n",
            "@@ -1 +1,2 @@\n",
            "-old line\n",
            "+new line\n",
            "+second line\n",
            "diff --git a/old dir/old name.txt b/new dir/new name.txt\n",
            "similarity index 100%\n",
            "rename from old dir/old name.txt\n",
            "rename to new dir/new name.txt\n",
            "diff --git \"a/quoted dir/a \\\"file\\\".txt\" \"b/quoted dir/a \\\"file\\\".txt\"\n",
            "new file mode 100644\n",
            "--- /dev/null\n",
            "+++ \"b/quoted dir/a \\\"file\\\".txt\"\n",
            "@@ -0,0 +1 @@\n",
            "+added\n",
        );
        let files = parse_unified_diff(diff);
        assert_eq!(files.len(), 3);
        assert_eq!(files[0].old_path, "my docs/hello world.md");
        assert_eq!(files[0].path, "my docs/hello world.md");
        assert_eq!(files[0].status, "modified");
        assert_eq!(files[0].additions, 2);
        assert_eq!(files[0].deletions, 1);

        assert_eq!(files[1].old_path, "old dir/old name.txt");
        assert_eq!(files[1].path, "new dir/new name.txt");
        assert_eq!(files[1].status, "renamed");

        assert_eq!(files[2].path, "quoted dir/a \"file\".txt");
        assert_eq!(files[2].status, "added");
        assert_eq!(files[2].additions, 1);
    }

    fn sample_pr() -> PullRequestRecord {
        PullRequestRecord {
            pull_request_id: "pr-1".into(),
            workspace_id: "ws-1".into(),
            workspace_repo_id: "repo-1".into(),
            pr_number: 42,
            session_id: String::new(),
            title: "Add rate limiting".into(),
            author: "alice".into(),
            state: "open".into(),
            base_ref: "main".into(),
            head_ref: "feat-rate-limit".into(),
            base_oid: "aaaa1111".into(),
            head_oid: "1111aaaa".into(),
            watched: true,
            checks_json: "[]".into(),
            synced_at_ms: 1,
            url: "https://github.com/example/api/pull/42".into(),
            refresh_error: String::new(),
            body: String::new(),
            is_draft: false,
            review_decision: String::new(),
            participating: true,
            repo_name: "api".into(),
            updated_at_ms: 1,
            task_ids: vec![],
            authored_by_me: false,
            review_requested: false,
            labels: vec![],
            additions: 10,
            deletions: 2,
            unresolved_threads: -1,
        }
    }

    fn sample_snapshot() -> Snapshot {
        Snapshot {
            is_cross_repository: false,
            number: 42,
            url: "https://github.com/example/api/pull/42".into(),
            title: "Add rate limiting".into(),
            body: String::new(),
            author: "alice".into(),
            state: "open".into(),
            is_draft: false,
            review_decision: String::new(),
            participating: true,
            authored_by_me: Some(false),
            additions: 10,
            deletions: 2,
            unresolved_threads: None,
            review_requested: false,
            labels: vec![],
            base_ref: "main".into(),
            head_ref: "feat-rate-limit".into(),
            base_oid: "aaaa1111".into(),
            head_oid: "1111aaaa".into(),
            checks_json: "[]".into(),
            review_count: 0,
        }
    }

    #[test]
    fn ignores_routine_pr_updates() {
        let old = sample_pr();
        let mut new = sample_snapshot();
        new.head_oid = "2222bbbb".into();
        new.checks_json = r#"[{"name":"ci","status":"completed","conclusion":"success"}]"#.into();
        new.review_count = 3;
        new.title = "Add rate limiting (v2)".into();
        new.review_decision = "REVIEW_REQUIRED".into();

        assert_eq!(build_important_pr_notification("api", &old, &new), None);
    }

    #[test]
    fn notifies_on_important_lifecycle_and_review_events() {
        let old = sample_pr();

        let mut merged = sample_snapshot();
        merged.state = "merged".into();
        merged.review_decision = "APPROVED".into();
        let n = build_important_pr_notification("api", &old, &merged).unwrap();
        assert_eq!(n.event_key, "merged");
        assert_eq!(n.severity, "info");
        assert_eq!(n.title, "PR #42 merged");

        let mut closed = sample_snapshot();
        closed.state = "closed".into();
        let n = build_important_pr_notification("api", &old, &closed).unwrap();
        assert_eq!(n.event_key, "closed");
        assert_eq!(n.title, "PR #42 closed");

        let mut closed_old = sample_pr();
        closed_old.state = "closed".into();
        let reopened = sample_snapshot();
        let n = build_important_pr_notification("api", &closed_old, &reopened).unwrap();
        assert_eq!(n.event_key, "reopened");
        assert_eq!(n.title, "PR #42 reopened");

        let mut approved = sample_snapshot();
        approved.review_decision = "APPROVED".into();
        let n = build_important_pr_notification("api", &old, &approved).unwrap();
        assert_eq!(n.event_key, "approved");
        assert_eq!(n.severity, "info");
        assert_eq!(n.title, "PR #42 approved");

        let mut changes = sample_snapshot();
        changes.review_decision = "CHANGES_REQUESTED".into();
        let n = build_important_pr_notification("api", &old, &changes).unwrap();
        assert_eq!(n.event_key, "changes_requested");
        assert_eq!(n.severity, "attention");
        assert_eq!(n.title, "Changes requested on PR #42");

        let mut review_req = sample_snapshot();
        review_req.review_requested = true;
        let n = build_important_pr_notification("api", &old, &review_req).unwrap();
        assert_eq!(n.event_key, "review_requested");
        assert_eq!(n.severity, "attention");
        assert_eq!(n.title, "Review requested on PR #42");

        let mut draft_old = sample_pr();
        draft_old.is_draft = true;
        let ready = sample_snapshot();
        let n = build_important_pr_notification("api", &draft_old, &ready).unwrap();
        assert_eq!(n.event_key, "ready_for_review");
        assert_eq!(n.severity, "info");
        assert_eq!(n.title, "PR #42 ready for review");
    }

    #[test]
    fn does_not_repeat_already_known_important_state() {
        let mut old = sample_pr();
        old.review_decision = "APPROVED".into();
        let mut new = sample_snapshot();
        new.review_decision = "APPROVED".into();
        new.head_oid = "9999ffff".into();
        assert_eq!(build_important_pr_notification("api", &old, &new), None);
    }
}
