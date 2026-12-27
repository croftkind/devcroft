use super::*;

impl Orchestrator {
    pub(super) async fn drive_attempt_events(
        self: &Arc<Self>,
        mut dispatch: PreparedDispatch,
        runtime: Arc<ActiveAttemptRuntime>,
        mut rx: mpsc::UnboundedReceiver<ProviderEvent>,
        mut session: Option<live::LiveProviderSession>,
    ) {
        let mut streamed_text = String::new();
        let mut terminal: Option<Result<SettlementOutcome, (Option<i64>, String)>> = None;

        while let Some(event) = crate::orchestrator::live::next(
            self,
            &runtime,
            &mut session,
            &mut rx,
            &mut dispatch.request_id,
            &mut streamed_text,
        )
        .await
        {
            if runtime.is_settled() {
                // Attempt was already transitioned (e.g., watchdog marked `uncertain`), so keep
                // draining until the provider actually emits its terminal stop or closes the
                // channel—persisting any late `ProcessStarted` PID along the way.
                match event {
                    ProviderEvent::ProcessStarted {
                        process_pid,
                        process_start_ms,
                    } => {
                        runtime.record_process(process_pid, process_start_ms);
                        if process_pid > 0
                            && let Ok(ws_db) =
                                self.workspaces.conversation_db(&dispatch.workspace_id)
                        {
                            let _ = ws_db.with_tx(|tx| {
                                tx.execute(
                                    "UPDATE main.attempts
                                     SET process_pid = COALESCE(process_pid, ?1),
                                         process_start_ms = COALESCE(process_start_ms, ?2)
                                     WHERE attempt_id = ?3",
                                    params![
                                        process_pid as i64,
                                        process_start_ms,
                                        dispatch.attempt_id
                                    ],
                                )?;
                                Ok(())
                            });
                        }
                    }
                    ProviderEvent::Completed { .. }
                    | ProviderEvent::Cancelled
                    | ProviderEvent::Failed { .. }
                    | ProviderEvent::StopUnconfirmed { .. } => {
                        break;
                    }
                    _ => {}
                }
                continue;
            }
            match event {
                ProviderEvent::ProcessStarted {
                    process_pid,
                    process_start_ms,
                } => {
                    runtime.record_process(process_pid, process_start_ms);
                    if process_pid > 0
                        && let Ok(ws_db) = self.workspaces.conversation_db(&dispatch.workspace_id)
                    {
                        let _ = ws_db.with_tx(|tx| {
                            tx.execute(
                                "UPDATE main.attempts
                                 SET process_pid = ?1, process_start_ms = ?2
                                 WHERE attempt_id = ?3",
                                params![process_pid as i64, process_start_ms, dispatch.attempt_id],
                            )?;
                            Ok(())
                        });
                    }
                }
                ProviderEvent::Acknowledged {
                    native_conversation_id,
                    native_turn_id,
                    cwd,
                } => {
                    if let Ok(ws_db) = self.workspaces.conversation_db(&dispatch.workspace_id) {
                        let cwd_str = cwd.to_string_lossy().into_owned();
                        let _ = ws_db.with_tx_post_commit(
                            |tx| {
                                let now = now_ms();
                                tx.execute(
                                    "UPDATE main.attempts
                                     SET status = CASE WHEN status = 'dispatching' THEN 'running' ELSE status END,
                                         native_conversation_id = ?1,
                                         native_turn_id = ?2,
                                         acknowledged_at_ms = COALESCE(acknowledged_at_ms, ?3)
                                     WHERE attempt_id = ?4",
                                    params![
                                        native_conversation_id,
                                        native_turn_id,
                                        now,
                                        dispatch.attempt_id
                                    ],
                                )?;
                                if !native_conversation_id.trim().is_empty() {
                                    let (scope_hash, tasks_hash) = runtime
                                        .delivered_scope_hashes
                                        .lock()
                                        .expect("delivered_scope_hashes lock")
                                        .clone();
                                    upsert_native_session_in_tx(
                                        tx,
                                        &dispatch.conversation_id,
                                        &dispatch.provider_instance_id,
                                        &cwd_str,
                                        &native_conversation_id,
                                        &scope_hash,
                                        &tasks_hash,
                                        now,
                                    )?;
                                }
                                append_stream_event(
                                    tx,
                                    &format!("conversation:{}", dispatch.conversation_id),
                                    "attempt_acknowledged",
                                    &json!({
                                        "conversation_id": dispatch.conversation_id,
                                        "attempt_id": dispatch.attempt_id,
                                        "native_conversation_id": native_conversation_id,
                                        "native_turn_id": native_turn_id,
                                    }),
                                )
                            },
                            |evt| {
                                self.events
                                    .publish_workspace(&dispatch.workspace_id, evt.clone());
                                Ok(())
                            },
                        );
                    }
                }
                ProviderEvent::ThoughtDelta { text } => {
                    if !text.is_empty() {
                        let now = now_ms();
                        runtime
                            .live_trace
                            .lock()
                            .expect("live_trace lock")
                            .push_thought(&text, now);
                        self.events.publish_workspace(
                            &dispatch.workspace_id,
                            EventEnvelope {
                                seq: 0,
                                scope: format!("conversation:{}", dispatch.conversation_id),
                                kind: "thought_delta".to_owned(),
                                payload_json: json!({
                                    "conversation_id": dispatch.conversation_id,
                                    "attempt_id": dispatch.attempt_id,
                                    "text": text,
                                    "timestamp_ms": now,
                                })
                                .to_string(),
                                resnapshot_required: false,
                            },
                        );
                    }
                }
                ProviderEvent::TextDelta { text } => {
                    let now = now_ms();
                    streamed_text.push_str(&text);
                    runtime
                        .live_trace
                        .lock()
                        .expect("live_trace lock")
                        .push_text(&text, now);
                    // Ephemeral delta (`seq = 0`) never hits SQLite.
                    self.events.publish_workspace(
                        &dispatch.workspace_id,
                        EventEnvelope {
                            seq: 0,
                            scope: format!("conversation:{}", dispatch.conversation_id),
                            kind: "text_delta".to_owned(),
                            payload_json: json!({
                                "conversation_id": dispatch.conversation_id,
                                "attempt_id": dispatch.attempt_id,
                                "text": text,
                                "timestamp_ms": now,
                            })
                            .to_string(),
                            resnapshot_required: false,
                        },
                    );
                }
                ProviderEvent::ToolCallStarted {
                    tool_call_id,
                    kind,
                    title,
                    target,
                } => {
                    let now = now_ms();
                    runtime
                        .live_trace
                        .lock()
                        .expect("live_trace lock")
                        .tool_started(
                            tool_call_id.clone(),
                            kind,
                            title.clone(),
                            target.clone(),
                            now,
                        );
                    self.events.publish_workspace(
                        &dispatch.workspace_id,
                        EventEnvelope {
                            seq: 0,
                            scope: format!("conversation:{}", dispatch.conversation_id),
                            kind: "tool_call".to_owned(),
                            payload_json: json!({
                                "conversation_id": dispatch.conversation_id,
                                "attempt_id": dispatch.attempt_id,
                                "phase": "started",
                                "tool_call_id": tool_call_id,
                                "kind": kind.as_str(),
                                "title": title,
                                "target": target,
                                "timestamp_ms": now,
                            })
                            .to_string(),
                            resnapshot_required: false,
                        },
                    );
                }
                ProviderEvent::ToolCallUpdated {
                    tool_call_id,
                    title,
                    target,
                    detail,
                } => {
                    let now = now_ms();
                    runtime
                        .live_trace
                        .lock()
                        .expect("live_trace lock")
                        .tool_updated(&tool_call_id, title.clone(), target.clone(), detail.clone());
                    self.events.publish_workspace(
                        &dispatch.workspace_id,
                        EventEnvelope {
                            seq: 0,
                            scope: format!("conversation:{}", dispatch.conversation_id),
                            kind: "tool_call".to_owned(),
                            payload_json: json!({
                                "conversation_id": dispatch.conversation_id,
                                "attempt_id": dispatch.attempt_id,
                                "phase": "updated",
                                "tool_call_id": tool_call_id,
                                "title": title,
                                "target": target,
                                "detail": detail,
                                "timestamp_ms": now,
                            })
                            .to_string(),
                            resnapshot_required: false,
                        },
                    );
                }
                ProviderEvent::ToolCallFinished {
                    tool_call_id,
                    status,
                    exit_code,
                    output,
                } => {
                    let now = now_ms();
                    runtime
                        .live_trace
                        .lock()
                        .expect("live_trace lock")
                        .tool_finished(&tool_call_id, status, exit_code, output.clone(), now);
                    self.events.publish_workspace(
                        &dispatch.workspace_id,
                        EventEnvelope {
                            seq: 0,
                            scope: format!("conversation:{}", dispatch.conversation_id),
                            kind: "tool_call".to_owned(),
                            payload_json: json!({
                                "conversation_id": dispatch.conversation_id,
                                "attempt_id": dispatch.attempt_id,
                                "phase": "finished",
                                "tool_call_id": tool_call_id,
                                "status": status.as_str(),
                                "exit_code": exit_code,
                                "output": output,
                                "timestamp_ms": now,
                            })
                            .to_string(),
                            resnapshot_required: false,
                        },
                    );
                }
                ProviderEvent::RuntimeRequest {
                    native_request_id,
                    kind,
                    title,
                    detail,
                    options,
                    metadata_json: _,
                } => {
                    self.handle_runtime_request(
                        &dispatch,
                        &native_request_id,
                        kind,
                        &title,
                        &detail,
                        &options,
                    );
                }
                ProviderEvent::TitleUpdated(title) => {
                    if dispatch.conversation_kind == "session_main"
                        && let Some(session_id) = &dispatch.session_id
                        && let Err(error) = self.workspace_manager.apply_provider_title(
                            &dispatch.workspace_id,
                            session_id,
                            &title,
                        )
                    {
                        eprintln!("Could not update session title: {error}");
                    }
                }
                ProviderEvent::UsageUpdated(usage) => {
                    if let Some(details) = usage.attempt_details() {
                        let stored = self
                            .workspaces
                            .conversation_db(&dispatch.workspace_id)
                            .and_then(|ws_db| {
                                ws_db.with_tx(|tx| {
                                    tx.execute(
                                        "UPDATE main.attempts
                                     SET usage_json = json_patch(COALESCE(usage_json, '{}'), ?1)
                                     WHERE attempt_id = ?2",
                                        params![
                                            serde_json::to_string(&details)?,
                                            dispatch.attempt_id
                                        ],
                                    )?;
                                    Ok(())
                                })
                            });
                        if let Err(error) = stored {
                            eprintln!("Could not store attempt usage: {error}");
                        } else if let Some(context) = &details.context {
                            self.events.publish_workspace(
                                &dispatch.workspace_id,
                                crate::threads::attempt_context_event(
                                    &dispatch.conversation_id,
                                    &dispatch.attempt_id,
                                    context,
                                ),
                            );
                        }
                    }
                    if let Err(error) = self.profiles.record_usage(
                        &dispatch.provider_instance_id,
                        dispatch.driver,
                        usage,
                    ) {
                        eprintln!("Could not store provider usage: {error}");
                    }
                }
                ProviderEvent::Completed { final_text } => {
                    let steps = runtime.finalize_trace(&final_text, now_ms());
                    terminal = Some(Ok(SettlementOutcome::completed_with_steps(
                        &streamed_text,
                        final_text,
                        steps,
                    )));
                    break;
                }
                ProviderEvent::Cancelled => {
                    terminal = Some(Ok(SettlementOutcome::Cancelled {
                        partial_text: streamed_text.clone(),
                    }));
                    break;
                }
                ProviderEvent::Failed { message } => {
                    terminal = Some(Ok(SettlementOutcome::Failed {
                        message,
                        partial_text: streamed_text.clone(),
                    }));
                    break;
                }
                ProviderEvent::BackgroundTaskStarted { .. }
                | ProviderEvent::BackgroundTaskUpdated { .. }
                | ProviderEvent::BackgroundTaskCompleted { .. }
                | ProviderEvent::ProactiveTurnPending { .. }
                | ProviderEvent::TurnCompleted { .. }
                | ProviderEvent::TurnFailed { .. }
                | ProviderEvent::TurnCancelled
                | ProviderEvent::SessionClosed => unreachable!("session event on one-shot adapter"),
                ProviderEvent::SessionStopUnconfirmed {
                    process_pid,
                    message,
                }
                | ProviderEvent::StopUnconfirmed {
                    process_pid,
                    message,
                } => {
                    let pid_opt = (process_pid > 0)
                        .then_some(process_pid as i64)
                        .or_else(|| runtime.process_info().map(|(p, _)| p as i64));
                    terminal = Some(Err((pid_opt, message)));
                    break;
                }
            }
        }

        // Provider has now emitted its terminal stop confirmation (or closed its event channel).
        // Release in-process ownership before settling or returning so `ResolveUncertainAttempt`
        // can observe confirmed stop.
        runtime.mark_provider_stopped();
        self.active_attempts
            .lock()
            .expect("active_attempts lock")
            .remove(&dispatch.attempt_id);

        if !runtime.try_claim_settlement() {
            return;
        }

        match terminal {
            Some(Ok(outcome)) => {
                self.settle_confirmed_attempt(&dispatch, outcome).await;
            }
            Some(Err((pid_opt, message))) => {
                if let Ok(ws_db) = self.workspaces.conversation_db(&dispatch.workspace_id) {
                    let _ = self.mark_attempt_uncertain_db(
                        &ws_db,
                        &dispatch.workspace_id,
                        dispatch.session_id.as_deref(),
                        &dispatch.conversation_id,
                        &dispatch.request_id,
                        &dispatch.attempt_id,
                        &dispatch.provider_instance_id,
                        &dispatch.cwd.to_string_lossy(),
                        pid_opt,
                        &message,
                    );
                }
            }
            None => {
                // Event channel closed without an explicit terminal event.
                let still_alive = runtime
                    .process_info()
                    .is_some_and(|(pid, start)| is_attempt_process_still_alive(pid, Some(start)));
                if matches!(
                    dispatch.driver,
                    ProviderDriver::Antigravity | ProviderDriver::OpenCode
                ) || still_alive
                    || (dispatch.driver != ProviderDriver::Scripted
                        && runtime.process_info().is_none())
                {
                    if let Ok(ws_db) = self.workspaces.conversation_db(&dispatch.workspace_id) {
                        let _ = self.mark_attempt_uncertain_db(
                            &ws_db,
                            &dispatch.workspace_id,
                            dispatch.session_id.as_deref(),
                            &dispatch.conversation_id,
                            &dispatch.request_id,
                            &dispatch.attempt_id,
                            &dispatch.provider_instance_id,
                            &dispatch.cwd.to_string_lossy(),
                            runtime.process_info().map(|(p, _)| p as i64),
                            "provider event channel closed without confirming stop",
                        );
                    }
                } else {
                    self.settle_confirmed_attempt(
                        &dispatch,
                        SettlementOutcome::Interrupted {
                            message: "provider event channel closed unexpectedly".to_owned(),
                        },
                    )
                    .await;
                }
            }
        }
    }

