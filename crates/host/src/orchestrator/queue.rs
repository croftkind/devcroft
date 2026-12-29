use super::*;

pub(super) struct NewSession {
    id: String,
    title: String,
    task_ids: Vec<String>,
    manual: bool,
    continuation: Option<devcroft_protocol::v1::CheckoutRepoSpec>,
    fingerprint: String,
}

struct Enqueued {
    db: Arc<WorkspaceDb>,
    request_id: String,
    user_item_id: Option<String>,
    revision: i64,
    deduplicated: bool,
}

impl Orchestrator {
    pub async fn cancel_queued_work(
        self: &Arc<Self>,
        req: CancelQueuedWorkRequest,
    ) -> Result<CancelQueuedWorkResponse, HostError> {
        self.worker(move |host| host.cancel_queued_work_blocking(req))
            .await
    }

    fn cancel_queued_work_blocking(
        self: &Arc<Self>,
        req: CancelQueuedWorkRequest,
    ) -> Result<CancelQueuedWorkResponse, HostError> {
        let request_id = require_text(&req.request_id, "request_id is required")?;
        let ws_id = req.workspace_id.trim();

        let ws_db = self.workspaces.conversation_db(ws_id)?;
        let ((work_request, deduplicated), _) = ws_db.with_tx_post_commit(
            |tx| {

                let row: Option<(String, String)> = tx
                    .query_row(
                        "SELECT conversation_id, status FROM work_requests WHERE request_id = ?1",
                        params![request_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((conversation_id, status)) = row else {
                    return Err(HostError::NotFound(format!(
                        "work request '{request_id}' was not found"
                    )));
                };
                if status != "queued" {
                    return Err(HostError::FailedPrecondition(format!(
                        "work request '{request_id}' is '{status}', not queued"
                    )));
                }
                let now = now_ms();
                tx.execute(
                    "UPDATE main.work_requests SET status = 'cancelled', updated_at_ms = ?1 WHERE request_id = ?2",
                    params![now, request_id],
                )?;
                tx.execute(
                    "DELETE FROM main.timeline_items
                     WHERE conversation_id = ?1
                       AND role = 'user'
                       AND json_extract(metadata_json, '$.request_id') = ?2",
                    params![conversation_id, request_id],
                )?;
                tx.execute(
                    "UPDATE main.conversations SET revision = revision + 1, updated_at_ms = ?1 WHERE conversation_id = ?2",
                    params![now, conversation_id],
                )?;
                let evt = append_stream_event(
                    tx,
                    &format!("conversation:{conversation_id}"),
                    "work_request_cancelled",
                    &json!({
                        "conversation_id": conversation_id,
                        "request_id": request_id,
                    }),
                )?;
                let rec = load_work_request_record(tx, request_id)?;

                Ok(((rec, false), vec![evt]))
            },
            |(_, evts)| {
                for evt in evts {
                    self.events.publish_workspace(ws_id, evt.clone());
                }
                Ok(())
            },
        )?;
        Ok(CancelQueuedWorkResponse {
            work_request: Some(work_request),
            deduplicated,
        })
    }

    pub async fn enqueue_work(
        self: &Arc<Self>,
        req: EnqueueWorkRequest,
    ) -> Result<EnqueueWorkResponse, HostError> {
        self.enqueue_workspace_work(req, None, None).await
    }

    pub async fn create_session(
        self: &Arc<Self>,
        req: CreateSessionRequest,
    ) -> Result<Session, HostError> {
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let command_id = require_text(&req.command_id, "command_id is required")?;
        let key = hash_payload(&json!([workspace_id, command_id]));
        let session_id = format!("ses-{}", &key[..24]);
        let conversation_id = format!("conv-{}", &key[..24]);
        let title = if req.title.trim().is_empty() {
            let prompt = require_text(&req.initial_prompt, "initial_prompt is required")?;
            session_prompt_title(prompt)
        } else {
            req.title.trim().to_owned()
        };
        let fingerprint = command_fingerprint(&req);
        self.enqueue_workspace_work(
            EnqueueWorkRequest {
                command_id: command_id.to_owned(),
                workspace_id: workspace_id.to_owned(),
                conversation_id,
                provider_instance_id: req.provider_instance_id,
                model: req.model,
                effort: req.effort,
                prompt: req.initial_prompt,
                options_json: req.options_json,
                anchors_json: req.anchors_json,
                ..Default::default()
            },
            Some(NewSession {
                id: session_id.clone(),
                title,
                task_ids: req.task_ids,
                manual: !req.title.trim().is_empty(),
                continuation: req.continuation,
                fingerprint,
            }),
            None,
        )
        .await?;
        let workspace_manager = Arc::clone(&self.workspace_manager);
        let ws_id = workspace_id.to_owned();
        tokio::task::spawn_blocking(move || {
            workspace_manager.get_session(&GetSessionRequest {
                workspace_id: ws_id,
                session_id,
            })
        })
        .await
        .map_err(|err| HostError::Internal(anyhow::anyhow!("create_session worker: {err}")))?
    }

    pub(super) async fn enqueue_workspace_work(
        self: &Arc<Self>,
        req: EnqueueWorkRequest,
        new_session: Option<NewSession>,
        idle_attempt: Option<String>,
    ) -> Result<EnqueueWorkResponse, HostError> {
        // A dropped RPC must not strand committed work between persistence and admission.
        let host = self.clone();
        tokio::spawn(async move {
            let ws_id = req.workspace_id.trim().to_owned();
            let conversation_id = req.conversation_id.trim().to_owned();
            let key = format!("enqueue:{ws_id}:{}", req.command_id.trim());
            let enqueued = host
                .worker(move |host| {
                    host.with_command_lock(&key, || {
                        if let Some(session) = new_session {
                            let id = session.id.clone();
                            let ws = req.workspace_id.trim().to_owned();
                            host.checkout_io_locks
                                .with_session_layout_lock(&ws, &id, || {
                                    host.persist_work(req, Some(session), idle_attempt.as_deref())
                                })
                        } else {
                            host.persist_work(req, None, idle_attempt.as_deref())
                        }
                    })
                })
                .await?;
            host.notify_live(&conversation_id);
            let admitted = host
                .try_admit_conversation(&ws_id, &conversation_id)
                .await?
                .filter(|a| a.request_id == enqueued.request_id);
            host.worker(move |_| {
                enqueued.db.with_conn(|conn| {
                    let work_request = load_work_request_record(conn, &enqueued.request_id)?;
                    let user_item = enqueued
                        .user_item_id
                        .as_deref()
                        .map(|id| load_timeline_item_record(conn, id))
                        .transpose()?;
                    Ok(EnqueueWorkResponse {
                        work_request: Some(work_request),
                        attempt: admitted,
                        user_item,
                        conversation_revision: enqueued.revision,
                        deduplicated: enqueued.deduplicated,
                    })
                })
            })
            .await
        })
        .await
        .map_err(|err| HostError::Internal(anyhow::anyhow!("enqueue worker: {err}")))?
    }

    fn persist_work(
        &self,
        req: EnqueueWorkRequest,
        session: Option<NewSession>,
        idle_attempt: Option<&str>,
    ) -> Result<Enqueued, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?.to_owned();
        let conversation_id =
            require_text(&req.conversation_id, "conversation_id is required")?.to_owned();
        let requested_prompt = require_text(&req.prompt, "prompt is required")?;
        let ws_id = req.workspace_id.trim().to_owned();

        let options_json = validate_json_object(&req.options_json, "options_json")?;
        let mut anchors = parse_message_anchors(&req.anchors_json)?;
        let requested_pi_id = req.provider_instance_id.trim().to_owned();
        let requested_model = req.model.trim().to_owned();
        let requested_effort = req.effort.trim().to_owned();

        let ws_db = self.workspaces.conversation_db(&ws_id)?;

        let fingerprint = session
            .as_ref()
            .map(|s| s.fingerprint.clone())
            .unwrap_or_else(|| command_fingerprint(&req));
        // Look up the original result before staging files or checking the now-stale revision.
        if let Some(existing) = ws_db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT w.request_id, w.conversation_id, w.prompt, w.command_fingerprint, c.revision,
                        (SELECT item_id FROM timeline_items t WHERE t.conversation_id=w.conversation_id
                         AND t.role='user' AND json_extract(t.metadata_json,'$.request_id')=w.request_id LIMIT 1)
                 FROM work_requests w JOIN conversations c USING(conversation_id) WHERE w.command_id=?1")?;
            let mut rows = stmt.query([&command_id])?;
            let Some(row) = rows.next()? else {
                return Ok(None);
            };
            if row.get::<_, String>(1)? != conversation_id
                || row.get::<_, String>(2)? != requested_prompt
                || row.get::<_, Option<String>>(3)?.is_some_and(|saved| saved != fingerprint)
            {
                return Err(HostError::CommandConflict("enqueue command payload changed".into()));
            }
            Ok(Some(Enqueued {
                db: ws_db.clone(),
                request_id: row.get(0)?,
                revision: row.get(4)?,
                user_item_id: row.get(5)?,
                deduplicated: true,
            }))
        })? {
            return Ok(existing);
        }
        let new_session = session.as_ref().map(|s| {
            (
                s.id.as_str(),
                s.title.as_str(),
                s.task_ids.as_slice(),
                s.manual,
            )
        });
        let mut continuation = session
            .as_ref()
            .and_then(|s| s.continuation.as_ref().map(|spec| (s, spec)))
            .map(|(s, spec)| {
                self.workspace_manager
                    .stage_continuation(&ws_id, &s.id, spec, None)
            })
            .transpose()?;

