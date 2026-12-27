use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    process::Command as StdCommand,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

use devcroft_protocol::v1::{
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
    db::{EventBus, WorkspaceDb, WorkspaceRegistry, append_stream_event},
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
const PR_UPDATE_SOURCE: &str = "pull_request_update";
const WATCH_RULE_COLUMNS: &str = "rule_id, rule_kind, workspace_repo_id, match_value, auto_watch,
                                  include_drafts, enabled, created_at_ms, updated_at_ms";

type PullRequestKey = (String, String, i64);

#[doc(hidden)]
#[derive(Default)]
#[cfg(any(test, feature = "dev-seed"))]
pub struct PullRequestTestHooks {
    /// Invoked right after GitHub accepts a `SubmitPrReview` POST and before SQLite transitions
    /// the `'submitting'` drafts to `'submitted'`. Returning `Err(...)` simulates a host crash.
    pub after_github_submit_before_commit:
        Option<Arc<dyn Fn(&str, &str) -> Result<(), HostError> + Send + Sync>>,
    /// Overrides the `gh` executable path for this manager without mutating process-global `PATH`.
    pub gh_binary: Option<PathBuf>,
}

pub struct PullRequestManager {
    registry: Arc<WorkspaceRegistry>,
    profiles: Arc<ProfileManager>,
    inbox: Arc<InboxManager>,
    events: Arc<EventBus>,
    locks: Mutex<HashMap<PullRequestKey, Weak<tokio::sync::Mutex<()>>>>,
    #[cfg(any(test, feature = "dev-seed"))]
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
            #[cfg(any(test, feature = "dev-seed"))]
            test_hooks: Mutex::default(),
        }
    }

    #[doc(hidden)]
    #[cfg(any(test, feature = "dev-seed"))]
    pub fn set_test_hooks(&self, hooks: Option<Arc<PullRequestTestHooks>>) {
        *self.test_hooks.lock().expect("pr test hooks") = hooks;
    }

    #[cfg(any(test, feature = "dev-seed"))]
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
        let id = require_text(&req.pull_request_id, "pull_request_id is required")?;
        let db = self.registry.open(&req.workspace_id)?;

        let (pr, _) = db.with_tx_post_commit(
            |tx| {

                let updated = tx.execute(
                    "UPDATE main.pull_requests SET watched = ?1, updated_at_ms = ?2 WHERE pull_request_id = ?3",
                    params![req.watched, now_ms(), id],
                )?;
                if updated == 0 {
                    return Err(HostError::NotFound("Pull request not found".into()));
                }
                let pr = find_pr_by_id(tx, db.workspace_id(), id)?
                    .ok_or_else(|| HostError::NotFound("Pull request not found".into()))?;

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
        let input = require_text(
            &req.pull_request,
            "Enter a GitHub PR URL, repo#number, or PR number",
        )?;
        let requested_repo_id = req.workspace_repo_id.trim();
        let db = self.registry.open(&req.workspace_id)?;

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

                let existing = find_pr(tx, db.workspace_id(), &repo_id, number)?;
                let id = existing
                    .as_ref()
                    .map(|pr| pr.pull_request_id.clone())
                    .unwrap_or_else(|| format!("pr-{}", Uuid::new_v4()));
                let now = now_ms();
                tx.execute(
                    "INSERT INTO main.pull_requests (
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

    async fn upsert_discovered_pr(
        &self,
        db: &WorkspaceDb,
        repo_id: &str,
        repo_name: &str,
        snapshot: Snapshot,
        auto_watch_new: bool,
        sync_session_id: Option<&str>,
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
                             JOIN checkout_sources cs ON cs.checkout_id = sr.workspace_repo_id
                             WHERE cs.source_repo_id = ?1 AND sr.branch_name = ?2
                               AND sr.checkout_phase = 'ready' AND s.cleanup_phase = 'active'
                             HAVING COUNT(DISTINCT sr.session_id) = 1",
                            params![repo_id, snapshot.head_ref], |row| row.get(0),
                        ).optional()?.unwrap_or_default();
                    }
                    if session_id.is_empty()
                        && !snapshot.is_cross_repository
                        && !snapshot.head_ref.is_empty()
                        && let Some(target_session_id) = sync_session_id.filter(|s| !s.is_empty())
                    {
                        let claimed_by_other: bool = tx.query_row(
                            "SELECT EXISTS(
                                SELECT 1 FROM session_repos sr
                                JOIN sessions s USING(session_id)
                                JOIN checkout_sources cs ON cs.checkout_id = sr.workspace_repo_id
                                WHERE cs.source_repo_id = ?1 AND sr.branch_name = ?2
                                  AND sr.session_id != ?3
                                  AND sr.checkout_phase = 'ready' AND s.cleanup_phase = 'active'
                            )",
                            params![repo_id, snapshot.head_ref, target_session_id],
                            |row| row.get(0),
                        )?;
                        if !claimed_by_other {
                            session_id = target_session_id.to_owned();
                        }
                    }
                    let initial_watched = is_new && auto_watch_new;
                    tx.execute(
                        "INSERT INTO main.pull_requests (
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
        #[cfg(any(test, feature = "dev-seed"))]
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
                            "UPDATE main.pull_requests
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
                            "UPDATE main.pull_requests SET refresh_error = ?1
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
    ) -> Result<devcroft_protocol::v1::Profile, HostError> {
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
        let gh = GitHubCli::for_profile(self.registry.data_root(), &profile)?;
        #[cfg(any(test, feature = "dev-seed"))]
        let gh = gh.with_gh_binary(self.test_hooks().and_then(|hooks| hooks.gh_binary.clone()));
        Ok(gh)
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
            "UPDATE main.pull_requests SET authored_by_me=COALESCE(?1, authored_by_me),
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

struct RawReviewComment {
    comment_id: String,
    review_id: String,
    author: String,
    path: String,
    line: i32,
    side: String,
    body: String,
    created_at_ms: i64,
    url: String,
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

mod checkout;
mod drafts;
mod operations;
mod watch;
pub(crate) use checkout::{
    ensure_empty_pr_checkout_dir, pr_checkout_dir, prune_pr_checkouts_in_workspace,
};
use checkout::{prune_pr_checkout, run_git};
mod github;
use github::{
    fetch_pr, fetch_pr_comments, fetch_pr_head_delete_target, find_open_pr_for_head_and_base,
    graphql_error_message, hydrate_thread_counts, json_id, parse_iso_ms, run_gh_api_json,
    run_gh_read, run_gh_write_json, snapshot_from_gh, snapshot_from_rest_pr,
};
mod diff;
use diff::parse_unified_diff;