    pub(super) fn handle_runtime_request(
        &self,
        dispatch: &PreparedDispatch,
        native_request_id: &str,
        kind: AgentRuntimeRequestKind,
        title: &str,
        detail: &str,
        options: &[String],
    ) {
        let Ok(ws_db) = self.workspaces.conversation_db(&dispatch.workspace_id) else {
            return;
        };
        let options_json = serde_json::to_string(options).unwrap_or_else(|_| "[]".to_owned());
        let kind_str = kind.as_str();
        let inserted_id = ws_db
            .with_tx_post_commit(
                |tx| {
                    let existing: Option<String> = tx
                        .query_row(
                            "SELECT runtime_request_id FROM runtime_requests
                             WHERE attempt_id = ?1 AND native_request_id = ?2",
                            params![dispatch.attempt_id, native_request_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if existing.is_some() {
                        return Ok((None, Vec::new()));
                    }

                    let rr_id = format!("rr-{}", Uuid::new_v4());
                    let now = now_ms();
                    tx.execute(
                        "INSERT INTO main.runtime_requests (
                             runtime_request_id, attempt_id, conversation_id, native_request_id,
                             kind, status, title, detail, options_json, decision, answer_json,
                             created_at_ms, resolved_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, 'pending', ?6, ?7, ?8, '', '', ?9, NULL)",
                        params![
                            rr_id,
                            dispatch.attempt_id,
                            dispatch.conversation_id,
                            native_request_id,
                            kind_str,
                            title,
                            detail,
                            options_json,
                            now
                        ],
                    )?;
                    tx.execute(
                        "UPDATE main.attempts
                         SET status = CASE
                             WHEN status IN ('dispatching', 'running') THEN 'waiting_for_input'
                             ELSE status
                         END
                         WHERE attempt_id = ?1",
                        params![dispatch.attempt_id],
                    )?;

                    let mut evts = Vec::new();
                    evts.push(append_stream_event(
                        tx,
                        &format!("conversation:{}", dispatch.conversation_id),
                        "runtime_request_created",
                        &json!({
                            "conversation_id": dispatch.conversation_id,
                            "attempt_id": dispatch.attempt_id,
                            "runtime_request_id": rr_id,
                            "kind": kind_str,
                            "title": title,
                            "detail": detail,
                            "options": options,
                        }),
                    )?);

                    // If this is a delegated `session_child` request, surface the pending approval /
                    // question immediately in `session_main` (never auto-waking `session_main`).
                    let parent_del: Option<(String, String, String, String)> = tx
                        .query_row(
                            "SELECT d.delegation_id, d.batch_id, d.parent_conversation_id, c.title
                             FROM delegations d
                             JOIN conversations c ON c.conversation_id = d.child_conversation_id
                             WHERE d.child_request_id = ?1
                             LIMIT 1",
                            params![dispatch.request_id],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                        )
                        .optional()?;
                    if let Some((del_id, batch_id, parent_conv_id, child_title)) = parent_del {
                        let parent_label = if child_title.trim().is_empty() {
                            dispatch.conversation_id.as_str()
                        } else {
                            child_title.as_str()
                        };
                        let card_title = if title.trim().is_empty() {
                            format!("Pending {kind_str} request")
                        } else {
                            title.to_owned()
                        };
                        let card_content = if detail.trim().is_empty() {
                            format!("Child thread '{parent_label}' needs {kind_str}: {card_title}")
                        } else {
                            format!(
                                "Child thread '{parent_label}' needs {kind_str}: {card_title}\n{}",
                                detail.trim()
                            )
                        };
                        let parent_item = append_system_timeline_item_in_tx(
                            tx,
                            &parent_conv_id,
                            "child_approval_needed",
                            &card_content,
                            None,
                            &json!({
                                "delegation_id": del_id,
                                "batch_id": batch_id,
                                "child_conversation_id": dispatch.conversation_id,
                                "child_request_id": dispatch.request_id,
                                "child_attempt_id": dispatch.attempt_id,
                                "child_title": child_title,
                                "runtime_request_id": rr_id,
                                "request_kind": kind_str,
                                "title": card_title,
                                "detail": detail,
                                "options": options,
                            }),
                            now,
                        )?;
                        evts.push(parent_item);
                        evts.push(append_stream_event(
                            tx,
                            &format!("conversation:{parent_conv_id}"),
                            "delegation_approval_needed",
                            &json!({
                                "delegation_id": del_id,
                                "batch_id": batch_id,
                                "child_conversation_id": dispatch.conversation_id,
                                "runtime_request_id": rr_id,
                                "kind": kind_str,
                                "title": card_title,
                            }),
                        )?);
                    }
                    Ok((Some(rr_id), evts))
                },
                |(_, evts)| {
                    for evt in evts {
                        self.events
                            .publish_workspace(&dispatch.workspace_id, evt.clone());
                    }
                    Ok(())
                },
            )
            .ok()
            .and_then(|(id, _)| id);

        if let Some(rr_id) = inserted_id {
            let inbox_title = if title.trim().is_empty() {
                format!("Pending {kind_str} request")
            } else {
                title.to_owned()
            };
            let _ = self.inbox.upsert_live_item(
                &dispatch.workspace_id,
                dispatch.session_id.as_deref().unwrap_or(""),
                &dispatch.conversation_id,
                "runtime_request",
                &rr_id,
                "attention",
                &inbox_title,
                detail,
            );
        }
    }
}