        // Copy attached local files/images into workspace-owned storage so queued/retried turns
        // remain self-contained even if the original file is moved or deleted. Dropped copies are
        // cleaned up automatically if validation or the transaction fails.
        let attachments_dir = ws_db.workspace_dir().join("attachments");
        let staged_attachments = materialize_file_attachments(&attachments_dir, &mut anchors)?;
        let anchors_json = serde_json::to_string(&anchors)?;

        // Load workspace profile before opening the workspace write tx
        // (respecting lock order: host.db before checkout work).
        let profile_id = ws_db.with_conn(|conn| {
            if ws_id.is_empty() {
                let profile: String = conn
                    .query_row(
                        "SELECT profile_id FROM conversations WHERE conversation_id=?1",
                        [&conversation_id],
                        |r| r.get(0),
                    )
                    .optional()?
                    .ok_or_else(|| HostError::NotFound("general conversation not found".into()))?;
                if !req.profile_id.trim().is_empty() && req.profile_id.trim() != profile {
                    return Err(HostError::InvalidArgument(
                        "general conversation belongs to another profile".into(),
                    ));
                }
                return Ok(profile);
            }
            conn.query_row("SELECT profile_id FROM workspace_meta LIMIT 1", [], |row| {
                row.get::<_, String>(0)
            })
            .optional()?
            .ok_or_else(|| HostError::NotFound(format!("workspace '{ws_id}' metadata missing")))
        })?;
        let profile = self.profiles.get(&profile_id)?;

