use super::*;

pub(super) fn parse_pinned_review_manifest(
    pinned_refs_json: &str,
) -> Result<BTreeMap<String, PinnedReviewRepo>, HostError> {
    let trimmed = pinned_refs_json.trim();
    if trimmed.is_empty() || trimmed == "{}" {
        return Ok(BTreeMap::new());
    }
    serde_json::from_str(trimmed).map_err(|err| {
        HostError::FailedPrecondition(format!("invalid review pinned_refs_json manifest: {err}"))
    })
}

pub(super) fn latest_completed_checkpoint_oid(
    conn: &Connection,
    session_id: &str,
    workspace_repo_id: &str,
) -> Result<Option<String>, HostError> {
    conn.query_row(
        "SELECT ac.after_oid
         FROM attempt_checkpoints ac
         JOIN attempts a ON a.attempt_id = ac.attempt_id
         JOIN work_requests wr ON wr.request_id = a.request_id
         JOIN conversations c ON c.conversation_id = wr.conversation_id
         WHERE c.session_id = ?1
           AND ac.workspace_repo_id = ?2
           AND ac.after_oid IS NOT NULL
           AND ac.after_oid != ''
         ORDER BY ac.created_at_ms DESC, ac.rowid DESC
         LIMIT 1",
        params![session_id, workspace_repo_id],
        |r| r.get::<_, String>(0),
    )
    .optional()
    .map_err(Into::into)
}

pub(super) fn is_oid_retained_by_session_checkpoint(
    conn: &Connection,
    session_id: &str,
    workspace_repo_id: &str,
    oid: &str,
) -> Result<bool, HostError> {
    let retained: Option<i64> = conn
        .query_row(
            "SELECT 1
             FROM attempt_checkpoints ac
             JOIN attempts a ON a.attempt_id = ac.attempt_id
             JOIN work_requests wr ON wr.request_id = a.request_id
             JOIN conversations c ON c.conversation_id = wr.conversation_id
             WHERE c.session_id = ?1
               AND ac.workspace_repo_id = ?2
               AND ac.after_oid = ?3
               AND ac.after_ref IS NOT NULL
             LIMIT 1",
            params![session_id, workspace_repo_id, oid],
            |r| r.get(0),
        )
        .optional()?;
    Ok(retained.is_some())
}

pub(super) fn short_oid(oid: &str) -> &str {
    if oid.len() > 7 { &oid[..7] } else { oid }
}

pub(super) fn default_review_title(manifest: &BTreeMap<String, PinnedReviewRepo>) -> String {
    let focus: Vec<&PinnedReviewRepo> = manifest.values().filter(|e| e.targeted).collect();
    let chosen: Vec<&PinnedReviewRepo> = if !focus.is_empty() {
        focus
    } else {
        manifest.values().collect()
    };
    match chosen.as_slice() {
        [] => "Review".to_owned(),
        [one] => format!("Review: {} @ {}", one.repo_name, short_oid(&one.pinned_oid)),
        [a, b] => format!(
            "Review: {} @ {} · {} @ {}",
            a.repo_name,
            short_oid(&a.pinned_oid),
            b.repo_name,
            short_oid(&b.pinned_oid)
        ),
        many => format!("Review: {} repos", many.len()),
    }
}

pub(super) fn build_review_extra_instructions(
    session_title: &str,
    manifest: &BTreeMap<String, PinnedReviewRepo>,
) -> String {
    let mut lines = vec![
        "## Independent Code Review Context".to_owned(),
        format!("- Session goal: {}", session_title.trim()),
        "- You have zero implementation conversation history so your review remains independent and unbiased.".to_owned(),
        "- Every session repository is materialized at its exact pinned commit inside this disposable snapshot directory (`$DEVCROFT_SESSION_ROOT/<repo>`), preserving relative sibling paths (such as `../shared`).".to_owned(),
        "- You may run builds, tests, and linters freely inside this disposable snapshot; any files written here are discarded after your turn stops and never affect the canonical session checkouts.".to_owned(),
        "- Use the `devcroft` MCP tool `read_session_diff` to inspect exact pinned diffs (`base_oid..pinned_oid`) without reading live implementation trees.".to_owned(),
        String::new(),
        "### Pinned Repository Manifest".to_owned(),
    ];
    for entry in manifest.values() {
        let mut flags = Vec::new();
        if entry.targeted {
            flags.push("review target");
        }
        if entry.modified {
            flags.push("modified");
        } else {
            flags.push("unchanged sibling");
        }
        if entry.dirty {
            flags.push("pinned dirty worktree");
        }
        if entry.locked_at_pin {
            flags.push("canonical repo locked at pin; pinned to latest checkpoint/base");
        }
        lines.push(format!(
            "- `{}`: base `{}` -> pinned `{}` ({}; source: `{}`)",
            entry.repo_name,
            short_oid(&entry.base_oid),
            short_oid(&entry.pinned_oid),
            flags.join(", "),
            entry.pin_source,
        ));
    }
    lines.join("\n")
}

