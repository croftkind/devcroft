use super::*;

/// Finalizes or prunes checkpoints under `checkout_io_locks` and commits checkpoint updates,
/// assistant timeline item, attempt/work_request outcomes, and lock release in ONE SQLite tx.
#[allow(clippy::too_many_arguments)]
pub(super) fn finalize_and_commit_attempt_settlement(
    ws_db: &WorkspaceDb,
    ws_dir: &Path,
    ws_id: &str,
    session_id: Option<&str>,
    conversation_id: &str,
    request_id: &str,
    attempt_id: &str,
    provider_instance_id: &str,
    cwd: &str,
    outcome: &SettlementOutcome,
    checkout_locks: &CheckoutIoLocks,
    events: &EventBus,
) -> Result<SettledResult, HostError> {
    let locked_repo_ids: Vec<String> = ws_db.with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT workspace_repo_id FROM session_repos WHERE write_lock_attempt_id = ?1
             UNION
             SELECT workspace_repo_id FROM attempt_checkpoints WHERE attempt_id = ?1",
        )?;
        let rows = stmt
            .query_map(params![attempt_id], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    })?;

    let lock_session_id = session_id.unwrap_or("");
    checkout_locks.with_repo_io_locks(ws_id, lock_session_id, &locked_repo_ids, || {
        let baselines = ws_db.list_attempt_checkpoints(attempt_id)?;
        let mut finalized: Vec<(AttemptCheckpointRow, FinalizedCheckpoint)> =
            Vec::with_capacity(baselines.len());
        let mut changed_stats: Vec<CheckpointStatSummary> = Vec::new();
        for cp in baselines {
            let repo_path = ws_dir.join(&cp.canonical_rel_path);
            let res = finalize_checkpoint_on_disk(
                &repo_path,
                attempt_id,
                &cp.before_oid,
                &cp.before_head_oid,
            )
            .map_err(HostError::Internal)?;
            if let FinalizedCheckpoint::Changed {
                after_oid,
                head_oid,
                ..
            } = &res
            {
                let (lines_added, lines_deleted) =
                    compute_repo_numstat_commits(&repo_path, &cp.before_oid, after_oid)
                        .unwrap_or((0, 0));
                changed_stats.push(CheckpointStatSummary {
                    workspace_repo_id: cp.workspace_repo_id.clone(),
                    before_oid: cp.before_oid.clone(),
                    after_oid: after_oid.clone(),
                    head_oid: head_oid.clone(),
                    lines_added,
                    lines_deleted,
                });
            }
            finalized.push((cp, res));
        }

        let review_meta: Option<(Option<String>, Option<String>, String, String)> =
            ws_db.with_conn(|conn| {
                conn.query_row(
                    "SELECT snapshot_rel_path, parent_conversation_id, title, pinned_refs_json
                     FROM conversations
                     WHERE conversation_id = ?1 AND kind = 'session_review'",
                    params![conversation_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()
                .map_err(HostError::from)
            })?;

        // For `session_review`, delete the disposable snapshot working directory BEFORE committing
        // SQLite settlement (while this attempt is still active in SQLite) so a queued follow-up
        // review turn can never race and have its freshly re-materialized snapshot deleted.
        // Review Git refs (`refs/devcroft/reviews/<conv_id>/*`) are intentionally retained until
        // session archive/delete.
        if let Some((Some(snap_rel), _, _, _)) = &review_meta
            && !snap_rel.trim().is_empty()
        {
            remove_review_snapshot_dir(ws_dir, snap_rel).map_err(HostError::Internal)?;
        }

        let mut refs_to_delete: Vec<(PathBuf, String)> = Vec::new();
        let ((expired_rr_ids, inbox_upserts), _) = ws_db.with_tx_post_commit(
            |tx| {
                let mut changed_repo_ids = Vec::new();
                for (cp, res) in &finalized {
                    match res {
                        FinalizedCheckpoint::Changed {
                            after_ref,
                            after_oid,
                            head_oid,
                        } => {
                            tx.execute(
                                "UPDATE main.attempt_checkpoints
                                 SET after_ref = ?1, after_oid = ?2, head_oid = ?3
                                 WHERE attempt_id = ?4 AND workspace_repo_id = ?5",
                                params![
                                    after_ref,
                                    after_oid,
                                    head_oid,
                                    attempt_id,
                                    cp.workspace_repo_id
                                ],
                            )?;
                            changed_repo_ids.push(cp.workspace_repo_id.clone());
                        }
                        FinalizedCheckpoint::Unchanged => {
                            tx.execute(
                                "DELETE FROM main.attempt_checkpoints
                                 WHERE attempt_id = ?1 AND workspace_repo_id = ?2",
                                params![attempt_id, cp.workspace_repo_id],
                            )?;
                            refs_to_delete
                                .push((ws_dir.join(&cp.canonical_rel_path), cp.before_ref.clone()));
                        }
                    }
                }

                let now = now_ms();
                let rr_final_status = if matches!(outcome, SettlementOutcome::Cancelled { .. }) {
                    "cancelled"
                } else {
                    "expired"
                };
                let expired_rr_ids =
                    expire_pending_runtime_requests_in_tx(tx, attempt_id, rr_final_status, now)?;

                let mut evts = Vec::new();

                let (assistant_text, summary_text, error_text) = match outcome {
                    SettlementOutcome::Completed { final_text, .. } => (
                        Some(final_text.as_str()),
                        truncate_summary(final_text),
                        String::new(),
                    ),
                    SettlementOutcome::Failed {
                        message,
                        partial_text,
                    } => (
                        non_empty(partial_text.trim()),
                        String::new(),
                        message.clone(),
                    ),
                    SettlementOutcome::Cancelled { partial_text } => (
                        non_empty(partial_text.trim()),
                        "Cancelled".to_owned(),
                        String::new(),
                    ),
                    SettlementOutcome::Interrupted { message } => {
                        (None, String::new(), message.clone())
                    }
                };

                let (already_completed, proactive, compacting): (bool, bool, bool) = tx.query_row(
                    "SELECT status='completed', source_kind='provider_proactive', trim(prompt)='/compact'
                     FROM work_requests WHERE request_id=?1",
                    [request_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )?;
                let mut latest_item_seq: Option<i64> = None;
                if !already_completed && let Some(text) = assistant_text
                    && (!text.trim().is_empty() || outcome.is_clean_completion())
                {
                    let next_seq: i64 = tx.query_row(
                        "SELECT COALESCE(MAX(item_seq), 0) + 1
                         FROM timeline_items
                         WHERE conversation_id = ?1",
                        params![conversation_id],
                        |r| r.get(0),
                    )?;
                    let item_id = format!("item-{}", Uuid::new_v4());
                    let mut metadata = json!({
                        "request_id": request_id,
                        "status": outcome.status_str(),
                        "progress": outcome.progress(),
                    });
                    if !outcome.steps().is_empty() {
                        metadata["steps"] = json!(outcome.steps());
                    }
                    if !changed_stats.is_empty() {
                        let total_added: i64 =
                            changed_stats.iter().map(|s| i64::from(s.lines_added)).sum();
                        let total_deleted: i64 =
                            changed_stats.iter().map(|s| i64::from(s.lines_deleted)).sum();
                        let mut repo_names = Vec::new();
                        for stat in &changed_stats {
                            let name: String = tx
                                .query_row(
                                    "SELECT repo_name FROM checkout_repos WHERE workspace_repo_id = ?1",
                                    params![stat.workspace_repo_id],
                                    |r| r.get(0),
                                )
                                .optional()?
                                .unwrap_or_else(|| stat.workspace_repo_id.clone());
                            repo_names.push(name);
                        }
                        metadata["checkpoints"] = json!({
                            "total_added": total_added,
                            "total_deleted": total_deleted,
                            "repos": repo_names,
                        });
                    }
                    tx.execute(
                        "INSERT INTO main.timeline_items (
                             item_id, conversation_id, item_seq, role, kind, content,
                             anchors_json, attempt_id, metadata_json, created_at_ms
                         ) VALUES (?1, ?2, ?3, 'assistant', 'message', ?4, '[]', ?5, ?6, ?7)",
                        params![
                            item_id,
                            conversation_id,
                            next_seq,
                            text,
                            attempt_id,
                            metadata.to_string(),
                            now
                        ],
                    )?;
                    tx.execute(
                        "UPDATE main.conversations
                         SET revision = revision + 1, updated_at_ms = ?1
                         WHERE conversation_id = ?2",
                        params![now, conversation_id],
                    )?;
                    latest_item_seq = Some(next_seq);
                    evts.push(append_stream_event(
                        tx,
                        &format!("conversation:{conversation_id}"),
                        "timeline_item_added",
                        &json!({
                            "conversation_id": conversation_id,
                            "item_id": item_id,
                            "item_seq": next_seq,
                            "role": "assistant",
                            "kind": "message",
                            "attempt_id": attempt_id,
                        }),
                    )?);
                }

                if outcome.is_clean_completion() {
                    let coverage_seq = match latest_item_seq {
                        Some(seq) => seq,
                        None => tx.query_row(
                            "SELECT COALESCE(MAX(ti.item_seq), 0)
                             FROM timeline_items ti
                             LEFT JOIN work_requests wr
                               ON ((ti.role = 'user' AND ti.kind = 'message') OR ti.kind = 'child_completion_wake')
                              AND wr.request_id = json_extract(ti.metadata_json, '$.request_id')
                             WHERE ti.conversation_id = ?1
                               AND COALESCE(wr.status, '') != 'queued'",
                            params![conversation_id],
                            |r| r.get(0),
                        )?,
                    };
                    if coverage_seq > 0 {
                        // Compaction never delivers new child results to the provider.
                        // Keep the coverage gap so the next turn receives the handoff.
                        tx.execute(
                            "UPDATE main.native_sessions
                             SET coverage_item_seq = CASE WHEN ?6 AND EXISTS (
                                 SELECT 1 FROM timeline_items ti WHERE ti.conversation_id = ?3
                                   AND ti.item_seq > native_sessions.coverage_item_seq
                                   AND ti.role = 'system' AND ti.kind IN ('child_completed','child_failed','child_cancelled')
                             ) THEN coverage_item_seq ELSE ?1 END, updated_at_ms = ?2
                             WHERE conversation_id = ?3
                               AND provider_instance_id = ?4
                               AND cwd = ?5",
                            params![
                                coverage_seq,
                                now,
                                conversation_id,
                                provider_instance_id,
                                cwd,
                                compacting
                            ],
                        )?;
                    }
                } else {
                    clear_native_session_in_tx(tx, conversation_id, provider_instance_id, cwd)?;
                }

                let mut released_stmt = tx.prepare(
                    "SELECT wr.repo_name
                     FROM session_repos tr
                     JOIN checkout_repos wr ON wr.workspace_repo_id = tr.workspace_repo_id
                     WHERE tr.write_lock_attempt_id = ?1
                     ORDER BY wr.repo_name ASC",
                )?;
                let released_repos: Vec<String> = released_stmt
                    .query_map(params![attempt_id], |r| r.get(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                drop(released_stmt);

                tx.execute(
                    "UPDATE main.session_repos
                     SET write_lock_attempt_id = NULL, updated_at_ms = ?1
                     WHERE write_lock_attempt_id = ?2",
                    params![now, attempt_id],
                )?;

                tx.execute(
                    "UPDATE main.attempts
                     SET status = ?1, summary = ?2, error_message = ?3, completed_at_ms = ?4
                     WHERE attempt_id = ?5",
                    params![
                        outcome.status_str(),
                        summary_text,
                        error_text,
                        now,
                        attempt_id
                    ],
                )?;

                tx.execute(
                    "UPDATE main.work_requests
                     SET status = ?1, updated_at_ms = ?2
                     WHERE request_id = ?3 AND status != 'completed'",
                    params![outcome.status_str(), now, request_id],
                )?;

                let mut inbox_upserts = settle_delegation_in_tx(
                    tx,
                    ws_id,
                    session_id,
                    conversation_id,
                    request_id,
                    attempt_id,
                    outcome,
                    &changed_stats,
                    now,
                    true,
                    &mut evts,
                )?;
                // The parent reports successful auto-waking children to the user.
                if outcome.is_clean_completion() && !already_completed && !tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM delegations WHERE child_request_id=?1 AND wake_parent=1 AND status='completed')",
                    [request_id], |row| row.get::<_,bool>(0),
                )? {
                    inbox_upserts.push(PendingInboxUpsert {
                        workspace_id: ws_id.to_owned(),
                        session_id: session_id.unwrap_or_default().to_owned(),
                        conversation_id: conversation_id.to_owned(),
                        source_kind: COMPLETION_SOURCE,
                        source_id: attempt_id.to_owned(),
                        severity: "info",
                        title: if proactive{crate::inbox::BACKGROUND_TITLE}else{COMPLETION_TITLE}.to_owned(),
                        body: summary_text.clone(),
                    });
                }

                if let Some((_, Some(parent_conv_id), review_title, pinned_refs_json)) = &review_meta
                {
                    let manifest =
                        parse_pinned_review_manifest(pinned_refs_json).unwrap_or_default();
                    let pin_badges: Vec<String> = manifest
                        .values()
                        .filter(|e| e.targeted || e.modified)
                        .map(|e| format!("{} @ {}", e.repo_name, short_oid(&e.pinned_oid)))
                        .collect();
                    let badge_text = if pin_badges.is_empty() {
                        "snapshot".to_owned()
                    } else {
                        pin_badges.join(" · ")
                    };
                    let label = if review_title.trim().is_empty() {
                        conversation_id
                    } else {
                        review_title.as_str()
                    };
                    match outcome {
                        SettlementOutcome::Completed { final_text, .. } => {
                            let summary = truncate_summary(final_text);
                            let content = if summary.is_empty() {
                                format!("Review '{label}' ({badge_text}) completed.")
                            } else {
                                format!("Review '{label}' ({badge_text}) completed: {summary}")
                            };
                            evts.push(append_system_timeline_item_in_tx(
                                tx,
                                parent_conv_id,
                                "review_completed",
                                &content,
                                None,
                                &json!({
                                    "review_conversation_id": conversation_id,
                                    "review_request_id": request_id,
                                    "review_attempt_id": attempt_id,
                                    "title": review_title,
                                    "pinned_refs": manifest,
                                    "summary": summary,
                                }),
                                now,
                            )?);
                            evts.push(append_stream_event(
                                tx,
                                &format!("conversation:{parent_conv_id}"),
                                "review_completed",
                                &json!({
                                    "session_id": session_id,
                                    "review_conversation_id": conversation_id,
                                    "review_request_id": request_id,
                                    "review_attempt_id": attempt_id,
                                    "summary": summary,
                                }),
                            )?);
                            evts.push(append_stream_event(
                                tx,
                                &format!("workspace:{ws_id}"),
                                "review_completed",
                                &json!({
                                    "session_id": session_id,
                                    "review_conversation_id": conversation_id,
                                    "review_request_id": request_id,
                                    "review_attempt_id": attempt_id,
                                }),
                            )?);
                        }
                        SettlementOutcome::Failed { message, .. } => {
                            let err_summary = truncate_summary(message);
                            let content = format!(
                                "Review '{label}' ({badge_text}) failed: {err_summary}"
                            );
                            evts.push(append_system_timeline_item_in_tx(
                                tx,
                                parent_conv_id,
                                "review_failed",
                                &content,
                                None,
                                &json!({
                                    "review_conversation_id": conversation_id,
                                    "review_request_id": request_id,
                                    "review_attempt_id": attempt_id,
                                    "title": review_title,
                                    "pinned_refs": manifest,
                                    "error_message": message,
                                }),
                                now,
                            )?);
                            evts.push(append_stream_event(
                                tx,
                                &format!("conversation:{parent_conv_id}"),
                                "review_failed",
                                &json!({
                                    "session_id": session_id,
                                    "review_conversation_id": conversation_id,
                                    "review_request_id": request_id,
                                    "review_attempt_id": attempt_id,
                                    "error_message": message,
                                }),
                            )?);
                        }
                        SettlementOutcome::Cancelled { .. }
                        | SettlementOutcome::Interrupted { .. } => {}
                    }
                }

                evts.push(append_stream_event(
                    tx,
                    &format!("conversation:{conversation_id}"),
                    "attempt_settled",
                    &json!({
                        "conversation_id": conversation_id,
                        "request_id": request_id,
                        "attempt_id": attempt_id,
                        "status": outcome.status_str(),
                        "released_repos": released_repos,
                        "changed_repo_ids": changed_repo_ids,
                        "error_message": error_text,
                    }),
                )?);
                if !released_repos.is_empty() {
                    evts.push(append_stream_event(
                        tx,
                        &format!("workspace:{ws_id}"),
                        "session_repo_locks_changed",
                        &json!({
                            "session_id": session_id,
                            "attempt_id": attempt_id,
                            "released_repos": released_repos,
                        }),
                    )?);
                }

                Ok(((expired_rr_ids, inbox_upserts), evts))
            },
            |(_, evts)| {
                for evt in evts {
                    events.publish_workspace(ws_id, evt.clone());
                }
                Ok(())
            },
        )?;

        for (repo_path, before_ref) in refs_to_delete {
            let _ = delete_checkpoint_ref(&repo_path, &before_ref);
        }

        Ok(SettledResult {
            expired_runtime_request_ids: expired_rr_ids,
            inbox_upserts,
        })
    })
}

impl Orchestrator {
    pub(super) async fn settle_confirmed_attempt(
        self: &Arc<Self>,
        dispatch: &PreparedDispatch,
        outcome: SettlementOutcome,
    ) {
        let Ok(ws_db) = self.workspaces.conversation_db(&dispatch.workspace_id) else {
            self.mcp.fence_attempt_immediate(
                &dispatch.conversation_id,
                &dispatch.attempt_id,
                outcome.is_clean_completion(),
            );
            return;
        };

        // Fence this attempt's MCP token immediately and drain all in-flight MCP handlers BEFORE
        // committing settlement, releasing repo locks, or admitting a subsequent attempt.
        let drained = self
            .mcp
            .fence_and_drain_attempt(
                &dispatch.conversation_id,
                &dispatch.attempt_id,
                outcome.is_clean_completion(),
                mcp_drain_timeout(),
            )
            .await;
        if !drained {
            let _ = self.mark_attempt_uncertain_db(
                &ws_db,
                &dispatch.workspace_id,
                dispatch.session_id.as_deref(),
                &dispatch.conversation_id,
                &dispatch.request_id,
                &dispatch.attempt_id,
                &dispatch.provider_instance_id,
                &dispatch.cwd.to_string_lossy(),
                None,
                "in-flight MCP handler did not drain before settlement timeout",
            );
            return;
        }

        let ws_dir = ws_db.workspace_dir().to_path_buf();
        let ws_id = dispatch.workspace_id.clone();
        let session_id = dispatch.session_id.clone();
        let conv_id = dispatch.conversation_id.clone();
        let req_id = dispatch.request_id.clone();
        let att_id = dispatch.attempt_id.clone();
        let pi_id = dispatch.provider_instance_id.clone();
        let cwd_str = dispatch.cwd.to_string_lossy().into_owned();
        let checkout_locks = Arc::clone(&self.checkout_io_locks);
        let events = Arc::clone(&self.events);
        let ws_db_bg = Arc::clone(&ws_db);

        let completed = outcome.is_clean_completion();
        let settle_res = tokio::task::spawn_blocking(move || {
            finalize_and_commit_attempt_settlement(
                &ws_db_bg,
                &ws_dir,
                &ws_id,
                session_id.as_deref(),
                &conv_id,
                &req_id,
                &att_id,
                &pi_id,
                &cwd_str,
                &outcome,
                &checkout_locks,
                &events,
            )
        })
        .await;

        match settle_res {
            Ok(Ok(settled)) => {
                if completed {
                    self.schedule_idle_compaction(dispatch, Arc::clone(&ws_db));
                }
                // Clean up scratch dir strictly AFTER confirmed stop + settlement commit.
                for rr_id in settled.expired_runtime_request_ids {
                    let _ = self.inbox.resolve_live_source(
                        &dispatch.workspace_id,
                        "runtime_request",
                        &rr_id,
                    );
                }
                for notice in settled.inbox_upserts {
                    let _ = self.inbox.upsert_live_item(
                        &notice.workspace_id,
                        &notice.session_id,
                        &notice.conversation_id,
                        &notice.source_kind,
                        &notice.source_id,
                        &notice.severity,
                        &notice.title,
                        &notice.body,
                    );
                }
                if let Some(tid) = dispatch.session_id.clone() {
                    let orch = Arc::clone(self);
                    let ws_id_sched = dispatch.workspace_id.clone();
                    tokio::spawn(async move {
                        orch.schedule_session(&ws_id_sched, &tid).await;
                    });
                } else {
                    let orch = Arc::clone(self);
                    let ws_id_sched = dispatch.workspace_id.clone();
                    let conv_id_sched = dispatch.conversation_id.clone();
                    tokio::spawn(async move {
                        let _ = orch
                            .try_admit_conversation(&ws_id_sched, &conv_id_sched)
                            .await;
                    });
                }
            }
            Ok(Err(err)) => {
                // Checkpoint finalization or settlement failed -> retain write locks as `uncertain`!
                let _ = self.mark_attempt_uncertain_db(
                    &ws_db,
                    &dispatch.workspace_id,
                    dispatch.session_id.as_deref(),
                    &dispatch.conversation_id,
                    &dispatch.request_id,
                    &dispatch.attempt_id,
                    &dispatch.provider_instance_id,
                    &dispatch.cwd.to_string_lossy(),
                    None,
                    &format!("checkpoint finalization failed: {err}"),
                );
            }
            Err(join_err) => {
                let _ = self.mark_attempt_uncertain_db(
                    &ws_db,
                    &dispatch.workspace_id,
                    dispatch.session_id.as_deref(),
                    &dispatch.conversation_id,
                    &dispatch.request_id,
                    &dispatch.attempt_id,
                    &dispatch.provider_instance_id,
                    &dispatch.cwd.to_string_lossy(),
                    None,
                    &format!("settlement worker failed: {join_err}"),
                );
            }
        }
    }
}
