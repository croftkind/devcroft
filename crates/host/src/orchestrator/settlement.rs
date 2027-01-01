use super::*;

fn settlement_repo_ids(ws_db: &WorkspaceDb, attempt_id: &str) -> Result<Vec<String>, HostError> {
    ws_db.with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT workspace_repo_id FROM session_repos WHERE write_lock_attempt_id = ?1
             UNION
             SELECT workspace_repo_id FROM attempt_checkpoints WHERE attempt_id = ?1",
        )?;
        let rows = stmt
            .query_map(params![attempt_id], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    })
}

fn checkpoint_stats(
    path: &Path,
    cp: &AttemptCheckpointRow,
    finalized: &FinalizedCheckpoint,
) -> Option<CheckpointStatSummary> {
    let FinalizedCheckpoint::Changed {
        after_oid,
        head_oid,
        ..
    } = finalized
    else {
        return None;
    };
    let (lines_added, lines_deleted) =
        compute_repo_numstat_commits(path, &cp.before_oid, after_oid).unwrap_or((0, 0));
    Some(CheckpointStatSummary {
        workspace_repo_id: cp.workspace_repo_id.clone(),
        before_oid: cp.before_oid.clone(),
        after_oid: after_oid.clone(),
        head_oid: head_oid.clone(),
        lines_added,
        lines_deleted,
    })
}

struct ReviewMeta {
    snapshot: Option<String>,
    parent: Option<String>,
    title: String,
    pinned_refs: String,
}

pub(super) enum SettlementMode {
    Confirmed,
    ResolveUncertain,
}

pub(super) struct PreparedSettlement {
    finalized: Vec<(AttemptCheckpointRow, FinalizedCheckpoint)>,
    pub(super) changed_stats: Vec<CheckpointStatSummary>,
    pub(super) checkpoint_notes: Vec<String>,
    review: Option<ReviewMeta>,
}

impl PreparedSettlement {
    /// Run under the checkout locks, before opening the write transaction.
    fn prepare(
        ws_db: &WorkspaceDb,
        attempt_id: &str,
        conversation_id: &str,
        mode: SettlementMode,
    ) -> Result<Self, HostError> {
        let ws_dir = ws_db.workspace_dir();
        let mut checkpoint_notes = Vec::new();
        let baselines = ws_db.list_attempt_checkpoints(attempt_id)?;
        let mut finalized: Vec<(AttemptCheckpointRow, FinalizedCheckpoint)> =
            Vec::with_capacity(baselines.len());
        let mut changed_stats: Vec<CheckpointStatSummary> = Vec::new();
        for cp in baselines {
            let repo_path = ws_dir.join(&cp.canonical_rel_path);
            let res = match finalize_checkpoint_on_disk(
                &repo_path,
                attempt_id,
                &cp.before_oid,
                &cp.before_head_oid,
            ) {
                Ok(res) => res,
                Err(err) => match mode {
                    SettlementMode::Confirmed => return Err(HostError::Internal(err)),
                    SettlementMode::ResolveUncertain => {
                        checkpoint_notes.push(format!(
                            "checkpoint reconcile skipped for '{}': {err:#}",
                            cp.canonical_rel_path
                        ));
                        continue;
                    }
                },
            };
            if let Some(stats) = checkpoint_stats(&repo_path, &cp, &res) {
                changed_stats.push(stats);
            }
            finalized.push((cp, res));
        }

        let review = ws_db.with_conn(|conn| {
            conn.query_row(
                "SELECT snapshot_rel_path, parent_conversation_id, title, pinned_refs_json
                 FROM conversations
                 WHERE conversation_id = ?1 AND kind = 'session_review'",
                params![conversation_id],
                |r| {
                    Ok(ReviewMeta {
                        snapshot: r.get(0)?,
                        parent: r.get(1)?,
                        title: r.get(2)?,
                        pinned_refs: r.get(3)?,
                    })
                },
            )
            .optional()
            .map_err(HostError::from)
        })?;

        // For `session_review`, delete the disposable snapshot working directory BEFORE committing
        // SQLite settlement (while this attempt is still active in SQLite) so a queued follow-up
        // review turn can never race and have its freshly re-materialized snapshot deleted.
        // Review Git refs (`refs/devcroft/reviews/<conv_id>/*`) are intentionally retained until
        // session archive/delete.
        if let Some(snap_rel) = review
            .as_ref()
            .and_then(|r| r.snapshot.as_deref())
            .filter(|path| !path.trim().is_empty())
        {
            remove_review_snapshot_dir(ws_dir, snap_rel).map_err(HostError::Internal)?;
        }
        Ok(Self {
            finalized,
            changed_stats,
            checkpoint_notes,
            review,
        })
    }

