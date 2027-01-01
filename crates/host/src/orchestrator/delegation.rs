use super::*;

/// Returns `true` when `request_id` is a `delegations.child_request_id` whose `parent_attempt_id`
/// is still active or uncertain — preventing mid-turn lock handoff and premature partial-batch
/// dispatch while `session_main` is still running.
pub(super) fn is_delegated_parent_attempt_active(
    conn: &Connection,
    request_id: &str,
) -> Result<bool, HostError> {
    let active: Option<i64> = conn
        .query_row(
            "SELECT 1
             FROM delegations d
             JOIN attempts pa ON pa.attempt_id = d.parent_attempt_id
             WHERE d.child_request_id = ?1
               AND pa.status IN ('dispatching', 'running', 'background_running', 'waiting_for_input', 'cancelling', 'uncertain')
             LIMIT 1",
            params![request_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(active.is_some())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn settle_delegation_in_tx(
    tx: &rusqlite::Transaction<'_>,
    ws_id: &str,
    session_id: Option<&str>,
    conversation_id: &str,
    request_id: &str,
    attempt_id: &str,
    outcome: &SettlementOutcome,
    changed_stats: &[CheckpointStatSummary],
    now: i64,
    allow_auto_wake: bool,
    evts: &mut Vec<EventEnvelope>,
) -> Result<Vec<PendingInboxUpsert>, HostError> {
    // Match strictly on `child_request_id = request_id` so direct user follow-ups inside a
    // `session_child` (`source_kind = 'user'`) NEVER re-settle the original delegation or auto-wake
    // `session_main`.
    let del_row: Option<(String, String, String, Option<String>, String, bool, String)> = tx
        .query_row(
            "SELECT delegation_id, session_id, parent_conversation_id, parent_attempt_id,
                    batch_id, wake_parent, status
             FROM delegations
             WHERE child_request_id = ?1
             LIMIT 1",
            params![request_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get::<_, i64>(5)? != 0,
                    r.get(6)?,
                ))
            },
        )
        .optional()?;
    let Some((
        delegation_id,
        del_session_id,
        parent_conv_id,
        parent_attempt_id,
        batch_id,
        wake_parent,
        current_del_status,
    )) = del_row
    else {
        return Ok(Vec::new());
    };

    // Preserve explicit `blocked` status recorded via `report_blocker` mid-turn: never overwrite
    // it with `completed` and never auto-wake `session_main`.
    if current_del_status == "blocked" {
        return Ok(Vec::new());
    }

    let child_title: String = tx
        .query_row(
            "SELECT title FROM conversations WHERE conversation_id = ?1",
            params![conversation_id],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or_default();
    let child_label = if child_title.trim().is_empty() {
        conversation_id
    } else {
        child_title.as_str()
    };

    let mut repo_names_by_id: HashMap<String, String> = HashMap::new();
    let mut rn_stmt = tx.prepare("SELECT workspace_repo_id, repo_name FROM checkout_repos")?;
    let rn_rows =
        rn_stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    for pair in rn_rows {
        let (id, name) = pair?;
        repo_names_by_id.insert(id, name);
    }
    drop(rn_stmt);

    let structured_result = briefing::result(
        &delegation_id,
        conversation_id,
        outcome,
        changed_stats,
        &repo_names_by_id,
    );
    let mut inbox_upserts = Vec::new();
    match outcome {
        SettlementOutcome::Completed { final_text, .. } => {
            let summary = truncate_summary(final_text);
            tx.execute(
                "UPDATE main.delegations
                 SET status = 'completed', result_summary = ?1, settled_at_ms = ?2
                 WHERE delegation_id = ?3",
                params![summary, now, delegation_id],
            )?;

            let mut total_added = 0_i32;
            let mut total_deleted = 0_i32;
            let mut checkpoint_json = Vec::with_capacity(changed_stats.len());
            let mut repo_tags = Vec::with_capacity(changed_stats.len());
            for cp in changed_stats {
                let repo_name = repo_names_by_id
                    .get(&cp.workspace_repo_id)
                    .cloned()
                    .unwrap_or_else(|| cp.workspace_repo_id.clone());
                total_added = total_added.saturating_add(cp.lines_added);
                total_deleted = total_deleted.saturating_add(cp.lines_deleted);
                repo_tags.push(format!(
                    "{repo_name} (+{} -{})",
                    cp.lines_added, cp.lines_deleted
                ));
                checkpoint_json.push(json!({
                    "workspace_repo_id": cp.workspace_repo_id,
                    "repo_name": repo_name,
                    "before_oid": cp.before_oid,
                    "after_oid": cp.after_oid,
                    "head_oid": cp.head_oid,
                    "lines_added": cp.lines_added,
                    "lines_deleted": cp.lines_deleted,
                }));
            }

            let diff_suffix = if repo_tags.is_empty() {
                "no file changes".to_owned()
            } else {
                format!("diff: {}", repo_tags.join(", "))
            };
            let card_content = if summary.is_empty() {
                format!("Child thread '{child_label}' completed ({diff_suffix}).")
            } else {
                format!("Child thread '{child_label}' completed ({diff_suffix}): {summary}")
            };

            evts.push(
                append_system_timeline_item_in_tx(
                    tx,
                    &parent_conv_id,
                    "child_completed",
                    &card_content,
                    None,
                    &json!({
                        "delegation_id": delegation_id,
                        "batch_id": batch_id,
                        "child_conversation_id": conversation_id,
                        "child_request_id": request_id,
                        "child_attempt_id": attempt_id,
                        "structured_result":structured_result,
                        "child_title": child_title,
                        "summary": summary,
                        "checkpoints": checkpoint_json,
                        "total_lines_added": total_added,
                        "total_lines_deleted": total_deleted,
                    }),
                    now,
                )?
                .event,
            );
            evts.push(append_stream_event(
                tx,
                &format!("conversation:{parent_conv_id}"),
                "delegation_settled",
                &json!({
                    "delegation_id": delegation_id,
                    "batch_id": batch_id,
                    "session_id": del_session_id,
                    "child_conversation_id": conversation_id,
                    "status": "completed",
                    "total_lines_added": total_added,
                    "total_lines_deleted": total_deleted,
                }),
            )?);
            evts.push(append_stream_event(
                tx,
                &format!("workspace:{ws_id}"),
                "delegation_settled",
                &json!({
                    "delegation_id": delegation_id,
                    "batch_id": batch_id,
                    "session_id": del_session_id,
                    "child_conversation_id": conversation_id,
                    "status": "completed",
                }),
            )?);

            // Evaluate bounded `wake_parent` inside this same SQLite transaction so archive/delete
            // cleanup, batch completion, and wake deduplication never race.
            if allow_auto_wake && wake_parent {
                let effective_session_id = session_id.unwrap_or(del_session_id.as_str());
                if let Some(notice) = maybe_enqueue_parent_wake_in_tx(
                    tx,
                    ws_id,
                    effective_session_id,
                    &parent_conv_id,
                    parent_attempt_id.as_deref(),
                    &batch_id,
                    now,
                    evts,
                )? {
                    inbox_upserts.push(notice);
                }
            }
        }
        SettlementOutcome::Failed { message, .. } | SettlementOutcome::Interrupted { message } => {
            let err_summary = truncate_summary(message);
            tx.execute(
                "UPDATE main.delegations
                 SET status = 'failed', result_summary = ?1, settled_at_ms = ?2
                 WHERE delegation_id = ?3",
                params![err_summary, now, delegation_id],
            )?;
            let card_content = if err_summary.is_empty() {
                format!("Child thread '{child_label}' failed.")
            } else {
                format!("Child thread '{child_label}' failed: {err_summary}")
            };
            evts.push(
                append_system_timeline_item_in_tx(
                    tx,
                    &parent_conv_id,
                    "child_failed",
                    &card_content,
                    None,
                    &json!({
                        "delegation_id": delegation_id,
                        "batch_id": batch_id,
                        "child_conversation_id": conversation_id,
                        "child_request_id": request_id,
                        "child_attempt_id": attempt_id,
                        "structured_result":structured_result,
                        "child_title": child_title,
                        "status": outcome.status_str(),
                        "error_message": message,
                    }),
                    now,
                )?
                .event,
            );
            evts.push(append_stream_event(
                tx,
                &format!("conversation:{parent_conv_id}"),
                "delegation_settled",
                &json!({
                    "delegation_id": delegation_id,
                    "batch_id": batch_id,
                    "session_id": del_session_id,
                    "child_conversation_id": conversation_id,
                    "status": "failed",
                    "error_message": message,
                }),
            )?);
            evts.push(append_stream_event(
                tx,
                &format!("workspace:{ws_id}"),
                "delegation_settled",
                &json!({
                    "delegation_id": delegation_id,
                    "batch_id": batch_id,
                    "session_id": del_session_id,
                    "child_conversation_id": conversation_id,
                    "status": "failed",
                }),
            )?);
            inbox_upserts.push(PendingInboxUpsert {
                workspace_id: ws_id.to_owned(),
                session_id: del_session_id,
                conversation_id: conversation_id.to_owned(),
                source_kind: "delegation_failed",
                source_id: delegation_id,
                severity: "attention",
                title: "Child thread failed".to_owned(),
                body: if err_summary.is_empty() {
                    format!("Child thread '{child_label}' failed.")
                } else {
                    err_summary
                },
            });
        }
        SettlementOutcome::Cancelled { .. } => {
            tx.execute(
                "UPDATE main.delegations
                 SET status = 'cancelled', result_summary = 'Cancelled', settled_at_ms = ?1
                 WHERE delegation_id = ?2",
                params![now, delegation_id],
            )?;
            evts.push(
                append_system_timeline_item_in_tx(
                    tx,
                    &parent_conv_id,
                    "child_cancelled",
                    &format!("Child thread '{child_label}' was cancelled."),
                    None,
                    &json!({
                        "delegation_id": delegation_id,
                        "batch_id": batch_id,
                        "child_conversation_id": conversation_id,
                        "child_request_id": request_id,
                        "child_attempt_id": attempt_id,
                        "structured_result":structured_result,
                        "child_title": child_title,
                        "status": "cancelled",
                    }),
                    now,
                )?
                .event,
            );
            evts.push(append_stream_event(
                tx,
                &format!("conversation:{parent_conv_id}"),
                "delegation_settled",
                &json!({
                    "delegation_id": delegation_id,
                    "batch_id": batch_id,
                    "session_id": del_session_id,
                    "child_conversation_id": conversation_id,
                    "status": "cancelled",
                }),
            )?);
            evts.push(append_stream_event(
                tx,
                &format!("workspace:{ws_id}"),
                "delegation_settled",
                &json!({
                    "delegation_id": delegation_id,
                    "batch_id": batch_id,
                    "session_id": del_session_id,
                    "child_conversation_id": conversation_id,
                    "status": "cancelled",
                }),
            )?);
        }
    }

    Ok(inbox_upserts)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn maybe_enqueue_parent_wake_in_tx(
    tx: &rusqlite::Transaction<'_>,
    ws_id: &str,
    session_id: &str,
    parent_conv_id: &str,
    parent_attempt_id: Option<&str>,
    batch_id: &str,
    now: i64,
    evts: &mut Vec<EventEnvelope>,
) -> Result<Option<PendingInboxUpsert>, HostError> {
    // 1. Verify session cleanup_phase == 'active' inside this same SQLite transaction.
    let cleanup_phase: Option<String> = tx
        .query_row(
            "SELECT cleanup_phase FROM sessions WHERE session_id = ?1",
            params![session_id],
            |r| r.get(0),
        )
        .optional()?;
    if cleanup_phase.as_deref() != Some("active") {
        return Ok(None);
    }

    // 2. Verify all delegations in `(session_id, batch_id)` with `wake_parent = 1` succeeded cleanly
    //    and no delegation in the batch is blocked, failed, or cancelled.
    let incomplete_or_bad: i64 = tx.query_row(
        "SELECT COUNT(*) FROM delegations
         WHERE session_id = ?1
           AND batch_id = ?2
           AND (
               (wake_parent = 1 AND status != 'completed')
               OR status IN ('blocked', 'failed', 'cancelled')
           )",
        params![session_id, batch_id],
        |r| r.get(0),
    )?;
    if incomplete_or_bad > 0 {
        return Ok(None);
    }

    // 3. Verify no parent attempt in this batch is still active/uncertain.
    let active_parent: Option<i64> = tx
        .query_row(
            "SELECT 1
             FROM delegations d
             JOIN attempts pa ON pa.attempt_id = d.parent_attempt_id
             WHERE d.session_id = ?1
               AND d.batch_id = ?2
               AND pa.status IN ('dispatching', 'running', 'background_running', 'waiting_for_input', 'cancelling', 'uncertain')
             LIMIT 1",
            params![session_id, batch_id],
            |r| r.get(0),
        )
        .optional()?;
    if active_parent.is_some() {
        return Ok(None);
    }

    // 4. Pause automatic wake-up if any pending approval/question exists on `session_main` or any
    //    conversation in this batch.
    let pending_approval: Option<i64> = tx
        .query_row(
            "SELECT 1 FROM runtime_requests
             WHERE status = 'pending'
               AND (
                   conversation_id = ?1
                   OR conversation_id IN (
                       SELECT child_conversation_id FROM delegations
                       WHERE session_id = ?2 AND batch_id = ?3
                   )
               )
             LIMIT 1",
            params![parent_conv_id, session_id, batch_id],
            |r| r.get(0),
        )
        .optional()?;
    if pending_approval.is_some() {
        return Ok(None);
    }

    // 5. Deduplicate wakes per `(session_id, batch_id)`.
    let wake_command_id = format!("wake:{session_id}:{batch_id}");
    let already_woken: Option<i64> = tx
        .query_row(
            "SELECT 1 FROM work_requests WHERE command_id = ?1 LIMIT 1",
            params![wake_command_id],
            |r| r.get(0),
        )
        .optional()?;
    if already_woken.is_some() {
        return Ok(None);
    }

    // 6. Compute bounded `wake_depth = max(parent_request.wake_depth) + 1`.
    //    Depths 1, 2, 3 are allowed; depth 4+ is skipped with an Inbox notice.
    let parent_wake_depth: i32 = tx.query_row(
        "SELECT COALESCE(MAX(wr.wake_depth), 0)
         FROM delegations d
         LEFT JOIN attempts pa ON pa.attempt_id = d.parent_attempt_id
         LEFT JOIN work_requests wr ON wr.request_id = pa.request_id
         WHERE d.session_id = ?1 AND d.batch_id = ?2",
        params![session_id, batch_id],
        |r| r.get(0),
    )?;
    let next_wake_depth = parent_wake_depth.saturating_add(1);

    // Gather completed children summary for both the wake prompt and the limit-reached notice.
    let mut child_stmt = tx.prepare(
        "SELECT d.delegation_id, d.child_conversation_id, c.title,
                CASE WHEN ?3 THEN d.result_summary ELSE
                coalesce((SELECT json_extract(t.metadata_json,'$.structured_result') FROM timeline_items t
                   WHERE t.conversation_id=d.parent_conversation_id AND t.kind='child_completed'
                     AND json_extract(t.metadata_json,'$.delegation_id')=d.delegation_id
                   ORDER BY t.item_seq DESC LIMIT 1),d.result_summary) END
         FROM delegations d
         JOIN conversations c ON c.conversation_id = d.child_conversation_id
         WHERE d.session_id = ?1 AND d.batch_id = ?2 AND d.wake_parent = 1
         ORDER BY d.created_at_ms ASC, d.rowid ASC",
    )?;
    let batch_children: Vec<(String, String, String, String)> = child_stmt
        .query_map(
            params![session_id, batch_id, next_wake_depth > MAX_AUTO_WAKE_DEPTH],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?
        .collect::<Result<Vec<_>, _>>()?;
    drop(child_stmt);

    let child_lines: Vec<String> = batch_children
        .iter()
        .map(|(del_id, cid, title, summary)| {
            let label = if title.trim().is_empty() {
                cid.as_str()
            } else {
                title.as_str()
            };
            if summary.trim().is_empty() {
                format!("- {label} (conversation `{cid}`, delegation `{del_id}`): completed")
            } else {
                format!("- {label} (conversation `{cid}`, delegation `{del_id}`): {summary}")
            }
        })
        .collect();

    let child_lines = child_lines
        .into_iter()
        .map(|line| handoff::authorized_text(tx, parent_conv_id, &line))
        .collect::<Result<Vec<_>, _>>()?;
    if next_wake_depth > MAX_AUTO_WAKE_DEPTH {
        let notice_body = if child_lines.is_empty() {
            format!(
                "Batch `{batch_id}` finished after reaching the maximum automatic wake depth ({MAX_AUTO_WAKE_DEPTH}). Review child results in Main."
            )
        } else {
            format!(
                "Batch `{batch_id}` finished (automatic wake depth limit {MAX_AUTO_WAKE_DEPTH} reached):\n{}",
                child_lines.join("\n")
            )
        };
        evts.push(
            append_system_timeline_item_in_tx(
                tx,
                parent_conv_id,
                "wake_limit_reached",
                WAKE_LIMIT_NOTICE,
                None,
                &json!({
                    "batch_id": batch_id,
                    "wake_depth": next_wake_depth,
                    "max_wake_depth": MAX_AUTO_WAKE_DEPTH,
                    "children_count": batch_children.len(),
                    "body": notice_body,
                }),
                now,
            )?
            .event,
        );
        evts.push(append_stream_event(
            tx,
            &format!("conversation:{parent_conv_id}"),
            "wake_limit_reached",
            &json!({
                "conversation_id": parent_conv_id,
                "session_id": session_id,
                "batch_id": batch_id,
                "wake_depth": next_wake_depth,
                "message": WAKE_LIMIT_NOTICE,
            }),
        )?);
        evts.push(append_stream_event(
            tx,
            &format!("workspace:{ws_id}"),
            "wake_limit_reached",
            &json!({
                "conversation_id": parent_conv_id,
                "session_id": session_id,
                "batch_id": batch_id,
                "wake_depth": next_wake_depth,
                "message": WAKE_LIMIT_NOTICE,
            }),
        )?);
        return Ok(Some(PendingInboxUpsert {
            workspace_id: ws_id.to_owned(),
            session_id: session_id.to_owned(),
            conversation_id: parent_conv_id.to_owned(),
            source_kind: "wake_limit_reached",
            source_id: format!("{session_id}:{batch_id}"),
            severity: "attention",
            title: WAKE_LIMIT_NOTICE.to_owned(),
            body: notice_body,
        }));
    }

    // Inherit provider_instance_id, model, effort, and options_json from the delegating parent
    // work_request (falling back to the latest parent work_request or pinned provider).
    let parent_req_meta: Option<(String, String, String, String)> =
        if let Some(pa_id) = parent_attempt_id {
            tx.query_row(
                "SELECT wr.provider_instance_id, wr.model, wr.effort, wr.options_json
             FROM attempts a
             JOIN work_requests wr ON wr.request_id = a.request_id
             WHERE a.attempt_id = ?1",
                params![pa_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?
        } else {
            None
        };
    let parent_req_meta = match parent_req_meta {
        Some(meta) => Some(meta),
        None => tx
            .query_row(
                "SELECT provider_instance_id, model, effort, options_json
                 FROM work_requests
                 WHERE conversation_id = ?1
                 ORDER BY created_at_ms DESC, rowid DESC LIMIT 1",
                params![parent_conv_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?,
    };
    let (pi_id, model, effort, parent_options_json) = match parent_req_meta {
        Some(meta) => meta,
        None => {
            let pinned: String = tx
                .query_row(
                    "SELECT provider_instance_id FROM conversations WHERE conversation_id = ?1",
                    params![parent_conv_id],
                    |r| r.get(0),
                )
                .optional()?
                .unwrap_or_default();
            if pinned.is_empty() {
                return Ok(None);
            }
            (pinned, String::new(), String::new(), "{}".to_owned())
        }
    };

    let wake_options_json = derive_wake_options_json(&parent_options_json);
    let wake_prompt = format!(
        "Delegated child batch `{batch_id}` completed (automatic wake {next_wake_depth}/{MAX_AUTO_WAKE_DEPTH}):\n{}\n\n\
         Review the results (use `read_child_result` for full details or checkpoint diffs) and continue the session.",
        child_lines.join("\n")
    );
    let wake_request_id = format!("req-{}", Uuid::new_v4());

    tx.execute(
        "INSERT INTO main.work_requests (
             request_id, command_id, conversation_id, source_kind,
             provider_instance_id, model, effort, options_json,
             target_repos_json, anchors_json, prompt, wake_depth,
             status, created_at_ms, updated_at_ms
         ) VALUES (?1, ?2, ?3, 'child_completion_wake', ?4, ?5, ?6, ?7, '[]', '[]', ?8, ?9, 'queued', ?10, ?10)",
        params![
            wake_request_id,
            wake_command_id,
            parent_conv_id,
            pi_id,
            model,
            effort,
            wake_options_json,
            wake_prompt,
            next_wake_depth,
            now
        ],
    )?;

    evts.push(
        append_system_timeline_item_in_tx(
            tx,
            parent_conv_id,
            "child_completion_wake",
            &wake_prompt,
            None,
            &json!({
                "request_id": wake_request_id,
                "source_kind": "child_completion_wake",
                "delegation_ids": batch_children.iter().map(|child| &child.0).collect::<Vec<_>>(),
                "batch_id": batch_id,
                "wake_depth": next_wake_depth,
            }),
            now,
        )?
        .event,
    );
    evts.push(append_stream_event(
        tx,
        &format!("conversation:{parent_conv_id}"),
        "work_enqueued",
        &json!({
            "conversation_id": parent_conv_id,
            "request_id": wake_request_id,
            "source_kind": "child_completion_wake",
            "batch_id": batch_id,
            "wake_depth": next_wake_depth,
            "status": "queued",
            "target_repos": [],
        }),
    )?);

    Ok(None)
}

pub(super) fn profile_context_fields(profile: &Profile) -> Vec<ProviderRoutingSummary> {
    profile
        .provider_instances
        .iter()
        .map(|pi| {
            let provider = provider_kind_to_driver(pi.provider)
                .map(|d| d.as_str().to_owned())
                .unwrap_or_else(|_| "unknown".to_owned());
            ProviderRoutingSummary {
                provider_instance_id: pi.provider_instance_id.clone(),
                provider,
                display_name: pi.display_name.clone(),
                default_model: pi.default_model.clone(),
                default_effort: pi.default_effort.clone(),
                models: pi.cached_models.iter().map(model_summary).collect(),
            }
        })
        .collect()
}

pub(super) fn resolve_delegated_target<'a>(
    profile: &'a Profile,
    requested_pi_id: &str,
    requested_provider: &str,
    requested_model: &str,
    requested_effort: &str,
    parent_defaults: Option<&ParentExecutionDefaults>,
) -> Result<ResolvedDelegatedTarget<'a>, HostError> {
    let req_pi = requested_pi_id.trim();
    let req_prov = requested_provider.trim();
    let explicit_provider = !req_pi.is_empty() || !req_prov.is_empty();
    let instances = &profile.provider_instances;
    let instance = if explicit_provider {
        let name = if req_pi.is_empty() { req_prov } else { req_pi };
        let driver = if name.eq_ignore_ascii_case("agy") {
            Some(ProviderDriver::Antigravity)
        } else {
            ProviderDriver::parse(&name.to_ascii_lowercase())
        };
        instances
            .iter()
            .find(|p| p.provider_instance_id == name)
            .or_else(|| {
                instances
                    .iter()
                    .find(|p| p.display_name.eq_ignore_ascii_case(name))
            })
            .or_else(|| {
                instances.iter().find(|p| {
                    driver.is_some() && provider_kind_to_driver(p.provider).ok() == driver
                })
            })
            .ok_or_else(|| {
                HostError::InvalidArgument(format!(
                    "Unknown provider '{name}'. Choose from {}",
                    instances
                        .iter()
                        .map(|p| format!("{} ({})", p.display_name, p.provider_instance_id))
                        .collect::<Vec<_>>()
                        .join(", ")
                ))
            })?
    } else {
        resolve_conversation_provider_instance(
            profile,
            parent_defaults.map_or("", |p| &p.provider_instance_id),
            "",
        )?
    };
    let driver = provider_kind_to_driver(instance.provider)?;
    if !execution_supported(driver) {
        return Err(HostError::Unimplemented(format!(
            "provider '{}' execution is unavailable on this host",
            driver.as_str()
        )));
    }
    let model_request = requested_model.trim();
    let inherited = parent_defaults.filter(|_| !explicit_provider && model_request.is_empty());
    let mut model = if model_request.is_empty() {
        inherited
            .map_or(&instance.default_model, |p| &p.model)
            .clone()
    } else {
        model_request.to_owned()
    };
    let models = &instance.cached_models;
    let invalid = |reason: &str| {
        HostError::InvalidArgument(format!(
            "{reason} for {}. Available models and efforts: {}",
            instance.display_name,
            models
                .iter()
                .map(model_summary)
                .collect::<Vec<_>>()
                .join(", ")
        ))
    };
    let info = if model.is_empty() {
        models
            .iter()
            .find(|m| m.is_default)
            .or_else(|| models.first())
    } else {
        models
            .iter()
            .find(|m| m.slug.eq_ignore_ascii_case(&model))
            .or_else(|| {
                let names: Vec<_> = models
                    .iter()
                    .filter(|m| m.display_name.eq_ignore_ascii_case(&model))
                    .collect();
                if !names.is_empty() {
                    return (names.len() == 1).then(|| names[0]);
                }
                if model_request.is_empty() {
                    return None;
                }
                let query = model.to_lowercase();
                let tokens: Vec<_> = query
                    .split(|c: char| !c.is_alphanumeric())
                    .filter(|s| !s.is_empty())
                    .collect();
                let mut matches = models.iter().filter(|m| {
                    let label = format!("{} {}", m.slug, m.display_name).to_lowercase();
                    !tokens.is_empty() && tokens.iter().all(|t| label.contains(t))
                });
                matches.next().filter(|_| matches.next().is_none())
            })
    };
    let explicit_effort = requested_effort.trim();
    if !models.is_empty()
        && info.is_none()
        && (!model_request.is_empty() || !explicit_effort.is_empty())
    {
        return Err(invalid(&format!("Unknown or ambiguous model '{model}'")));
    }
    if let Some(m) = info
        && !model_request.is_empty()
    {
        model = m.slug.clone();
    }
    let effort = if !explicit_effort.is_empty() {
        let key = effort_key(explicit_effort);
        if let Some(m) = info {
            m.supported_efforts
                .iter()
                .find(|e| effort_key(&e.value) == key)
                .ok_or_else(|| {
                    invalid(&format!(
                        "Unsupported effort '{explicit_effort}' for '{model}'"
                    ))
                })?
                .value
                .clone()
        } else {
            key
        }
    } else if let Some(parent) = inherited {
        parent.effort.clone()
    } else if model_request.is_empty() {
        instance.default_effort.clone()
    } else if let Some(m) = info {
        [&m.default_effort, &instance.default_effort]
            .into_iter()
            .find_map(|candidate| {
                m.supported_efforts
                    .iter()
                    .find(|e| effort_key(&e.value) == effort_key(candidate))
                    .map(|e| e.value.clone())
            })
            .unwrap_or_default()
    } else {
        String::new()
    };
    Ok(ResolvedDelegatedTarget {
        instance,
        model,
        effort,
    })
}

pub(super) fn effort_key(value: &str) -> String {
    let key = value.to_ascii_lowercase().replace(['-', '_', ' '], "");
    match key.as_str() {
        "med" => "medium".into(),
        "extrahigh" => "xhigh".into(),
        _ => key,
    }
}

pub(super) fn model_summary(m: &devcroft_protocol::v1::ProviderModelInfo) -> String {
    let efforts = m
        .supported_efforts
        .iter()
        .map(|e| e.value.as_str())
        .collect::<Vec<_>>()
        .join("/");
    let default = if m.default_effort.is_empty() {
        String::new()
    } else {
        format!(", default {}", m.default_effort)
    };
    format!(
        "{} ({}, {}{})",
        m.slug,
        m.display_name,
        if efforts.is_empty() {
            "fixed"
        } else {
            &efforts
        },
        default
    )
}

pub(super) fn latest_main_defaults(
    conn: &rusqlite::Connection,
    session_id: &str,
) -> Result<Option<ParentExecutionDefaults>, HostError> {
    Ok(conn
        .query_row(
            "SELECT w.provider_instance_id, w.model, w.effort
         FROM work_requests w JOIN conversations c ON c.conversation_id = w.conversation_id
         WHERE c.session_id = ?1 AND c.kind = 'session_main'
         ORDER BY w.created_at_ms DESC, w.rowid DESC LIMIT 1",
            [session_id],
            |row| {
                Ok(ParentExecutionDefaults {
                    provider_instance_id: row.get(0)?,
                    model: row.get(1)?,
                    effort: row.get(2)?,
                })
            },
        )
        .optional()?)
}

pub(super) fn default_child_title(target_repos: &[String], prompt: &str) -> String {
    let snippet: String = prompt
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or(prompt)
        .trim()
        .chars()
        .take(64)
        .collect();
    if target_repos.is_empty() {
        if snippet.is_empty() {
            "Child thread".to_owned()
        } else {
            snippet
        }
    } else {
        let repos = target_repos.join(", ");
        if snippet.is_empty() {
            format!("Child: {repos}")
        } else {
            format!("{repos}: {snippet}")
        }
    }
}

/// Copies safe runtime policy options (`approval_policy`, `network_access`, `cancel_grace_ms`)
/// from a parent work request onto a delegated child when the caller did not pass explicit
/// `options_json` (without copying parent-turn `ScriptSpec` fields).
pub(super) fn inherit_child_policy_options(parent_options_json: &str) -> String {
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(parent_options_json) else {
        return "{}".to_owned();
    };
    let mut out = serde_json::Map::new();
    for key in ["approval_policy", "network_access", "cancel_grace_ms"] {
        if let Some(val) = map.get(key) {
            out.insert(key.to_owned(), val.clone());
        }
    }
    Value::Object(out).to_string()
}

/// Derives `options_json` for a `child_completion_wake` turn on `session_main`.
/// If the parent request's `options_json` carries a `next_wake_options` JSON object, unwraps it
/// so deterministic tests can chain distinct wake-turn scripts; otherwise inherits the parent's
/// `options_json` (preserving `approval_policy`, `network_access`, etc.).
pub(super) fn derive_wake_options_json(parent_options_json: &str) -> String {
    #[cfg(any(test, feature = "dev-seed"))]
    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(parent_options_json)
        && let Some(next_opts) = map.get("next_wake_options")
        && next_opts.is_object()
    {
        return next_opts.to_string();
    }
    let trimmed = parent_options_json.trim();
    if trimmed.is_empty() {
        "{}".to_owned()
    } else {
        trimmed.to_owned()
    }
}

impl Orchestrator {
    /// Atomically creates a developer-initiated `session_child` conversation, enqueues its initial
    /// `work_request`, persists a `delegations` row with `wake_parent = false` and
    /// `parent_attempt_id = NULL`, posts the `delegation_created` card to `session_main`, and admits
    /// the child request immediately (or leaves it queued if target repo write locks are busy).
    pub async fn delegate_child(
        self: &Arc<Self>,
        req: DelegateChildRequest,
    ) -> Result<DelegateChildResponse, HostError> {
        let orchestrator = Arc::clone(self);
        let handle = tokio::spawn(async move {
            let ws_id = req.workspace_id.trim().to_owned();
            let key = format!("delegate:{ws_id}:{}", req.command_id.trim());
            let ChildWork {
                db: ws_db,
                conversation_id: child_conv_id,
                request_id: child_request_id,
                delegation_id,
                deduplicated,
            } = orchestrator
                .worker(move |host| host.with_command_lock(&key, || host.persist_child(req)))
                .await?;

            orchestrator
                .try_admit_conversation(&ws_id, &child_conv_id)
                .await?;
            orchestrator
                .worker(move |_| {
                    let (conversation, work_request, delegation) = ws_db.with_conn(|conn| {
                        let conv = load_workspace_conversation_snapshot(
                            conn,
                            &ws_id,
                            &child_conv_id,
                            100,
                            0,
                        )?;
                        let wr = load_work_request_record(conn, &child_request_id)?;
                        let del = load_delegation_record(conn, &delegation_id)?;
                        Ok((conv, wr, del))
                    })?;

                    Ok::<_, HostError>(DelegateChildResponse {
                        conversation: Some(conversation),
                        work_request: Some(work_request),
                        delegation: Some(delegation),
                        deduplicated,
                    })
                })
                .await
        });

        handle.await.map_err(|err| {
            HostError::Internal(anyhow::anyhow!("delegate_child session panicked: {err}"))
        })?
    }

    fn persist_child(&self, req: DelegateChildRequest) -> Result<ChildWork, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?.to_owned();
        let ws_id = require_text(&req.workspace_id, "workspace_id is required")?.to_owned();
        let session_id = require_text(&req.session_id, "session_id is required")?.to_owned();
        let prompt = require_text(&req.prompt, "prompt is required")?.to_owned();
        let raw_title = non_empty(&req.title).map(str::to_owned);
        let raw_pi = req.provider_instance_id.trim().to_owned();
        let raw_model = req.model.trim().to_owned();
        let raw_effort = req.effort.trim().to_owned();
        let effective_options_json = validate_json_object(&req.options_json, "options_json")?;
        let fingerprint = command_fingerprint(&req);
        let target_repos = req.target_repos;

        let ws_db = self.workspaces.open(&ws_id)?;
        if let Some((conv, request, delegation)) = ws_db.with_conn(|conn| {
            existing_delegation(conn, &command_id, &session_id, None, &prompt, &fingerprint)
        })? {
            return Ok(ChildWork {
                db: ws_db,
                conversation_id: conv,
                request_id: request,
                delegation_id: delegation,
                deduplicated: true,
            });
        }
        let profile_id = ws_db.profile_id()?.ok_or_else(|| {
            HostError::FailedPrecondition(format!("workspace '{ws_id}' has no profile_id"))
        })?;
        let profile = self.profiles.get(&profile_id)?;

        if !target_repos.is_empty() {
            self.workspace_manager.materialize_delegation_targets(
                &ws_id,
                &session_id,
                &target_repos,
            )?;
        }

        let (child, _) = ws_db.with_tx_post_commit(
            |tx| {
                let parent = latest_main_defaults(tx, &session_id)?;
                let resolved = resolve_delegated_target(
                    &profile,
                    &raw_pi,
                    "",
                    &raw_model,
                    &raw_effort,
                    parent.as_ref(),
                )?;
                create_delegated_child_in_tx(
                    tx,
                    ChildDelegation {
                        brief_source_ids: &req.brief_source_ids,
                        workspace_id: &ws_id,
                        session_id: &session_id,
                        command_id: &command_id,
                        fingerprint: &fingerprint,
                        caller: None,
                        batch_id: &format!("ui-{}", Uuid::new_v4()),
                        wake_parent: false,
                        prompt: &prompt,
                        raw_title,
                        target_repos: &target_repos,
                        effective_options_json: &effective_options_json,
                        resolved: &resolved,
                    },
                )
            },
            |(_, evts)| {
                for evt in evts {
                    self.events.publish_workspace(&ws_id, evt.clone());
                }
                Ok(())
            },
        )?;

        Ok(ChildWork {
            db: ws_db,
            conversation_id: child.child_conv_id,
            request_id: child.child_request_id,
            delegation_id: child.delegation_id,
            deduplicated: false,
        })
    }
}

struct ChildWork {
    db: Arc<WorkspaceDb>,
    conversation_id: String,
    request_id: String,
    delegation_id: String,
    deduplicated: bool,
}

pub(super) fn existing_delegation(
    conn: &Connection,
    command_id: &str,
    session_id: &str,
    parent_attempt: Option<&str>,
    prompt: &str,
    fingerprint: &str,
) -> Result<Option<(String, String, String)>, HostError> {
    let mut stmt = conn.prepare(
        "SELECT d.child_conversation_id, d.child_request_id, d.delegation_id, d.session_id,
                d.parent_attempt_id, w.prompt, w.command_fingerprint
         FROM delegations d JOIN work_requests w ON w.request_id = d.child_request_id
         WHERE d.command_id = ?1",
    )?;
    let mut rows = stmt.query([command_id])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    if row.get::<_, String>(3)? != session_id
        || row.get::<_, Option<String>>(4)?.as_deref() != parent_attempt
        || row.get::<_, String>(5)? != prompt
        || row
            .get::<_, Option<String>>(6)?
            .is_some_and(|saved| saved != fingerprint)
    {
        return Err(HostError::CommandConflict(
            "delegation command payload changed".into(),
        ));
    }
    Ok(Some((row.get(0)?, row.get(1)?, row.get(2)?)))
}

pub(super) struct ChildDelegation<'a> {
    pub(super) brief_source_ids: &'a [String],
    pub(super) workspace_id: &'a str,
    pub(super) session_id: &'a str,
    pub(super) command_id: &'a str,
    pub(super) fingerprint: &'a str,
    pub(super) caller: Option<&'a McpAttemptContext>,
    pub(super) batch_id: &'a str,
    pub(super) wake_parent: bool,
    pub(super) prompt: &'a str,
    pub(super) raw_title: Option<String>,
    pub(super) target_repos: &'a [String],
    pub(super) effective_options_json: &'a str,
    pub(super) resolved: &'a ResolvedDelegatedTarget<'a>,
}

pub(super) struct CreatedChild {
    pub(super) child_conv_id: String,
    pub(super) child_request_id: String,
    pub(super) delegation_id: String,
    pub(super) child_title: String,
    pub(super) normalized_target_repos: Vec<String>,
}

pub(super) fn create_delegated_child_in_tx(
    tx: &rusqlite::Transaction<'_>,
    ChildDelegation {
        brief_source_ids,
        workspace_id,
        session_id,
        command_id,
        fingerprint,
        caller,
        batch_id,
        wake_parent,
        prompt,
        raw_title,
        target_repos,
        effective_options_json,
        resolved,
    }: ChildDelegation<'_>,
) -> Result<(CreatedChild, Vec<EventEnvelope>), HostError> {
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

    let parent_attempt_id = caller.map(|ctx| ctx.attempt_id.as_str());
    let parent_conv_id = if let Some(ctx) = caller {
        validate_delegating_attempt(tx, ctx)?;
        ctx.conversation_id.clone()
    } else {
        tx.query_row(
            "SELECT conversation_id FROM conversations
             WHERE session_id = ?1 AND kind = 'session_main'
             LIMIT 1",
            params![session_id],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(|| {
            HostError::FailedPrecondition(format!(
                "session '{session_id}' has no main conversation"
            ))
        })?
    };

    briefing::compose(tx, &parent_conv_id, brief_source_ids)?;
    let session_repos = load_session_repos_conn(tx, session_id)?;
    let normalized_target_repos = resolve_target_repos(&session_repos, target_repos)?;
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
    let resolved_model = &resolved.model;
    let resolved_effort = &resolved.effort;
    let child_title =
        raw_title.unwrap_or_else(|| default_child_title(&normalized_target_repos, prompt));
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
            parent_conv_id,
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
         ) VALUES (?1, ?2, ?3, 'parent_delegation', ?4, ?5, ?6, ?7, ?8,
                   '[]', ?9, 0, 'queued', ?10, ?10, ?11)",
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
            now,
            fingerprint
        ],
    )?;

    let mut metadata = json!({
        "request_id": child_request_id,
        "source_kind": "parent_delegation",
        "brief_source_ids":brief_source_ids,
        "delegation_id": delegation_id,
        "parent_conversation_id": parent_conv_id,
    });
    if let Some(id) = parent_attempt_id {
        metadata["parent_attempt_id"] = json!(id);
    }
    tx.execute(
        "INSERT INTO main.timeline_items (
             item_id, conversation_id, item_seq, role, kind, content,
             anchors_json, attempt_id, metadata_json, created_at_ms
         ) VALUES (?1, ?2, 1, 'user', 'message', ?3, '[]', NULL, ?4, ?5)",
        params![
            child_user_item_id,
            child_conv_id,
            prompt,
            metadata.to_string(),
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
            parent_conv_id,
            parent_attempt_id,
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
        truncate_summary(prompt)
    );

    let mut evts = Vec::new();
    evts.push(
        append_system_timeline_item_in_tx(
            tx,
            &parent_conv_id,
            "delegation_created",
            &card_content,
            parent_attempt_id,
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
        )?
        .event,
    );
    evts.push(append_stream_event(
        tx,
        &format!("conversation:{child_conv_id}"),
        "conversation_created",
        &json!({
            "workspace_id": workspace_id,
            "conversation_id": child_conv_id,
            "kind": "session_child",
            "session_id": session_id,
            "parent_conversation_id": parent_conv_id,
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
    let created = json!({
        "delegation_id": delegation_id,
        "batch_id": batch_id,
        "session_id": session_id,
        "child_conversation_id": child_conv_id,
        "child_request_id": child_request_id,
        "target_repos": normalized_target_repos,
        "wake_parent": wake_parent,
    });
    for scope in [
        format!("conversation:{parent_conv_id}"),
        format!("workspace:{workspace_id}"),
    ] {
        evts.push(append_stream_event(
            tx,
            &scope,
            "delegation_created",
            &created,
        )?);
    }
    Ok((
        CreatedChild {
            child_conv_id,
            child_request_id,
            delegation_id,
            child_title,
            normalized_target_repos,
        },
        evts,
    ))
}
