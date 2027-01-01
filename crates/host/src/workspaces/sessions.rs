use super::*;

pub(super) fn update_session_title(
    tx: &rusqlite::Transaction<'_>,
    workspace_id: &str,
    session_id: &str,
    title: &str,
    manual: bool,
) -> Result<Option<EventEnvelope>, HostError> {
    let changed = tx.execute(
        "UPDATE main.sessions SET title = ?1, updated_at_ms = ?2, title_manually_set = ?4
         WHERE session_id = ?3 AND cleanup_phase = 'active'
           AND (?4 OR (title_manually_set = 0 AND title <> ?1))",
        params![title, now_ms(), session_id, manual],
    )?;
    if changed == 0 {
        if !manual {
            return Ok(None);
        }
        load_session_summary(tx, workspace_id, session_id)?;
        return Err(HostError::FailedPrecondition(
            "Session title can only be edited while the session is active".to_owned(),
        ));
    }
    append_stream_event(
        tx,
        &format!("workspace:{workspace_id}"),
        "session_title_updated",
        &json!({ "session_id": session_id, "title": title }),
    )
    .map(Some)
}

pub(super) fn load_session_summary(
    conn: &Connection,
    workspace_id: &str,
    session_id: &str,
) -> Result<SessionSummary, HostError> {
    let (title, cleanup_op, cleanup_phase, created_at_ms, updated_at_ms, pinned, open_pr_status): (
        String,
        String,
        String,
        i64,
        i64,
        bool,
        String,
    ) = conn
        .query_row(
            "SELECT title, COALESCE(cleanup_op, ''), cleanup_phase, created_at_ms, updated_at_ms, pinned,
                    (SELECT CASE
                        WHEN MAX(upper(review_decision) = 'CHANGES_REQUESTED') THEN 'changes_requested'
                        WHEN MAX(is_draft = 0) THEN 'open'
                        WHEN COUNT(*) > 0 THEN 'draft'
                        ELSE ''
                     END FROM pull_requests WHERE session_id = ?1 AND state = 'open')
             FROM sessions
             WHERE session_id = ?1",
            params![session_id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            },
        )
        .optional()?
        .ok_or_else(|| HostError::NotFound(format!("session '{session_id}' was not found")))?;

    let (checkout_total_count, checkout_ready_count, checkout_failed_count): (i32, i32, i32) = conn
        .query_row(
            "SELECT COUNT(*),
                    COALESCE(SUM(CASE WHEN checkout_phase = 'ready' THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN checkout_phase = 'failed' THEN 1 ELSE 0 END), 0)
             FROM session_repos
             WHERE session_id = ?1",
            params![session_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;

    let running_thread_count: i32 = conn.query_row(
        "SELECT COUNT(*)
         FROM attempts a
         JOIN work_requests wr ON wr.request_id = a.request_id
         JOIN conversations c ON c.conversation_id = wr.conversation_id
         WHERE c.session_id = ?1
           AND a.status IN ('dispatching', 'running', 'background_running', 'waiting_for_input', 'cancelling')",
        params![session_id],
        |row| row.get(0),
    )?;
    let pending_approval_count: i32 = conn.query_row(
        "SELECT COUNT(*)
         FROM runtime_requests rr
         JOIN conversations c ON c.conversation_id = rr.conversation_id
         WHERE c.session_id = ?1 AND rr.status = 'pending'",
        params![session_id],
        |row| row.get(0),
    )?;
    let blocker_count: i32 = conn.query_row(
        "SELECT COUNT(*) FROM delegations WHERE session_id = ?1 AND status = 'blocked'",
        params![session_id],
        |row| row.get(0),
    )?;
    let uncertain_count: i32 = conn.query_row(
        "SELECT COUNT(*)
         FROM attempts a
         JOIN work_requests wr ON wr.request_id = a.request_id
         JOIN conversations c ON c.conversation_id = wr.conversation_id
         WHERE c.session_id = ?1 AND a.status = 'uncertain'",
        params![session_id],
        |row| row.get(0),
    )?;

    let latest_attempt_status = conn
        .query_row(
            "SELECT a.status FROM attempts a
         JOIN work_requests wr ON wr.request_id = a.request_id
         JOIN conversations c ON c.conversation_id = wr.conversation_id
         WHERE c.session_id = ?1 AND c.kind = 'session_main'
         ORDER BY a.created_at_ms DESC, a.rowid DESC LIMIT 1",
            params![session_id],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or_default();

    Ok(SessionSummary {
        latest_attempt_status,
        pinned,
        open_pr_status,
        session_id: session_id.to_owned(),
        workspace_id: workspace_id.to_owned(),
        title,
        cleanup_op,
        cleanup_phase,
        checkout_ready_count,
        checkout_total_count,
        checkout_failed_count,
        running_thread_count,
        pending_approval_count,
        blocker_count,
        uncertain_count,
        linked_tasks: crate::tasks::linked_tasks(conn, session_id)?,
        created_at_ms,
        updated_at_ms,
    })
}

pub(super) fn load_session(
    conn: &Connection,
    workspace_id: &str,
    session_id: &str,
) -> Result<Session, HostError> {
    let summary = load_session_summary(conn, workspace_id, session_id)?;
    let session_rel_path = conn.query_row(
        "SELECT session_rel_path FROM sessions WHERE session_id = ?1",
        params![session_id],
        |row| row.get(0),
    )?;
    let main_conversation_id: String = conn
        .query_row(
            "SELECT conversation_id FROM conversations WHERE session_id = ?1 AND kind = 'session_main'",
            params![session_id],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or_default();

    let child_conversations = load_workspace_conversation_summaries(
        conn,
        workspace_id,
        Some(session_id),
        Some("session_child"),
    )?;
    let review_conversations = load_workspace_conversation_summaries(
        conn,
        workspace_id,
        Some(session_id),
        Some("session_review"),
    )?;

    let mut repos_stmt = conn.prepare(
        "SELECT tr.workspace_repo_id, wr.repo_name, tr.strategy, tr.canonical_rel_path,
                tr.branch_name, tr.base_ref, tr.base_oid, tr.checkout_phase,
                COALESCE(tr.checkout_error, ''), COALESCE(tr.write_lock_attempt_id, ''),
                tr.updated_at_ms,
                COALESCE((
                    SELECT ac.after_oid
                    FROM attempt_checkpoints ac
                    JOIN attempts a ON a.attempt_id = ac.attempt_id
                    JOIN work_requests req ON req.request_id = a.request_id
                    JOIN conversations c ON c.conversation_id = req.conversation_id
                    WHERE c.session_id = tr.session_id
                      AND ac.workspace_repo_id = tr.workspace_repo_id
                      AND ac.after_oid IS NOT NULL
                    ORDER BY ac.created_at_ms DESC, ac.rowid DESC LIMIT 1
                ), ''), wr.source_repo_id
         FROM session_repos tr
         JOIN checkout_repos wr ON wr.workspace_repo_id = tr.workspace_repo_id
         WHERE tr.session_id = ?1
         ORDER BY wr.repo_name ASC",
    )?;
    let pull_requests = crate::tasks::session_pull_requests(conn, session_id)?;
    let mut repos = Vec::new();
    let mut rows = repos_stmt.query(params![session_id])?;
    while let Some(row) = rows.next()? {
        let latest_checkpoint_oid: String = row.get(11)?;
        let modified = !latest_checkpoint_oid.is_empty();
        let mut repo = SessionRepo {
            source_repo_id: row.get(12)?,
            workspace_repo_id: row.get(0)?,
            repo_name: row.get(1)?,
            strategy: row.get(2)?,
            canonical_rel_path: row.get(3)?,
            branch_name: row.get(4)?,
            base_ref: row.get(5)?,
            base_oid: row.get(6)?,
            checkout_phase: row.get(7)?,
            checkout_error: row.get(8)?,
            write_lock_attempt_id: row.get(9)?,
            latest_checkpoint_oid,
            modified,
            lines_added: 0,
            lines_deleted: 0,
            updated_at_ms: row.get(10)?,
            local_branches: Vec::new(),
            upstream: String::new(),
            diff_base_ref: String::new(),
        };
        if let Some(parent) = diff::stack_parent(
            &pull_requests,
            &repo.source_repo_id,
            &repo.branch_name,
            &repo.base_ref,
        ) {
            repo.diff_base_ref.clone_from(&parent.base_ref);
        }
        repos.push(repo);
    }

    Ok(Session {
        linked_tasks: summary.linked_tasks.clone(),
        summary: Some(summary),
        session_rel_path,
        main_conversation_id,
        child_conversations,
        review_conversations,
        repos,
        pull_requests,
    })
}

impl WorkspaceManager {
    pub fn checkout_session_repos(
        &self,
        req: CheckoutSessionReposRequest,
    ) -> Result<Session, HostError> {
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let session_id = require_text(&req.session_id, "session_id is required")?;
        self.materialize_session_repos(workspace_id, session_id, &req.repos)?;
        self.get_session(&GetSessionRequest {
            workspace_id: workspace_id.to_owned(),
            session_id: session_id.to_owned(),
        })
    }

    pub fn retry_session_checkouts(&self, req: &GetSessionRequest) -> Result<Session, HostError> {
        let ws_db = self.registry.open(&req.workspace_id)?;
        let selections = ws_db
            .list_session_repos(&req.session_id)?
            .into_iter()
            .filter(|repo| repo.checkout_phase != "ready")
            .map(|repo| CheckoutRepoSpec {
                workspace_repo_id: repo.source_repo_id,
                base_ref: repo.base_ref,
                branch_name: repo.branch_name,
                ..Default::default()
            })
            .collect::<Vec<_>>();
        if !selections.is_empty() {
            self.materialize_session_repos(&req.workspace_id, &req.session_id, &selections)?;
        }
        self.get_session(req)
    }

    pub(crate) fn materialize_delegation_targets(
        &self,
        workspace_id: &str,
        session_id: &str,
        targets: &[String],
    ) -> Result<(), HostError> {
        let existing = self
            .registry
            .open(workspace_id)?
            .list_session_repos(session_id)?;
        let mut seen = HashSet::new();
        let mut requested = Vec::new();
        for target in targets
            .iter()
            .map(|target| target.trim())
            .filter(|target| !target.is_empty())
        {
            if existing.iter().any(|repo| {
                repo.checkout_phase == "ready"
                    && (repo.repo_name == target || repo.workspace_repo_id == target)
            }) {
                continue;
            }
            let repo = self.resolve_active_repo(workspace_id, target)?;
            if seen.insert(repo.workspace_repo_id.clone()) {
                requested.push(CheckoutRepoSpec {
                    workspace_repo_id: repo.workspace_repo_id,
                    ..Default::default()
                });
            }
        }
        if !requested.is_empty() {
            self.materialize_session_repos(workspace_id, session_id, &requested)?;
        }
        Ok(())
    }

    pub(crate) fn materialize_session_repos(
        &self,
        workspace_id: &str,
        session_id: &str,
        requested: &[CheckoutRepoSpec],
    ) -> Result<(), HostError> {
        if requested.is_empty() {
            return Err(invalid("at least one repository is required"));
        }
        let ws_db = self.registry.open(workspace_id)?;
        let identity = self.workspace_git_identity(&ws_db)?;
        let selections = requested
            .iter()
            .map(|req| {
                let repo = self.resolve_active_repo(workspace_id, &req.workspace_repo_id)?;
                if !req.continue_branch && (!req.source_session_id.is_empty() || req.pr_number != 0)
                {
                    return Err(invalid(
                        "source_session_id and pr_number require continue_branch",
                    ));
                }
                if req.continue_branch && non_empty(&req.branch_name).is_none() {
                    return Err(invalid("continue_branch requires branch_name"));
                }
                if let Some(branch) = non_empty(&req.branch_name) {
                    let is_valid = !branch.starts_with('-')
                        && GitCmd::default()
                            .command()
                            .args(["check-ref-format", "--branch", branch])
                            .output()?
                            .status
                            .success()
                        && !branch.starts_with("@{");
                    if !is_valid {
                        return Err(invalid(format!("invalid branch name '{branch}'")));
                    }
                }
                Ok(RepoSelection {
                    workspace_repo_id: repo.workspace_repo_id,
                    repo_name: repo.repo_name,
                    discovery_path: ws_db.workspace_dir().join(repo.discovery_rel_path),
                    default_branch: repo.default_branch,
                    requested_base_ref: non_empty(&req.base_ref).map(str::to_owned),
                    requested_branch: non_empty(&req.branch_name).map(str::to_owned),
                })
            })
            .collect::<Result<Vec<_>, HostError>>()?;
        let ids = selections
            .iter()
            .map(|repo| repo.workspace_repo_id.clone())
            .collect::<Vec<_>>();
        if selections
            .iter()
            .map(|r| (&r.workspace_repo_id, &r.requested_branch))
            .collect::<HashSet<_>>()
            .len()
            != ids.len()
        {
            return Err(invalid("duplicate repository branch in checkout request"));
        }
        self.checkout_io_locks.with_session_layout_lock(workspace_id, session_id, || {
            let mut ids = ids;
            ids.extend(ws_db.list_session_repos(session_id)?.into_iter()
                .filter(|r| selections.iter().any(|s| s.workspace_repo_id == r.source_repo_id))
                .map(|r| r.workspace_repo_id));
            self.checkout_io_locks.with_repo_io_locks(workspace_id, session_id, &ids, || {
                let (phase, rel_path): (String, String) = ws_db.with_conn(|conn| {
                    conn.query_row("SELECT cleanup_phase, session_rel_path FROM sessions WHERE session_id = ?1",
                        [session_id], |row| Ok((row.get(0)?, row.get(1)?)))
                        .optional()?.ok_or_else(|| HostError::NotFound(format!("session '{session_id}' was not found")))
                })?;
                if phase != "active" {
                    return Err(HostError::FailedPrecondition(format!("session '{session_id}' is {phase}")));
                }
                let mut existing = ws_db.list_session_repos(session_id)?;
                // A shell may have switched branches since the last session snapshot.
                for repo in &mut existing {
                    if repo.checkout_phase == "ready" && selections.iter().any(|s| s.workspace_repo_id == repo.source_repo_id && s.requested_branch.is_some()) {
                        match inspect_repo_current_branch(&ws_db.workspace_dir().join(&repo.canonical_rel_path)) {
                            Ok(RepoBranchState::Branch(branch)) => repo.branch_name = branch,
                            Ok(RepoBranchState::Detached) => repo.branch_name.clear(),
                            Err(_) => {}
                        }
                    }
                }
                let mut pending = Vec::new();
                let mut new_checkouts = Vec::new();
                let mut continued = Vec::new();
                let mut primary_ids: HashSet<_> = existing.iter().map(|r| r.source_repo_id.clone()).collect();
                for (mut selection, request) in selections.into_iter().zip(requested) {
                    if existing.iter().any(|r| r.repo_name.eq_ignore_ascii_case(&selection.repo_name) && r.source_repo_id != selection.workspace_repo_id) {
                        return Err(HostError::FailedPrecondition(format!("a checkout named '{}' already belongs to this session", selection.repo_name)));
                    }
                    let continuation = request.continue_branch.then_some(request);
                    let matching = existing.iter().find(|r| {
                        r.source_repo_id == selection.workspace_repo_id && match &selection.requested_branch {
                            Some(branch) => r.branch_name == *branch,
                            None => r.workspace_repo_id == selection.workspace_repo_id,
                        }
                    });
                    if let Some(repo) = matching {
                        if continuation.is_some() {
                            return Err(HostError::FailedPrecondition(format!("Branch '{}' already has a checkout here. Use that checkout or start a fresh session.", repo.branch_name)));
                        }
                        selection.workspace_repo_id.clone_from(&repo.workspace_repo_id);
                        selection.repo_name.clone_from(&repo.repo_name);
                        if repo.checkout_phase == "ready" {
                            let base_matches = selection.requested_base_ref.as_ref().is_none_or(|base| {
                                *base == repo.base_ref || *base == repo.base_oid
                                    || resolve_explicit_base_ref(&selection.discovery_path, base)
                                        .is_ok_and(|(base_ref, oid)| base_ref == repo.base_ref || oid == repo.base_oid)
                            });
                            if !base_matches {
                                return Err(HostError::FailedPrecondition(format!("repository '{}' is already checked out on '{}' from '{}'", repo.repo_name, repo.branch_name, repo.base_ref)));
                            }
                            continue;
                        }
                    } else if !primary_ids.insert(selection.workspace_repo_id.clone()) {
                        // Directory names must stay stable across branch switches and must never
                        // incorporate user-supplied Git ref paths.
                        let suffix = Uuid::new_v4().simple().to_string();
                        let name = format!("{}-{}", selection.repo_name, &suffix[..8]);
                        let id = format!("checkout-{suffix}");
                        new_checkouts.push((id.clone(), selection.workspace_repo_id, name.clone()));
                        selection.workspace_repo_id = id;
                        selection.repo_name = name;
                    }
                    if let Some(req) = continuation {
                        continued.push(self.stage_continuation(workspace_id, session_id, req, Some((&selection.workspace_repo_id, &selection.repo_name)))?);
                    } else {
                        pending.push(selection);
                    }
                }
                if pending.is_empty() && continued.is_empty() {
                    return Ok(());
                }
                if !new_checkouts.is_empty() || !continued.is_empty() {
                    for checkout in &mut continued { checkout.install()?; }
                    ws_db.with_tx(|tx| {
                        for (id, source_id, name) in new_checkouts {
                            tx.execute("INSERT INTO main.checkout_sources (checkout_id, source_repo_id, checkout_name, session_id)
                                        VALUES (?1, ?2, ?3, ?4)", params![id, source_id, name, session_id])?;
                        }
                        for checkout in &continued { checkout.publish(tx)?; }
                        Ok(())
                    })?;
                    for checkout in &mut continued { checkout.commit(); }
                }
                let checkout = CheckoutManager::new(&ws_db).with_git_identity(identity);
                let mut outcome = checkout.prepare_session_checkouts(
                    session_id, &ws_db.workspace_dir().join(rel_path), &pending,
                    true, None,
                )?;
                outcome.materialized_repos.extend(continued.iter().map(|c| c.spec.repo_name.clone()));
                ws_db.with_tx_post_commit(
                    |tx| append_stream_event(tx, &format!("workspace:{workspace_id}"), "session_checkout_changed",
                        &json!({ "session_id": session_id, "materialized_repos": outcome.materialized_repos, "failed_repos": outcome.failed_repos })),
                    |event| { self.events.publish_workspace(workspace_id, event.clone()); Ok(()) },
                )?;
                if !outcome.ready {
                    return Err(HostError::FailedPrecondition(format!("checkout failed for {}", outcome.failed_repos.join(", "))));
                }
                Ok(())
            })
        })
    }

    /// Lightweight DB-only session loader for mutation responses (`rename_session`, etc.) that
    /// avoids spawning live Git subprocesses per repository.
    pub fn get_session_db_only(
        &self,
        workspace_id: &str,
        session_id: &str,
    ) -> Result<Session, HostError> {
        let workspace_id = require_text(workspace_id, "workspace_id is required")?;
        let session_id = require_text(session_id, "session_id is required")?;
        let ws_db = self.registry.open(workspace_id)?;
        ws_db.with_conn(|conn| load_session(conn, workspace_id, session_id))
    }

    pub fn get_session(&self, req: &GetSessionRequest) -> Result<Session, HostError> {
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let session_id = require_text(&req.session_id, "session_id is required")?;
        let ws_db = self.registry.open(workspace_id)?;
        let mut session = ws_db.with_conn(|conn| load_session(conn, workspace_id, session_id))?;
        let cleanup_phase = session
            .summary
            .as_ref()
            .map(|s| s.cleanup_phase.as_str())
            .unwrap_or("active");
        if matches!(cleanup_phase, "active") {
            let ws_dir = ws_db.workspace_dir().to_path_buf();
            // Prune any previously discovered linked git worktree whose directory was removed.
            let stale_worktree_ids: Vec<String> = session
                .repos
                .iter()
                .filter(|r| {
                    r.strategy == "git_worktree"
                        && !fs::symlink_metadata(ws_dir.join(&r.canonical_rel_path))
                            .is_ok_and(|m| m.is_dir())
                })
                .map(|r| r.workspace_repo_id.clone())
                .collect();
            if !stale_worktree_ids.is_empty() {
                let _ = ws_db.with_tx(|tx| {
                    for id in &stale_worktree_ids {
                        tx.execute(
                            "DELETE FROM main.session_repos WHERE session_id = ?1 AND workspace_repo_id = ?2",
                            params![session_id, id],
                        )?;
                        let _ = tx.execute(
                            "DELETE FROM main.checkout_sources WHERE checkout_id = ?1 AND session_id = ?2",
                            params![id, session_id],
                        );
                    }
                    Ok::<_, HostError>(())
                });
                session
                    .repos
                    .retain(|r| !stale_worktree_ids.contains(&r.workspace_repo_id));
            }

            // Discover linked git worktrees created inside this session directory.
            if let (Ok(canonical_ws_dir), Ok(canonical_session_root)) = (
                fs::canonicalize(&ws_dir),
                fs::canonicalize(ws_dir.join(&session.session_rel_path)),
            ) {
                let mut known_rel_paths: HashSet<String> = session
                    .repos
                    .iter()
                    .map(|r| r.canonical_rel_path.clone())
                    .collect();
                let mut known_names: HashSet<String> = session
                    .repos
                    .iter()
                    .map(|r| r.repo_name.to_ascii_lowercase())
                    .collect();
                let mut discovered_worktrees = Vec::new();
                for primary in &session.repos {
                    if primary.checkout_phase != "ready" || primary.strategy == "git_worktree" {
                        continue;
                    }
                    let primary_path = ws_dir.join(&primary.canonical_rel_path);
                    for (wt_path, wt_branch) in list_linked_worktrees(&primary_path) {
                        let Ok(canonical_wt) = fs::canonicalize(&wt_path) else {
                            continue;
                        };
                        if !canonical_wt.starts_with(&canonical_session_root) {
                            continue;
                        }
                        let Ok(rel) = canonical_wt.strip_prefix(&canonical_ws_dir) else {
                            continue;
                        };
                        let rel_str = rel
                            .components()
                            .map(|c| c.as_os_str().to_string_lossy())
                            .collect::<Vec<_>>()
                            .join("/");
                        if !known_rel_paths.insert(rel_str.clone()) {
                            continue;
                        }
                        let suffix = Uuid::new_v4().simple().to_string();
                        let checkout_id = format!("checkout-{suffix}");
                        let candidate_name = canonical_wt
                            .file_name()
                            .and_then(|n| n.to_str())
                            .filter(|n| !n.is_empty())
                            .map(str::to_owned)
                            .filter(|n| !known_names.contains(&n.to_ascii_lowercase()))
                            .unwrap_or_else(|| format!("{}-{}", primary.repo_name, &suffix[..8]));
                        known_names.insert(candidate_name.to_ascii_lowercase());
                        discovered_worktrees.push(SessionRepo {
                            source_repo_id: primary.source_repo_id.clone(),
                            workspace_repo_id: checkout_id,
                            repo_name: candidate_name,
                            strategy: "git_worktree".to_owned(),
                            canonical_rel_path: rel_str,
                            branch_name: wt_branch.unwrap_or_default(),
                            base_ref: primary.base_ref.clone(),
                            base_oid: primary.base_oid.clone(),
                            checkout_phase: "ready".to_owned(),
                            checkout_error: String::new(),
                            write_lock_attempt_id: String::new(),
                            latest_checkpoint_oid: String::new(),
                            modified: false,
                            lines_added: 0,
                            lines_deleted: 0,
                            updated_at_ms: now_ms(),
                            local_branches: Vec::new(),
                            upstream: String::new(),
                            diff_base_ref: String::new(),
                        });
                    }
                }
                if !discovered_worktrees.is_empty() {
                    let now = now_ms();
                    ws_db.with_tx(|tx| {
                        for wt in &discovered_worktrees {
                            // Another GetSession may have discovered this path since our snapshot.
                            if tx.query_row(
                                "SELECT EXISTS(SELECT 1 FROM session_repos
                                 WHERE session_id = ?1 AND canonical_rel_path = ?2)",
                                params![session_id, wt.canonical_rel_path],
                                |row| row.get::<_, bool>(0),
                            )? {
                                continue;
                            }
                            tx.execute(
                                "INSERT INTO main.checkout_sources (checkout_id, source_repo_id, checkout_name, session_id)
                                 VALUES (?1, ?2, ?3, ?4)",
                                params![wt.workspace_repo_id, wt.source_repo_id, wt.repo_name, session_id],
                            )?;
                            tx.execute(
                                "INSERT INTO main.session_repos (
                                     session_id, workspace_repo_id, strategy, canonical_rel_path,
                                     branch_name, base_ref, base_oid, checkout_phase, checkout_error, updated_at_ms
                                 ) VALUES (?1, ?2, 'git_worktree', ?3, ?4, ?5, ?6, 'ready', NULL, ?7)",
                                params![
                                    session_id,
                                    wt.workspace_repo_id,
                                    wt.canonical_rel_path,
                                    wt.branch_name,
                                    wt.base_ref,
                                    wt.base_oid,
                                    now,
                                ],
                            )?;
                        }
                        Ok::<_, HostError>(())
                    })?;
                    session =
                        ws_db.with_conn(|conn| load_session(conn, workspace_id, session_id))?;
                }
            }

            let mut branch_updates: Vec<(String, String)> = Vec::new();
            for repo in &mut session.repos {
                if repo.checkout_phase != "ready" {
                    continue;
                }
                let repo_id = repo.workspace_repo_id.clone();
                let repo_path = ws_db.workspace_dir().join(&repo.canonical_rel_path);
                let base_ref = repo.base_ref.clone();
                let fallback_base_oid = repo.base_oid.clone();
                if let Some((branch_state, local_branches, stat_result)) =
                    self.checkout_io_locks.with_repo_io_locks(
                        workspace_id,
                        session_id,
                        std::slice::from_ref(&repo_id),
                        || {
                            if !fs::symlink_metadata(&repo_path).is_ok_and(|m| m.is_dir()) {
                                return None;
                            }
                            let (branch_state, local_branches, upstream) =
                                crate::checkouts::inspect_local_branches(&repo_path);
                            repo.upstream = upstream;
                            let stat_result = if !fallback_base_oid.is_empty()
                                || !base_ref.trim().is_empty()
                            {
                                let branch = match &branch_state {
                                    Some(RepoBranchState::Branch(name)) => name.as_str(),
                                    Some(RepoBranchState::Detached) => "",
                                    None => &repo.branch_name,
                                };
                                let parent = diff::stack_parent(
                                    &session.pull_requests,
                                    &repo.source_repo_id,
                                    branch,
                                    &base_ref,
                                );
                                repo.diff_base_ref =
                                    parent.map(|pr| pr.base_ref.clone()).unwrap_or_default();
                                let effective_base_oid = diff::comparison_oid(
                                    &repo_path,
                                    "HEAD",
                                    parent,
                                    &base_ref,
                                    &fallback_base_oid,
                                );
                                if effective_base_oid.is_empty() {
                                    if let Some(pr) = parent {
                                        repo.lines_added =
                                            i32::try_from(pr.additions).unwrap_or(i32::MAX);
                                        repo.lines_deleted =
                                            i32::try_from(pr.deletions).unwrap_or(i32::MAX);
                                    }
                                    None
                                } else {
                                    compute_repo_stat_against_base(&repo_path, &effective_base_oid)
                                        .ok()
                                        .map(|stat| (effective_base_oid, stat))
                                }
                            } else {
                                None
                            };
                            Some((branch_state, local_branches, stat_result))
                        },
                    )
                {
                    match branch_state {
                        Some(RepoBranchState::Branch(live)) => {
                            if live != repo.branch_name {
                                repo.branch_name = live.clone();
                                branch_updates.push((repo_id, live));
                            }
                        }
                        Some(RepoBranchState::Detached) => {
                            if !repo.branch_name.is_empty() {
                                repo.branch_name.clear();
                                branch_updates.push((repo_id, String::new()));
                            }
                        }
                        None => {}
                    }
                    repo.local_branches = local_branches;
                    if let Some((effective_base_oid, stat)) = stat_result {
                        repo.base_oid = effective_base_oid.clone();
                        repo.lines_added = stat.lines_added;
                        repo.lines_deleted = stat.lines_deleted;
                        repo.modified =
                            stat.has_diff || stat.dirty || stat.head_oid != effective_base_oid;
                    }
                }
            }
            if !branch_updates.is_empty() {
                let now = now_ms();
                let _ = ws_db.with_tx(|conn| {
                    for (repo_id, live_branch) in &branch_updates {
                        conn.execute(
                            "UPDATE main.session_repos SET branch_name = ?1, updated_at_ms = ?2
                             WHERE session_id = ?3 AND workspace_repo_id = ?4",
                            params![live_branch, now, session_id, repo_id],
                        )?;
                    }
                    Ok::<_, HostError>(())
                });
            }
        }
        Ok(session)
    }

    pub fn update_session_repo_base(
        &self,
        req: &UpdateSessionRepoBaseRequest,
    ) -> Result<Session, HostError> {
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let session_id = require_text(&req.session_id, "session_id is required")?;
        let repo_id = require_text(&req.workspace_repo_id, "workspace_repo_id is required")?;
        let requested_base_ref = require_text(&req.base_ref, "base_ref is required")?;
        let ws_db = self.registry.open(workspace_id)?;
        let lock_repo_ids = [repo_id.to_owned()];

        let envelope = self.checkout_io_locks.with_repo_io_locks(
            workspace_id,
            session_id,
            &lock_repo_ids,
            || -> Result<EventEnvelope, HostError> {
                let (cleanup_phase, canonical_rel, checkout_phase, discovery_rel) =
                    ws_db.with_conn(|conn| {
                        let phase: Option<String> = conn
                            .query_row(
                                "SELECT cleanup_phase FROM sessions WHERE session_id = ?1",
                                params![session_id],
                                |row| row.get(0),
                            )
                            .optional()?;
                        let Some(phase) = phase else {
                            return Err(HostError::NotFound(format!(
                                "session '{session_id}' was not found"
                            )));
                        };
                        let repo_row: Option<(String, String, String)> = conn
                            .query_row(
                                "SELECT tr.canonical_rel_path, tr.checkout_phase, wr.discovery_rel_path
                                 FROM session_repos tr
                                 JOIN checkout_repos wr ON wr.workspace_repo_id = tr.workspace_repo_id
                                 WHERE tr.session_id = ?1 AND tr.workspace_repo_id = ?2",
                                params![session_id, repo_id],
                                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                            )
                            .optional()?;
                        let Some((canonical_rel, checkout_phase, discovery_rel)) = repo_row else {
                            return Err(HostError::NotFound(format!(
                                "repository '{repo_id}' was not found in session '{session_id}'"
                            )));
                        };
                        Ok((phase, canonical_rel, checkout_phase, discovery_rel))
                    })?;

                if cleanup_phase != "active" {
                    return Err(HostError::FailedPrecondition(format!(
                        "cannot update base branch while session '{session_id}' cleanup_phase is '{cleanup_phase}'"
                    )));
                }
                if checkout_phase != "ready" {
                    return Err(HostError::FailedPrecondition(format!(
                        "repository '{repo_id}' checkout is not ready"
                    )));
                }

                let repo_path = ws_db.workspace_dir().join(&canonical_rel);
                let discovery_path = ws_db.workspace_dir().join(&discovery_rel);
                if !fs::symlink_metadata(&repo_path).is_ok_and(|m| m.is_dir()) {
                    return Err(HostError::FailedPrecondition(format!(
                        "repository checkout directory does not exist: {}",
                        repo_path.display()
                    )));
                }

                let resolved = match resolve_base_branch_ref(&repo_path, requested_base_ref) {
                    Ok(found) => found,
                    Err(local_err) => {
                        if fs::symlink_metadata(&discovery_path).is_ok_and(|m| m.is_dir())
                            && let Ok(discovery_resolved) =
                                resolve_base_branch_ref(&discovery_path, requested_base_ref)
                        {
                            fetch_branch_ref_from_local_repo(
                                &repo_path,
                                &discovery_path,
                                &discovery_resolved.full_ref,
                            )?;
                            resolve_base_branch_ref(&repo_path, &discovery_resolved.full_ref)?
                        } else {
                            return Err(local_err);
                        }
                    }
                };

                if let Ok(RepoBranchState::Branch(current_branch)) =
                    inspect_repo_current_branch(&repo_path)
                    && resolved.full_ref == format!("refs/heads/{current_branch}")
                {
                    return Err(HostError::InvalidArgument(format!(
                        "base_ref cannot be the currently checked-out branch '{current_branch}'"
                    )));
                }

                let effective_oid =
                    resolve_effective_base_oid(&repo_path, &resolved.base_ref, &resolved.oid);
                if !repo_has_commit_object(&repo_path, &effective_oid) {
                    return Err(HostError::FailedPrecondition(format!(
                        "resolved base commit '{effective_oid}' for '{}' does not exist in session checkout",
                        resolved.base_ref
                    )));
                }

                let now = now_ms();
                ws_db.with_tx(|tx| {
                    let tx_phase: Option<String> = tx
                        .query_row(
                            "SELECT cleanup_phase FROM sessions WHERE session_id = ?1",
                            params![session_id],
                            |row| row.get(0),
                        )
                        .optional()?;
                    if tx_phase.as_deref() != Some("active") {
                        return Err(HostError::FailedPrecondition(format!(
                            "cannot update base branch while session '{session_id}' cleanup_phase is '{}'",
                            tx_phase.as_deref().unwrap_or("missing")
                        )));
                    }
                    let tx_checkout_phase: Option<String> = tx
                        .query_row(
                            "SELECT checkout_phase FROM session_repos
                             WHERE session_id = ?1 AND workspace_repo_id = ?2",
                            params![session_id, repo_id],
                            |row| row.get(0),
                        )
                        .optional()?;
                    if tx_checkout_phase.as_deref() != Some("ready") {
                        return Err(HostError::FailedPrecondition(format!(
                            "repository '{repo_id}' checkout is not ready"
                        )));
                    }
                    tx.execute(
                        "UPDATE main.session_repos
                         SET base_ref = ?1, base_oid = ?2, updated_at_ms = ?3
                         WHERE session_id = ?4 AND workspace_repo_id = ?5",
                        params![resolved.base_ref, effective_oid, now, session_id, repo_id],
                    )?;
                    let env = append_stream_event(
                        tx,
                        &format!("workspace:{workspace_id}"),
                        "session_updated",
                        &json!({
                            "session_id": session_id,
                            "workspace_repo_id": repo_id,
                            "base_ref": resolved.base_ref,
                            "base_oid": effective_oid,
                        }),
                    )?;
                    Ok(env)
                })
            },
        )?;

        self.events.publish_workspace(workspace_id, envelope);
        self.get_session(&GetSessionRequest {
            workspace_id: workspace_id.to_owned(),
            session_id: session_id.to_owned(),
        })
    }

    pub(crate) fn apply_provider_title(
        &self,
        workspace_id: &str,
        session_id: &str,
        title: &str,
    ) -> Result<(), HostError> {
        let title = title.trim();
        if title.is_empty() {
            return Ok(());
        }
        self.registry.open(workspace_id)?.with_tx_post_commit(
            |tx| update_session_title(tx, workspace_id, session_id, title, false),
            |evt| {
                if let Some(evt) = evt {
                    self.events.publish_workspace(workspace_id, evt.clone());
                }
                Ok(())
            },
        )?;
        Ok(())
    }

    pub fn set_session_pinned(
        &self,
        req: SetSessionPinnedRequest,
    ) -> Result<SessionSummary, HostError> {
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let session_id = require_text(&req.session_id, "session_id is required")?;
        let ws_db = self.registry.open(workspace_id)?;
        let (summary, _) = ws_db.with_tx_post_commit(
            |tx| {
                let mut summary = load_session_summary(tx, workspace_id, session_id)?;
                if summary.cleanup_phase != "active" {
                    return Err(HostError::FailedPrecondition(
                        "Only active sessions can be pinned".into(),
                    ));
                }
                if summary.pinned == req.pinned {
                    return Ok((summary, None));
                }
                tx.execute(
                    "UPDATE main.sessions SET pinned = ?1 WHERE session_id = ?2",
                    params![req.pinned, session_id],
                )?;
                summary.pinned = req.pinned;
                let evt = append_stream_event(
                    tx,
                    &format!("workspace:{workspace_id}"),
                    "session_pin_updated",
                    &json!({ "session_id": session_id, "pinned": req.pinned }),
                )?;
                Ok((summary, Some(evt)))
            },
            |(_, evt)| {
                if let Some(evt) = evt {
                    self.events.publish_workspace(workspace_id, evt.clone());
                }
                Ok(())
            },
        )?;
        Ok(summary)
    }

    pub fn rename_session(&self, req: RenameSessionRequest) -> Result<Session, HostError> {
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let session_id = require_text(&req.session_id, "session_id is required")?;
        let title = require_text(&req.title, "Session title is required")?;
        let ws_db = self.registry.open(workspace_id)?;

        ws_db.with_tx_post_commit(
            |tx| {
                let evt = update_session_title(tx, workspace_id, session_id, title, true)?;

                Ok(evt)
            },
            |evt| {
                if let Some(evt) = evt {
                    self.events.publish_workspace(workspace_id, evt.clone());
                }
                Ok(())
            },
        )?;
        self.get_session_db_only(workspace_id, session_id)
    }
}