impl Orchestrator {
    /// Creates a fresh `session_review` conversation pinned to every repository in `session_id`,
    /// enqueues its initial prompt, and admits it to materialize a full-layout disposable CoW
    /// snapshot under `<session-root>/review-snapshots/<conversation-id>/`.
    ///
    /// Runs creation through admission inside a host-owned Tokio session so dropping the caller's RPC
    /// future mid-pinning cannot strand the review in `queued`, and deduplicated retries resume
    /// admission whenever the persisted initial review request is still `queued`.
    pub async fn start_review(
        self: &Arc<Self>,
        req: StartReviewRequest,
    ) -> Result<StartReviewResponse, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?.to_owned();
        let ws_id = require_text(&req.workspace_id, "workspace_id is required")?.to_owned();
        let session_id = require_text(&req.session_id, "session_id is required")?.to_owned();
        let prompt = non_empty(&req.prompt)
            .unwrap_or(DEFAULT_REVIEW_PROMPT)
            .to_owned();
        let input = StartReviewInput {
            prompt: Some(prompt),
            title: None,
            target_repos: req.target_repos,
            provider_instance_id: non_empty(&req.provider_instance_id).map(str::to_owned),
            provider: None,
            model: non_empty(&req.model).map(str::to_owned),
            effort: non_empty(&req.effort).map(str::to_owned),
            options_json: None,
        };

        let orchestrator = Arc::clone(self);
        let handle = tokio::spawn(async move {
            let orch_bg = Arc::clone(&orchestrator);
            let ws_id_bg = ws_id.clone();
            let session_id_bg = session_id.clone();
            let command_id_bg = command_id.clone();
            let created = tokio::task::spawn_blocking(move || {
                orch_bg.create_review_conversation_blocking(
                    &ws_id_bg,
                    &session_id_bg,
                    &command_id_bg,
                    "start_review",
                    None,
                    input,
                )
            })
            .await
            .map_err(|err| HostError::Internal(anyhow::anyhow!("start_review worker: {err}")))??;

            // Always ensure the initial review request is admitted—including on deduplicated
            // retries after a dropped call or recoverable snapshot-preparation failure.
            orchestrator
                .ensure_review_request_admitted(
                    &ws_id,
                    &created.review_conversation_id,
                    &created.review_request_id,
                )
                .await?;

            orchestrator
                .worker(move |host| {
                    let ws_db = host.workspaces.open(&ws_id)?;
                    let (conversation, work_request) = ws_db.with_conn(|conn| {
                        let conv = load_workspace_conversation_snapshot(
                            conn,
                            &ws_id,
                            &created.review_conversation_id,
                            100,
                            0,
                        )?;
                        let wr = load_work_request_record(conn, &created.review_request_id)?;
                        Ok((conv, wr))
                    })?;

                    Ok::<_, HostError>(StartReviewResponse {
                        conversation: Some(conversation),
                        work_request: Some(work_request),
                        deduplicated: created.deduplicated,
                    })
                })
                .await
        });