    pub(super) fn write_checkpoints(
        &self,
        tx: &Connection,
        attempt_id: &str,
    ) -> Result<(), HostError> {
        for (cp, res) in &self.finalized {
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
                }
                FinalizedCheckpoint::Unchanged => {
                    tx.execute(
                        "DELETE FROM main.attempt_checkpoints
                         WHERE attempt_id = ?1 AND workspace_repo_id = ?2",
                        params![attempt_id, cp.workspace_repo_id],
                    )?;
                }
            }
        }

        Ok(())
    }

    fn prune_after_commit(self, ws_dir: &Path) {
        for (cp, result) in self.finalized {
            if matches!(result, FinalizedCheckpoint::Unchanged) {
                let _ = delete_checkpoint_ref(&ws_dir.join(cp.canonical_rel_path), &cp.before_ref);
            }
        }
    }
}

pub(super) fn release_repos_in_tx(
    tx: &Connection,
    attempt_id: &str,
    now: i64,
) -> Result<Vec<String>, HostError> {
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

    Ok(released_repos)
}

struct Settlement<'a> {
    session_id: Option<&'a str>,
    conversation_id: &'a str,
    request_id: &'a str,
    attempt_id: &'a str,
    provider_instance_id: &'a str,
    cwd: &'a str,
    outcome: &'a SettlementOutcome,
}

impl Orchestrator {
    fn finalize_and_commit_attempt_settlement(
        &self,
        ws_db: &WorkspaceDb,
        settlement: Settlement<'_>,
    ) -> Result<SettledResult, HostError> {
        self.with_prepared_settlement(
            ws_db,
            settlement.session_id,
            settlement.attempt_id,
            settlement.conversation_id,
            SettlementMode::Confirmed,
            |tx, prepared| settlement.commit(tx, ws_db.workspace_id(), prepared),
        )
    }

    // Keep the same repository locks through disk preparation, commit, and ref cleanup.
    pub(super) fn with_prepared_settlement<T>(
        &self,
        ws_db: &WorkspaceDb,
        session_id: Option<&str>,
        attempt_id: &str,
        conversation_id: &str,
        mode: SettlementMode,
        commit: impl FnOnce(
            &rusqlite::Transaction<'_>,
            &PreparedSettlement,
        ) -> Result<(T, Vec<EventEnvelope>), HostError>,
    ) -> Result<T, HostError> {
        let ws_id = ws_db.workspace_id();
        let locked = settlement_repo_ids(ws_db, attempt_id)?;
        self.checkout_io_locks
            .with_repo_io_locks(ws_id, session_id.unwrap_or(""), &locked, || {
                let prepared =
                    PreparedSettlement::prepare(ws_db, attempt_id, conversation_id, mode)?;
                let (result, _) = ws_db.with_tx_post_commit(
                    |tx| commit(tx, &prepared),
                    |(_, evts)| {
                        for evt in evts {
                            self.events.publish_workspace(ws_id, evt.clone());
                        }
                        Ok(())
                    },
                )?;
                prepared.prune_after_commit(ws_db.workspace_dir());
                Ok(result)
            })
    }

    pub(super) fn settle_recovered_attempt(
        &self,
        ws_db: &WorkspaceDb,
        row: &InFlightAttemptRow,
        outcome: &SettlementOutcome,
    ) -> Result<SettledResult, HostError> {
        self.finalize_and_commit_attempt_settlement(
            ws_db,
            Settlement {
                session_id: row.session_id.as_deref(),
                conversation_id: &row.conversation_id,
                request_id: &row.request_id,
                attempt_id: &row.attempt_id,
                provider_instance_id: &row.provider_instance_id,
                cwd: &row.cwd,
                outcome,
            },
        )
    }
}