        if let Some((id, _, _, _)) = new_session {
            std::fs::create_dir_all(
                ws_db
                    .workspace_dir()
                    .join("sessions")
                    .join(id)
                    .join("repos"),
            )?;
        }
        if let Some(checkout) = &mut continuation {
            checkout.install()?;
        }
        let ((request_id, user_item_id, conversation_revision), _) =
            ws_db.with_tx_post_commit(
                |tx| {

                    if let Some(attempt) = idle_attempt {
                        warm::check_idle_turn(tx, &conversation_id, attempt, now_ms())?;
                    }
                    if let Some((session_id, title, task_ids, manual)) = new_session {
                        let now = now_ms();
                        let rel_path = format!("sessions/{session_id}");
                        tx.execute(
                            "INSERT INTO main.sessions (session_id, title, session_rel_path, created_at_ms, updated_at_ms, title_manually_set)
                             VALUES (?1, ?2, ?3, ?4, ?4, ?5)",
                            params![session_id, title, rel_path, now, manual],
                        )?;
                        tx.execute(
                            "INSERT INTO main.conversations (conversation_id, kind, session_id, title, created_at_ms, updated_at_ms)
                             VALUES (?1, 'session_main', ?2, ?3, ?4, ?4)",
                            params![conversation_id, session_id, title, now],
                        )?;
                        for task_id in task_ids {
                            crate::tasks::link_session_task_in_tx(
                                tx, session_id, task_id, now, crate::tasks::SessionTaskLink::Implementation,
                            )?;
                        }
                    }

                    let conv_row: Option<(String, Option<String>, String, i64, String, Option<String>)> = tx
                        .query_row(
                            "SELECT kind, session_id, provider_instance_id, revision,
                                    pinned_refs_json, snapshot_rel_path
                             FROM conversations
                             WHERE conversation_id = ?1",
                            params![conversation_id],
                            |row| {
                                Ok((
                                    row.get(0)?,
                                    row.get(1)?,
                                    row.get(2)?,
                                    row.get(3)?,
                                    row.get(4)?,
                                    row.get(5)?,
                                ))
                            },
                        )
                        .optional()?;
                    let Some((
                        conv_kind,
                        session_id,
                        pinned_pi_id,
                        current_revision,
                        pinned_refs_json,
                        snapshot_rel_path,
                    )) = conv_row
                    else {
                        return Err(HostError::NotFound(format!(
                            "conversation '{conversation_id}' was not found"
                        )));
                    };

                    if req.expected_revision > 0 && current_revision != req.expected_revision {
                        return Err(HostError::FailedPrecondition(format!(
                            "conversation revision mismatch: expected {}, actual {}",
                            req.expected_revision, current_revision
                        )));
                    }

                    match conv_kind.as_str() {
                        "session_main" | "session_child" | "session_review"
                        | "pr_review" | "general" => {}
                        other => {
                            return Err(HostError::InvalidArgument(format!(
                                "unsupported conversation kind '{other}'"
                            )));
                        }
                    }

                    // Validate session cleanup phase and normalize target_repos.
                    let normalized_target_repos = if let Some(tid) = session_id.as_deref() {
                        let cleanup_phase: Option<String> = tx
                            .query_row(
                                "SELECT cleanup_phase FROM sessions WHERE session_id = ?1",
                                params![tid],
                                |row| row.get(0),
                            )
                            .optional()?;
                        match cleanup_phase.as_deref() {
                            Some("active") => {}
                            Some(other) => {
                                return Err(HostError::FailedPrecondition(format!(
                                    "cannot enqueue work for session '{tid}' while cleanup_phase is '{other}'"
                                )));
                            }
                            None => {
                                return Err(HostError::NotFound(format!(
                                    "session '{tid}' was not found"
                                )));
                            }
                        }

                        if conv_kind == "session_review" {
                            if !req.target_repos.is_empty() {
                                return Err(HostError::InvalidArgument(
                                    "session_review conversations run in a pinned disposable snapshot and do not accept target_repos"
                                        .to_owned(),
                                ));
                            }
                            let manifest = parse_pinned_review_manifest(&pinned_refs_json)?;
                            if manifest.is_empty()
                                || snapshot_rel_path
                                    .as_deref()
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                    .is_none()
                            {
                                return Err(HostError::FailedPrecondition(
                                    "session_review conversation has no pinned snapshot manifest; start reviews via StartReview"
                                        .to_owned(),
                                ));
                            }
                            Vec::new()
                        } else {
                            let session_repos = load_session_repos_conn(tx, tid)?;
                            let normalized = resolve_target_repos(&session_repos, &req.target_repos)?;
                            let repos_to_check = session_repos
                                .iter()
                                .filter(|repo| normalized.contains(&repo.repo_name));
                            for repo in repos_to_check {
                                if repo.checkout_phase == "failed" {
                                    return Err(HostError::FailedPrecondition(format!(
                                        "session repository '{}' checkout failed; retry checkouts before running",
                                        repo.repo_name
                                    )));
                                }
                            }
                            normalized
                        }
                    } else {
                        if !req.target_repos.is_empty() {
                            return Err(HostError::InvalidArgument(
                                "target_repos is only valid for session conversations".to_owned(),
                            ));
                        }
                        Vec::new()
                    };

                    // Resolve the provider instance for this turn: an explicit request switches
                    // providers in-place (with context handoff on the new session); otherwise
                    // stay on the conversation's current provider.

                    let resolved_instance = resolve_conversation_provider_instance(
                        &profile,
                        &pinned_pi_id,
                        &requested_pi_id,
                    )?;
                    let driver = provider_kind_to_driver(resolved_instance.provider)?;
                    if !execution_supported(driver) {
                        return Err(HostError::Unimplemented(format!(
                            "provider '{}' execution is unavailable on this host",
                            driver.as_str()
                        )));
                    }
                    validate_provider_attachments(driver, requested_prompt, &anchors)?;

                    let resolved_model = if !requested_model.is_empty() {
                        requested_model.clone()
                    } else if !resolved_instance.default_model.trim().is_empty() {
                        resolved_instance.default_model.trim().to_owned()
                    } else {
                        String::new()
                    };
                    let resolved_effort = if !requested_effort.is_empty() {
                        requested_effort.clone()
                    } else {
                        resolved_instance.default_effort.trim().to_owned()
                    };
                    self.profiles.validate_model_override(
                        resolved_instance,
                        &requested_model,
                        &resolved_model,
                        &requested_effort,
                    )?;

                    let now = now_ms();
                    let prompt = requested_prompt;
                    if let Some(session_id) = session_id.as_deref() {
                        tx.execute(
                            "UPDATE main.sessions SET updated_at_ms = ?1 WHERE session_id = ?2",
                            params![now, session_id],
                        )?;
                    }
                    let new_revision = current_revision + 1;
                    let request_id = format!("req-{}", Uuid::new_v4());
                    let user_item_id = format!("item-{}", Uuid::new_v4());
                    let target_repos_json = serde_json::to_string(&normalized_target_repos)?;

                    for anchor in &anchors {
                        validate_artifact_anchor(&ws_db, tx, anchor)?;
                        if let Some(session_id) = session_id.as_deref()
                            && let MessageAnchor::Artifact { artifact_id, .. } = anchor
                        {
                            link_session_artifact_in_tx(
                                tx,
                                session_id,
                                artifact_id,
                                SessionArtifactRelation::Consumed,
                                now,
                            )?;
                        }
                    }

                    tx.execute(
                        "UPDATE main.conversations
                         SET provider_instance_id = ?1, revision = ?2, updated_at_ms = ?3
                         WHERE conversation_id = ?4",
                        params![
                            resolved_instance.provider_instance_id,
                            new_revision,
                            now,
                            conversation_id
                        ],
                    )?;

                    tx.execute(
                        "INSERT INTO main.work_requests (
                             request_id, command_id, conversation_id, source_kind,
                             provider_instance_id, model, effort, options_json,
                             target_repos_json, anchors_json, prompt, wake_depth,
                             status, created_at_ms, updated_at_ms, command_fingerprint
                         ) VALUES (?1, ?2, ?3, 'user', ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0, 'queued', ?11, ?11, ?12)",
                        params![
                            request_id,
                            command_id,
                            conversation_id,
                            resolved_instance.provider_instance_id,
                            resolved_model,
                            resolved_effort,
                            options_json,
                            target_repos_json,
                            anchors_json,
                            prompt,
                            now, fingerprint
                        ],
                    )?;

                    let mut evts = Vec::new();
                    if let Some((session_id, title, _, _)) = new_session {
                        evts.push(append_stream_event(
                            tx,
                            &format!("workspace:{ws_id}"),
                            "session_created",
                            &json!({ "session_id": session_id, "title": title, "conversation_id": conversation_id }),
                        )?);
                    }
                    let previous_pi_id = pinned_pi_id.trim();
                    if !previous_pi_id.is_empty()
                        && previous_pi_id != resolved_instance.provider_instance_id
                    {
                        let old_label = profile
                            .provider_instances
                            .iter()
                            .find(|pi| pi.provider_instance_id == previous_pi_id)
                            .map(|pi| pi.display_name.as_str())
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or(previous_pi_id);
                        let new_label = if resolved_instance.display_name.trim().is_empty() {
                            resolved_instance.provider_instance_id.as_str()
                        } else {
                            resolved_instance.display_name.as_str()
                        };
                        let switch_item_id = format!("item-{}", Uuid::new_v4());
                        let switch_seq: i64 = tx.query_row(
                            "SELECT COALESCE(MAX(item_seq), 0) + 1
                             FROM timeline_items
                             WHERE conversation_id = ?1",
                            params![conversation_id],
                            |row| row.get(0),
                        )?;
                        tx.execute(
                            "INSERT INTO main.timeline_items (
                                 item_id, conversation_id, item_seq, role, kind, content,
                                 anchors_json, attempt_id, metadata_json, created_at_ms
                             ) VALUES (?1, ?2, ?3, 'system', 'provider_switched', ?4, '[]', NULL, ?5, ?6)",
                            params![
                                switch_item_id,
                                conversation_id,
                                switch_seq,
                                format!("Switched provider from {old_label} to {new_label}"),
                                json!({
                                    "from_provider_instance_id": previous_pi_id,
                                    "to_provider_instance_id": resolved_instance.provider_instance_id,
                                })
                                .to_string(),
                                now
                            ],
                        )?;
                        evts.push(append_stream_event(
                            tx,
                            &format!("conversation:{conversation_id}"),
                            "timeline_item_added",
                            &json!({
                                "conversation_id": conversation_id,
                                "item_id": switch_item_id,
                                "item_seq": switch_seq,
                                "role": "system",
                                "kind": "provider_switched",
                            }),
                        )?);
                    }