        handle.await.map_err(|err| {
            HostError::Internal(anyhow::anyhow!("start_review session panicked: {err}"))
        })?
    }

    /// Host-owned execution for MCP `start_review`: pins and persists (or replays) the review
    /// conversation and immediately admits its initial request—resuming admission on deduplicated
    /// retries and propagating snapshot-preparation errors honestly so callers can retry cleanly.
    pub async fn mcp_start_review_and_admit(
        self: &Arc<Self>,
        ctx: McpAttemptContext,
        input: StartReviewInput,
        command_id: String,
    ) -> Result<Value, HostError> {
        if ctx.conversation_kind != "session_main" {
            return Err(HostError::FailedPrecondition(
                "start_review is only available inside session_main conversations".to_owned(),
            ));
        }
        let session_id = ctx
            .session_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                HostError::FailedPrecondition("start_review requires a session context".to_owned())
            })?
            .to_owned();

        let orchestrator = Arc::clone(self);
        let handle = tokio::spawn(async move {
            let orch_bg = Arc::clone(&orchestrator);
            let ws_id = ctx.workspace_id.clone();
            let ws_id_bg = ws_id.clone();
            let session_id_bg = session_id.clone();
            let conv_id_bg = ctx.conversation_id.clone();
            let att_id_bg = ctx.attempt_id.clone();
            let command_id_bg = command_id.clone();
            let created = tokio::task::spawn_blocking(move || {
                orch_bg.create_review_conversation_blocking(
                    &ws_id_bg,
                    &session_id_bg,
                    &command_id_bg,
                    "mcp_start_review",
                    Some((conv_id_bg.as_str(), att_id_bg.as_str())),
                    input,
                )
            })
            .await
            .map_err(|err| {
                HostError::Internal(anyhow::anyhow!("mcp_start_review worker: {err}"))
            })??;

            let (live_status, live_attempt_id) = orchestrator
                .ensure_review_request_admitted(
                    &ws_id,
                    &created.review_conversation_id,
                    &created.review_request_id,
                )
                .await?;

            let mut value = created.to_mcp_json();
            if let Some(obj) = value.as_object_mut() {
                obj.insert("status".to_owned(), json!(live_status));
                if let Some(att_id) = live_attempt_id {
                    obj.insert("attempt_id".to_owned(), json!(att_id));
                }
            }
            Ok::<_, HostError>(value)
        });

        handle.await.map_err(|err| {
            HostError::Internal(anyhow::anyhow!("mcp_start_review session panicked: {err}"))
        })?
    }

    pub(super) async fn ensure_review_request_admitted(
        self: &Arc<Self>,
        workspace_id: &str,
        review_conversation_id: &str,
        review_request_id: &str,
    ) -> Result<(String, Option<String>), HostError> {
        let ws = workspace_id.to_owned();
        let review_request_id = review_request_id.to_owned();
        let (ws_db, review_request_id, is_queued) = self
            .worker(move |host| {
                let ws_db = host.workspaces.open(&ws)?;
                let is_queued = ws_db.with_conn(|conn| {
                    let status: Option<String> = conn
                        .query_row(
                            "SELECT status FROM work_requests WHERE request_id = ?1",
                            params![review_request_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    Ok(status.as_deref() == Some("queued"))
                })?;

                Ok((ws_db, review_request_id, is_queued))
            })
            .await?;
        if is_queued {
            let _ = self
                .try_admit_conversation(workspace_id, review_conversation_id)
                .await?;
        }

        self.worker(move |_| {
            ws_db.with_conn(|conn| {
                let req_status: String = conn
                    .query_row(
                        "SELECT status FROM work_requests WHERE request_id = ?1",
                        params![review_request_id],
                        |r| r.get(0),
                    )
                    .optional()?
                    .unwrap_or_else(|| "queued".to_owned());
                let latest_att: Option<(String, String)> = conn
                    .query_row(
                        "SELECT attempt_id, status FROM attempts
                     WHERE request_id = ?1
                     ORDER BY attempt_no DESC LIMIT 1",
                        params![review_request_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                match latest_att {
                    Some((att_id, att_status)) => Ok((att_status, Some(att_id))),
                    None => Ok((req_status, None)),
                }
            })
        })
        .await
    }

    /// Reads pinned `base_oid..pinned_oid` diffs for a `session_review` conversation from its
    /// immutable review manifest (never inspecting live write-locked canonical working trees).
    pub fn mcp_read_session_diff(
        &self,
        ctx: &McpAttemptContext,
        repo_filter: Option<&str>,
        include_patch: bool,
        include_unchanged: bool,
    ) -> Result<Value, HostError> {
        if ctx.conversation_kind != "session_review" {
            return Err(HostError::FailedPrecondition(
                "read_session_diff is only available inside session_review conversations"
                    .to_owned(),
            ));
        }
        let ws_db = self.workspaces.open(&ctx.workspace_id)?;
        let ws_dir = ws_db.workspace_dir().to_path_buf();
        let (session_id, pinned_refs_json, snapshot_rel_path) = ws_db.with_conn(|conn| {
            let row: Option<(Option<String>, String, Option<String>)> = conn
                .query_row(
                    "SELECT session_id, pinned_refs_json, snapshot_rel_path
                     FROM conversations
                     WHERE conversation_id = ?1 AND kind = 'session_review'",
                    params![ctx.conversation_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let Some((Some(session_id), pinned_refs_json, snapshot_rel_path)) = row else {
                return Err(HostError::NotFound(format!(
                    "review conversation '{}' was not found",
                    ctx.conversation_id
                )));
            };
            Ok((session_id, pinned_refs_json, snapshot_rel_path))
        })?;

        let manifest = parse_pinned_review_manifest(&pinned_refs_json)?;
        if manifest.is_empty() {
            return Err(HostError::FailedPrecondition(format!(
                "review conversation '{}' has no pinned repository manifest",
                ctx.conversation_id
            )));
        }

        let trimmed_filter = repo_filter.map(str::trim).filter(|s| !s.is_empty());
        if let Some(filter) = trimmed_filter {
            let exists = manifest
                .iter()
                .any(|(repo_id, entry)| repo_id == filter || entry.repo_name == filter);
            if !exists {
                return Err(HostError::InvalidArgument(format!(
                    "repository '{filter}' is not part of this review manifest"
                )));
            }
        }

        let mut total_lines_added: i32 = 0;
        let mut total_lines_deleted: i32 = 0;
        let mut repos_out = Vec::new();

        for (repo_id, entry) in &manifest {
            if let Some(filter) = trimmed_filter
                && repo_id != filter
                && entry.repo_name != filter
            {
                continue;
            }
            if trimmed_filter.is_none() && !include_unchanged && !entry.modified && !entry.targeted
            {
                continue;
            }

            let snapshot_repo_path = snapshot_rel_path
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|rel| ws_dir.join(rel).join(&entry.repo_name))
                .filter(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()));

            let diff = if let Some(snap_path) = snapshot_repo_path {
                compute_repo_diff_commits(&snap_path, &entry.base_oid, &entry.pinned_oid, None)
                    .map_err(HostError::Internal)?
            } else {
                let canonical_path = ws_dir.join(&entry.canonical_rel_path);
                self.checkout_io_locks.with_repo_io_locks(
                    &ctx.workspace_id,
                    &session_id,
                    std::slice::from_ref(repo_id),
                    || {
                        compute_repo_diff_commits(
                            &canonical_path,
                            &entry.base_oid,
                            &entry.pinned_oid,
                            None,
                        )
                        .map_err(HostError::Internal)
                    },
                )?
            };

            total_lines_added = total_lines_added.saturating_add(diff.lines_added);
            total_lines_deleted = total_lines_deleted.saturating_add(diff.lines_deleted);

            let mut item = json!({
                "workspace_repo_id": repo_id,
                "repo_name": entry.repo_name,
                "base_oid": entry.base_oid,
                "pinned_oid": entry.pinned_oid,
                "modified": entry.modified,
                "targeted": entry.targeted,
                "dirty_at_pin": entry.dirty,
                "locked_at_pin": entry.locked_at_pin,
                "pin_source": entry.pin_source,
                "lines_added": diff.lines_added,
                "lines_deleted": diff.lines_deleted,
            });
            if include_patch {
                item["unified_patch"] = Value::String(diff.unified_patch);
            }
            repos_out.push(item);
        }

        Ok(json!({
            "session_id": session_id,
            "conversation_id": ctx.conversation_id,
            "total_lines_added": total_lines_added,
            "total_lines_deleted": total_lines_deleted,
            "repos": repos_out,
        }))
    }

    pub(super) fn create_review_conversation_blocking(
        &self,
        ws_id: &str,
        session_id: &str,
        command_id: &str,
        _command_kind: &str,
        parent_caller: Option<(&str, &str)>,
        input: StartReviewInput,
    ) -> Result<CreatedReviewConversation, HostError> {
        let prompt = input
            .prompt
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_REVIEW_PROMPT)
            .to_owned();
        let raw_title = input
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let raw_pi = input
            .provider_instance_id
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .to_owned();
        let raw_provider = input
            .provider
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .to_owned();
        let raw_model = input
            .model
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .to_owned();
        let raw_effort = input
            .effort
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .to_owned();
        let explicit_options_json = match input.options_json.as_deref() {
            Some(raw) => Some(validate_json_object(raw, "options_json")?),
            None => None,
        };

        self.with_command_lock(&format!("review:{ws_id}:{command_id}"), || {
            #[cfg(any(test, feature = "dev-seed"))]
            if let Some(hook) = self
                .test_hooks()
                .and_then(|h| h.inside_start_review_worker.clone())
            {
                hook(command_id);
            }
            let ws_db = self.workspaces.open(ws_id)?;


            // A detached pinning worker may have committed before its caller disconnected.
            // Resume admission from the actual request, including after a failed checkout.
            if let Some(created) = ws_db.with_conn(|conn| {
                let mut stmt = conn.prepare("SELECT c.conversation_id, w.request_id, c.title,
                    w.provider_instance_id, w.model, w.effort, c.snapshot_rel_path, c.pinned_refs_json,
                    w.target_repos_json, w.prompt FROM work_requests w JOIN conversations c USING(conversation_id)
                    WHERE w.command_id = ?1 AND c.session_id = ?2 AND c.kind = 'session_review'")?;
                let mut rows = stmt.query(params![format!("{command_id}:req"), session_id])?;
                let Some(row) = rows.next()? else { return Ok(None) };
                if row.get::<_,String>(9)? != prompt {
                    return Err(HostError::CommandConflict("review prompt changed".into()));
                }
                Ok(Some(CreatedReviewConversation {
                    session_id: session_id.to_owned(), review_conversation_id: row.get(0)?,
                    review_request_id: row.get(1)?, title: row.get(2)?, provider_instance_id: row.get(3)?,
                    model: row.get(4)?, effort: row.get(5)?, snapshot_rel_path: row.get(6)?,
                    pinned_refs: serde_json::from_str(&row.get::<_,String>(7)?)?,
                    target_repos: serde_json::from_str(&row.get::<_,String>(8)?)?, deduplicated: true,
                }))
            })? {return Ok(created);}
            // Load profile before acquiring checkout locks (lock order:
            // host.db before checkout work / checkout locks).
            let (profile_id, parent_defaults, parent_options_json) = ws_db
                .with_conn(|conn| {
                    let profile_id: String = conn
                        .query_row(
                            "SELECT profile_id FROM workspace_meta LIMIT 1",
                            [],
                            |r| r.get(0),
                        )
                        .optional()?
                        .ok_or_else(|| {
                            HostError::NotFound(format!("workspace '{ws_id}' metadata missing"))
                        })?;
                    let parent_row: Option<(String, String, String, String)> =
                        if let Some((_, parent_att_id)) = parent_caller {
                            conn.query_row(
                                "SELECT wr.provider_instance_id, wr.model, wr.effort, wr.options_json
                                 FROM attempts a
                                 JOIN work_requests wr ON wr.request_id = a.request_id
                                 WHERE a.attempt_id = ?1",
                                params![parent_att_id],
                                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                            )
                            .optional()?
                        } else {
                            None
                        };
                    let (parent_defaults, parent_opts) = match parent_row {
                        Some((pi, model, effort, opts)) => (
                            Some(ParentExecutionDefaults {
                                provider_instance_id: pi,
                                model,
                                effort,
                            }),
                            opts,
                        ),
                        None => (None, "{}".to_owned()),
                    };
                    let parent_defaults = if parent_caller.is_none() {
                        latest_main_defaults(conn, session_id)?
                    } else {
                        parent_defaults
                    };
                    Ok((profile_id, parent_defaults, parent_opts))
                })?;
            let profile = self.profiles.get(&profile_id)?;
            let resolved = resolve_delegated_target(
                &profile, &raw_pi, &raw_provider, &raw_model, &raw_effort, parent_defaults.as_ref(),
            )?;
            let effective_options_json = match explicit_options_json {
                Some(opts) => opts,
                None => inherit_child_policy_options(&parent_options_json),
            };

            let ws_dir = ws_db.workspace_dir().to_path_buf();

            self.checkout_io_locks.with_session_layout_lock(ws_id, session_id, || {
                let initial_repos = ws_db.with_conn(|conn| {
                    let phase: Option<String> = conn
                        .query_row(
                            "SELECT cleanup_phase FROM sessions WHERE session_id = ?1",
                            params![session_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    match phase.as_deref() {
                        Some("active") => {}
                        Some(other) => {
                            return Err(HostError::FailedPrecondition(format!(
                                "cannot start review while session '{session_id}' cleanup_phase is '{other}'"
                            )));
                        }
                        None => {
                            return Err(HostError::NotFound(format!(
                                "session '{session_id}' was not found"
                            )));
                        }
                    }
                    load_session_repos_conn(conn, session_id)
                })?;

                if initial_repos.is_empty() {
                    return Err(HostError::FailedPrecondition(format!(
                        "session '{session_id}' has no repositories"
                    )));
                }
                let normalized_target_repos =
                    resolve_target_repos(&initial_repos, &input.target_repos)?;
                for repo in &initial_repos {
                    if repo.checkout_phase == "failed" {
                        return Err(HostError::FailedPrecondition(format!(
                            "session repository '{}' checkout failed; retry checkouts before starting a review",
                            repo.repo_name
                        )));
                    }
                    if repo.checkout_phase != "ready" {
                        return Err(HostError::FailedPrecondition(format!(
                            "session repository '{}' checkout is '{}' (deferred while a root-writable turn is active); wait for all session checkouts to become ready before starting a full-layout review",
                            repo.repo_name, repo.checkout_phase
                        )));
                    }
                }

                let ready_repo_ids: Vec<String> = initial_repos
                    .iter()
                    .map(|r| r.workspace_repo_id.clone())
                    .collect();

                self.checkout_io_locks.with_repo_io_locks(
                    ws_id,
                    session_id,
                    &ready_repo_ids,
                    || {


                        // Re-read fresh session state & repo lock holders inside `checkout_io_locks`.
                        let (session_main_conv_id, fresh_repos) = ws_db.with_conn(|conn| {
                            let phase: Option<String> = conn
                                .query_row(
                                    "SELECT cleanup_phase FROM sessions WHERE session_id = ?1",
                                    params![session_id],
                                    |r| r.get(0),
                                )
                                .optional()?;
                            if phase.as_deref() != Some("active") {
                                return Err(HostError::FailedPrecondition(format!(
                                    "cannot start review while session '{session_id}' cleanup_phase is '{}'",
                                    phase.as_deref().unwrap_or("missing")
                                )));
                            }

                            if let Some((parent_conv_id, parent_att_id)) = parent_caller {
                                let row: Option<(String, String)> = conn
                                    .query_row(
                                        "SELECT a.status, wr.conversation_id
                                         FROM attempts a
                                         JOIN work_requests wr ON wr.request_id = a.request_id
                                         WHERE a.attempt_id = ?1",
                                        params![parent_att_id],
                                        |r| Ok((r.get(0)?, r.get(1)?)),
                                    )
                                    .optional()?;
                                let Some((att_status, att_conv)) = row else {
                                    return Err(HostError::FailedPrecondition(format!(
                                        "parent attempt '{parent_att_id}' was not found"
                                    )));
                                };
                                if att_conv != parent_conv_id {
                                    return Err(HostError::FailedPrecondition(format!(
                                        "parent attempt '{parent_att_id}' does not belong to conversation '{parent_conv_id}'"
                                    )));
                                }
                                if !matches!(
                                    att_status.as_str(),
                                    "dispatching" | "running" | "waiting_for_input"
                                ) {
                                    return Err(HostError::FailedPrecondition(format!(
                                        "parent attempt '{parent_att_id}' in status '{att_status}' cannot start a review"
                                    )));
                                }
                            }

                            let main_conv: Option<String> = conn
                                .query_row(
                                    "SELECT conversation_id FROM conversations
                                     WHERE session_id = ?1 AND kind = 'session_main'
                                     LIMIT 1",
                                    params![session_id],
                                    |r| r.get(0),
                                )
                                .optional()?;
                            let repos = load_session_repos_conn(conn, session_id)?;
                            Ok((main_conv, repos))
                        })?;

                        for repo in &fresh_repos {
                            if repo.checkout_phase == "failed" {
                                return Err(HostError::FailedPrecondition(format!(
                                    "session repository '{}' checkout failed; retry checkouts before starting a review",
                                    repo.repo_name
                                )));
                            }
                            if repo.checkout_phase != "ready" {
                                return Err(HostError::FailedPrecondition(format!(
                                    "session repository '{}' checkout is '{}' (deferred while a root-writable turn is active); wait for all session checkouts to become ready before starting a full-layout review",
                                    repo.repo_name, repo.checkout_phase
                                )));
                            }
                        }
                        let ready_set: HashSet<&str> =
                            ready_repo_ids.iter().map(String::as_str).collect();
                        if fresh_repos
                            .iter()
                            .any(|r| !ready_set.contains(r.workspace_repo_id.as_str()))
                        {
                            return Err(HostError::FailedPrecondition(format!(
                                "session '{session_id}' repository layout changed during review pinning; retry starting the review"
                            )));
                        }
                        let repos_to_pin = fresh_repos;
                        if repos_to_pin.is_empty() {
                            return Err(HostError::FailedPrecondition(format!(
                                "session '{session_id}' has no ready repositories to review"
                            )));
                        }

                        let review_conv_id = format!("conv-{}", Uuid::new_v4());
                        let mut created_review_refs: Vec<(PathBuf, String)> = Vec::new();
                        let mut manifest: BTreeMap<String, PinnedReviewRepo> = BTreeMap::new();

                        for repo in &repos_to_pin {
                            let repo_path = ws_dir.join(&repo.canonical_rel_path);
                            let baseline_checkpoint_oid = ws_db
                                .with_conn(|conn| {
                                    latest_completed_checkpoint_oid(
                                        conn,
                                        session_id,
                                        &repo.workspace_repo_id,
                                    )
                                })?
                                .unwrap_or_default();
                            if repo.write_lock_attempt_id.is_some() {
                                // Locked repo: NEVER inspect live working tree! Pin strictly to
                                // the latest completed canonical `attempt_checkpoints.after_oid`
                                // (or `base_oid` if no attempt has completed yet).
                                let (pinned_oid, effective_base_oid, pin_source) =
                                    if baseline_checkpoint_oid.is_empty() {
                                        (repo.base_oid.clone(), repo.base_oid.clone(), "base")
                                    } else {
                                        let effective_base = resolve_effective_base_oid_for_target(
                                            &repo_path,
                                            &repo.base_ref,
                                            &baseline_checkpoint_oid,
                                            &repo.base_oid,
                                        );
                                        (
                                            baseline_checkpoint_oid.clone(),
                                            effective_base,
                                            "checkpoint",
                                        )
                                    };
                                let modified = !effective_base_oid.is_empty()
                                    && pinned_oid != effective_base_oid;
                                manifest.insert(
                                    repo.workspace_repo_id.clone(),
                                    PinnedReviewRepo {
                                        repo_name: repo.repo_name.clone(),
                                        canonical_rel_path: repo.canonical_rel_path.clone(),
                                        base_oid: effective_base_oid,
                                        pinned_oid,
                                        baseline_checkpoint_oid,
                                        modified,
                                        targeted: false,
                                        dirty: false,
                                        locked_at_pin: true,
                                        pin_source: pin_source.to_owned(),
                                        review_ref: None,
                                    },
                                );
                            } else {
                                // Idle repo: pin dirty working tree via synthetic commit under
                                // `refs/devcroft/reviews/<conv_id>/<repo>`, or clean `HEAD` (+
                                // protective review ref if not already retained by a checkpoint).
                                let effective_base_oid = resolve_effective_base_oid(
                                    &repo_path,
                                    &repo.base_ref,
                                    &repo.base_oid,
                                );
                                let pin_res = pin_idle_repo_for_review(
                                    &repo_path,
                                    &review_conv_id,
                                    &repo.repo_name,
                                    &effective_base_oid,
                                    |head_oid| {
                                        ws_db.with_conn(|conn| {
                                            is_oid_retained_by_session_checkpoint(
                                                conn,
                                                session_id,
                                                &repo.workspace_repo_id,
                                                head_oid,
                                            )
                                        })
                                    },
                                );
                                match pin_res {
                                    Ok(pin) => {
                                        if let Some(ref_name) = &pin.review_ref {
                                            created_review_refs
                                                .push((repo_path.clone(), ref_name.clone()));
                                        }
                                        manifest.insert(
                                            repo.workspace_repo_id.clone(),
                                            PinnedReviewRepo {
                                                repo_name: repo.repo_name.clone(),
                                                canonical_rel_path: repo.canonical_rel_path.clone(),
                                                base_oid: effective_base_oid,
                                                pinned_oid: pin.pinned_oid,
                                                baseline_checkpoint_oid,
                                                modified: pin.modified,
                                                targeted: false,
                                                dirty: pin.dirty,
                                                locked_at_pin: false,
                                                pin_source: pin.pin_source.to_owned(),
                                                review_ref: pin.review_ref,
                                            },
                                        );
                                    }
                                    Err(err) => {
                                        for (prev_path, prev_ref) in &created_review_refs {
                                            let _ = delete_review_ref(prev_path, prev_ref);
                                        }
                                        return Err(err);
                                    }
                                }
                            }
                        }

                        // Compute `targeted` focus set: explicit `target_repos` if provided,
                        // otherwise all modified repos (falling back to all repos if clean).
                        let any_modified = manifest.values().any(|e| e.modified);
                        for entry in manifest.values_mut() {
                            entry.targeted = if !normalized_target_repos.is_empty() {
                                normalized_target_repos
                                    .iter()
                                    .any(|name| name == &entry.repo_name)
                            } else if any_modified {
                                entry.modified
                            } else {
                                true
                            };
                        }

                        let targeted_repo_names: Vec<String> = manifest
                            .values()
                            .filter(|e| e.targeted)
                            .map(|e| e.repo_name.clone())
                            .collect();
                        let resolved_instance = resolved.instance;
                        let resolved_model = resolved.model;
                        let resolved_effort = resolved.effort;
                        let review_title = raw_title
                            .clone()
                            .unwrap_or_else(|| default_review_title(&manifest));
                        let pinned_refs_json = serde_json::to_string(&manifest)?;
                        let snapshot_rel_path =
                            format!("sessions/{session_id}/review-snapshots/{review_conv_id}");
                        let review_request_id = format!("req-{}", Uuid::new_v4());
                        let review_user_item_id = format!("item-{}", Uuid::new_v4());
                        let source_kind = if parent_caller.is_some() {
                            "parent_delegation"
                        } else {
                            "user"
                        };
                        let parent_conv_id = parent_caller
                            .map(|(c, _)| c.to_owned())
                            .or(session_main_conv_id);
                        let parent_att_id = parent_caller.map(|(_, a)| a.to_owned());

                        let tx_res = ws_db.with_tx_post_commit(
                            |tx| {


                                let now = now_ms();
                                tx.execute(
                                    "INSERT INTO main.conversations (
                                         conversation_id, kind, session_id, parent_conversation_id,
                                         pull_request_id, title, provider_instance_id,
                                         pinned_refs_json, snapshot_rel_path,
                                         revision, created_at_ms, updated_at_ms
                                     ) VALUES (?1, 'session_review', ?2, ?3, NULL, ?4, ?5, ?6, ?7, 1, ?8, ?8)",
                                    params![
                                        review_conv_id,
                                        session_id,
                                        parent_conv_id,
                                        review_title,
                                        resolved_instance.provider_instance_id,
                                        pinned_refs_json,
                                        snapshot_rel_path,
                                        now
                                    ],
                                )?;

                                let review_req_command_id = format!("{command_id}:req");
                                tx.execute(
                                    "INSERT INTO main.work_requests (
                                         request_id, command_id, conversation_id, source_kind,
                                         provider_instance_id, model, effort, options_json,
                                         target_repos_json, anchors_json, prompt, wake_depth,
                                         status, created_at_ms, updated_at_ms
                                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, '[]', '[]', ?9, 0, 'queued', ?10, ?10)",
                                    params![
                                        review_request_id,
                                        review_req_command_id,
                                        review_conv_id,
                                        source_kind,
                                        resolved_instance.provider_instance_id,
                                        resolved_model,
                                        resolved_effort,
                                        effective_options_json,
                                        prompt,
                                        now
                                    ],
                                )?;

                                tx.execute(
                                    "INSERT INTO main.timeline_items (
                                         item_id, conversation_id, item_seq, role, kind, content,
                                         anchors_json, attempt_id, metadata_json, created_at_ms
                                     ) VALUES (?1, ?2, 1, 'user', 'message', ?3, '[]', NULL, ?4, ?5)",
                                    params![
                                        review_user_item_id,
                                        review_conv_id,
                                        prompt,
                                        json!({
                                            "request_id": review_request_id,
                                            "source_kind": source_kind,
                                            "target_repos": targeted_repo_names,
                                        })
                                        .to_string(),
                                        now
                                    ],
                                )?;

                                let mut evts = Vec::new();
                                if let Some(main_cid) = parent_conv_id.as_deref() {
                                    let pin_badges: Vec<String> = manifest
                                        .values()
                                        .filter(|e| e.targeted || e.modified)
                                        .map(|e| {
                                            format!(
                                                "{} @ {}",
                                                e.repo_name,
                                                short_oid(&e.pinned_oid)
                                            )
                                        })
                                        .collect();
                                    let badge_text = if pin_badges.is_empty() {
                                        "clean session".to_owned()
                                    } else {
                                        pin_badges.join(" · ")
                                    };
                                    let card_content = format!(
                                        "Started independent review '{review_title}' ({badge_text})"
                                    );
                                    evts.push(append_system_timeline_item_in_tx(
                                        tx,
                                        main_cid,
                                        "review_started",
                                        &card_content,
                                        parent_att_id.as_deref(),
                                        &json!({
                                            "review_conversation_id": review_conv_id,
                                            "review_request_id": review_request_id,
                                            "title": review_title,
                                            "target_repos": targeted_repo_names,
                                            "pinned_refs": manifest,
                                            "provider_instance_id": resolved_instance.provider_instance_id,
                                            "model": resolved_model,
                                            "effort": resolved_effort,
                                        }),
                                        now,
                                    )?);
                                    evts.push(append_stream_event(
                                        tx,
                                        &format!("conversation:{main_cid}"),
                                        "review_started",
                                        &json!({
                                            "session_id": session_id,
                                            "review_conversation_id": review_conv_id,
                                            "review_request_id": review_request_id,
                                            "title": review_title,
                                            "target_repos": targeted_repo_names,
                                        }),
                                    )?);
                                }

                                evts.push(append_stream_event(
                                    tx,
                                    &format!("conversation:{review_conv_id}"),
                                    "conversation_created",
                                    &json!({
                                        "workspace_id": ws_id,
                                        "conversation_id": review_conv_id,
                                        "kind": "session_review",
                                        "session_id": session_id,
                                        "parent_conversation_id": parent_conv_id,
                                    }),
                                )?);
                                evts.push(append_stream_event(
                                    tx,
                                    &format!("conversation:{review_conv_id}"),
                                    "timeline_item_added",
                                    &json!({
                                        "conversation_id": review_conv_id,
                                        "item_id": review_user_item_id,
                                        "item_seq": 1,
                                        "role": "user",
                                        "kind": "message",
                                    }),
                                )?);
                                evts.push(append_stream_event(
                                    tx,
                                    &format!("conversation:{review_conv_id}"),
                                    "work_enqueued",
                                    &json!({
                                        "conversation_id": review_conv_id,
                                        "request_id": review_request_id,
                                        "source_kind": source_kind,
                                        "status": "queued",
                                        "target_repos": [],
                                        "revision": 1,
                                    }),
                                )?);
                                evts.push(append_stream_event(
                                    tx,
                                    &format!("workspace:{ws_id}"),
                                    "review_started",
                                    &json!({
                                        "session_id": session_id,
                                        "review_conversation_id": review_conv_id,
                                        "review_request_id": review_request_id,
                                        "title": review_title,
                                        "target_repos": targeted_repo_names,
                                    }),
                                )?);

                                let created = CreatedReviewConversation {
                                    session_id: session_id.to_owned(),
                                    review_conversation_id: review_conv_id.clone(),
                                    review_request_id: review_request_id.clone(),
                                    title: review_title.clone(),
                                    provider_instance_id: resolved_instance
                                        .provider_instance_id
                                        .clone(),
                                    model: resolved_model.clone(),
                                    effort: resolved_effort.clone(),
                                    snapshot_rel_path: snapshot_rel_path.clone(),
                                    pinned_refs: manifest.clone(),
                                    target_repos: targeted_repo_names.clone(),
                                    deduplicated: false,
                                };

                                Ok((created, evts))
                            },
                            |(_, evts)| {
                                for evt in evts {
                                    self.events.publish_workspace(ws_id, evt.clone());
                                }
                                Ok(())
                            },
                        );

                        match tx_res {
                            Ok((created, _)) => {
                                if created.deduplicated {
                                    for (prev_path, prev_ref) in &created_review_refs {
                                        let _ = delete_review_ref(prev_path, prev_ref);
                                    }
                                }
                                Ok(created)
                            }
                            Err(err) => {
                                for (prev_path, prev_ref) in &created_review_refs {
                                    let _ = delete_review_ref(prev_path, prev_ref);
                                }
                                Err(err)
                            }
                        }
                    },
                )
            })
        })
    }
}