impl Settlement<'_> {
    fn commit(
        &self,
        tx: &rusqlite::Transaction<'_>,
        ws_id: &str,
        prepared: &PreparedSettlement,
    ) -> Result<(SettledResult, Vec<EventEnvelope>), HostError> {
        let Self {
            session_id,
            conversation_id,
            request_id,
            attempt_id,
            outcome,
            ..
        } = *self;
        prepared.write_checkpoints(tx, attempt_id)?;
        let changed_repo_ids: Vec<_> = prepared
            .changed_stats
            .iter()
            .map(|stat| &stat.workspace_repo_id)
            .collect();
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
            SettlementOutcome::Completed { final_text, .. } => {
                let clean = trace::redact_image(final_text.clone());
                let summary = truncate_summary(&clean);
                (Some(clean), summary, String::new())
            }
            SettlementOutcome::Failed {
                message,
                partial_text,
            } => {
                let clean_partial = trace::redact_image(partial_text.clone());
                let clean_msg = trace::redact_image(message.clone());
                (
                    non_empty(clean_partial.trim()).map(str::to_owned),
                    String::new(),
                    clean_msg,
                )
            }
            SettlementOutcome::Cancelled { partial_text } => {
                let clean_partial = trace::redact_image(partial_text.clone());
                (
                    non_empty(clean_partial.trim()).map(str::to_owned),
                    "Cancelled".to_owned(),
                    String::new(),
                )
            }
            SettlementOutcome::Interrupted { message } => {
                (None, String::new(), trace::redact_image(message.clone()))
            }
        };

        let (already_completed, proactive, compacting): (bool, bool, bool) = tx.query_row(
            "SELECT status='completed', source_kind='provider_proactive', trim(prompt)='/compact'
             FROM work_requests WHERE request_id=?1",
            [request_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;

        self.record_response(
            tx,
            assistant_text.as_deref().filter(|_| !already_completed),
            compacting,
            &prepared.changed_stats,
            now,
            &mut evts,
        )?;
        let released_repos = release_repos_in_tx(tx, attempt_id, now)?;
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
            &prepared.changed_stats,
            now,
            true,
            &mut evts,
        )?;
        // The parent reports successful auto-waking children to the user.
        if outcome.is_clean_completion()
            && !already_completed
            && !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM delegations WHERE child_request_id=?1
                 AND wake_parent=1 AND status='completed')",
                [request_id],
                |row| row.get::<_, bool>(0),
            )?
        {
            inbox_upserts.push(PendingInboxUpsert {
                workspace_id: ws_id.to_owned(),
                session_id: session_id.unwrap_or_default().to_owned(),
                conversation_id: conversation_id.to_owned(),
                source_kind: COMPLETION_SOURCE,
                source_id: attempt_id.to_owned(),
                severity: "info",
                title: if proactive {
                    crate::inbox::BACKGROUND_TITLE
                } else {
                    COMPLETION_TITLE
                }
                .to_owned(),
                body: summary_text.clone(),
            });
        }

        if let Some(review) = &prepared.review {
            self.report_review(tx, ws_id, review, now, &mut evts)?;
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

        Ok((
            SettledResult {
                expired_runtime_request_ids: expired_rr_ids,
                inbox_upserts,
            },
            evts,
        ))
    }

    fn record_response(
        &self,
        tx: &rusqlite::Transaction<'_>,
        assistant_text: Option<&str>,
        compacting: bool,
        changed_stats: &[CheckpointStatSummary],
        now: i64,
        evts: &mut Vec<EventEnvelope>,
    ) -> Result<(), HostError> {
        let Self {
            conversation_id,
            request_id,
            attempt_id,
            provider_instance_id,
            cwd,
            outcome,
            ..
        } = *self;
        let mut latest_item_seq: Option<i64> = None;
        if let Some(text) = assistant_text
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
                metadata["observed_exit_codes"] = json!(true);
            }
            if !changed_stats.is_empty() {
                let total_added: i64 = changed_stats.iter().map(|s| i64::from(s.lines_added)).sum();
                let total_deleted: i64 = changed_stats
                    .iter()
                    .map(|s| i64::from(s.lines_deleted))
                    .sum();
                let mut repo_names = Vec::new();
                for stat in changed_stats {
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
                     SET observed_cache_ttl_ms = COALESCE((
                         SELECT json_extract(usage_json, '$.cacheTtlMs') FROM attempts
                         WHERE attempt_id = ?7 AND native_conversation_id = native_sessions.native_ref
                     ), observed_cache_ttl_ms),
                     coverage_item_seq = CASE WHEN ?6 AND EXISTS (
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
                        compacting,
                        attempt_id
                    ],
                )?;
            }
        } else {
            clear_native_session_in_tx(tx, conversation_id, provider_instance_id, cwd)?;
        }

        Ok(())
    }

    fn report_review(
        &self,
        tx: &rusqlite::Transaction<'_>,
        ws_id: &str,
        review: &ReviewMeta,
        now: i64,
        evts: &mut Vec<EventEnvelope>,
    ) -> Result<(), HostError> {
        let Self {
            conversation_id,
            request_id,
            attempt_id,
            session_id,
            outcome,
            ..
        } = *self;
        let ReviewMeta {
            parent: Some(parent_conv_id),
            title: review_title,
            pinned_refs: pinned_refs_json,
            ..
        } = review
        else {
            return Ok(());
        };
        let manifest = parse_pinned_review_manifest(pinned_refs_json).unwrap_or_default();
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
                evts.push(
                    append_system_timeline_item_in_tx(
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
                    )?
                    .event,
                );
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
                let content = format!("Review '{label}' ({badge_text}) failed: {err_summary}");
                evts.push(
                    append_system_timeline_item_in_tx(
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
                    )?
                    .event,
                );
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
            SettlementOutcome::Cancelled { .. } | SettlementOutcome::Interrupted { .. } => {}
        }

        Ok(())
    }
}

