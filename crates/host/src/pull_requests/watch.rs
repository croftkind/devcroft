use super::*;

fn normalize_branch_ref(raw: &str) -> String {
    let trimmed = raw.trim();
    trimmed
        .strip_prefix("refs/remotes/origin/")
        .or_else(|| trimmed.strip_prefix("origin/"))
        .or_else(|| trimmed.strip_prefix("refs/heads/"))
        .unwrap_or(trimmed)
        .to_owned()
}

pub(super) fn list_watch_rules_db(db: &WorkspaceDb) -> Result<Vec<PrWatchRuleRecord>, HostError> {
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

pub(super) fn find_watch_rule_by_id(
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

pub(super) fn decode_watch_rule(
    workspace_id: &str,
    row: &Row<'_>,
) -> rusqlite::Result<PrWatchRuleRecord> {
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

pub(super) fn rule_matches_snapshot(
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

impl PullRequestManager {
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

        let (rule, _) = db.with_tx_post_commit(
            |tx| {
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
                        "INSERT INTO main.pr_watch_rules (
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
                        "UPDATE main.pr_watch_rules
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
        let rule_id = require_text(&req.rule_id, "rule_id is required")?;
        let db = self.registry.open(&req.workspace_id)?;

        let (deleted, _) = db.with_tx_post_commit(
            |tx| {
                let deleted = tx.execute(
                    "DELETE FROM main.pr_watch_rules WHERE rule_id = ?1",
                    [rule_id],
                )? != 0;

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

    pub(super) async fn sync_watch_rules_for_db(
        &self,
        db: &WorkspaceDb,
    ) -> Result<(usize, usize), HostError> {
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
                    .upsert_discovered_pr(db, repo_id, repo_name, snapshot, auto_watch, None)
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

        let (branches_by_repo, default_branches_by_repo): (
            HashMap<String, Vec<String>>,
            HashMap<String, String>,
        ) = if session_id.is_empty() {
            (HashMap::new(), HashMap::new())
        } else {
            let ready_repos: Vec<_> = db
                .list_session_repos(session_id)?
                .into_iter()
                .filter(|repo| repo.checkout_phase == "ready")
                .collect();
            let ws_dir = db.workspace_dir().to_path_buf();
            tokio::task::spawn_blocking(move || {
                let mut by_repo: HashMap<String, Vec<String>> = HashMap::new();
                let mut defaults: HashMap<String, String> = HashMap::new();
                for repo in ready_repos {
                    let default_branch = normalize_branch_ref(&repo.default_branch);
                    if !default_branch.is_empty() {
                        defaults
                            .entry(repo.source_repo_id.clone())
                            .or_insert_with(|| default_branch.clone());
                    }
                    let entry = by_repo.entry(repo.source_repo_id).or_default();
                    let mut push_unique = |branch: String| {
                        if !branch.is_empty() && !entry.contains(&branch) {
                            entry.push(branch);
                        }
                    };
                    let repo_path = ws_dir.join(&repo.canonical_rel_path);
                    let live_branch = if repo_path.is_dir() {
                        crate::checkouts::repo_current_branch(&repo_path)
                    } else {
                        None
                    };
                    if let Some(live) = live_branch {
                        push_unique(live);
                    } else if !repo.branch_name.is_empty() {
                        push_unique(repo.branch_name.clone());
                    }
                    if !repo.branch_name.is_empty() && repo.branch_name != default_branch {
                        push_unique(repo.branch_name.clone());
                    }
                    let base = normalize_branch_ref(&repo.base_ref);
                    if !base.is_empty() && base != default_branch && base != "HEAD" {
                        push_unique(base);
                    }
                    if repo_path.is_dir() {
                        for local in crate::checkouts::list_local_branches(&repo_path) {
                            if local != default_branch {
                                push_unique(local);
                            }
                        }
                    }
                }
                (by_repo, defaults)
            })
            .await
            .map_err(|err| HostError::Internal(anyhow::anyhow!("session branch inspect: {err}")))?
        };

        let viewer = if session_id.is_empty() || !branches_by_repo.is_empty() {
            self.viewer_login(&db).await.ok().filter(|v| !v.is_empty())
        } else {
            None
        };
        let enabled_rules: Vec<PrWatchRuleRecord> = list_watch_rules_db(&db)?
            .into_iter()
            .filter(|r| r.enabled)
            .collect();

        // Session sync also discovers PRs created outside the desktop, including via gh
        // and stacked PRs whose branches live in the same session.
        let active_repos = list_active_workspace_repos(&db)?;

        let host = self.github_host_for_workspace(&db);
        let mut seen_keys: HashSet<(String, i64)> = HashSet::new();
        for (repo_id, repo_name, clone_url) in &active_repos {
            let mut pending_heads: std::collections::VecDeque<Option<String>> =
                std::collections::VecDeque::new();
            let mut queried_heads: HashSet<String> = HashSet::new();
            if session_id.is_empty() {
                pending_heads.push_back(None);
            } else if let Some(heads) = branches_by_repo.get(repo_id) {
                for head in heads {
                    if queried_heads.insert(head.clone()) {
                        pending_heads.push_back(Some(head.clone()));
                    }
                }
            }
            let default_branch = default_branches_by_repo
                .get(repo_id)
                .map(String::as_str)
                .unwrap_or("");
            let sync_session = (!session_id.is_empty()).then_some(session_id);
            while let Some(head) = pending_heads.pop_front() {
                let Ok(gh_repo) = GitHubRepo::from_origin(clone_url, &host) else {
                    continue;
                };
                let Ok(discovered) = self
                    .list_repo_prs(&db, &gh_repo, viewer.as_deref(), head.as_deref())
                    .await
                else {
                    continue;
                };
                for snapshot in discovered {
                    seen_keys.insert((repo_id.clone(), snapshot.number));
                    if !session_id.is_empty() && !snapshot.is_cross_repository {
                        let base = normalize_branch_ref(&snapshot.base_ref);
                        if !base.is_empty()
                            && base != default_branch
                            && queried_heads.insert(base.clone())
                        {
                            pending_heads.push_back(Some(base));
                        }
                    }
                    let auto_watch = enabled_rules.iter().any(|rule| {
                        rule.auto_watch
                            && rule_matches_snapshot(rule, repo_id, &snapshot, viewer.as_deref())
                    });
                    self.upsert_discovered_pr(
                        &db,
                        repo_id,
                        repo_name,
                        snapshot,
                        auto_watch,
                        sync_session,
                    )
                    .await?;
                }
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

    /// Refresh watched PRs and open PRs shown in session sidebars.
    /// Only watched PRs generate Global Inbox notifications.
    pub async fn poll_watched_prs_once(&self) -> Result<usize, HostError> {
        let scan = self.registry.list()?;
        let mut refreshed = 0usize;
        for ws_db in scan {
            if let Ok((added, _)) = self.sync_watch_rules_for_db(&ws_db).await {
                refreshed += added;
            }
            let candidates = ws_db.with_conn(|conn| {
                let mut stmt = conn.prepare(&format!(
                    "SELECT {PR_COLUMNS} FROM pull_requests
                     WHERE watched = 1 OR (state = 'open' AND session_id != '')
                     ORDER BY watched DESC, updated_at_ms DESC, workspace_repo_id, pr_number"
                ))?;
                let rows = stmt.query_map([], |row| decode_pr(ws_db.workspace_id(), row))?;
                Ok(rows.collect::<Result<Vec<_>, _>>()?)
            })?;
            if candidates.is_empty() {
                continue;
            }
            let viewer = self
                .viewer_login(&ws_db)
                .await
                .ok()
                .filter(|v| !v.is_empty());
            for pr in candidates {
                if self.refresh(&ws_db, pr, viewer.as_deref()).await.is_ok() {
                    refreshed += 1;
                }
            }
        }
        Ok(refreshed)
    }

    pub fn spawn_watched_pr_poller(self: &Arc<Self>, shutdown: Arc<Notify>) {
        let manager = Arc::clone(self);
        let interval_secs = std::env::var("DEVCROFT_PR_POLL_SECS")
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
}
