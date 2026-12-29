use super::*;

pub(super) fn query_in_flight_attempts(
    conn: &Connection,
) -> Result<Vec<InFlightAttemptRow>, HostError> {
    let mut stmt = conn.prepare(
        "SELECT a.attempt_id, a.request_id, a.status, a.cwd,
                a.process_pid, a.process_start_ms, a.launch_started_at_ms,
                a.acknowledged_at_ms, wr.conversation_id, c.session_id, wr.provider_instance_id,
                a.requires_session_close
         FROM attempts a
         JOIN work_requests wr ON wr.request_id = a.request_id
         JOIN conversations c ON c.conversation_id = wr.conversation_id
         WHERE a.status IN ('dispatching', 'running', 'background_running', 'waiting_for_input', 'cancelling')
         ORDER BY a.created_at_ms ASC, a.rowid ASC",
    )?;
    let rows = stmt
        .query_map([], |r| {
            Ok(InFlightAttemptRow {
                attempt_id: r.get(0)?,
                request_id: r.get(1)?,
                status: r.get(2)?,
                cwd: r.get(3)?,
                process_pid: r.get(4)?,
                process_start_ms: r.get(5)?,
                launch_started_at_ms: r.get(6)?,
                acknowledged_at_ms: r.get(7)?,
                conversation_id: r.get(8)?,
                session_id: r.get(9)?,
                provider_instance_id: r.get(10)?,
                requires_session_close: r.get(11)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

pub(super) fn load_attempt_execution_meta(
    conn: &Connection,
    attempt_id: &str,
) -> Result<InFlightAttemptRow, HostError> {
    conn.query_row(
        "SELECT a.attempt_id, a.request_id, a.status, a.cwd,
                a.process_pid, a.process_start_ms, a.launch_started_at_ms,
                a.acknowledged_at_ms, wr.conversation_id, c.session_id, wr.provider_instance_id,
                a.requires_session_close
         FROM attempts a
         JOIN work_requests wr ON wr.request_id = a.request_id
         JOIN conversations c ON c.conversation_id = wr.conversation_id
         WHERE a.attempt_id = ?1",
        params![attempt_id],
        |r| {
            Ok(InFlightAttemptRow {
                attempt_id: r.get(0)?,
                request_id: r.get(1)?,
                status: r.get(2)?,
                cwd: r.get(3)?,
                process_pid: r.get(4)?,
                process_start_ms: r.get(5)?,
                launch_started_at_ms: r.get(6)?,
                acknowledged_at_ms: r.get(7)?,
                conversation_id: r.get(8)?,
                session_id: r.get(9)?,
                provider_instance_id: r.get(10)?,
                requires_session_close: r.get(11)?,
            })
        },
    )
    .optional()?
    .ok_or_else(|| HostError::NotFound(format!("attempt '{attempt_id}' was not found")))
}

impl Orchestrator {
    /// Resumes admission for any persisted `queued` work requests across all readable workspaces
    /// after host startup recovery completes. Uncertain attempts and their retained repo write
    /// locks naturally remain admission barriers inside `admit_conversation_locked`.
    pub async fn schedule_queued_work_after_startup(self: &Arc<Self>) -> usize {
        let scan = match self.workspaces.list() {
            Ok(scan) => scan,
            Err(error) => {
                eprintln!("Startup queue scheduling failed to scan workspaces: {error}");
                return 0;
            }
        };
        let mut admitted = 0;
        for ws_db in scan.into_iter().chain([self.workspaces.general()]) {
            let ws_id = ws_db.workspace_id().to_owned();
            let conv_ids: Vec<String> = ws_db
                .with_conn(|conn| {
                    let mut stmt = conn.prepare(
                        "SELECT wr.conversation_id
                         FROM work_requests wr
                         JOIN conversations c ON c.conversation_id = wr.conversation_id
                         LEFT JOIN sessions t ON t.session_id = c.session_id
                         WHERE wr.status = 'queued'
                           AND (c.session_id IS NULL OR t.cleanup_phase = 'active')
                         GROUP BY wr.conversation_id
                         ORDER BY MIN(wr.created_at_ms) ASC, MIN(wr.rowid) ASC",
                    )?;
                    let ids = stmt
                        .query_map([], |r| r.get(0))?
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(ids)
                })
                .unwrap_or_default();

            for conv_id in conv_ids {
                match self.try_admit_conversation(&ws_id, &conv_id).await {
                    Ok(Some(_)) => admitted += 1,
                    Ok(None) => {}
                    Err(err) => {
                        eprintln!(
                            "Startup queue scheduling failed for conversation '{conv_id}' in workspace '{ws_id}': {err}"
                        );
                    }
                }
            }
        }

        admitted
    }

    /// Startup crash recovery across all readable workspaces:
    /// - `dispatching` with `process_pid IS NULL` and `acknowledged_at_ms IS NULL` (proven
    ///   unspawned) -> `interrupted`, baselines cleaned, locks released.
    /// - `dispatching` / `running` / `waiting_for_input` with `process_pid` confirmed dead AND
    ///   checkpoint reconciled -> `interrupted`, locks released.
    /// - `cancelling` with `process_pid` confirmed dead AND checkpoint reconciled -> `cancelled`,
    ///   locks released.
    /// - Alive/unreaped process, unknown PID after spawn began, session stop required, or
    ///   checkpoint reconciliation failure -> `uncertain`, locks retained until
    ///   `ResolveUncertainAttempt`.
    pub fn recover_attempts_on_startup(&self) -> Result<AttemptRecoverySummary, HostError> {
        // Live provider metadata is shared by readers, but expires with the daemon.
        self.host_db.with_tx(|tx| {
            tx.execute("DELETE FROM background_tasks", [])?;
            Ok(())
        })?;
        let scan = self.workspaces.list()?;
        let mut summary = AttemptRecoverySummary::default();
        for ws_db in scan.into_iter().chain([self.workspaces.general()]) {
            let ws_id = ws_db.workspace_id().to_owned();
            let active_rows = ws_db.with_conn(query_in_flight_attempts)?;

            for row in active_rows {
                match self.recover_single_attempt(&ws_db, &ws_id, &row) {
                    Ok(RecoveredState::Interrupted) => summary.interrupted += 1,
                    Ok(RecoveredState::Cancelled) => summary.cancelled += 1,
                    Ok(RecoveredState::Uncertain) => summary.uncertain += 1,
                    Err(error) => {
                        eprintln!(
                            "Attempt recovery fallback to uncertain for attempt '{}' in workspace '{}': {error}",
                            row.attempt_id, ws_id
                        );
                        let _ = self.mark_attempt_uncertain_db(
                            &ws_db,
                            &ws_id,
                            row.session_id.as_deref(),
                            &row.conversation_id,
                            &row.request_id,
                            &row.attempt_id,
                            &row.provider_instance_id,
                            &row.cwd,
                            row.process_pid,
                            &format!("startup recovery failed: {error}"),
                        );
                        summary.uncertain += 1;
                    }
                }
            }

            if ws_id.is_empty() {
                continue;
            }
            // Reconcile orphaned disposable review snapshot directories (and interrupted
            // `.snapshot-*` staging dirs) while keeping any snapshot dir owned by a still-active
            // or `uncertain` review attempt intact and preserving `refs/devcroft/reviews/*`.
            let active_snapshot_rel_paths: HashSet<String> = ws_db
                .with_conn(|conn| {
                    let mut stmt = conn.prepare(
                        "SELECT DISTINCT c.snapshot_rel_path
                         FROM conversations c
                         JOIN work_requests wr ON wr.conversation_id = c.conversation_id
                         JOIN attempts a ON a.request_id = wr.request_id
                         WHERE c.snapshot_rel_path IS NOT NULL
                           AND c.snapshot_rel_path != ''
                           AND a.status IN ('dispatching', 'running', 'background_running', 'waiting_for_input', 'cancelling', 'uncertain')",
                    )?;
                    let rows = stmt
                        .query_map([], |r| r.get::<_, String>(0))?
                        .collect::<Result<HashSet<_>, _>>()?;
                    Ok(rows)
                })
                .unwrap_or_default();
            match reconcile_orphaned_review_snapshots_in_workspace(
                ws_db.workspace_dir(),
                &active_snapshot_rel_paths,
            ) {
                Ok(removed) => summary.cleaned_review_snapshots += removed,
                Err(error) => {
                    eprintln!(
                        "Orphaned review snapshot reconciliation failed in workspace '{ws_id}': {error:#}"
                    );
                }
            }
        }

        Ok(summary)
    }

    pub(super) fn recover_single_attempt(
        &self,
        ws_db: &WorkspaceDb,
        ws_id: &str,
        row: &InFlightAttemptRow,
    ) -> Result<RecoveredState, HostError> {
        // Case 1: Proven unspawned (`dispatching`, launch boundary never entered, no PID, not acknowledged).
        if row.status == "dispatching"
            && row.launch_started_at_ms.is_none()
            && row.process_pid.is_none()
            && row.acknowledged_at_ms.is_none()
        {
            let outcome = SettlementOutcome::Interrupted {
                message: "host restarted before provider launch".to_owned(),
            };
            let settled = finalize_and_commit_attempt_settlement(
                ws_db,
                ws_db.workspace_dir(),
                ws_id,
                row.session_id.as_deref(),
                &row.conversation_id,
                &row.request_id,
                &row.attempt_id,
                &row.provider_instance_id,
                &row.cwd,
                &outcome,
                &self.checkout_io_locks,
                &self.events,
            )?;
            for rr_id in settled.expired_runtime_request_ids {
                let _ = self
                    .inbox
                    .resolve_live_source(ws_id, "runtime_request", &rr_id);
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
            return Ok(RecoveredState::Interrupted);
        }

        // Antigravity shell tools can run in a separate PTY group. The ACP
        // process may be gone even when its session stop was unconfirmed.
        if row.requires_session_close {
            self.mark_attempt_uncertain_db(
                ws_db,
                ws_id,
                row.session_id.as_deref(),
                &row.conversation_id,
                &row.request_id,
                &row.attempt_id,
                &row.provider_instance_id,
                &row.cwd,
                row.process_pid,
                "Host restarted during Antigravity execution. Verify that Antigravity and its shell tools have stopped before resolving the attempt.",
            )?;
            return Ok(RecoveredState::Uncertain);
        }

        // Case 2: Known PID -> verify process & process group are confirmed dead.
        if let Some(pid) = row.process_pid
            && let Some(pid_u32) = persisted_attempt_pid(pid)
        {
            if is_attempt_process_still_alive(pid_u32, row.process_start_ms) {
                self.mark_attempt_uncertain_db(
                    ws_db,
                    ws_id,
                    row.session_id.as_deref(),
                    &row.conversation_id,
                    &row.request_id,
                    &row.attempt_id,
                    &row.provider_instance_id,
                    &row.cwd,
                    Some(pid),
                    &format!(
                        "provider process {pid} was still alive after host restart; inspect and resolve to release locks"
                    ),
                )?;
                return Ok(RecoveredState::Uncertain);
            }

            // Confirmed dead: reconcile checkpoints and release locks cleanly.
            let was_cancelling = row.status == "cancelling";
            let outcome = if was_cancelling {
                SettlementOutcome::Cancelled {
                    partial_text: String::new(),
                }
            } else {
                SettlementOutcome::Interrupted {
                    message: "host restarted after provider process exited".to_owned(),
                }
            };
            match finalize_and_commit_attempt_settlement(
                ws_db,
                ws_db.workspace_dir(),
                ws_id,
                row.session_id.as_deref(),
                &row.conversation_id,
                &row.request_id,
                &row.attempt_id,
                &row.provider_instance_id,
                &row.cwd,
                &outcome,
                &self.checkout_io_locks,
                &self.events,
            ) {
                Ok(settled) => {
                    for rr_id in settled.expired_runtime_request_ids {
                        let _ = self
                            .inbox
                            .resolve_live_source(ws_id, "runtime_request", &rr_id);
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
                    return Ok(if was_cancelling {
                        RecoveredState::Cancelled
                    } else {
                        RecoveredState::Interrupted
                    });
                }
                Err(err) => {
                    self.mark_attempt_uncertain_db(
                        ws_db,
                        ws_id,
                        row.session_id.as_deref(),
                        &row.conversation_id,
                        &row.request_id,
                        &row.attempt_id,
                        &row.provider_instance_id,
                        &row.cwd,
                        Some(pid),
                        &format!("checkpoint reconciliation failed on startup: {err}"),
                    )?;
                    return Ok(RecoveredState::Uncertain);
                }
            }
        }

        // Case 3: PID unknown after launch boundary began (or in running/waiting/cancelling) ->
        // mark `uncertain` and retain locks!
        let reason = if row.status == "dispatching" && row.launch_started_at_ms.is_some() {
            "host restarted after provider launch began before process PID was persisted; inspect changes and resolve to release locks"
        } else {
            "host restarted with unknown provider process PID; inspect changes and resolve to release locks"
        };
        self.mark_attempt_uncertain_db(
            ws_db,
            ws_id,
            row.session_id.as_deref(),
            &row.conversation_id,
            &row.request_id,
            &row.attempt_id,
            &row.provider_instance_id,
            &row.cwd,
            None,
            reason,
        )?;
        Ok(RecoveredState::Uncertain)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn mark_attempt_uncertain_db(
        &self,
        ws_db: &WorkspaceDb,
        ws_id: &str,
        session_id: Option<&str>,
        conversation_id: &str,
        request_id: &str,
        attempt_id: &str,
        provider_instance_id: &str,
        cwd: &str,
        process_pid: Option<i64>,
        reason: &str,
    ) -> Result<(), HostError> {
        self.mcp
            .fence_attempt_immediate(conversation_id, attempt_id, false);
        let (expired_rr_ids, _) = ws_db.with_tx_post_commit(
            |tx| {
                let now = now_ms();
                let expired =
                    expire_pending_runtime_requests_in_tx(tx, attempt_id, "expired", now)?;
                tx.execute(
                    "UPDATE main.attempts
                     SET status = 'uncertain',
                         process_pid = COALESCE(process_pid, ?1),
                         error_message = ?2
                     WHERE attempt_id = ?3",
                    params![process_pid, reason, attempt_id],
                )?;
                tx.execute(
                    "UPDATE main.work_requests
                     SET status = 'uncertain', updated_at_ms = ?1
                     WHERE request_id = ?2 AND status != 'completed'",
                    params![now, request_id],
                )?;
                if !provider_instance_id.is_empty() && !cwd.is_empty() {
                    clear_native_session_in_tx(tx, conversation_id, provider_instance_id, cwd)?;
                }
                let mut evts = Vec::new();
                evts.push(append_stream_event(
                    tx,
                    &format!("conversation:{conversation_id}"),
                    "attempt_uncertain",
                    &json!({
                        "conversation_id": conversation_id,
                        "request_id": request_id,
                        "attempt_id": attempt_id,
                        "error_message": reason,
                    }),
                )?);

                // If this uncertain attempt belongs to a delegated `session_child`, surface it
                // immediately in `session_main` (retaining `delegations.status = 'active'` so the
                // batch never auto-wakes while uncertain).
                let parent_del: Option<(String, String, String, String)> = tx
                    .query_row(
                        "SELECT d.delegation_id, d.batch_id, d.parent_conversation_id, c.title
                         FROM delegations d
                         JOIN conversations c ON c.conversation_id = d.child_conversation_id
                         WHERE d.child_request_id = ?1
                         LIMIT 1",
                        params![request_id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()?;
                if let Some((del_id, batch_id, parent_conv_id, child_title)) = parent_del {
                    let label = if child_title.trim().is_empty() {
                        conversation_id
                    } else {
                        child_title.as_str()
                    };
                    evts.push(append_system_timeline_item_in_tx(
                        tx,
                        &parent_conv_id,
                        "child_uncertain",
                        &format!("Child thread '{label}' stopped in uncertain state: {reason}"),
                        None,
                        &json!({
                            "delegation_id": del_id,
                            "batch_id": batch_id,
                            "child_conversation_id": conversation_id,
                            "child_request_id": request_id,
                            "child_attempt_id": attempt_id,
                            "child_title": child_title,
                            "error_message": reason,
                        }),
                        now,
                    )?);
                    evts.push(append_stream_event(
                        tx,
                        &format!("conversation:{parent_conv_id}"),
                        "delegation_uncertain",
                        &json!({
                            "delegation_id": del_id,
                            "batch_id": batch_id,
                            "child_conversation_id": conversation_id,
                            "attempt_id": attempt_id,
                            "error_message": reason,
                        }),
                    )?);
                }
                Ok((expired, evts))
            },
            |(_, evts)| {
                for evt in evts {
                    self.events.publish_workspace(ws_id, evt.clone());
                }
                Ok(())
            },
        )?;

        for rr_id in expired_rr_ids {
            let _ = self
                .inbox
                .resolve_live_source(ws_id, "runtime_request", &rr_id);
        }
        let _ = self.inbox.upsert_live_item(
            ws_id,
            session_id.unwrap_or(""),
            conversation_id,
            "uncertain_attempt",
            attempt_id,
            "error",
            "Uncertain attempt requires resolution",
            reason,
        );
        Ok(())
    }
}
