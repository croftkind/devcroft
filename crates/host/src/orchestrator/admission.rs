use super::*;

/// Core atomic admission function executed under `session_layout_lock` (for session conversations) and
/// `checkout_io_locks` (for all repos being locked). Captures pre-dispatch `before` checkpoints
/// before committing `work_requests.status = 'running'`, `attempts`, `session_repos.write_lock_attempt_id`,
/// and `attempt_checkpoints` in ONE SQLite transaction.
#[allow(clippy::too_many_arguments)]
pub(super) fn admit_conversation_locked(
    workspace_id: &str,
    conversation_id: &str,
    ws_db: &WorkspaceDb,
    data_root: &Path,
    profile: &Profile,
    repo_index_md: &str,
    checkout_locks: &CheckoutIoLocks,
    events: &EventBus,
) -> Result<Option<PreparedDispatch>, HostError> {
    // 1. Inspect conversation + oldest queued work_request + session repo state.
    let candidate = ws_db.with_conn(|conn| load_admission_candidate(conn, conversation_id))?;
    let Some(candidate) = candidate else {
        return Ok(None);
    };

    let instance = profile
        .provider_instances
        .iter()
        .find(|pi| pi.provider_instance_id == candidate.provider_instance_id)
        .ok_or_else(|| {
            HostError::FailedPrecondition(format!(
                "provider_instance_id '{}' no longer exists in profile '{}'",
                candidate.provider_instance_id, profile.profile_id
            ))
        })?;
    let driver = provider_kind_to_driver(instance.provider)?;
    let account = crate::profiles::managed_account(data_root, profile, instance, driver)?;
    let approval_policy = resolve_approval_policy(&candidate.options_json, instance);
    let cancel_grace_ms = resolve_cancel_grace_ms(&candidate.options_json, driver);

    let ws_dir = ws_db.workspace_dir().to_path_buf();

    // Pull request review conversations use their separate checkout and hold no session repo locks.
    let Some(session_id) = candidate.session_id.clone() else {
        let (cwd, pr_instructions) = if candidate.conversation_kind == "pr_review" {
            let pr_id = candidate
                .pull_request_id
                .as_deref()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    HostError::FailedPrecondition(
                        "pr_review conversation is missing pull_request_id".to_owned(),
                    )
                })?;
            let (pr, repo_name) = ws_db.with_conn(|conn| {
                let pr = crate::pull_requests::find_pr_by_id(conn, workspace_id, pr_id)?
                    .ok_or_else(|| {
                        HostError::NotFound(format!("pull request '{pr_id}' was not found"))
                    })?;
                let repo_name: String = conn
                    .query_row(
                        "SELECT repo_name FROM workspace_repos WHERE workspace_repo_id = ?1",
                        [&pr.workspace_repo_id],
                        |r| r.get(0),
                    )
                    .optional()?
                    .unwrap_or_else(|| pr.repo_name.clone());
                Ok((pr, repo_name))
            })?;
            let checkout_dir = crate::pull_requests::ensure_empty_pr_checkout_dir(
                &ws_dir,
                &repo_name,
                pr.pr_number,
            )?;
            let instructions = format!(
                "You are reviewing GitHub Pull Request #{num} in `{repo}`: \"{title}\" by @{author}.\n\
                 - Pull Request ID: `{pr_id}`\n\
                 - URL: {url}\n\
                 - Base: `{base_ref}` ({base_oid}) <- Head: `{head_ref}` ({head_oid})\n\
                 - State: `{state}`\n\n\
                 Use `read_pr_diff`, `read_pr_comments`, `draft_pr_comment`, and (when full repo context is needed) `materialize_pr_checkout`. \
                 Never claim comments were posted to GitHub; `draft_pr_comment` only saves local drafts for user approval.",
                num = pr.pr_number,
                repo = repo_name,
                title = pr.title,
                author = pr.author,
                url = pr.url,
                base_ref = pr.base_ref,
                base_oid = pr.base_oid,
                head_ref = pr.head_ref,
                head_oid = pr.head_oid,
                state = pr.state,
            );
            (checkout_dir, Some(instructions))
        } else {
            let dir = data_root.join("general-scratch").join(&profile.profile_id);
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&dir)?;
            (dir, None)
        };
        let canonical_cwd = std::fs::canonicalize(&cwd).unwrap_or(cwd);
        let attempt_id = format!("att-{}", Uuid::new_v4());
        let (resume_session, handoff) = ws_db.with_conn(|conn| {
            load_session_and_handoff(
                conn,
                conversation_id,
                &candidate.provider_instance_id,
                &canonical_cwd,
                &candidate.request_id,
            )
        })?;

        let (attempt_record, _) = ws_db.with_tx_post_commit(
            |tx| {
                if !is_conversation_free_and_request_queued(
                    tx,
                    conversation_id,
                    &candidate.request_id,
                )? {
                    return Ok((None, None));
                }
                let attempt_no: i32 = tx.query_row(
                    "SELECT COALESCE(MAX(attempt_no), 0) + 1 FROM attempts WHERE request_id = ?1",
                    params![candidate.request_id],
                    |r| r.get(0),
                )?;
                let now = now_ms();
                tx.execute(
                    "UPDATE main.work_requests SET status = 'running', updated_at_ms = ?1 WHERE request_id = ?2",
                    params![now, candidate.request_id],
                )?;
                promote_admitted_user_item_in_tx(tx, conversation_id, &candidate.request_id, now)?;
                tx.execute(
                    "INSERT INTO main.attempts (
                         attempt_id, request_id, attempt_no, status, cwd,
                         locked_repos_json, created_at_ms
                     ) VALUES (?1, ?2, ?3, 'dispatching', ?4, '[]', ?5)",
                    params![
                        attempt_id,
                        candidate.request_id,
                        attempt_no,
                        canonical_cwd.to_string_lossy(),
                        now
                    ],
                )?;
                let evt = append_stream_event(
                    tx,
                    &format!("conversation:{conversation_id}"),
                    "attempt_started",
                    &json!({
                        "conversation_id": conversation_id,
                        "request_id": candidate.request_id,
                        "attempt_id": attempt_id,
                        "attempt_no": attempt_no,
                        "status": "dispatching",
                        "locked_repos": [],
                        "cwd": canonical_cwd.to_string_lossy(),
                    }),
                )?;
                let rec = load_attempt_record(tx, &attempt_id)?;
                Ok((Some(rec), Some(evt)))
            },
            |(_, evt)| {
                if let Some(evt) = evt {
                    events.publish_workspace(workspace_id, evt.clone());
                }
                Ok(())
            },
        )?;

        let Some(attempt_record) = attempt_record else {
            return Ok(None);
        };
        return Ok(Some(PreparedDispatch {
            workspace_id: workspace_id.to_owned(),
            session_id: None,
            pull_request_id: candidate.pull_request_id,
            conversation_id: conversation_id.to_owned(),
            conversation_kind: candidate.conversation_kind,
            request_id: candidate.request_id,
            attempt_id,
            provider_instance_id: candidate.provider_instance_id,
            driver,
            account,
            profile_instructions_md: profile.instructions_md.clone(),
            profile_skills_dir: non_empty(&profile.skills_dir).map(PathBuf::from),
            profile_providers: Vec::new(),
            profile_mcp_servers: crate::profiles::parse_profile_mcp_servers(
                &profile.mcp_servers_json,
            ),
            workspace_dir: ws_dir,
            repo_index_md: repo_index_md.to_owned(),
            model: candidate.model,
            effort: candidate.effort,
            options_json: candidate.options_json,
            prompt: candidate.prompt,
            attachments: candidate.attachments,
            cwd: canonical_cwd,
            approval_policy,
            session_repos_root: None,
            locked_repos: Vec::new(),
            read_only_sibling_repos: Vec::new(),
            extra_instructions_md: pr_instructions,
            linked_tasks_md: None,
            resume_session,
            conversation_handoff: handoff,
            cancel_grace_ms,
            attempt_record,
        }));
    };

    // Session conversation (`session_main`, `session_child`, or `session_review`).
    let linked_tasks_md =
        ws_db.with_conn(|conn| crate::tasks::launch_context(conn, &session_id))?;
    if candidate.conversation_kind == "session_review" {
        let (session_title, pinned_refs_json, snapshot_rel_path) =
            match ws_db.with_conn(|conn| {
                let phase_and_title: Option<(String, String)> = conn
                    .query_row(
                        "SELECT cleanup_phase, title FROM sessions WHERE session_id = ?1",
                        params![session_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((phase, title)) = phase_and_title else {
                    return Ok(None);
                };
                if phase != "active" {
                    return Ok(None);
                }
                let conv_row: Option<(String, Option<String>)> = conn
                    .query_row(
                        "SELECT pinned_refs_json, snapshot_rel_path
                     FROM conversations
                     WHERE conversation_id = ?1",
                        params![conversation_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((pinned_json, Some(snap_rel))) = conv_row else {
                    return Ok(None);
                };
                if snap_rel.trim().is_empty() {
                    return Ok(None);
                }
                Ok(Some((title, pinned_json, snap_rel)))
            })? {
                Some(v) => v,
                None => return Ok(None),
            };

        let manifest = parse_pinned_review_manifest(&pinned_refs_json)?;
        if manifest.is_empty() {
            return Err(HostError::FailedPrecondition(format!(
                "session_review conversation '{conversation_id}' has an empty pinned_refs_json manifest"
            )));
        }

        let manifest_repo_ids: Vec<String> = manifest.keys().cloned().collect();
        let specs: Vec<ReviewSnapshotRepoSpec> = manifest
            .iter()
            .map(|(repo_id, entry)| ReviewSnapshotRepoSpec {
                workspace_repo_id: repo_id.clone(),
                repo_name: entry.repo_name.clone(),
                canonical_path: ws_dir.join(&entry.canonical_rel_path),
                pinned_oid: entry.pinned_oid.clone(),
            })
            .collect();

        return checkout_locks.with_repo_io_locks(
            workspace_id,
            &session_id,
            &manifest_repo_ids,
            || {
                let still_eligible = ws_db.with_conn(|conn| {
                    if !is_conversation_free_and_request_queued(
                        conn,
                        conversation_id,
                        &candidate.request_id,
                    )? {
                        return Ok(false);
                    }
                    let phase: Option<String> = conn
                        .query_row(
                            "SELECT cleanup_phase FROM sessions WHERE session_id = ?1",
                            params![session_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    Ok(phase.as_deref() == Some("active"))
                })?;
                if !still_eligible {
                    return Ok(None);
                }

                let attempt_id = format!("att-{}", Uuid::new_v4());
                let snapshot_dir = ws_dir.join(&snapshot_rel_path);
                materialize_review_snapshot(&snapshot_dir, &specs).map_err(|err| {
                    HostError::FailedPrecondition(format!(
                        "failed to materialize disposable review snapshot: {err:#}"
                    ))
                })?;
                let canonical_snapshot_dir =
                    std::fs::canonicalize(&snapshot_dir).unwrap_or(snapshot_dir.clone());

                // Load session/handoff strictly from this `session_review` conversation's own
                // timeline — NEVER any implementation (`session_main`/`session_child`) history.
                let (resume_session, handoff) = ws_db.with_conn(|conn| {
                    load_session_and_handoff(
                        conn,
                        conversation_id,
                        &candidate.provider_instance_id,
                        &canonical_snapshot_dir,
                        &candidate.request_id,
                    )
                })?;

                let tx_res = ws_db.with_tx_post_commit(
                    |tx| {
                        if !is_conversation_free_and_request_queued(
                            tx,
                            conversation_id,
                            &candidate.request_id,
                        )? {
                            return Ok((None, Vec::new()));
                        }
                        let phase: Option<String> = tx
                            .query_row(
                                "SELECT cleanup_phase FROM sessions WHERE session_id = ?1",
                                params![session_id],
                                |r| r.get(0),
                            )
                            .optional()?;
                        if phase.as_deref() != Some("active") {
                            return Ok((None, Vec::new()));
                        }

                        let attempt_no: i32 = tx.query_row(
                            "SELECT COALESCE(MAX(attempt_no), 0) + 1 FROM attempts WHERE request_id = ?1",
                            params![candidate.request_id],
                            |r| r.get(0),
                        )?;
                        let now = now_ms();

                        promote_admitted_user_item_in_tx(tx, conversation_id, &candidate.request_id, now)?;
                        tx.execute(
                            "UPDATE main.work_requests
                             SET status = 'running', updated_at_ms = ?1
                             WHERE request_id = ?2",
                            params![now, candidate.request_id],
                        )?;
                        tx.execute(
                            "INSERT INTO main.attempts (
                                 attempt_id, request_id, attempt_no, status, cwd,
                                 locked_repos_json, created_at_ms
                             ) VALUES (?1, ?2, ?3, 'dispatching', ?4, '[]', ?5)",
                            params![
                                attempt_id,
                                candidate.request_id,
                                attempt_no,
                                canonical_snapshot_dir.to_string_lossy(),
                                now
                            ],
                        )?;

                        let evt = append_stream_event(
                            tx,
                            &format!("conversation:{conversation_id}"),
                            "attempt_started",
                            &json!({
                                "conversation_id": conversation_id,
                                "request_id": candidate.request_id,
                                "attempt_id": attempt_id,
                                "attempt_no": attempt_no,
                                "status": "dispatching",
                                "locked_repos": [],
                                "cwd": canonical_snapshot_dir.to_string_lossy(),
                                "snapshot_rel_path": snapshot_rel_path,
                            }),
                        )?;
                        let rec = load_attempt_record(tx, &attempt_id)?;
                        Ok((Some(rec), vec![evt]))
                    },
                    |(rec, evts)| {
                        if rec.is_some() {
                            for evt in evts {
                                events.publish_workspace(workspace_id, evt.clone());
                            }
                        }
                        Ok(())
                    },
                );

                let attempt_record = match tx_res {
                    Ok((Some(rec), _)) => rec,
                    Ok((None, _)) => {
                        let _ = remove_review_snapshot_dir(&ws_dir, &snapshot_rel_path);
                        return Ok(None);
                    }
                    Err(err) => {
                        let _ = remove_review_snapshot_dir(&ws_dir, &snapshot_rel_path);
                        return Err(err);
                    }
                };

                let extra_instructions_md =
                    Some(build_review_extra_instructions(&session_title, &manifest));

                Ok(Some(PreparedDispatch {
                    workspace_id: workspace_id.to_owned(),
                    session_id: Some(session_id.clone()),
                    pull_request_id: None,
                    conversation_id: conversation_id.to_owned(),
                    conversation_kind: candidate.conversation_kind,
                    request_id: candidate.request_id,
                    attempt_id,
                    provider_instance_id: candidate.provider_instance_id,
                    driver,
                    account,
                    profile_instructions_md: profile.instructions_md.clone(),
                    profile_skills_dir: non_empty(&profile.skills_dir).map(PathBuf::from),
                    profile_providers: Vec::new(),
                    profile_mcp_servers: crate::profiles::parse_profile_mcp_servers(
                        &profile.mcp_servers_json,
                    ),
                    workspace_dir: ws_dir,
                    repo_index_md: repo_index_md.to_owned(),
                    model: candidate.model,
                    effort: candidate.effort,
                    options_json: candidate.options_json,
                    prompt: candidate.prompt,
                    attachments: candidate.attachments,
                    cwd: canonical_snapshot_dir.clone(),
                    approval_policy,
                    session_repos_root: Some(canonical_snapshot_dir),
                    locked_repos: Vec::new(),
                    read_only_sibling_repos: Vec::new(),
                    extra_instructions_md,
                    linked_tasks_md,
                    resume_session,
                    conversation_handoff: handoff,
                    cancel_grace_ms,
                    attempt_record,
                }))
            },
        );
    }

    // Delegated child requests stay queued until their `parent_attempt_id` confirms stop and
    // releases its locks — never handing off locks mid-turn or admitting partial batches while
    // `session_main` is still emitting delegations.
    if ws_db.with_conn(|conn| is_delegated_parent_attempt_active(conn, &candidate.request_id))? {
        return Ok(None);
    }

    let (session_rel_path, session_repos) = ws_db
        .with_conn(|conn| {
            let session_row: Option<(String, String)> = conn
                .query_row(
                    "SELECT cleanup_phase, session_rel_path FROM sessions WHERE session_id = ?1",
                    params![session_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((phase, rel_path)) = session_row else {
                return Ok(None);
            };
            if phase != "active" {
                return Ok(None);
            }
            let repos = load_session_repos_conn(conn, &session_id)?;
            Ok(Some((rel_path, repos)))
        })?
        .map_or((String::new(), Vec::new()), |(r, v)| (r, v));

    if session_rel_path.is_empty() {
        return Ok(None);
    }

    // Explicit targets wait for their checkouts and locks. The main thread can
    // explore and acquire more repos even when other checkouts are unavailable.
    let mut extra_instructions_md = None;
    let repos_to_lock: Vec<SessionRepoRow> = if !candidate.target_repos.is_empty() {
        let mut selected = Vec::with_capacity(candidate.target_repos.len());
        for target_name in &candidate.target_repos {
            let Some(repo) = session_repos.iter().find(|r| &r.repo_name == target_name) else {
                return Ok(None);
            };
            if repo.checkout_phase != "ready" || repo.write_lock_attempt_id.is_some() {
                return Ok(None);
            }
            selected.push(repo.clone());
        }
        selected
    } else if candidate.conversation_kind == "session_main" {
        let locked_by_others: Vec<_> = session_repos
            .iter()
            .filter(|repo| repo.write_lock_attempt_id.is_some())
            .map(|repo| format!("`{}`", repo.repo_name))
            .collect();
        if !locked_by_others.is_empty() {
            extra_instructions_md = Some(format!(
                "## Active Repository Locks\nChild threads hold write locks on {}. This turn starts without locks. Use acquire_repo_write_lock before editing any checked-out repository.",
                locked_by_others.join(", ")
            ));
            Vec::new()
        } else {
            session_repos
                .iter()
                .filter(|repo| repo.checkout_phase == "ready")
                .cloned()
                .collect()
        }
    } else {
        Vec::new()
    };

    let coordination_guidance = match candidate.conversation_kind.as_str() {
        "session_main" => Some(
            "## Devcroft Session Coordination Tools\nYou are the session's main thread (`session_main`). \
             You can edit repositories you hold a write lock for or coordinate parallel work via the `devcroft` MCP tools: \
             `query_repo_index`, `checkout_repo` (materializes repos and acquires write locks in this turn), `delegate_child` (spawns interactive `session_child` threads that queue until this turn finishes \
             and then run in parallel across disjoint repos), \
             `start_review` (launches an independent fresh-context `session_review` in a full-layout disposable CoW snapshot), `list_child_threads`, `read_child_result`, and \
             non-blocking `acquire_repo_write_lock`."
                .to_owned(),
        ),
        "session_child" => Some(
            "## Devcroft Child Thread Tools\nYou are an interactive child thread (`session_child`). \
             You can read all sibling repositories under `$DEVCROFT_SESSION_ROOT`, write strictly within your locked repository set, \
             and use the `devcroft` MCP tools: `query_repo_index`, `checkout_repo`, non-blocking `acquire_repo_write_lock`, \
             `report_progress` (informational only; never ends your turn), and `report_blocker` \
             (surfaces a blocker immediately to Main and Inbox and pauses automatic parent wake-up)."
                .to_owned(),
        ),
        _ => None,
    };
    extra_instructions_md = match (extra_instructions_md, coordination_guidance) {
        (Some(a), Some(b)) => Some(format!("{a}\n\n{b}")),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };

    let lock_repo_ids: Vec<String> = repos_to_lock
        .iter()
        .map(|r| r.workspace_repo_id.clone())
        .collect();
    let all_repo_names: Vec<String> = session_repos
        .iter()
        .filter(|r| r.checkout_phase == "ready")
        .map(|r| r.repo_name.clone())
        .collect();
    let locked_repo_names: Vec<String> =
        repos_to_lock.iter().map(|r| r.repo_name.clone()).collect();

    checkout_locks.with_repo_io_locks(workspace_id, &session_id, &lock_repo_ids, || {
        // Re-check conversation and repo locks inside repo_io_locks before touching disk.
        let still_eligible = ws_db.with_conn(|conn| {
            if !is_conversation_free_and_request_queued(conn, conversation_id, &candidate.request_id)?
            {
                return Ok(false);
            }
            if is_delegated_parent_attempt_active(conn, &candidate.request_id)? {
                return Ok(false);
            }
            let phase: Option<String> = conn
                .query_row(
                    "SELECT cleanup_phase FROM sessions WHERE session_id = ?1",
                    params![session_id],
                    |r| r.get(0),
                )
                .optional()?;
            if phase.as_deref() != Some("active") {
                return Ok(false);
            }
            for repo_id in &lock_repo_ids {
                let lock_holder: Option<Option<String>> = conn
                    .query_row(
                        "SELECT write_lock_attempt_id FROM session_repos
                         WHERE session_id = ?1 AND workspace_repo_id = ?2 AND checkout_phase = 'ready'",
                        params![session_id, repo_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                if !matches!(lock_holder, Some(None)) {
                    return Ok(false);
                }
            }
            Ok(true)
        })?;
        if !still_eligible {
            return Ok(None);
        }

        let attempt_id = format!("att-{}", Uuid::new_v4());
        let repos_root = ws_dir.join(&session_rel_path).join("repos");
        let cwd = std::fs::canonicalize(&repos_root)?;
        let read_only_sibling_repos = all_repo_names
            .into_iter()
            .filter(|name| !locked_repo_names.contains(name))
            .collect();

        // Capture pre-dispatch `before` checkpoints on disk while holding `checkout_io_locks`!
        let mut captured_baselines: Vec<(SessionRepoRow, BaselineCheckpoint)> =
            Vec::with_capacity(repos_to_lock.len());
        for repo in &repos_to_lock {
            let repo_path = ws_dir.join(&repo.canonical_rel_path);
            match capture_baseline_checkpoint(&repo_path, &attempt_id) {
                Ok(baseline) => captured_baselines.push((repo.clone(), baseline)),
                Err(err) => {
                    for (prev_repo, prev_cp) in &captured_baselines {
                        let _ = delete_checkpoint_ref(
                            &ws_dir.join(&prev_repo.canonical_rel_path),
                            &prev_cp.before_ref,
                        );
                    }
                    return Err(HostError::Internal(err));
                }
            }
        }

        let (resume_session, handoff) = ws_db.with_conn(|conn| {
            load_session_and_handoff(
                conn,
                conversation_id,
                &candidate.provider_instance_id,
                &cwd,
                &candidate.request_id,
            )
        })?;

        let locked_repos_json = serde_json::to_string(&locked_repo_names)?;
        // Commit work_request='running', attempt='dispatching', repo write locks, AND baseline
        // attempt_checkpoints ALL in ONE atomic SQLite transaction!
        let tx_res = ws_db.with_tx_post_commit(
            |tx| {
                if !is_conversation_free_and_request_queued(
                    tx,
                    conversation_id,
                    &candidate.request_id,
                )? {
                    return Ok((None, Vec::new()));
                }
                if is_delegated_parent_attempt_active(tx, &candidate.request_id)? {
                    return Ok((None, Vec::new()));
                }
                let phase: Option<String> = tx
                    .query_row(
                        "SELECT cleanup_phase FROM sessions WHERE session_id = ?1",
                        params![session_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                if phase.as_deref() != Some("active") {
                    return Ok((None, Vec::new()));
                }
                for repo in &repos_to_lock {
                    let holder: Option<Option<String>> = tx
                        .query_row(
                            "SELECT write_lock_attempt_id FROM session_repos
                             WHERE session_id = ?1 AND workspace_repo_id = ?2 AND checkout_phase = 'ready'",
                            params![session_id, repo.workspace_repo_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if !matches!(holder, Some(None)) {
                        return Ok((None, Vec::new()));
                    }
                }

                let attempt_no: i32 = tx.query_row(
                    "SELECT COALESCE(MAX(attempt_no), 0) + 1 FROM attempts WHERE request_id = ?1",
                    params![candidate.request_id],
                    |r| r.get(0),
                )?;
                let now = now_ms();

                tx.execute(
                    "UPDATE main.work_requests
                     SET status = 'running', updated_at_ms = ?1
                     WHERE request_id = ?2",
                    params![now, candidate.request_id],
                )?;
                promote_admitted_user_item_in_tx(tx, conversation_id, &candidate.request_id, now)?;

                tx.execute(
                    "INSERT INTO main.attempts (
                         attempt_id, request_id, attempt_no, status, cwd,
                         locked_repos_json, created_at_ms
                     ) VALUES (?1, ?2, ?3, 'dispatching', ?4, ?5, ?6)",
                    params![
                        attempt_id,
                        candidate.request_id,
                        attempt_no,
                        cwd.to_string_lossy(),
                        locked_repos_json,
                        now
                    ],
                )?;

                for (repo, baseline) in &captured_baselines {
                    tx.execute(
                        "UPDATE main.session_repos
                         SET write_lock_attempt_id = ?1, updated_at_ms = ?2
                         WHERE session_id = ?3 AND workspace_repo_id = ?4",
                        params![attempt_id, now, session_id, repo.workspace_repo_id],
                    )?;
                    tx.execute(
                        "INSERT INTO main.attempt_checkpoints (
                             attempt_id, workspace_repo_id, canonical_rel_path,
                             before_ref, before_oid, before_head_oid, created_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                        params![
                            attempt_id,
                            repo.workspace_repo_id,
                            repo.canonical_rel_path,
                            baseline.before_ref,
                            baseline.before_oid,
                            baseline.before_head_oid,
                            now
                        ],
                    )?;
                }

                let mut evts = Vec::new();
                evts.push(append_stream_event(
                    tx,
                    &format!("conversation:{conversation_id}"),
                    "attempt_started",
                    &json!({
                        "conversation_id": conversation_id,
                        "request_id": candidate.request_id,
                        "attempt_id": attempt_id,
                        "attempt_no": attempt_no,
                        "status": "dispatching",
                        "locked_repos": locked_repo_names,
                        "cwd": cwd.to_string_lossy(),
                    }),
                )?);
                if !locked_repo_names.is_empty() {
                    evts.push(append_stream_event(
                        tx,
                        &format!("workspace:{workspace_id}"),
                        "session_repo_locks_changed",
                        &json!({
                            "session_id": session_id,
                            "attempt_id": attempt_id,
                            "locked_repos": locked_repo_names,
                        }),
                    )?);
                }

                let rec = load_attempt_record(tx, &attempt_id)?;
                Ok((Some(rec), evts))
            },
            |(rec, evts)| {
                if rec.is_some() {
                    for evt in evts {
                        events.publish_workspace(workspace_id, evt.clone());
                    }
                }
                Ok(())
            },
        );

        let attempt_record = match tx_res {
            Ok((Some(rec), _)) => rec,
            Ok((None, _)) => {
                for (repo, baseline) in &captured_baselines {
                    let _ = delete_checkpoint_ref(
                        &ws_dir.join(&repo.canonical_rel_path),
                        &baseline.before_ref,
                    );
                }
                return Ok(None);
            }
            Err(err) => {
                for (repo, baseline) in &captured_baselines {
                    let _ = delete_checkpoint_ref(
                        &ws_dir.join(&repo.canonical_rel_path),
                        &baseline.before_ref,
                    );
                }
                return Err(err);
            }
        };

        let profile_providers =
            if candidate.conversation_kind == "session_main" {
                profile_context_fields(profile)
            } else {
                Vec::new()
            };

        Ok(Some(PreparedDispatch {
            workspace_id: workspace_id.to_owned(),
            session_id: Some(session_id.clone()),
            pull_request_id: None,
            conversation_id: conversation_id.to_owned(),
            conversation_kind: candidate.conversation_kind,
            request_id: candidate.request_id,
            attempt_id,
            provider_instance_id: candidate.provider_instance_id,
            driver,
            account,
            profile_instructions_md: profile.instructions_md.clone(),
            profile_skills_dir: non_empty(&profile.skills_dir).map(PathBuf::from),
            profile_providers,
            profile_mcp_servers: crate::profiles::parse_profile_mcp_servers(
                &profile.mcp_servers_json,
            ),
            workspace_dir: ws_dir,
            repo_index_md: repo_index_md.to_owned(),
            model: candidate.model,
            effort: candidate.effort,
            options_json: candidate.options_json,
            prompt: candidate.prompt,
            attachments: candidate.attachments,
            cwd: cwd,
            approval_policy,
            session_repos_root: Some(repos_root),
            locked_repos: locked_repo_names,
            read_only_sibling_repos,
            extra_instructions_md,
            linked_tasks_md,
            resume_session,
            conversation_handoff: handoff,
            cancel_grace_ms,
            attempt_record,
        }))
    })
}

pub(super) fn load_admission_candidate(
    conn: &Connection,
    conversation_id: &str,
) -> Result<Option<AdmissionCandidate>, HostError> {
    let busy: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM work_requests
             WHERE conversation_id = ?1 AND status IN ('running', 'uncertain')
             LIMIT 1",
            params![conversation_id],
            |r| r.get(0),
        )
        .optional()?;
    if busy.is_some() {
        return Ok(None);
    }

    let active_att: Option<i64> = conn
        .query_row(
            "SELECT 1
             FROM attempts a
             JOIN work_requests wr ON wr.request_id = a.request_id
             WHERE wr.conversation_id = ?1
               AND a.status IN ('dispatching', 'running', 'background_running', 'waiting_for_input', 'cancelling', 'uncertain')
             LIMIT 1",
            params![conversation_id],
            |r| r.get(0),
        )
        .optional()?;
    if active_att.is_some() {
        return Ok(None);
    }

    conn.query_row(
        "SELECT c.kind, c.session_id, c.pull_request_id, wr.request_id, wr.provider_instance_id,
                wr.model, wr.effort, wr.options_json, wr.target_repos_json, wr.prompt, wr.anchors_json
         FROM work_requests wr
         JOIN conversations c ON c.conversation_id = wr.conversation_id
         WHERE wr.conversation_id = ?1 AND wr.status = 'queued'
         ORDER BY wr.created_at_ms ASC, wr.rowid ASC
         LIMIT 1",
        params![conversation_id],
        |row| {
            let target_json: String = row.get(8)?;
            let anchors_json: String = row.get(10)?;
            Ok(AdmissionCandidate {
                conversation_kind: row.get(0)?,
                session_id: row.get(1)?,
                pull_request_id: row.get(2)?,
                request_id: row.get(3)?,
                provider_instance_id: row.get(4)?,
                model: row.get(5)?,
                effort: row.get(6)?,
                options_json: row.get(7)?,
                target_repos: serde_json::from_str(&target_json).unwrap_or_default(),
                prompt: prompt_with_artifact_anchors(row.get(9)?, &anchors_json),
                attachments: extract_prompt_attachments(&anchors_json),
            })
        },
    )
    .optional()
    .map_err(Into::into)
}

pub(super) fn is_conversation_free_and_request_queued(
    conn: &Connection,
    conversation_id: &str,
    request_id: &str,
) -> Result<bool, HostError> {
    let busy: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM work_requests
             WHERE conversation_id = ?1 AND status IN ('running', 'uncertain')
             LIMIT 1",
            params![conversation_id],
            |r| r.get(0),
        )
        .optional()?;
    if busy.is_some() {
        return Ok(false);
    }

    let active_att: Option<i64> = conn
        .query_row(
            "SELECT 1
             FROM attempts a
             JOIN work_requests wr ON wr.request_id = a.request_id
             WHERE wr.conversation_id = ?1
               AND a.status IN ('dispatching', 'running', 'background_running', 'waiting_for_input', 'cancelling', 'uncertain')
             LIMIT 1",
            params![conversation_id],
            |r| r.get(0),
        )
        .optional()?;
    if active_att.is_some() {
        return Ok(false);
    }

    let oldest_queued: Option<String> = conn
        .query_row(
            "SELECT request_id FROM work_requests
             WHERE conversation_id = ?1 AND status = 'queued'
             ORDER BY created_at_ms ASC, rowid ASC
             LIMIT 1",
            params![conversation_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(oldest_queued.as_deref() == Some(request_id))
}

impl Orchestrator {
    /// Scans all conversations in `session_id` with queued work requests (oldest-first) and admits
    /// every eligible conversation whose required repos are unlocked.
    pub async fn schedule_session(self: &Arc<Self>, workspace_id: &str, session_id: &str) {
        let ws = workspace_id.to_owned();
        let session_id = session_id.to_owned();
        let conv_ids: Vec<String> = self
            .worker(move |host| {
                host.workspaces.conversation_db(&ws)?.with_conn(|conn| {
                    let mut stmt = conn.prepare(
                        "SELECT wr.conversation_id
                     FROM work_requests wr
                     JOIN conversations c ON c.conversation_id = wr.conversation_id
                     WHERE c.session_id = ?1 AND wr.status = 'queued'
                     GROUP BY wr.conversation_id
                     ORDER BY MIN(wr.created_at_ms) ASC, MIN(wr.rowid) ASC",
                    )?;
                    let ids = stmt
                        .query_map(params![session_id], |r| r.get(0))?
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(ids)
                })
            })
            .await
            .unwrap_or_default();

        for conv_id in conv_ids {
            if let Err(err) = self.try_admit_conversation(workspace_id, &conv_id).await {
                eprintln!(
                    "Orchestrator failed to admit queued work for conversation '{conv_id}': {err}"
                );
            }
        }
    }

    /// Attempts to admit the oldest queued `work_request` for `conversation_id`.
    /// Runs admission through provider launch in a host-owned Tokio session so cancelling/dropping
    /// the caller's RPC future while checkpoint capture or DB admission is in flight can never
    /// orphan a committed `dispatching` attempt or its repository write locks.
    /// Returns `Ok(Some(attempt))` if an attempt was committed and dispatched, or `Ok(None)` if
    /// queued work is blocked by per-conversation serialization, repo write locks, or cleanup.
    pub async fn try_admit_conversation(
        self: &Arc<Self>,
        workspace_id: &str,
        conversation_id: &str,
    ) -> Result<Option<AttemptRecord>, HostError> {
        let orchestrator = Arc::clone(self);
        let ws_id = workspace_id.to_owned();
        let conv_id = conversation_id.to_owned();
        let handle = tokio::spawn(async move {
            let prepared = orchestrator
                .prepare_and_commit_admission(&ws_id, &conv_id)
                .await?;
            let Some(dispatch) = prepared else {
                return Ok(None);
            };
            let attempt_record = dispatch.attempt_record.clone();
            orchestrator.spawn_dispatched_attempt(dispatch).await;
            Ok(Some(attempt_record))
        });
        handle.await.map_err(|err| {
            HostError::Internal(anyhow::anyhow!("admission session panicked: {err}"))
        })?
    }

    pub(super) async fn prepare_and_commit_admission(
        self: &Arc<Self>,
        workspace_id: &str,
        conversation_id: &str,
    ) -> Result<Option<PreparedDispatch>, HostError> {
        let ws_id_owned = workspace_id.to_owned();
        let conv_id_owned = conversation_id.to_owned();
        self.worker(move |host| {
            let workspace_id = ws_id_owned.as_str();
            let conversation_id = conv_id_owned.as_str();
            let ws_db = host.workspaces.conversation_db(workspace_id)?;

            // Load profile once (lock order: host.db before checkout work / checkout locks).
            let (profile_id, repo_index_md) = ws_db.with_conn(|conn| {
                if workspace_id.is_empty() {
                    return Ok(conn.query_row(
                        "SELECT profile_id, '' FROM conversations WHERE conversation_id=?1",
                        [conversation_id],
                        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                    )?);
                }
                conn.query_row(
                    "SELECT profile_id, repo_index_md FROM workspace_meta LIMIT 1",
                    [],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
                )
                .optional()?
                .ok_or_else(|| {
                    HostError::NotFound(format!("workspace '{workspace_id}' metadata missing"))
                })
            })?;
            let profile = host.profiles.get(&profile_id)?;

            let session_id_opt: Option<String> = ws_db.with_conn(|conn| {
                conn.query_row(
                    "SELECT session_id FROM conversations WHERE conversation_id = ?1",
                    params![conversation_id],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or_else(|| {
                    HostError::NotFound(format!("conversation '{conversation_id}' was not found"))
                })
            })?;

            let data_root = host.workspaces.data_root().to_path_buf();
            let checkout_locks = Arc::clone(&host.checkout_io_locks);
            let events = Arc::clone(&host.events);
            let registry = host.workspaces.clone();
            #[cfg(any(test, feature = "dev-seed"))]
            let admission_hook = host
                .test_hooks()
                .and_then(|h| h.inside_admission_worker.clone());

            #[cfg(any(test, feature = "dev-seed"))]
            if let Some(hook) = admission_hook {
                hook(&conv_id_owned);
            }
            let _admission = registry.admission.read().unwrap();
            registry.conversation_db(&ws_id_owned)?;
            let admit_fn = || {
                admit_conversation_locked(
                    &ws_id_owned,
                    &conv_id_owned,
                    &ws_db,
                    &data_root,
                    &profile,
                    &repo_index_md,
                    &checkout_locks,
                    &events,
                )
            };
            if let Some(tid) = session_id_opt.as_deref() {
                checkout_locks.with_session_layout_lock(&ws_id_owned, tid, admit_fn)
            } else {
                admit_fn()
            }
        })
        .await
    }
}
