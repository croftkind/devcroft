use super::*;

impl Orchestrator {
    /// Creates a `session_child` conversation, enqueues its initial `parent_delegation` work request,
    /// and persists a `delegations` row atomically in ONE SQLite transaction.
    ///
    /// Delegated children stay `queued` until `ctx.attempt_id` (`session_main`) confirms stop and
    /// releases its locks — never handing off locks mid-turn.
    pub fn mcp_delegate_child(
        &self,
        ctx: &McpAttemptContext,
        input: DelegateChildInput,
        command_id: &str,
    ) -> Result<Value, HostError> {
        self.with_command_lock(
            &format!("delegate:{}:{command_id}", ctx.workspace_id),
            || self.persist_mcp_delegation(ctx, input, command_id),
        )
    }

    fn persist_mcp_delegation(
        &self,
        ctx: &McpAttemptContext,
        input: DelegateChildInput,
        command_id: &str,
    ) -> Result<Value, HostError> {
        let fingerprint = hash_payload(&json!(input));
        if ctx.conversation_kind != "session_main" {
            return Err(HostError::FailedPrecondition(
                "delegate_child is only available inside session_main conversations".to_owned(),
            ));
        }
        let session_id = ctx
            .session_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                HostError::FailedPrecondition(
                    "delegate_child requires a session context".to_owned(),
                )
            })?
            .to_owned();
        let prompt = require_text(&input.prompt, "prompt is required")?.to_owned();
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
        let batch_id = input
            .batch_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("batch-{}", ctx.attempt_id));
        let wake_parent = input.wake_parent;

        let ws_db = self.workspaces.open(&ctx.workspace_id)?;

        if let Some(response) = ws_db.with_conn(|conn| {
            validate_delegating_attempt(conn, ctx)?;
            let Some((conv, request, id)) = delegation::existing_delegation(
                conn,
                command_id,
                &session_id,
                Some(&ctx.attempt_id),
                &prompt,
                &fingerprint,
            )?
            else {
                return Ok(None);
            };
            let d = load_delegation_record(conn, &id)?;
            let w = load_work_request_record(conn, &request)?;
            let title: String = conn.query_row(
                "SELECT title FROM conversations WHERE conversation_id=?1",
                [&conv],
                |r| r.get(0),
            )?;
            Ok(Some(json!({
                "delegation_id": id, "batch_id": d.batch_id, "session_id": session_id,
                "parent_conversation_id": ctx.conversation_id, "parent_attempt_id": ctx.attempt_id,
                "child_conversation_id": conv, "child_request_id": request, "title": title,
                "target_repos": w.target_repos, "provider_instance_id": w.provider_instance_id,
                "model": w.model, "effort": w.effort, "wake_parent": d.wake_parent,
                "status": "queued", "deduplicated": true,
            })))
        })? {
            return Ok(response);
        }

        // Load profile before opening the workspace write tx (lock order: host.db
        // before the write transaction).
        let (profile_id, parent_defaults, parent_options_json) = ws_db.with_conn(|conn| {
            let profile_id: String = conn
                .query_row("SELECT profile_id FROM workspace_meta LIMIT 1", [], |r| {
                    r.get(0)
                })
                .optional()?
                .ok_or_else(|| {
                    HostError::NotFound(format!(
                        "workspace '{}' metadata missing",
                        ctx.workspace_id
                    ))
                })?;
            let parent_row: Option<(String, String, String, String)> = conn
                .query_row(
                    "SELECT wr.provider_instance_id, wr.model, wr.effort, wr.options_json
                         FROM attempts a
                         JOIN work_requests wr ON wr.request_id = a.request_id
                         WHERE a.attempt_id = ?1",
                    params![ctx.attempt_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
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
            Ok((profile_id, parent_defaults, parent_opts))
        })?;
        let profile = self.profiles.get(&profile_id)?;

        let resolved = resolve_delegated_target(
            &profile,
            &raw_pi,
            &raw_provider,
            &raw_model,
            &raw_effort,
            parent_defaults.as_ref(),
        )?;
        let effective_options_json = match explicit_options_json {
            Some(opts) => opts,
            None => inherit_child_policy_options(&parent_options_json),
        };

        if !input.target_repos.is_empty() {
            self.workspace_manager.materialize_delegation_targets(
                &ctx.workspace_id,
                &session_id,
                &input.target_repos,
            )?;
        }

        let (response, _) = ws_db.with_tx_post_commit(
            |tx| {


                let phase: Option<String> = tx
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
                            "cannot delegate child while session '{session_id}' cleanup_phase is '{other}'"
                        )));
                    }
                    None => {
                        return Err(HostError::NotFound(format!(
                            "session '{session_id}' was not found"
                        )));
                    }
                }

                validate_delegating_attempt(tx, ctx)?;

                let session_repos = load_session_repos_conn(tx, &session_id)?;
                let normalized_target_repos =
                    resolve_target_repos(&session_repos, &input.target_repos)?;
                for target_name in &normalized_target_repos {
                    if let Some(repo) = session_repos.iter().find(|r| &r.repo_name == target_name)
                        && repo.checkout_phase == "failed"
                    {
                        return Err(HostError::FailedPrecondition(format!(
                            "session repository '{}' checkout failed; retry checkouts before delegating",
                            repo.repo_name
                        )));
                    }
                }

                let resolved_instance = resolved.instance;
                let resolved_model = resolved.model;
                let resolved_effort = resolved.effort;
                let child_title = raw_title.clone().unwrap_or_else(|| {
                    default_child_title(&normalized_target_repos, &prompt)
                });
                let now = now_ms();
                let child_conv_id = format!("conv-{}", Uuid::new_v4());
                let child_request_id = format!("req-{}", Uuid::new_v4());
                let child_user_item_id = format!("item-{}", Uuid::new_v4());
                let delegation_id = format!("del-{}", Uuid::new_v4());
                let target_repos_json = serde_json::to_string(&normalized_target_repos)?;

                tx.execute(
                    "INSERT INTO main.conversations (
                         conversation_id, kind, session_id, parent_conversation_id, pull_request_id,
                         title, provider_instance_id, pinned_refs_json, snapshot_rel_path,
                         revision, created_at_ms, updated_at_ms
                     ) VALUES (?1, 'session_child', ?2, ?3, NULL, ?4, ?5, '{}', NULL, 1, ?6, ?6)",
                    params![
                        child_conv_id,
                        session_id,
                        ctx.conversation_id,
                        child_title,
                        resolved_instance.provider_instance_id,
                        now
                    ],
                )?;

                let child_req_command_id = format!("{command_id}:req");
                tx.execute(
                    "INSERT INTO main.work_requests (
                         request_id, command_id, conversation_id, source_kind,
                         provider_instance_id, model, effort, options_json,
                         target_repos_json, anchors_json, prompt, wake_depth,
                         status, created_at_ms, updated_at_ms, command_fingerprint
                     ) VALUES (?1, ?2, ?3, 'parent_delegation', ?4, ?5, ?6, ?7, ?8, '[]', ?9, 0, 'queued', ?10, ?10, ?11)",
                    params![
                        child_request_id,
                        child_req_command_id,
                        child_conv_id,
                        resolved_instance.provider_instance_id,
                        resolved_model,
                        resolved_effort,
                        effective_options_json,
                        target_repos_json,
                        prompt,
                        now, fingerprint
                    ],
                )?;

                tx.execute(
                    "INSERT INTO main.timeline_items (
                         item_id, conversation_id, item_seq, role, kind, content,
                         anchors_json, attempt_id, metadata_json, created_at_ms
                     ) VALUES (?1, ?2, 1, 'user', 'message', ?3, '[]', NULL, ?4, ?5)",
                    params![
                        child_user_item_id,
                        child_conv_id,
                        prompt,
                        json!({
                            "request_id": child_request_id,
                            "source_kind": "parent_delegation",
                            "delegation_id": delegation_id,
                            "parent_conversation_id": ctx.conversation_id,
                            "parent_attempt_id": ctx.attempt_id,
                        })
                        .to_string(),
                        now
                    ],
                )?;

                tx.execute(
                    "INSERT INTO main.delegations (
                         delegation_id, command_id, session_id, parent_conversation_id,
                         parent_attempt_id, child_conversation_id, child_request_id,
                         batch_id, wake_parent, status, result_summary,
                         created_at_ms, settled_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'active', '', ?10, NULL)",
                    params![
                        delegation_id,
                        command_id,
                        session_id,
                        ctx.conversation_id,
                        ctx.attempt_id,
                        child_conv_id,
                        child_request_id,
                        batch_id,
                        i64::from(wake_parent),
                        now
                    ],
                )?;

                let repo_summary = if normalized_target_repos.is_empty() {
                    "read-only".to_owned()
                } else {
                    normalized_target_repos.join(", ")
                };
                let card_content = format!(
                    "Delegated child thread '{child_title}' ({repo_summary}): {}",
                    truncate_summary(&prompt)
                );

                let mut evts = Vec::new();
                evts.push(append_system_timeline_item_in_tx(
                    tx,
                    &ctx.conversation_id,
                    "delegation_created",
                    &card_content,
                    Some(&ctx.attempt_id),
                    &json!({
                        "delegation_id": delegation_id,
                        "batch_id": batch_id,
                        "child_conversation_id": child_conv_id,
                        "child_request_id": child_request_id,
                        "title": child_title,
                        "target_repos": normalized_target_repos,
                        "provider_instance_id": resolved_instance.provider_instance_id,
                        "model": resolved_model,
                        "effort": resolved_effort,
                        "wake_parent": wake_parent,
                    }),
                    now,
                )?);
                evts.push(append_stream_event(
                    tx,
                    &format!("conversation:{child_conv_id}"),
                    "conversation_created",
                    &json!({
                        "workspace_id": ctx.workspace_id,
                        "conversation_id": child_conv_id,
                        "kind": "session_child",
                        "session_id": session_id,
                        "parent_conversation_id": ctx.conversation_id,
                    }),
                )?);
                evts.push(append_stream_event(
                    tx,
                    &format!("conversation:{child_conv_id}"),
                    "timeline_item_added",
                    &json!({
                        "conversation_id": child_conv_id,
                        "item_id": child_user_item_id,
                        "item_seq": 1,
                        "role": "user",
                        "kind": "message",
                    }),
                )?);
                evts.push(append_stream_event(
                    tx,
                    &format!("conversation:{child_conv_id}"),
                    "work_enqueued",
                    &json!({
                        "conversation_id": child_conv_id,
                        "request_id": child_request_id,
                        "source_kind": "parent_delegation",
                        "status": "queued",
                        "target_repos": normalized_target_repos,
                        "revision": 1,
                    }),
                )?);
                evts.push(append_stream_event(
                    tx,
                    &format!("conversation:{}", ctx.conversation_id),
                    "delegation_created",
                    &json!({
                        "delegation_id": delegation_id,
                        "batch_id": batch_id,
                        "session_id": session_id,
                        "child_conversation_id": child_conv_id,
                        "child_request_id": child_request_id,
                        "target_repos": normalized_target_repos,
                        "wake_parent": wake_parent,
                    }),
                )?);
                evts.push(append_stream_event(
                    tx,
                    &format!("workspace:{}", ctx.workspace_id),
                    "delegation_created",
                    &json!({
                        "delegation_id": delegation_id,
                        "batch_id": batch_id,
                        "session_id": session_id,
                        "child_conversation_id": child_conv_id,
                        "child_request_id": child_request_id,
                        "target_repos": normalized_target_repos,
                        "wake_parent": wake_parent,
                    }),
                )?);

                let resp = json!({
                    "delegation_id": delegation_id,
                    "batch_id": batch_id,
                    "session_id": session_id,
                    "parent_conversation_id": ctx.conversation_id,
                    "parent_attempt_id": ctx.attempt_id,
                    "child_conversation_id": child_conv_id,
                    "child_request_id": child_request_id,
                    "title": child_title,
                    "target_repos": normalized_target_repos,
                    "provider_instance_id": resolved_instance.provider_instance_id,
                    "model": resolved_model,
                    "effort": resolved_effort,
                    "wake_parent": wake_parent,
                    "status": "queued",
                    "deduplicated": false,
                });

                Ok((resp, evts))
            },
            |(_, evts)| {
                for evt in evts {
                    self.events.publish_workspace(&ctx.workspace_id, evt.clone());
                }
                Ok(())
            },
        )?;

        Ok(response)
    }

    pub fn mcp_list_child_threads(
        &self,
        ctx: &McpAttemptContext,
        include_settled: bool,
        batch_id_filter: Option<&str>,
    ) -> Result<Value, HostError> {
        let session_id = ctx
            .session_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                HostError::FailedPrecondition(
                    "list_child_threads requires a session context".to_owned(),
                )
            })?;
        let batch_filter = batch_id_filter.map(str::trim).filter(|s| !s.is_empty());
        let ws_db = self.workspaces.open(&ctx.workspace_id)?;

        let children = ws_db.with_conn(|conn| {
            let mut locks = std::collections::HashMap::<String, Vec<String>>::new();
            let mut lock_stmt = conn.prepare(
                "SELECT req.conversation_id, wr.repo_name
                 FROM session_repos tr JOIN checkout_repos wr USING(workspace_repo_id)
                 JOIN attempts a ON a.attempt_id = tr.write_lock_attempt_id
                 JOIN work_requests req ON req.request_id = a.request_id
                 WHERE tr.session_id = ?1 ORDER BY wr.repo_name",
            )?;
            let mut lock_rows = lock_stmt.query([session_id])?;
            while let Some(row) = lock_rows.next()? {
                locks.entry(row.get(0)?).or_default().push(row.get(1)?);
            }
            let mut stmt = conn.prepare(
                "SELECT c.conversation_id, c.title, c.provider_instance_id,
                        c.created_at_ms, c.updated_at_ms,
                        d.delegation_id, d.batch_id, d.wake_parent, d.status, d.result_summary,
                        d.child_request_id,
                        (SELECT wr.request_id FROM work_requests wr
                         WHERE wr.conversation_id = c.conversation_id
                         ORDER BY wr.created_at_ms DESC, wr.rowid DESC LIMIT 1),
                        (SELECT wr.status FROM work_requests wr
                         WHERE wr.conversation_id = c.conversation_id
                         ORDER BY wr.created_at_ms DESC, wr.rowid DESC LIMIT 1),
                        (SELECT wr.target_repos_json FROM work_requests wr
                         WHERE wr.conversation_id = c.conversation_id
                         ORDER BY wr.created_at_ms DESC, wr.rowid DESC LIMIT 1),
                        (SELECT a.attempt_id FROM attempts a
                         JOIN work_requests wr ON wr.request_id = a.request_id
                         WHERE wr.conversation_id = c.conversation_id
                         ORDER BY a.created_at_ms DESC, a.rowid DESC LIMIT 1),
                        (SELECT a.status FROM attempts a
                         JOIN work_requests wr ON wr.request_id = a.request_id
                         WHERE wr.conversation_id = c.conversation_id
                         ORDER BY a.created_at_ms DESC, a.rowid DESC LIMIT 1),
                        (SELECT COUNT(*) FROM work_requests wr
                         WHERE wr.conversation_id = c.conversation_id AND wr.status = 'queued'),
                        (SELECT COUNT(*) FROM runtime_requests rr
                         WHERE rr.conversation_id = c.conversation_id AND rr.status = 'pending')
                 FROM conversations c
                 LEFT JOIN delegations d
                   ON d.delegation_id = (
                       SELECT d2.delegation_id FROM delegations d2
                       WHERE d2.child_conversation_id = c.conversation_id
                       ORDER BY d2.created_at_ms DESC, d2.rowid DESC LIMIT 1
                   )
                 WHERE c.session_id = ?1 AND c.kind = 'session_child'
                 ORDER BY c.created_at_ms ASC, c.rowid ASC",
            )?;

            let mut rows = stmt.query(params![session_id])?;
            let mut out = Vec::new();
            while let Some(row) = rows.next()? {
                let conv_id: String = row.get(0)?;
                let title: String = row.get(1)?;
                let provider_instance_id: String = row.get(2)?;
                let created_at_ms: i64 = row.get(3)?;
                let updated_at_ms: i64 = row.get(4)?;
                let delegation_id: Option<String> = row.get(5)?;
                let batch_id: Option<String> = row.get(6)?;
                let wake_parent: Option<i64> = row.get(7)?;
                let delegation_status: Option<String> = row.get(8)?;
                let result_summary: Option<String> = row.get(9)?;
                let delegated_request_id: Option<String> = row.get(10)?;
                let latest_request_id: Option<String> = row.get(11)?;
                let latest_request_status: Option<String> = row.get(12)?;
                let target_repos_json: Option<String> = row.get(13)?;
                let latest_attempt_id: Option<String> = row.get(14)?;
                let latest_attempt_status: Option<String> = row.get(15)?;
                let queued_count: i64 = row.get(16)?;
                let pending_request_count: i64 = row.get(17)?;

                if let Some(filter) = batch_filter
                    && batch_id.as_deref() != Some(filter)
                {
                    continue;
                }

                let is_settled = matches!(
                    delegation_status.as_deref(),
                    Some("completed" | "failed" | "cancelled")
                ) && !matches!(
                    latest_request_status.as_deref(),
                    Some("queued" | "running" | "uncertain")
                );
                if !include_settled && is_settled {
                    continue;
                }

                let locked_repos = locks.remove(&conv_id).unwrap_or_default();

                let target_repos: Vec<String> = target_repos_json
                    .as_deref()
                    .and_then(|raw| serde_json::from_str(raw).ok())
                    .unwrap_or_default();

                out.push(json!({
                    "conversation_id": conv_id,
                    "title": title,
                    "provider_instance_id": provider_instance_id,
                    "delegation_id": delegation_id,
                    "batch_id": batch_id,
                    "delegation_status": delegation_status,
                    "wake_parent": wake_parent.map(|v| v != 0),
                    "delegated_request_id": delegated_request_id,
                    "latest_request_id": latest_request_id,
                    "latest_request_status": latest_request_status,
                    "latest_attempt_id": latest_attempt_id,
                    "latest_attempt_status": latest_attempt_status,
                    "target_repos": target_repos,
                    "locked_repos": locked_repos,
                    "queued_count": queued_count,
                    "pending_request_count": pending_request_count,
                    "blocked": delegation_status.as_deref() == Some("blocked"),
                    "result_summary": result_summary.unwrap_or_default(),
                    "created_at_ms": created_at_ms,
                    "updated_at_ms": updated_at_ms,
                }));
            }
            Ok(out)
        })?;

        Ok(json!({
            "session_id": session_id,
            "children": children,
        }))
    }

    pub fn mcp_read_child_result(
        &self,
        ctx: &McpAttemptContext,
        child_conversation_id: Option<&str>,
        delegation_id: Option<&str>,
    ) -> Result<Value, HostError> {
        let session_id = ctx
            .session_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                HostError::FailedPrecondition(
                    "read_child_result requires a session context".to_owned(),
                )
            })?;
        let conv_selector = child_conversation_id
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let del_selector = delegation_id.map(str::trim).filter(|s| !s.is_empty());
        if conv_selector.is_none() && del_selector.is_none() {
            return Err(HostError::InvalidArgument(
                "either child_conversation_id or delegation_id is required".to_owned(),
            ));
        }

        let ws_db = self.workspaces.open(&ctx.workspace_id)?;
        let ws_dir = ws_db.workspace_dir().to_path_buf();

        let (
            resolved_conv_id,
            title,
            provider_instance_id,
            delegation_val,
            latest_request_val,
            latest_attempt_val,
            latest_assistant_message,
            progress_updates,
            blockers,
            pending_requests,
            checkpoint_rows,
        ) = ws_db.with_conn(|conn| {
            let resolved_conv_id = if let Some(del_id) = del_selector {
                let row: Option<(String, String)> = conn
                    .query_row(
                        "SELECT child_conversation_id, session_id FROM delegations WHERE delegation_id = ?1",
                        params![del_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((cid, del_session_id)) = row else {
                    return Err(HostError::NotFound(format!(
                        "delegation '{del_id}' was not found"
                    )));
                };
                if del_session_id != session_id {
                    return Err(HostError::InvalidArgument(format!(
                        "delegation '{del_id}' does not belong to session '{session_id}'"
                    )));
                }
                if let Some(explicit_cid) = conv_selector
                    && explicit_cid != cid
                {
                    return Err(HostError::InvalidArgument(format!(
                        "delegation '{del_id}' belongs to conversation '{cid}', not '{explicit_cid}'"
                    )));
                }
                cid
            } else {
                conv_selector.unwrap().to_owned()
            };

            let conv_row: Option<(String, Option<String>, String, String)> = conn
                .query_row(
                    "SELECT kind, session_id, title, provider_instance_id
                     FROM conversations WHERE conversation_id = ?1",
                    params![resolved_conv_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let Some((kind, conv_session_id, title, provider_instance_id)) = conv_row else {
                return Err(HostError::NotFound(format!(
                    "child conversation '{resolved_conv_id}' was not found"
                )));
            };
            if kind != "session_child" || conv_session_id.as_deref() != Some(session_id) {
                return Err(HostError::InvalidArgument(format!(
                    "conversation '{resolved_conv_id}' is not a child thread of session '{session_id}'"
                )));
            }

            let delegation_row: Option<(
                String,
                String,
                String,
                bool,
                String,
                String,
                i64,
                Option<i64>,
            )> = if let Some(del_id) = del_selector {
                conn.query_row(
                    "SELECT delegation_id, batch_id, child_request_id, wake_parent, status,
                            result_summary, created_at_ms, settled_at_ms
                     FROM delegations WHERE delegation_id = ?1",
                    params![del_id],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get::<_, i64>(3)? != 0,
                            r.get(4)?,
                            r.get(5)?,
                            r.get(6)?,
                            r.get(7)?,
                        ))
                    },
                )
                .optional()?
            } else {
                conn.query_row(
                    "SELECT delegation_id, batch_id, child_request_id, wake_parent, status,
                            result_summary, created_at_ms, settled_at_ms
                     FROM delegations
                     WHERE child_conversation_id = ?1
                     ORDER BY created_at_ms DESC, rowid DESC LIMIT 1",
                    params![resolved_conv_id],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get::<_, i64>(3)? != 0,
                            r.get(4)?,
                            r.get(5)?,
                            r.get(6)?,
                            r.get(7)?,
                        ))
                    },
                )
                .optional()?
            };

            let target_request_id = delegation_row.as_ref().map(|d| d.2.clone());
            let delegation_val = delegation_row.map(
                |(del_id, batch_id, child_req_id, wake, status, summary, created, settled)| {
                    json!({
                        "delegation_id": del_id,
                        "batch_id": batch_id,
                        "child_request_id": child_req_id,
                        "wake_parent": wake,
                        "status": status,
                        "result_summary": summary,
                        "created_at_ms": created,
                        "settled_at_ms": settled,
                    })
                },
            );

            let latest_request_row: Option<(String, String, String, String, String, String)> =
                if let Some(req_id) = target_request_id.as_deref() {
                    conn.query_row(
                        "SELECT request_id, source_kind, status, model, effort, target_repos_json
                         FROM work_requests WHERE request_id = ?1",
                        params![req_id],
                        |r| {
                            Ok((
                                r.get(0)?,
                                r.get(1)?,
                                r.get(2)?,
                                r.get(3)?,
                                r.get(4)?,
                                r.get(5)?,
                            ))
                        },
                    )
                    .optional()?
                } else {
                    conn.query_row(
                        "SELECT request_id, source_kind, status, model, effort, target_repos_json
                         FROM work_requests
                         WHERE conversation_id = ?1
                         ORDER BY created_at_ms DESC, rowid DESC LIMIT 1",
                        params![resolved_conv_id],
                        |r| {
                            Ok((
                                r.get(0)?,
                                r.get(1)?,
                                r.get(2)?,
                                r.get(3)?,
                                r.get(4)?,
                                r.get(5)?,
                            ))
                        },
                    )
                    .optional()?
                };

            let effective_req_id = latest_request_row.as_ref().map(|r| r.0.clone());
            let latest_request_val = latest_request_row.map(
                |(req_id, source_kind, status, model, effort, target_json)| {
                    let target_repos: Vec<String> =
                        serde_json::from_str(&target_json).unwrap_or_default();
                    json!({
                        "request_id": req_id,
                        "source_kind": source_kind,
                        "status": status,
                        "model": model,
                        "effort": effort,
                        "target_repos": target_repos,
                    })
                },
            );

            let latest_attempt_row: Option<(
                String,
                i32,
                String,
                String,
                String,
                String,
                String,
                Option<i64>,
            )> = if let Some(req_id) = effective_req_id.as_deref() {
                conn.query_row(
                    "SELECT attempt_id, attempt_no, status, cwd, locked_repos_json,
                            summary, error_message, completed_at_ms
                     FROM attempts
                     WHERE request_id = ?1
                     ORDER BY attempt_no DESC LIMIT 1",
                    params![req_id],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                            r.get(6)?,
                            r.get(7)?,
                        ))
                    },
                )
                .optional()?
            } else {
                None
            };
            let latest_attempt_id = latest_attempt_row.as_ref().map(|a| a.0.clone());
            let latest_attempt_val = latest_attempt_row.map(
                |(att_id, att_no, status, cwd, locked_json, summary, err, completed_at)| {
                    let locked_repos: Vec<String> =
                        serde_json::from_str(&locked_json).unwrap_or_default();
                    json!({
                        "attempt_id": att_id,
                        "attempt_no": att_no,
                        "status": status,
                        "cwd": cwd,
                        "locked_repos": locked_repos,
                        "summary": summary,
                        "error_message": err,
                        "completed_at_ms": completed_at,
                    })
                },
            );

            let (latest_assistant_message, progress_updates, blockers, pending_requests) =
                if let Some(req_id) = effective_req_id.as_deref() {
                    let latest_msg: Option<String> = conn
                        .query_row(
                            "SELECT content FROM timeline_items
                             WHERE conversation_id = ?1
                               AND role = 'assistant'
                               AND kind = 'message'
                               AND (
                                   json_extract(metadata_json, '$.request_id') = ?2
                                   OR attempt_id IN (
                                       SELECT attempt_id FROM attempts WHERE request_id = ?2
                                   )
                               )
                             ORDER BY item_seq DESC LIMIT 1",
                            params![resolved_conv_id, req_id],
                            |r| r.get(0),
                        )
                        .optional()?;

                    let mut prog_stmt = conn.prepare(
                        "SELECT content, metadata_json, created_at_ms
                         FROM timeline_items
                         WHERE conversation_id = ?1
                           AND kind = 'progress'
                           AND (
                               json_extract(metadata_json, '$.request_id') = ?2
                               OR attempt_id IN (
                                   SELECT attempt_id FROM attempts WHERE request_id = ?2
                               )
                           )
                         ORDER BY item_seq ASC",
                    )?;
                    let progress: Vec<Value> = prog_stmt
                        .query_map(params![resolved_conv_id, req_id], |r| {
                            let content: String = r.get(0)?;
                            let meta_str: String = r.get(1)?;
                            let created_at_ms: i64 = r.get(2)?;
                            let meta: Value =
                                serde_json::from_str(&meta_str).unwrap_or_else(|_| json!({}));
                            Ok(json!({
                                "summary": content,
                                "detail": meta.get("detail").cloned().unwrap_or(Value::Null),
                                "percent": meta.get("percent").cloned().unwrap_or(Value::Null),
                                "created_at_ms": created_at_ms,
                            }))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    drop(prog_stmt);

                    let mut blk_stmt = conn.prepare(
                        "SELECT content, metadata_json, created_at_ms
                         FROM timeline_items
                         WHERE conversation_id = ?1
                           AND kind = 'blocker'
                           AND (
                               json_extract(metadata_json, '$.request_id') = ?2
                               OR attempt_id IN (
                                   SELECT attempt_id FROM attempts WHERE request_id = ?2
                               )
                           )
                         ORDER BY item_seq ASC",
                    )?;
                    let blks: Vec<Value> = blk_stmt
                        .query_map(params![resolved_conv_id, req_id], |r| {
                            let content: String = r.get(0)?;
                            let meta_str: String = r.get(1)?;
                            let created_at_ms: i64 = r.get(2)?;
                            let meta: Value =
                                serde_json::from_str(&meta_str).unwrap_or_else(|_| json!({}));
                            Ok(json!({
                                "reason": content,
                                "suggested_options": meta.get("suggested_options").cloned().unwrap_or_else(|| json!([])),
                                "created_at_ms": created_at_ms,
                            }))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    drop(blk_stmt);

                    let mut rr_stmt = conn.prepare(
                        "SELECT rr.runtime_request_id, rr.kind, rr.title, rr.detail,
                                rr.options_json, rr.created_at_ms
                         FROM runtime_requests rr
                         JOIN attempts a ON a.attempt_id = rr.attempt_id
                         WHERE rr.conversation_id = ?1
                           AND rr.status = 'pending'
                           AND a.request_id = ?2
                         ORDER BY rr.created_at_ms ASC",
                    )?;
                    let pending: Vec<Value> = rr_stmt
                        .query_map(params![resolved_conv_id, req_id], |r| {
                            let opts_str: String = r.get(4)?;
                            let opts: Vec<String> =
                                serde_json::from_str(&opts_str).unwrap_or_default();
                            Ok(json!({
                                "runtime_request_id": r.get::<_, String>(0)?,
                                "kind": r.get::<_, String>(1)?,
                                "title": r.get::<_, String>(2)?,
                                "detail": r.get::<_, String>(3)?,
                                "options": opts,
                                "created_at_ms": r.get::<_, i64>(5)?,
                            }))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    drop(rr_stmt);

                    (latest_msg, progress, blks, pending)
                } else {
                    (None, Vec::new(), Vec::new(), Vec::new())
                };

            let checkpoint_rows: Vec<(String, String, String, String, Option<String>, Option<String>)> =
                if let Some(att_id) = latest_attempt_id.as_deref() {
                    let mut cp_stmt = conn.prepare(
                        "SELECT ac.workspace_repo_id, wr.repo_name, ac.canonical_rel_path,
                                ac.before_oid, ac.after_oid, ac.head_oid
                         FROM attempt_checkpoints ac
                         JOIN checkout_repos wr ON wr.workspace_repo_id = ac.workspace_repo_id
                         WHERE ac.attempt_id = ?1
                         ORDER BY wr.repo_name ASC",
                    )?;
                    let rows = cp_stmt
                        .query_map(params![att_id], |r| {
                            Ok((
                                r.get(0)?,
                                r.get(1)?,
                                r.get(2)?,
                                r.get(3)?,
                                r.get(4)?,
                                r.get(5)?,
                            ))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    rows
                } else {
                    Vec::new()
                };

            Ok((
                resolved_conv_id,
                title,
                provider_instance_id,
                delegation_val,
                latest_request_val,
                latest_attempt_val,
                latest_assistant_message,
                progress_updates,
                blockers,
                pending_requests,
                checkpoint_rows,
            ))
        })?;

        let mut checkpoints = Vec::with_capacity(checkpoint_rows.len());
        let mut total_added = 0_i32;
        let mut total_deleted = 0_i32;
        for (repo_id, repo_name, canonical_rel_path, before_oid, after_oid, head_oid) in
            checkpoint_rows
        {
            let (lines_added, lines_deleted) = if let Some(after) = after_oid.as_deref() {
                let repo_path = ws_dir.join(&canonical_rel_path);
                self.checkout_io_locks.with_repo_io_locks(
                    &ctx.workspace_id,
                    session_id,
                    std::slice::from_ref(&repo_id),
                    || {
                        compute_repo_numstat_commits(&repo_path, &before_oid, after)
                            .unwrap_or((0, 0))
                    },
                )
            } else {
                (0, 0)
            };
            total_added = total_added.saturating_add(lines_added);
            total_deleted = total_deleted.saturating_add(lines_deleted);
            checkpoints.push(json!({
                "workspace_repo_id": repo_id,
                "repo_name": repo_name,
                "before_oid": before_oid,
                "after_oid": after_oid,
                "head_oid": head_oid,
                "lines_added": lines_added,
                "lines_deleted": lines_deleted,
            }));
        }

        Ok(json!({
            "session_id": session_id,
            "child_conversation_id": resolved_conv_id,
            "title": title,
            "provider_instance_id": provider_instance_id,
            "delegation": delegation_val,
            "work_request": latest_request_val,
            "attempt": latest_attempt_val,
            "latest_assistant_message": latest_assistant_message,
            "progress_updates": progress_updates,
            "blockers": blockers,
            "pending_requests": pending_requests,
            "checkpoints": checkpoints,
            "total_lines_added": total_added,
            "total_lines_deleted": total_deleted,
        }))
    }

    /// Records a progress update for a running `session_child` attempt.
    /// Invariant: progress reports NEVER end an attempt or settle a delegation.
    pub fn mcp_report_progress(
        &self,
        ctx: &McpAttemptContext,
        summary: &str,
        detail: Option<&str>,
        percent: Option<i64>,
        _command_id: &str,
    ) -> Result<Value, HostError> {
        if ctx.conversation_kind != "session_child" {
            return Err(HostError::FailedPrecondition(
                "report_progress is only available inside session_child conversations".to_owned(),
            ));
        }
        let summary = require_text(summary, "summary is required")?.to_owned();
        let detail_opt = detail
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        if let Some(pct) = percent
            && !(0..=100).contains(&pct)
        {
            return Err(HostError::InvalidArgument(
                "percent must be between 0 and 100".to_owned(),
            ));
        }

        let ws_db = self.workspaces.open(&ctx.workspace_id)?;

        let (resp, _) = ws_db.with_tx_post_commit(
            |tx| {
                let att_row: Option<(String, String)> = tx
                    .query_row(
                        "SELECT a.status, a.request_id FROM attempts a WHERE a.attempt_id = ?1",
                        params![ctx.attempt_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((att_status, req_id)) = att_row else {
                    return Err(HostError::NotFound(format!(
                        "attempt '{}' was not found",
                        ctx.attempt_id
                    )));
                };
                if !matches!(
                    att_status.as_str(),
                    "dispatching" | "running" | "waiting_for_input"
                ) {
                    return Err(HostError::FailedPrecondition(format!(
                        "cannot report progress for attempt '{}' in status '{att_status}'",
                        ctx.attempt_id
                    )));
                }

                let now = now_ms();
                let next_seq: i64 = tx.query_row(
                    "SELECT COALESCE(MAX(item_seq), 0) + 1
                     FROM timeline_items WHERE conversation_id = ?1",
                    params![ctx.conversation_id],
                    |r| r.get(0),
                )?;
                let item_id = format!("item-{}", Uuid::new_v4());
                tx.execute(
                    "INSERT INTO main.timeline_items (
                         item_id, conversation_id, item_seq, role, kind, content,
                         anchors_json, attempt_id, metadata_json, created_at_ms
                     ) VALUES (?1, ?2, ?3, 'assistant', 'progress', ?4, '[]', ?5, ?6, ?7)",
                    params![
                        item_id,
                        ctx.conversation_id,
                        next_seq,
                        summary,
                        ctx.attempt_id,
                        json!({
                            "request_id": req_id,
                            "detail": detail_opt,
                            "percent": percent,
                        })
                        .to_string(),
                        now
                    ],
                )?;
                tx.execute(
                    "UPDATE main.conversations
                     SET revision = revision + 1, updated_at_ms = ?1
                     WHERE conversation_id = ?2",
                    params![now, ctx.conversation_id],
                )?;

                let mut evts = Vec::new();
                evts.push(append_stream_event(
                    tx,
                    &format!("conversation:{}", ctx.conversation_id),
                    "timeline_item_added",
                    &json!({
                        "conversation_id": ctx.conversation_id,
                        "item_id": item_id,
                        "item_seq": next_seq,
                        "role": "assistant",
                        "kind": "progress",
                        "attempt_id": ctx.attempt_id,
                    }),
                )?);
                evts.push(append_stream_event(
                    tx,
                    &format!("conversation:{}", ctx.conversation_id),
                    "child_progress_reported",
                    &json!({
                        "conversation_id": ctx.conversation_id,
                        "attempt_id": ctx.attempt_id,
                        "summary": summary,
                        "detail": detail_opt,
                        "percent": percent,
                    }),
                )?);

                // If this request is a delegated child request, mirror a lightweight progress
                // stream event to the parent conversation without altering attempt/delegation state.
                let parent_del: Option<(String, String)> = tx
                    .query_row(
                        "SELECT delegation_id, parent_conversation_id
                         FROM delegations
                         WHERE child_request_id = ?1
                         LIMIT 1",
                        params![req_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                if let Some((del_id, parent_conv_id)) = parent_del {
                    evts.push(append_stream_event(
                        tx,
                        &format!("conversation:{parent_conv_id}"),
                        "child_progress_reported",
                        &json!({
                            "delegation_id": del_id,
                            "child_conversation_id": ctx.conversation_id,
                            "attempt_id": ctx.attempt_id,
                            "summary": summary,
                            "detail": detail_opt,
                            "percent": percent,
                        }),
                    )?);
                }

                let resp = json!({
                    "recorded": true,
                    "conversation_id": ctx.conversation_id,
                    "attempt_id": ctx.attempt_id,
                    "item_id": item_id,
                    "summary": summary,
                    "detail": detail_opt,
                    "percent": percent,
                    "attempt_status": att_status,
                    "deduplicated": false,
                });

                Ok((resp, evts))
            },
            |(_, evts)| {
                for evt in evts {
                    self.events
                        .publish_workspace(&ctx.workspace_id, evt.clone());
                }
                Ok(())
            },
        )?;

        Ok(resp)
    }

    /// Records an explicit blocker for a `session_child` attempt, surfacing it immediately in
    /// `session_main` (when linked to a delegation) and the developer's Inbox while suppressing
    /// automatic `wake_parent`. Direct user follow-ups stay isolated from delegation settlement.
    pub fn mcp_report_blocker(
        &self,
        ctx: &McpAttemptContext,
        reason: &str,
        suggested_options: &[String],
        _command_id: &str,
    ) -> Result<Value, HostError> {
        if ctx.conversation_kind != "session_child" {
            return Err(HostError::FailedPrecondition(
                "report_blocker is only available inside session_child conversations".to_owned(),
            ));
        }
        let session_id = ctx
            .session_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                HostError::FailedPrecondition(
                    "report_blocker requires a session context".to_owned(),
                )
            })?
            .to_owned();
        let reason = require_text(reason, "reason is required")?.to_owned();
        let normalized_options: Vec<String> = suggested_options
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();

        let ws_db = self.workspaces.open(&ctx.workspace_id)?;

        let ((resp, inbox_notice), _) = ws_db.with_tx_post_commit(
            |tx| {
                let att_row: Option<(String, String)> = tx
                    .query_row(
                        "SELECT a.status, a.request_id FROM attempts a WHERE a.attempt_id = ?1",
                        params![ctx.attempt_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((att_status, req_id)) = att_row else {
                    return Err(HostError::NotFound(format!(
                        "attempt '{}' was not found",
                        ctx.attempt_id
                    )));
                };
                if !matches!(
                    att_status.as_str(),
                    "dispatching" | "running" | "waiting_for_input"
                ) {
                    return Err(HostError::FailedPrecondition(format!(
                        "cannot report blocker for attempt '{}' in status '{att_status}'",
                        ctx.attempt_id
                    )));
                }

                let child_title: String = tx
                    .query_row(
                        "SELECT title FROM conversations WHERE conversation_id = ?1",
                        params![ctx.conversation_id],
                        |r| r.get(0),
                    )
                    .optional()?
                    .unwrap_or_default();

                let now = now_ms();
                let next_seq: i64 = tx.query_row(
                    "SELECT COALESCE(MAX(item_seq), 0) + 1
                     FROM timeline_items WHERE conversation_id = ?1",
                    params![ctx.conversation_id],
                    |r| r.get(0),
                )?;
                let item_id = format!("item-{}", Uuid::new_v4());
                tx.execute(
                    "INSERT INTO main.timeline_items (
                         item_id, conversation_id, item_seq, role, kind, content,
                         anchors_json, attempt_id, metadata_json, created_at_ms
                     ) VALUES (?1, ?2, ?3, 'assistant', 'blocker', ?4, '[]', ?5, ?6, ?7)",
                    params![
                        item_id,
                        ctx.conversation_id,
                        next_seq,
                        reason,
                        ctx.attempt_id,
                        json!({
                            "request_id": req_id,
                            "reason": reason,
                            "suggested_options": normalized_options,
                        })
                        .to_string(),
                        now
                    ],
                )?;
                tx.execute(
                    "UPDATE main.conversations
                     SET revision = revision + 1, updated_at_ms = ?1
                     WHERE conversation_id = ?2",
                    params![now, ctx.conversation_id],
                )?;

                let mut evts = Vec::new();
                evts.push(append_stream_event(
                    tx,
                    &format!("conversation:{}", ctx.conversation_id),
                    "timeline_item_added",
                    &json!({
                        "conversation_id": ctx.conversation_id,
                        "item_id": item_id,
                        "item_seq": next_seq,
                        "role": "assistant",
                        "kind": "blocker",
                        "attempt_id": ctx.attempt_id,
                    }),
                )?);

                // Match strictly on `child_request_id = req_id` so direct user follow-ups inside a
                // `session_child` never re-settle or overwrite an earlier delegation.
                let del_row: Option<(String, String, String)> = tx
                    .query_row(
                        "SELECT delegation_id, batch_id, parent_conversation_id
                         FROM delegations
                         WHERE child_request_id = ?1
                         LIMIT 1",
                        params![req_id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;

                let (delegation_id_opt, inbox_notice) =
                    if let Some((del_id, batch_id, parent_conv_id)) = del_row {
                        tx.execute(
                            "UPDATE main.delegations
                             SET status = 'blocked', result_summary = ?1, settled_at_ms = ?2
                             WHERE delegation_id = ?3",
                            params![reason, now, del_id],
                        )?;
                        let label = if child_title.trim().is_empty() {
                            ctx.conversation_id.as_str()
                        } else {
                            child_title.as_str()
                        };
                        evts.push(append_system_timeline_item_in_tx(
                            tx,
                            &parent_conv_id,
                            "child_blocker",
                            &format!("Child thread '{label}' reported a blocker: {reason}"),
                            None,
                            &json!({
                                "delegation_id": del_id,
                                "batch_id": batch_id,
                                "child_conversation_id": ctx.conversation_id,
                                "child_request_id": req_id,
                                "child_attempt_id": ctx.attempt_id,
                                "child_title": child_title,
                                "reason": reason,
                                "suggested_options": normalized_options,
                            }),
                            now,
                        )?);
                        evts.push(append_stream_event(
                            tx,
                            &format!("conversation:{parent_conv_id}"),
                            "delegation_blocked",
                            &json!({
                                "delegation_id": del_id,
                                "batch_id": batch_id,
                                "session_id": session_id,
                                "child_conversation_id": ctx.conversation_id,
                                "reason": reason,
                            }),
                        )?);
                        evts.push(append_stream_event(
                            tx,
                            &format!("workspace:{}", ctx.workspace_id),
                            "delegation_blocked",
                            &json!({
                                "delegation_id": del_id,
                                "batch_id": batch_id,
                                "session_id": session_id,
                                "child_conversation_id": ctx.conversation_id,
                                "reason": reason,
                            }),
                        )?);
                        let notice = PendingInboxUpsert {
                            workspace_id: ctx.workspace_id.clone(),
                            session_id: session_id.clone(),
                            conversation_id: ctx.conversation_id.clone(),
                            source_kind: "delegation_blocker",
                            source_id: del_id.clone(),
                            severity: "attention",
                            title: "Child thread blocked".to_owned(),
                            body: reason.clone(),
                        };
                        (Some(del_id), Some(notice))
                    } else {
                        evts.push(append_stream_event(
                            tx,
                            &format!("conversation:{}", ctx.conversation_id),
                            "child_blocker_reported",
                            &json!({
                                "conversation_id": ctx.conversation_id,
                                "attempt_id": ctx.attempt_id,
                                "reason": reason,
                            }),
                        )?);
                        let notice = PendingInboxUpsert {
                            workspace_id: ctx.workspace_id.clone(),
                            session_id: session_id.clone(),
                            conversation_id: ctx.conversation_id.clone(),
                            source_kind: "child_blocker",
                            source_id: ctx.attempt_id.clone(),
                            severity: "attention",
                            title: "Child thread blocked".to_owned(),
                            body: reason.clone(),
                        };
                        (None, Some(notice))
                    };

                let resp = json!({
                    "recorded": true,
                    "delegation_id": delegation_id_opt,
                    "conversation_id": ctx.conversation_id,
                    "attempt_id": ctx.attempt_id,
                    "item_id": item_id,
                    "status": "blocked",
                    "reason": reason,
                    "suggested_options": normalized_options,
                    "deduplicated": false,
                });

                Ok(((resp, inbox_notice), evts))
            },
            |(_, evts)| {
                for evt in evts {
                    self.events
                        .publish_workspace(&ctx.workspace_id, evt.clone());
                }
                Ok(())
            },
        )?;

        if let Some(notice) = inbox_notice {
            let _ = self.inbox.upsert_live_item(
                &notice.workspace_id,
                &notice.session_id,
                &notice.conversation_id,
                notice.source_kind,
                &notice.source_id,
                notice.severity,
                &notice.title,
                &notice.body,
            );
        }

        Ok(resp)
    }

    /// Strictly non-blocking per-repo dynamic write-lock acquisition under `checkout_io_locks`.
    ///
    /// - If already held by `ctx.attempt_id`: returns `status = "acquired"` (`already_held = true`).
    /// - If held by another attempt: immediately returns `status = "locked_by"` naming the holding
    ///   thread (eliminating AB-BA deadlocks).
    /// - If unlocked: captures the baseline `before` checkpoint on disk and atomically claims the
    ///   write lock + `attempt_checkpoints` row + `attempts.locked_repos_json` in ONE SQLite tx.
    pub fn mcp_acquire_repo_write_lock(
        &self,
        ctx: &McpAttemptContext,
        repo_selector: &str,
        command_id: &str,
    ) -> Result<Value, HostError> {
        if !matches!(
            ctx.conversation_kind.as_str(),
            "session_main" | "session_child"
        ) {
            return Err(HostError::FailedPrecondition(
                "acquire_repo_write_lock is only available inside session_main or session_child conversations"
                    .to_owned(),
            ));
        }
        let session_id = ctx
            .session_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                HostError::FailedPrecondition(
                    "acquire_repo_write_lock requires a session context".to_owned(),
                )
            })?
            .to_owned();
        let selector = require_text(repo_selector, "repo is required")?.to_owned();

        self.with_command_lock(command_id, || {
            let ws_db = self.workspaces.open(&ctx.workspace_id)?;


            let target_repo = ws_db.with_conn(|conn| {
                load_session_repos_conn(conn, &session_id)?
                    .into_iter()
                    .find(|r| r.repo_name == selector || r.workspace_repo_id == selector)
                    .ok_or_else(|| HostError::NotFound(format!(
                        "repository '{selector}' is not part of session '{session_id}'"
                    )))
            })?;
            let ws_dir = ws_db.workspace_dir().to_path_buf();
            let repo_id = target_repo.workspace_repo_id.clone();
            let repo_name = target_repo.repo_name.clone();
            let repo_rel_path = target_repo.canonical_rel_path.clone();

            enum LockInspection {
                AlreadyHeld {
                    before_ref: Option<String>,
                    before_oid: Option<String>,
                    locked_repos: Vec<String>,
                },
                LockedBy {
                    holder_attempt_id: String,
                    holder_conversation_id: String,
                    holder_conversation_kind: String,
                    holder_conversation_title: String,
                },
                Free,
            }

            let inspect_lock_state = |conn: &Connection| -> Result<LockInspection, HostError> {
                let phase: Option<String> = conn
                    .query_row(
                        "SELECT cleanup_phase FROM sessions WHERE session_id = ?1",
                        params![session_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                if phase.as_deref() != Some("active") {
                    return Err(HostError::FailedPrecondition(format!(
                        "cannot acquire repo write lock while session '{session_id}' cleanup_phase is '{}'",
                        phase.as_deref().unwrap_or("missing")
                    )));
                }

                let att_row: Option<(String, String)> = conn
                    .query_row(
                        "SELECT status, locked_repos_json FROM attempts WHERE attempt_id = ?1",
                        params![ctx.attempt_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((att_status, locked_json)) = att_row else {
                    return Err(HostError::NotFound(format!(
                        "attempt '{}' was not found",
                        ctx.attempt_id
                    )));
                };
                if !matches!(
                    att_status.as_str(),
                    "dispatching" | "running" | "waiting_for_input"
                ) {
                    return Err(HostError::FailedPrecondition(format!(
                        "attempt '{}' in status '{att_status}' cannot acquire write locks",
                        ctx.attempt_id
                    )));
                }

                let repo_state: Option<(String, Option<String>)> = conn
                    .query_row(
                        "SELECT checkout_phase, write_lock_attempt_id
                         FROM session_repos
                         WHERE session_id = ?1 AND workspace_repo_id = ?2",
                        params![session_id, repo_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((checkout_phase, lock_holder)) = repo_state else {
                    return Err(HostError::NotFound(format!(
                        "repository '{repo_name}' is not in session '{session_id}'"
                    )));
                };
                if checkout_phase != "ready" {
                    return Err(HostError::FailedPrecondition(format!(
                        "repository '{repo_name}' checkout_phase is '{checkout_phase}', not 'ready'"
                    )));
                }

                match lock_holder {
                    Some(holder) if holder == ctx.attempt_id => {
                        let cp: Option<(String, String)> = conn
                            .query_row(
                                "SELECT before_ref, before_oid FROM attempt_checkpoints
                                 WHERE attempt_id = ?1 AND workspace_repo_id = ?2",
                                params![ctx.attempt_id, repo_id],
                                |r| Ok((r.get(0)?, r.get(1)?)),
                            )
                            .optional()?;
                        let locked_repos: Vec<String> =
                            serde_json::from_str(&locked_json).unwrap_or_default();
                        Ok(LockInspection::AlreadyHeld {
                            before_ref: cp.as_ref().map(|c| c.0.clone()),
                            before_oid: cp.as_ref().map(|c| c.1.clone()),
                            locked_repos,
                        })
                    }
                    Some(holder) => {
                        let holder_meta: Option<(String, String, String)> = conn
                            .query_row(
                                "SELECT c.conversation_id, c.kind, c.title
                                 FROM attempts a
                                 JOIN work_requests wr ON wr.request_id = a.request_id
                                 JOIN conversations c ON c.conversation_id = wr.conversation_id
                                 WHERE a.attempt_id = ?1",
                                params![holder],
                                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                            )
                            .optional()?;
                        let (h_conv, h_kind, h_title) = holder_meta.unwrap_or_default();
                        Ok(LockInspection::LockedBy {
                            holder_attempt_id: holder,
                            holder_conversation_id: h_conv,
                            holder_conversation_kind: h_kind,
                            holder_conversation_title: h_title,
                        })
                    }
                    None => Ok(LockInspection::Free),
                }
            };

            // Strictly non-blocking checkout I/O acquisition: if another operation (such as
            // checkpoint finalization during settlement, admission, or `SaveFile`) currently holds
            // the repository's checkout I/O mutex, inspect current lock ownership immediately and
            // return `locked_by` (or `busy` if no DB lock holder is recorded yet) without waiting.


            if let Some(result) = self.checkout_io_locks.try_with_repo_io_lock(
                &ctx.workspace_id,
                &session_id,
                &repo_id,
                || {

                    let inspection = ws_db.with_conn(inspect_lock_state)?;

                    match inspection {
                        LockInspection::AlreadyHeld {
                            before_ref,
                            before_oid,
                            locked_repos,
                        } => {
                            let resp = json!({
                                "status": "acquired",
                                "already_held": true,
                                "workspace_repo_id": repo_id,
                                "repo_name": repo_name,
                                "before_ref": before_ref,
                                "before_oid": before_oid,
                                "locked_repos": locked_repos,
                                "deduplicated": false,
                            });
                            return Ok(resp);
                        }
                        LockInspection::LockedBy {
                            holder_attempt_id,
                            holder_conversation_id,
                            holder_conversation_kind,
                            holder_conversation_title,
                        } => {
                            let resp = json!({
                                "status": "locked_by",
                                "workspace_repo_id": repo_id,
                                "repo_name": repo_name,
                                "locked_by": {
                                    "attempt_id": holder_attempt_id,
                                    "conversation_id": holder_conversation_id,
                                    "conversation_kind": holder_conversation_kind,
                                    "conversation_title": holder_conversation_title,
                                },
                                "deduplicated": false,
                            });
                            return Ok(resp);
                        }
                        LockInspection::Free => {}
                    }

                    // Repo is unlocked: capture baseline `before` checkpoint on disk while holding
                    // `checkout_io_lock`, then commit lock + checkpoint atomically.
                    let repo_path = ws_dir.join(&repo_rel_path);
                    let baseline = capture_baseline_checkpoint(&repo_path, &ctx.attempt_id)
                        .map_err(HostError::Internal)?;

                    let tx_res = ws_db.with_tx_post_commit(
                        |tx| {

                            let phase: Option<String> = tx
                                .query_row(
                                    "SELECT cleanup_phase FROM sessions WHERE session_id = ?1",
                                    params![session_id],
                                    |r| r.get(0),
                                )
                                .optional()?;
                            if phase.as_deref() != Some("active") {
                                return Err(HostError::FailedPrecondition(format!(
                                    "cannot acquire repo write lock while session '{session_id}' cleanup_phase is '{}'",
                                    phase.as_deref().unwrap_or("missing")
                                )));
                            }

                            let att_row: Option<(String, String)> = tx
                                .query_row(
                                    "SELECT status, locked_repos_json FROM attempts WHERE attempt_id = ?1",
                                    params![ctx.attempt_id],
                                    |r| Ok((r.get(0)?, r.get(1)?)),
                                )
                                .optional()?;
                            let Some((att_status, locked_json)) = att_row else {
                                return Err(HostError::NotFound(format!(
                                    "attempt '{}' was not found",
                                    ctx.attempt_id
                                )));
                            };
                            if !matches!(
                                att_status.as_str(),
                                "dispatching" | "running" | "waiting_for_input"
                            ) {
                                return Err(HostError::FailedPrecondition(format!(
                                    "attempt '{}' in status '{att_status}' cannot acquire write locks",
                                    ctx.attempt_id
                                )));
                            }

                            let holder: Option<Option<String>> = tx
                                .query_row(
                                    "SELECT write_lock_attempt_id FROM session_repos
                                     WHERE session_id = ?1 AND workspace_repo_id = ?2 AND checkout_phase = 'ready'",
                                    params![session_id, repo_id],
                                    |r| r.get(0),
                                )
                                .optional()?;
                            let Some(holder_opt) = holder else {
                                return Err(HostError::FailedPrecondition(format!(
                                    "repository '{repo_name}' is not ready in session '{session_id}'"
                                )));
                            };
                            if let Some(other_holder) = holder_opt {
                                let holder_meta: Option<(String, String, String)> = tx
                                    .query_row(
                                        "SELECT c.conversation_id, c.kind, c.title
                                         FROM attempts a
                                         JOIN work_requests wr ON wr.request_id = a.request_id
                                         JOIN conversations c ON c.conversation_id = wr.conversation_id
                                         WHERE a.attempt_id = ?1",
                                        params![other_holder],
                                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                                    )
                                    .optional()?;
                                let (h_conv, h_kind, h_title) = holder_meta.unwrap_or_default();
                                let resp = json!({
                                    "status": "locked_by",
                                    "workspace_repo_id": repo_id,
                                    "repo_name": repo_name,
                                    "locked_by": {
                                        "attempt_id": other_holder,
                                        "conversation_id": h_conv,
                                        "conversation_kind": h_kind,
                                        "conversation_title": h_title,
                                    },
                                    "deduplicated": false,
                                });
                                return Ok((resp, false, Vec::new()));
                            }

                            let now = now_ms();
                            tx.execute(
                                "UPDATE main.session_repos
                                 SET write_lock_attempt_id = ?1, updated_at_ms = ?2
                                 WHERE session_id = ?3 AND workspace_repo_id = ?4",
                                params![ctx.attempt_id, now, session_id, repo_id],
                            )?;
                            tx.execute(
                                "INSERT INTO main.attempt_checkpoints (
                                     attempt_id, workspace_repo_id, canonical_rel_path,
                                     before_ref, before_oid, before_head_oid, created_at_ms
                                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                                params![
                                    ctx.attempt_id,
                                    repo_id,
                                    repo_rel_path,
                                    baseline.before_ref,
                                    baseline.before_oid,
                                    baseline.before_head_oid,
                                    now
                                ],
                            )?;

                            let mut locked_repos: Vec<String> =
                                serde_json::from_str(&locked_json).unwrap_or_default();
                            if !locked_repos.iter().any(|r| r == &repo_name) {
                                locked_repos.push(repo_name.clone());
                            }
                            let new_locked_json = serde_json::to_string(&locked_repos)?;
                            tx.execute(
                                "UPDATE main.attempts SET locked_repos_json = ?1 WHERE attempt_id = ?2",
                                params![new_locked_json, ctx.attempt_id],
                            )?;

                            let mut evts = Vec::new();
                            evts.push(append_stream_event(
                                tx,
                                &format!("workspace:{}", ctx.workspace_id),
                                "session_repo_locks_changed",
                                &json!({
                                    "session_id": session_id,
                                    "attempt_id": ctx.attempt_id,
                                    "locked_repos": [&repo_name],
                                }),
                            )?);
                            evts.push(append_stream_event(
                                tx,
                                &format!("conversation:{}", ctx.conversation_id),
                                "attempt_locks_updated",
                                &json!({
                                    "conversation_id": ctx.conversation_id,
                                    "attempt_id": ctx.attempt_id,
                                    "locked_repos": locked_repos,
                                }),
                            )?);

                            let resp = json!({
                                "status": "acquired",
                                "already_held": false,
                                "workspace_repo_id": repo_id,
                                "repo_name": repo_name,
                                "before_ref": baseline.before_ref,
                                "before_oid": baseline.before_oid,
                                "locked_repos": locked_repos,
                                "deduplicated": false,
                            });
                            Ok((resp, true, evts))
                        },
                        |(_, _, evts)| {
                            for evt in evts {
                                self.events.publish_workspace(&ctx.workspace_id, evt.clone());
                            }
                            Ok(())
                        },
                    );

                    match tx_res {
                        Ok((resp, acquired, _)) => {
                            if !acquired {
                                let _ = delete_checkpoint_ref(&repo_path, &baseline.before_ref);
                            }
                            Ok(resp)
                        }
                        Err(err) => {
                            let _ = delete_checkpoint_ref(&repo_path, &baseline.before_ref);
                            Err(err)
                        }
                    }
                },
            ) {
                return result;
            }

            // Checkout I/O mutex is currently occupied (e.g., an active writer finalizing its Git
            // checkpoint or an Editor save/admission in progress): return immediately without
            // blocking on the mutex.
            let resp = match ws_db.with_conn(inspect_lock_state)? {
                LockInspection::AlreadyHeld {
                    before_ref,
                    before_oid,
                    locked_repos,
                } => json!({
                    "status": "acquired",
                    "already_held": true,
                    "workspace_repo_id": repo_id,
                    "repo_name": repo_name,
                    "before_ref": before_ref,
                    "before_oid": before_oid,
                    "locked_repos": locked_repos,
                    "deduplicated": false,
                }),
                LockInspection::LockedBy {
                    holder_attempt_id,
                    holder_conversation_id,
                    holder_conversation_kind,
                    holder_conversation_title,
                } => json!({
                    "status": "locked_by",
                    "workspace_repo_id": repo_id,
                    "repo_name": repo_name,
                    "locked_by": {
                        "attempt_id": holder_attempt_id,
                        "conversation_id": holder_conversation_id,
                        "conversation_kind": holder_conversation_kind,
                        "conversation_title": holder_conversation_title,
                    },
                    "deduplicated": false,
                }),
                LockInspection::Free => json!({
                    "status": "busy",
                    "workspace_repo_id": repo_id,
                    "repo_name": repo_name,
                    "reason": "repository checkout I/O is currently in progress; retry shortly",
                    "deduplicated": false,
                }),
            };
            Ok(resp)
        })
    }
}