                    let next_item_seq: i64 = tx.query_row(
                        "SELECT COALESCE(MAX(item_seq), 0) + 1
                         FROM timeline_items
                         WHERE conversation_id = ?1",
                        params![conversation_id],
                        |row| row.get(0),
                    )?;

                    tx.execute(
                        "INSERT INTO main.timeline_items (
                             item_id, conversation_id, item_seq, role, kind, content,
                             anchors_json, attempt_id, metadata_json, created_at_ms
                         ) VALUES (?1, ?2, ?3, 'user', 'message', ?4, ?5, NULL, ?6, ?7)",
                        params![
                            user_item_id,
                            conversation_id,
                            next_item_seq,
                            prompt,
                            anchors_json,
                            json!({ "request_id": request_id }).to_string(),
                            now
                        ],
                    )?;

                    evts.push(append_stream_event(
                        tx,
                        &format!("conversation:{conversation_id}"),
                        "timeline_item_added",
                        &json!({
                            "conversation_id": conversation_id,
                            "item_id": user_item_id,
                            "item_seq": next_item_seq,
                            "role": "user",
                            "kind": "message",
                        }),
                    )?);
                    evts.push(append_stream_event(
                        tx,
                        &format!("conversation:{conversation_id}"),
                        "work_enqueued",
                        &json!({
                            "conversation_id": conversation_id,
                            "request_id": request_id,
                            "status": "queued",
                            "target_repos": normalized_target_repos,
                            "revision": new_revision,
                        }),
                    )?);

                    if let Some(checkout) = &continuation {
                        checkout.publish(tx)?;
                    }
                    Ok((
                        (request_id, user_item_id, new_revision),
                        evts,
                    ))
                },
                |(_, evts)| {
                    for evt in evts {
                        self.events.publish_workspace(&ws_id, evt.clone());
                    }
                    Ok(())
                },
            )?;

        if let Some(checkout) = &mut continuation {
            checkout.commit();
        }
        staged_attachments.commit();

        for source_kind in ["wake_limit_reached", "child_blocker"] {
            let _ =
                self.inbox
                    .resolve_conversation_source_kind(&ws_id, &conversation_id, source_kind);
        }

        Ok(Enqueued {
            db: ws_db,
            request_id,
            user_item_id: Some(user_item_id),
            revision: conversation_revision,
            deduplicated: false,
        })
    }

    pub async fn cancel_attempt(
        self: &Arc<Self>,
        req: CancelAttemptRequest,
    ) -> Result<CancelAttemptResponse, HostError> {
        self.worker(move |host| host.cancel_attempt_blocking(req))
            .await
    }

    fn cancel_attempt_blocking(
        self: &Arc<Self>,
        req: CancelAttemptRequest,
    ) -> Result<CancelAttemptResponse, HostError> {
        let attempt_id = require_text(&req.attempt_id, "attempt_id is required")?.to_owned();
        let ws_id = req.workspace_id.trim().to_owned();

        let ws_db = self.workspaces.conversation_db(&ws_id)?;

        let pre_tx_pid = self
            .active_attempts
            .lock()
            .expect("active_attempts lock")
            .get(&attempt_id)
            .and_then(|rt| rt.process_info());

        #[cfg(any(test, feature = "dev-seed"))]
        if let Some(hook) = self.test_hooks().and_then(|h| h.before_cancel_tx.clone()) {
            hook(&attempt_id);
        }

        let ((attempt, conversation_id_opt, should_signal, deduplicated), _) = ws_db
            .with_tx_post_commit(
                |tx| {
                    let row: Option<(String, String, Option<i64>, Option<i64>)> = tx
                        .query_row(
                            "SELECT a.status, wr.conversation_id, a.process_pid, a.process_start_ms
                             FROM attempts a
                             JOIN work_requests wr ON wr.request_id = a.request_id
                             WHERE a.attempt_id = ?1",
                            params![attempt_id],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                        )
                        .optional()?;
                    let Some((status, conversation_id, db_pid, db_start_ms)) = row else {
                        return Err(HostError::NotFound(format!(
                            "attempt '{attempt_id}' was not found"
                        )));
                    };

                    match status.as_str() {
                        "dispatching" | "running" | "background_running" | "waiting_for_input" => {
                            let pid = db_pid.or_else(|| pre_tx_pid.map(|(p, _)| p as i64));
                            let start_ms = db_start_ms.or_else(|| pre_tx_pid.map(|(_, s)| s));
                            tx.execute(
                                "UPDATE main.attempts
                                 SET status = 'cancelling',
                                     process_pid = COALESCE(process_pid, ?1),
                                     process_start_ms = COALESCE(process_start_ms, ?2)
                                 WHERE attempt_id = ?3",
                                params![pid, start_ms, attempt_id],
                            )?;
                            let evt = append_stream_event(
                                tx,
                                &format!("conversation:{conversation_id}"),
                                "attempt_cancelling",
                                &json!({
                                    "conversation_id": conversation_id,
                                    "attempt_id": attempt_id,
                                    "process_pid": pid.unwrap_or(0),
                                    "process_start_ms": start_ms.unwrap_or(0),
                                }),
                            )?;

                            let att = load_attempt_record(tx, &attempt_id)?;
                            Ok(((att, Some(conversation_id), true, false), Some(evt)))
                        }
                        "cancelling" | "cancelled" => {
                            let att = load_attempt_record(tx, &attempt_id)?;
                            Ok((
                                (att, Some(conversation_id), status == "cancelling", false),
                                None,
                            ))
                        }
                        other => Err(HostError::FailedPrecondition(format!(
                            "attempt '{attempt_id}' is already in terminal state '{other}'"
                        ))),
                    }
                },
                |(_, evt)| {
                    if let Some(evt) = evt {
                        self.events.publish_workspace(&ws_id, evt.clone());
                    }
                    Ok(())
                },
            )?;

        // Signal cancel and immediately fence MCP (recording the attempt ID in `fenced_attempts`
        // even if token registration has not happened yet) so a cancelling attempt can never mint
        // a fresh MCP token or start new host MCP mutations while shutting down.
        if should_signal {
            let live_runtime = self
                .active_attempts
                .lock()
                .expect("active_attempts lock")
                .get(&attempt_id)
                .cloned();
            if let Some(rt) = &live_runtime {
                rt.request_cancel();
            }
            if let Some(conv_id) = conversation_id_opt.as_deref() {
                self.mcp
                    .fence_attempt_immediate(conv_id, &attempt_id, false);
            }
            if let Some(rt) = live_runtime {
                self.ensure_cancel_watchdog(rt);
            }
        }

        Ok(CancelAttemptResponse {
            attempt: Some(attempt),
            deduplicated,
        })
    }

    pub async fn retry_attempt(
        self: &Arc<Self>,
        req: RetryAttemptRequest,
    ) -> Result<RetryAttemptResponse, HostError> {
        let host = self.clone();
        tokio::spawn(async move {
            let (ws_db, ws_id, conversation_id, request_id) =
                host.worker(move |host| host.persist_retry(req)).await?;
            let admitted = host
                .try_admit_conversation(&ws_id, &conversation_id)
                .await?;
            let attempt = admitted.filter(|a| a.request_id == request_id);
            let work_request = host
                .worker(move |_| {
                    ws_db.with_conn(|conn| load_work_request_record(conn, &request_id))
                })
                .await?;
            Ok(RetryAttemptResponse {
                work_request: Some(work_request),
                attempt,
                deduplicated: false,
            })
        })
        .await
        .map_err(|err| HostError::Internal(anyhow::anyhow!("retry worker: {err}")))?
    }

    fn persist_retry(
        &self,
        req: RetryAttemptRequest,
    ) -> Result<(Arc<WorkspaceDb>, String, String, String), HostError> {
        let request_id = require_text(&req.request_id, "request_id is required")?.to_owned();
        let ws_id = req.workspace_id.trim().to_owned();

        let ws_db = self.workspaces.conversation_db(&ws_id)?;

        let ((conversation_id, _prior_max_attempt_no, retried_delegation_id, _deduplicated), _) =
            ws_db.with_tx_post_commit(
                |tx| {

                    let row: Option<(String, String, Option<String>)> = tx
                        .query_row(
                            "SELECT wr.conversation_id, wr.status, c.session_id
                             FROM work_requests wr
                             JOIN conversations c ON c.conversation_id = wr.conversation_id
                             WHERE wr.request_id = ?1",
                            params![request_id],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .optional()?;
                    let Some((conversation_id, status, session_id)) = row else {
                        return Err(HostError::NotFound(format!(
                            "work request '{request_id}' was not found"
                        )));
                    };

                    match status.as_str() {
                        "failed" | "cancelled" | "interrupted" => {}
                        "completed" => {
                            // A delegated child that called `report_blocker` and then ended its
                            // turn normally leaves `work_requests.status = 'completed'` while
                            // `delegations.status = 'blocked'`. Allow retrying that exact request
                            // so the developer can reactivate the delegation and clear its blocker.
                            let has_blocked_delegation: Option<i64> = tx
                                .query_row(
                                    "SELECT 1 FROM delegations
                                     WHERE child_request_id = ?1 AND status = 'blocked'
                                     LIMIT 1",
                                    params![request_id],
                                    |r| r.get(0),
                                )
                                .optional()?;
                            if has_blocked_delegation.is_none() {
                                return Err(HostError::FailedPrecondition(format!(
                                    "work request '{request_id}' in status 'completed' cannot be retried"
                                )));
                            }
                        }
                        "uncertain" => {
                            return Err(HostError::FailedPrecondition(format!(
                                "work request '{request_id}' is uncertain; call ResolveUncertainAttempt before retrying"
                            )));
                        }
                        other => {
                            return Err(HostError::FailedPrecondition(format!(
                                "work request '{request_id}' in status '{other}' cannot be retried"
                            )));
                        }
                    }

                    if let Some(tid) = session_id.as_deref() {
                        let phase: Option<String> = tx
                            .query_row(
                                "SELECT cleanup_phase FROM sessions WHERE session_id = ?1",
                                params![tid],
                                |r| r.get(0),
                            )
                            .optional()?;
                        if phase.as_deref() != Some("active") {
                            return Err(HostError::FailedPrecondition(format!(
                                "cannot retry work request while session '{tid}' cleanup_phase is '{}'",
                                phase.as_deref().unwrap_or("missing")
                            )));
                        }
                    }

                    let active_attempt: Option<String> = tx
                        .query_row(
                            "SELECT attempt_id FROM attempts
                             WHERE request_id = ?1
                               AND status IN ('dispatching', 'running', 'background_running', 'waiting_for_input', 'cancelling', 'uncertain')
                             LIMIT 1",
                            params![request_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if let Some(att_id) = active_attempt {
                        return Err(HostError::FailedPrecondition(format!(
                            "work request '{request_id}' still has active or uncertain attempt '{att_id}'"
                        )));
                    }

                    let prior_max_attempt_no: i64 = tx.query_row("SELECT COALESCE(MAX(attempt_no),0) FROM attempts WHERE request_id=?1",params![request_id],|r|r.get(0))?;
                    let now = now_ms();
                    tx.execute(
                        "UPDATE main.work_requests
                         SET status = 'queued', updated_at_ms = ?1
                         WHERE request_id = ?2",
                        params![now, request_id],
                    )?;

                    // Look up any linked delegation before updating so manual retries suppress
                    // stale batch auto-wakes and resolve old
                    // blocker/failure Inbox notices.
                    let linked_del: Option<(String, String, String, String)> = tx
                        .query_row(
                            "SELECT delegation_id, session_id, parent_conversation_id, batch_id
                             FROM delegations
                             WHERE child_request_id = ?1
                               AND status IN ('failed', 'cancelled', 'blocked')
                             LIMIT 1",
                            params![request_id],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                        )
                        .optional()?;

                    let mut evts = Vec::new();
                    let retried_delegation_id = if let Some((del_id, del_session_id, parent_conv_id, batch_id)) = linked_del {
                        tx.execute(
                            "UPDATE main.delegations
                             SET status = 'active', settled_at_ms = NULL, wake_parent = 0
                             WHERE delegation_id = ?1",
                            params![del_id],
                        )?;
                        tx.execute(
                            "UPDATE main.delegations
                             SET wake_parent = 0
                             WHERE session_id = ?1 AND batch_id = ?2",
                            params![del_session_id, batch_id],
                        )?;
                        evts.push(append_stream_event(
                            tx,
                            &format!("conversation:{parent_conv_id}"),
                            "delegation_retried",
                            &json!({
                                "delegation_id": del_id,
                                "session_id": del_session_id,
                                "batch_id": batch_id,
                                "child_conversation_id": conversation_id,
                                "child_request_id": request_id,
                            }),
                        )?);
                        Some(del_id)
                    } else {
                        None
                    };

                    evts.push(append_stream_event(
                        tx,
                        &format!("conversation:{conversation_id}"),
                        "work_request_retried",
                        &json!({
                            "conversation_id": conversation_id,
                            "request_id": request_id,
                            "prior_max_attempt_no": prior_max_attempt_no,
                        }),
                    )?);

                    Ok((
                        (
                            conversation_id,
                            prior_max_attempt_no,
                            retried_delegation_id,
                            false,
                        ),
                        evts,
                    ))
                },
                |(_, evts)| {
                    for evt in evts {
                        self.events.publish_workspace(&ws_id, evt.clone());
                    }
                    Ok(())
                },
            )?;

        if let Some(del_id) = retried_delegation_id {
            let _ = self
                .inbox
                .resolve_live_source(&ws_id, "delegation_blocker", &del_id);
            let _ = self
                .inbox
                .resolve_live_source(&ws_id, "delegation_failed", &del_id);
        }

        Ok((ws_db, ws_id, conversation_id, request_id))
    }

    pub async fn resolve_uncertain_attempt(
        self: &Arc<Self>,
        req: ResolveUncertainAttemptRequest,
    ) -> Result<ResolveUncertainAttemptResponse, HostError> {
        let attempt_id = require_text(&req.attempt_id, "attempt_id is required")?.to_owned();
        let ws_id = req.workspace_id.trim().to_owned();

        let target_status = parse_uncertain_resolution(&req.resolution)?;
        let note = req.note.trim().to_owned();

        let ws = ws_id.clone();
        let id = attempt_id.clone();
        let (ws_db, info) = self
            .worker(move |host| {
                let db = host.workspaces.conversation_db(&ws)?;
                let info = db.with_conn(|conn| load_attempt_execution_meta(conn, &id))?;
                Ok((db, info))
            })
            .await?;
        if info.status != "uncertain" {
            return Err(HostError::FailedPrecondition(format!(
                "attempt '{attempt_id}' is in status '{}', not 'uncertain'",
                info.status
            )));
        }

        // Gate live-host resolution on in-process dispatch/runtime ownership: if a runtime is
        // still registered in `active_attempts` (e.g., dispatch has started, handle installation
        // is still pending, or the provider has not yet emitted a terminal stop), signal
        // force_kill and require stop confirmation before releasing repository write locks.
        let live_rt = self
            .active_attempts
            .lock()
            .expect("active_attempts lock")
            .get(&attempt_id)
            .cloned();
        let mut live_pid_from_rt: Option<(u32, i64)> = None;
        if let Some(rt) = live_rt {
            let kill = rt.clone();
            self.worker(move |_| {
                kill.request_force_kill();
                Ok(())
            })
            .await?;
            #[cfg(any(test, feature = "dev-seed"))]
            let hook_resolve_wait = self
                .test_hooks()
                .and_then(|hooks| hooks.resolve_wait_ms)
                .filter(|&v| v > 0);
            #[cfg(not(any(test, feature = "dev-seed")))]
            let hook_resolve_wait: Option<u64> = None;

            let wait_ms = hook_resolve_wait
                .or_else(|| {
                    std::env::var("DEVCROFT_RESOLVE_WAIT_MS")
                        .ok()
                        .and_then(|v| v.parse::<u64>().ok())
                        .filter(|&v| v > 0)
                })
                .unwrap_or(500);
            if !rt
                .wait_provider_stopped(Duration::from_millis(wait_ms))
                .await
            {
                return Err(HostError::FailedPrecondition(format!(
                    "in-process provider for uncertain attempt '{attempt_id}' is still active or completing dispatch; wait for stop confirmation before releasing write locks"
                )));
            }
            live_pid_from_rt = rt.process_info();
        }

        // Re-check persisted PID if `info.process_pid` was empty (the live dispatcher may have
        // persisted it while stopping) and confirm any external OS process group is dead before
        // releasing repository write locks.
        let (effective_pid, effective_start_ms) =
            if let Some(pid) = info.process_pid.and_then(persisted_attempt_pid) {
                (Some(pid), info.process_start_ms)
            } else {
                let db = ws_db.clone();
                let id = attempt_id.clone();
                let refreshed = self
                    .worker(move |_| {
                        db.with_conn(|conn| {
                            conn.query_row(
                        "SELECT process_pid, process_start_ms FROM attempts WHERE attempt_id = ?1",
                        params![id],
                        |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, Option<i64>>(1)?)),
                    )
                    .optional()
                    .map_err(Into::into)
                        })
                    })
                    .await?;
                if let Some((Some(raw), start_ms)) = refreshed
                    && let Some(pid) = persisted_attempt_pid(raw)
                {
                    (Some(pid), start_ms)
                } else if let Some((pid, start_ms)) = live_pid_from_rt {
                    (Some(pid), Some(start_ms))
                } else {
                    (None, None)
                }
            };

        if let Some(pid) = effective_pid {
            let start_ms = effective_start_ms;
            let still_alive = tokio::task::spawn_blocking(move || {
                if !is_attempt_process_still_alive(pid, start_ms) {
                    return false;
                }
                let _ = terminate_process_group(pid, Duration::from_secs(2));
                is_attempt_process_still_alive(pid, start_ms)
            })
            .await
            .map_err(|err| HostError::Internal(anyhow::anyhow!("process check worker: {err}")))?;
            if still_alive {
                return Err(HostError::FailedPrecondition(format!(
                    "process {pid} for uncertain attempt '{attempt_id}' is still alive; stop it before releasing write locks"
                )));
            }
        }

        let drain_timeout = mcp_drain_timeout();
        if !self
            .mcp
            .fence_and_drain_attempt(&info.conversation_id, &attempt_id, false, drain_timeout)
            .await
        {
            return Err(HostError::FailedPrecondition(format!(
                "in-flight MCP handler for uncertain attempt '{attempt_id}' is still running; wait for it to drain before releasing write locks"
            )));
        }

        let ws_dir = ws_db.workspace_dir().to_path_buf();
        let checkout_locks = Arc::clone(&self.checkout_io_locks);
        let ws_db_bg = Arc::clone(&ws_db);
        let events_bg = Arc::clone(&self.events);
        let ws_id_bg = ws_id.clone();
        let attempt_id_bg = attempt_id.clone();
        let note_bg = note.clone();
        let session_id_opt = info.session_id.clone();
        let conversation_id = info.conversation_id.clone();
        let request_id = info.request_id.clone();
        let provider_instance_id = info.provider_instance_id.clone();
        let cwd = info.cwd.clone();

        let orchestrator = Arc::clone(self);
        let ws_id_session = ws_id.clone();
        let session_id_post = info.session_id.clone();
        let conv_id_post = info.conversation_id.clone();

        // Execute the commit + post-commit cleanup/rescheduling inside a host-owned session so
        // dropping the caller's RPC future never strands scratch cleanup, Inbox resolution, or
        // queued follow-ups after locks are released.
        let handle = tokio::spawn(async move {
            let inbox = orchestrator.inbox.clone();
            let (attempt_record, released_repos) =
                tokio::task::spawn_blocking(move || -> Result<_, HostError> {
                    let locked_repo_ids = settlement::settlement_repo_ids(&ws_db_bg, &attempt_id_bg)?;
                    let lock_session_id = session_id_opt.as_deref().unwrap_or("");
                    let (attempt, released_repos, expired_rr_ids, notices) = checkout_locks.with_repo_io_locks(&ws_id_bg, lock_session_id, &locked_repo_ids, || {
                        let baselines = ws_db_bg.list_attempt_checkpoints(&attempt_id_bg)?;
                        let mut checkpoint_results = Vec::with_capacity(baselines.len());
                        let mut resolved_checkpoints = Vec::new();
                        let mut checkpoint_notes = Vec::new();
                        for cp in &baselines {
                            let repo_path = ws_dir.join(&cp.canonical_rel_path);
                            match finalize_checkpoint_on_disk(
                                &repo_path,
                                &attempt_id_bg,
                                &cp.before_oid,
                                &cp.before_head_oid,
                            ) {
                                Ok(outcome) => {
                                    if let Some(stats) = settlement::checkpoint_stats(&repo_path, cp, &outcome) {
                                        resolved_checkpoints.push(stats);
                                    }
                                    checkpoint_results.push((cp.clone(), Some(outcome)));
                                }
                                Err(err) => {
                                    checkpoint_notes.push(format!(
                                        "checkpoint reconcile skipped for '{}': {err:#}",
                                        cp.canonical_rel_path
                                    ));
                                    checkpoint_results.push((cp.clone(), None));
                                }
                            }
                        }

                        // For `session_review` uncertain attempts, delete the disposable snapshot
                        // directory BEFORE committing SQLite resolution so a subsequent review
                        // turn cannot race and have its freshly materialized snapshot deleted.
                        let review_snapshot_rel: Option<String> = ws_db_bg
                            .with_conn(|conn| {
                                conn.query_row(
                                    "SELECT snapshot_rel_path FROM conversations
                                     WHERE conversation_id = ?1 AND kind = 'session_review'",
                                    params![conversation_id],
                                    |r| r.get(0),
                                )
                                .optional()
                                .map(Option::flatten)
                                .map_err(HostError::from)
                            })?;
                        if let Some(rel) = review_snapshot_rel
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            remove_review_snapshot_dir(&ws_dir, rel)
                                .map_err(HostError::Internal)?;
                        }

                        let mut refs_to_delete: Vec<(PathBuf, String)> = Vec::new();
                        let ((attempt, released_repos, expired_rr_ids, notices), _) =
                            ws_db_bg.with_tx_post_commit(
                                |tx| {

                                    let cur_status: Option<String> = tx
                                        .query_row(
                                            "SELECT status FROM attempts WHERE attempt_id = ?1",
                                            params![attempt_id_bg],
                                            |r| r.get(0),
                                        )
                                        .optional()?;
                                    if cur_status.as_deref() != Some("uncertain") {
                                        return Err(HostError::FailedPrecondition(format!(
                                            "attempt '{}' is in status '{}', not 'uncertain'",
                                            attempt_id_bg,
                                            cur_status.as_deref().unwrap_or("missing")
                                        )));
                                    }

                                    for (cp, outcome) in &checkpoint_results {
                                        match outcome {
                                            Some(FinalizedCheckpoint::Changed {
                                                after_ref,
                                                after_oid,
                                                head_oid,
                                            }) => {
                                                tx.execute(
                                                    "UPDATE main.attempt_checkpoints
                                                     SET after_ref = ?1, after_oid = ?2, head_oid = ?3
                                                     WHERE attempt_id = ?4 AND workspace_repo_id = ?5",
                                                    params![
                                                        after_ref,
                                                        after_oid,
                                                        head_oid,
                                                        attempt_id_bg,
                                                        cp.workspace_repo_id
                                                    ],
                                                )?;
                                            }
                                            Some(FinalizedCheckpoint::Unchanged) => {
                                                tx.execute(
                                                    "DELETE FROM main.attempt_checkpoints
                                                     WHERE attempt_id = ?1 AND workspace_repo_id = ?2",
                                                    params![attempt_id_bg, cp.workspace_repo_id],
                                                )?;
                                                refs_to_delete.push((
                                                    ws_dir.join(&cp.canonical_rel_path),
                                                    cp.before_ref.clone(),
                                                ));
                                            }
                                            None => {}
                                        }
                                    }

                                    let now = now_ms();
                                    let expired_rr_ids = expire_pending_runtime_requests_in_tx(
                                        tx,
                                        &attempt_id_bg,
                                        "expired",
                                        now,
                                    )?;

                                    let mut released_stmt = tx.prepare(
                                        "SELECT wr.repo_name
                                         FROM session_repos tr
                                         JOIN checkout_repos wr ON wr.workspace_repo_id = tr.workspace_repo_id
                                         WHERE tr.write_lock_attempt_id = ?1
                                         ORDER BY wr.repo_name ASC",
                                    )?;
                                    let released_repos: Vec<String> = released_stmt
                                        .query_map(params![attempt_id_bg], |r| r.get(0))?
                                        .collect::<Result<Vec<_>, _>>()?;
                                    drop(released_stmt);

                                    tx.execute(
                                        "UPDATE main.session_repos
                                         SET write_lock_attempt_id = NULL, updated_at_ms = ?1
                                         WHERE write_lock_attempt_id = ?2",
                                        params![now, attempt_id_bg],
                                    )?;

                                    let mut summary_parts = Vec::new();
                                    if !note_bg.is_empty() {
                                        summary_parts.push(note_bg.clone());
                                    }
                                    if !checkpoint_notes.is_empty() {
                                        summary_parts.push(checkpoint_notes.join("; "));
                                    }
                                    let summary = if summary_parts.is_empty() {
                                        format!("Resolved uncertain attempt as {target_status}")
                                    } else {
                                        summary_parts.join(" | ")
                                    };

                                    tx.execute(
                                        "UPDATE main.attempts
                                         SET status = ?1,
                                             summary = CASE WHEN summary = '' THEN ?2 ELSE summary || ' | ' || ?2 END,
                                             completed_at_ms = COALESCE(completed_at_ms, ?3)
                                         WHERE attempt_id = ?4",
                                        params![target_status, summary, now, attempt_id_bg],
                                    )?;
                                    tx.execute(
                                        "UPDATE main.work_requests
                                         SET status = ?1, updated_at_ms = ?2
                                         WHERE request_id = ?3 AND status != 'completed'",
                                        params![target_status, now, request_id],
                                    )?;

                                    clear_native_session_in_tx(
                                        tx,
                                        &conversation_id,
                                        &provider_instance_id,
                                        &cwd,
                                    )?;

                                    let mut evts = Vec::new();
                                    let resolved_outcome = match target_status {
                                        "completed" => SettlementOutcome::Completed {
                                            final_text: summary.clone(),
                                            progress: String::new(),
                                            steps: Vec::new(),
                                        },
                                        "cancelled" => SettlementOutcome::Cancelled {
                                            partial_text: String::new(),
                                        },
                                        "failed" => SettlementOutcome::Failed {
                                            message: summary.clone(),
                                            partial_text: String::new(),
                                        },
                                        _ => SettlementOutcome::Interrupted {
                                            message: summary.clone(),
                                        },
                                    };
                                    let notices = settle_delegation_in_tx(
                                        tx,
                                        &ws_id_bg,
                                        session_id_opt.as_deref(),
                                        &conversation_id,
                                        &request_id,
                                        &attempt_id_bg,
                                        &resolved_outcome,
                                        &resolved_checkpoints,
                                        now,
                                        false,
                                        &mut evts,
                                    )?;
                                    evts.push(append_stream_event(
                                        tx,
                                        &format!("conversation:{conversation_id}"),
                                        "attempt_uncertain_resolved",
                                        &json!({
                                            "conversation_id": conversation_id,
                                            "request_id": request_id,
                                            "attempt_id": attempt_id_bg,
                                            "status": target_status,
                                            "released_repos": released_repos,
                                        }),
                                    )?);
                                    if !released_repos.is_empty() {
                                        evts.push(append_stream_event(
                                            tx,
                                            &format!("workspace:{ws_id_bg}"),
                                            "session_repo_locks_changed",
                                            &json!({
                                                "session_id": session_id_opt,
                                                "attempt_id": attempt_id_bg,
                                                "released_repos": released_repos,
                                            }),
                                        )?);
                                    }

                                    let att = load_attempt_record(tx, &attempt_id_bg)?;
                                    Ok(((att, released_repos, expired_rr_ids, notices), evts))
                                },
                                |(_, evts)| {
                                    for evt in evts {
                                        events_bg.publish_workspace(&ws_id_bg, evt.clone());
                                    }
                                    Ok(())
                                },
                            )?;

                        for (repo_path, before_ref) in refs_to_delete {
                            let _ = delete_checkpoint_ref(&repo_path, &before_ref);
                        }

                        Ok::<_, HostError>((attempt, released_repos, expired_rr_ids, notices))
                    })?;
                    for notice in notices {
                        notice.deliver(&inbox);
                    }
                    let _ = inbox.resolve_live_source(&ws_id_bg, "uncertain_attempt", &attempt_id_bg);
                    for rr_id in expired_rr_ids {
                        let _ = inbox.resolve_live_source(&ws_id_bg, "runtime_request", &rr_id);
                    }
                    Ok((attempt, released_repos))
                })
                .await
                .map_err(|err| HostError::Internal(anyhow::anyhow!("resolve uncertain worker: {err}")))??;

            if let Some(tid) = session_id_post.as_deref() {
                orchestrator.schedule_session(&ws_id_session, tid).await;
            } else {
                let _ = orchestrator
                    .try_admit_conversation(&ws_id_session, &conv_id_post)
                    .await;
            }

            Ok::<_, HostError>(ResolveUncertainAttemptResponse {
                attempt: Some(attempt_record),
                released_repos,
                deduplicated: false,
            })
        });

        handle.await.map_err(|err| {
            HostError::Internal(anyhow::anyhow!("resolve uncertain session: {err}"))
        })?
    }

    pub async fn answer_request(
        self: &Arc<Self>,
        req: AnswerRequestRequest,
    ) -> Result<AnswerRequestResponse, HostError> {
        self.worker(move |host| host.answer_request_blocking(req))
            .await
    }

    fn answer_request_blocking(
        self: &Arc<Self>,
        req: AnswerRequestRequest,
    ) -> Result<AnswerRequestResponse, HostError> {
        let runtime_request_id =
            require_text(&req.runtime_request_id, "runtime_request_id is required")?.to_owned();
        let ws_id = req.workspace_id.trim().to_owned();

        let decision = req.decision.trim().to_owned();
        let answer_json = validate_json_value_or_empty(&req.answer_json, "answer_json")?;
        if decision.is_empty() && answer_json == "{}" {
            return Err(HostError::InvalidArgument(
                "either decision or answer_json is required".to_owned(),
            ));
        }

        let ws_db = self.workspaces.conversation_db(&ws_id)?;

        let (attempt_id, native_request_id) = ws_db.with_conn(|conn| {
            conn.query_row(
                "SELECT attempt_id, native_request_id FROM runtime_requests WHERE runtime_request_id = ?1",
                params![runtime_request_id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?
            .ok_or_else(|| {
                HostError::NotFound(format!("runtime_request '{runtime_request_id}' was not found"))
            })
        })?;

        let runtime = self
            .active_attempts
            .lock()
            .expect("active_attempts lock")
            .get(&attempt_id)
            .cloned()
            .ok_or_else(|| {
                HostError::FailedPrecondition(format!(
                    "attempt '{attempt_id}' is no longer live; cannot deliver answer"
                ))
            })?;

        let ((record, deduplicated), _) = ws_db.with_tx_post_commit(
            |tx| {
                let row: Option<(String, String, String)> = tx
                    .query_row(
                        "SELECT rr.status, rr.conversation_id, a.status
                         FROM runtime_requests rr
                         JOIN attempts a ON a.attempt_id = rr.attempt_id
                         WHERE rr.runtime_request_id = ?1",
                        params![runtime_request_id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let Some((rr_status, conversation_id, att_status)) = row else {
                    return Err(HostError::NotFound(format!(
                        "runtime_request '{runtime_request_id}' was not found"
                    )));
                };
                if rr_status != "pending" {
                    return Err(HostError::FailedPrecondition(format!(
                        "runtime_request '{runtime_request_id}' is already '{rr_status}'"
                    )));
                }
                if !matches!(
                    att_status.as_str(),
                    "dispatching" | "running" | "waiting_for_input"
                ) {
                    return Err(HostError::FailedPrecondition(format!(
                        "attempt '{attempt_id}' in status '{att_status}' cannot accept answers"
                    )));
                }

                let now = now_ms();
                tx.execute(
                    "UPDATE main.runtime_requests
                     SET status = 'answered', decision = ?1, answer_json = ?2, resolved_at_ms = ?3
                     WHERE runtime_request_id = ?4",
                    params![decision, answer_json, now, runtime_request_id],
                )?;

                let remaining_pending: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM runtime_requests
                     WHERE attempt_id = ?1 AND status = 'pending'",
                    params![attempt_id],
                    |r| r.get(0),
                )?;
                if remaining_pending == 0 && att_status == "waiting_for_input" {
                    tx.execute(
                        "UPDATE main.attempts SET status = 'running' WHERE attempt_id = ?1",
                        params![attempt_id],
                    )?;
                }

                let mut evts = Vec::new();
                evts.push(append_stream_event(
                    tx,
                    &format!("conversation:{conversation_id}"),
                    "runtime_request_answered",
                    &json!({
                        "conversation_id": conversation_id,
                        "attempt_id": attempt_id,
                        "runtime_request_id": runtime_request_id,
                        "decision": decision,
                    }),
                )?);

                let rec = load_runtime_request_record(tx, &runtime_request_id)?;
                // All SQL has succeeded. Enqueue the answer on the provider's control
                // channel before committing, so a closed channel rolls back the transition.
                runtime.answer_request(&native_request_id, &decision, &answer_json)?;
                Ok(((rec, false), evts))
            },
            |(_, evts)| {
                for evt in evts {
                    self.events.publish_workspace(&ws_id, evt.clone());
                }
                Ok(())
            },
        )?;

        if !deduplicated {
            let _ = self
                .inbox
                .resolve_live_source(&ws_id, "runtime_request", &runtime_request_id);
        }

        Ok(AnswerRequestResponse {
            request: Some(record),
            deduplicated,
        })
    }
}