impl Orchestrator {
    pub(super) async fn settle_confirmed_attempt(
        self: &Arc<Self>,
        dispatch: &PreparedDispatch,
        outcome: SettlementOutcome,
    ) {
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
        let owner = self.clone();
        let turn = dispatch.clone();
        let result =
            tokio::task::spawn_blocking(move || owner.finish_settlement(&turn, outcome, drained))
                .await;
        if let Err(err) = result {
            let turn = dispatch.clone();
            let _ = self
                .worker(move |host| {
                    let db = host.workspaces.conversation_db(&turn.workspace_id)?;
                    host.mark_attempt_uncertain_db(
                        &db,
                        &turn.workspace_id,
                        turn.session_id.as_deref(),
                        &turn.conversation_id,
                        &turn.request_id,
                        &turn.attempt_id,
                        &turn.provider_instance_id,
                        &turn.cwd.to_string_lossy(),
                        None,
                        &format!("settlement worker failed: {err}"),
                    )
                })
                .await;
        }
    }

    fn finish_settlement(
        self: &Arc<Self>,
        dispatch: &PreparedDispatch,
        outcome: SettlementOutcome,
        drained: bool,
    ) {
        let Ok(ws_db) = self.workspaces.conversation_db(&dispatch.workspace_id) else {
            return;
        };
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

        let completed = outcome.is_clean_completion();

        match self.finalize_and_commit_attempt_settlement(
            &ws_db,
            Settlement {
                session_id: dispatch.session_id.as_deref(),
                conversation_id: &dispatch.conversation_id,
                request_id: &dispatch.request_id,
                attempt_id: &dispatch.attempt_id,
                provider_instance_id: &dispatch.provider_instance_id,
                cwd: &dispatch.cwd.to_string_lossy(),
                outcome: &outcome,
            },
        ) {
            Ok(settled) => {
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
                    notice.deliver(&self.inbox);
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
            Err(err) => {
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
        }
    }
}

#[test]
fn cache_lifetime_survives_read_only_turns_but_not_native_session_replacement() {
    let (_dir, mut db) = super::warm::tests::fixture();
    let tx = db.transaction().unwrap();
    let ttl = || {
        tx.query_row(
            "SELECT observed_cache_ttl_ms FROM native_sessions",
            [],
            |row| row.get::<_, Option<i64>>(0),
        )
        .unwrap()
    };
    let outcome = SettlementOutcome::completed("", "done".into());
    let settlement = Settlement {
        session_id: Some("s"),
        conversation_id: "c",
        request_id: "r",
        attempt_id: "a",
        provider_instance_id: "pi",
        cwd: "/tmp",
        outcome: &outcome,
    };
    let settle = |usage: &str| {
        tx.execute("UPDATE main.attempts SET usage_json=?1", [usage])
            .unwrap();
        settlement
            .record_response(&tx, Some("done"), false, &[], 30, &mut vec![])
            .unwrap();
    };
    settle(r#"{"cacheTtlMs":3600000}"#);
    assert_eq!(ttl(), Some(3_600_000));
    upsert_native_session_in_tx(&tx, "c", "pi", "/tmp", "native", "", "", 40).unwrap();
    settle(r#"{"turn":{"cachedReadTokens":80000}}"#);
    assert_eq!(ttl(), Some(3_600_000));
    settle(r#"{"cacheTtlMs":300000}"#);
    assert_eq!(ttl(), Some(300_000));
    upsert_native_session_in_tx(&tx, "c", "pi", "/tmp", "replacement", "", "", 50).unwrap();
    assert_eq!(ttl(), None);
}
