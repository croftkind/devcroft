use super::*;

impl Orchestrator {
    pub(super) fn spawn_dispatched_attempt<'a>(
        self: &'a Arc<Self>,
        dispatch: PreparedDispatch,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            let (stopped_tx, _) = watch::channel(false);
            let runtime = Arc::new(ActiveAttemptRuntime {
                queued: Default::default(),
                workspace_id: dispatch.workspace_id.clone(),
                session_id: dispatch.session_id.clone(),
                conversation_id: dispatch.conversation_id.clone(),
                request_id: dispatch.request_id.clone(),
                attempt_id: dispatch.attempt_id.clone(),
                driver: dispatch.driver,
                cancel_grace_ms: dispatch.cancel_grace_ms,
                handle: Mutex::new(None),
                process_pid: Mutex::new(None),
                live_trace: Mutex::new(trace::TurnTrace::new()),
                delivered_scope_hashes: Mutex::new((String::new(), String::new())),
                cancel_requested: AtomicBool::new(false),
                force_kill_requested: AtomicBool::new(false),
                watchdog_started: AtomicBool::new(false),
                settled: AtomicBool::new(false),
                stopped_tx,
            });

            #[cfg(any(test, feature = "dev-seed"))]
            let hooks = self.test_hooks();
            #[cfg(any(test, feature = "dev-seed"))]
            if let Some(hook) = hooks
                .as_ref()
                .and_then(|h| h.before_runtime_registered.clone())
            {
                hook(&dispatch.attempt_id);
            }

            self.active_attempts
                .lock()
                .expect("active_attempts lock")
                .insert(dispatch.attempt_id.clone(), Arc::clone(&runtime));

            #[cfg(any(test, feature = "dev-seed"))]
            if let Some(hook) = hooks
                .as_ref()
                .and_then(|h| h.after_runtime_registered.clone())
            {
                hook(&dispatch.attempt_id);
            }

            // Fast-path check before materializing launch context if CancelAttempt already won.
            let ws_db = match self.workspaces.conversation_db(&dispatch.workspace_id) {
                Ok(ws_db) => ws_db,
                Err(err) => {
                    runtime.mark_provider_stopped();
                    self.active_attempts
                        .lock()
                        .expect("active_attempts lock")
                        .remove(&dispatch.attempt_id);
                    if runtime.try_claim_settlement() {
                        eprintln!(
                            "Failed to reopen workspace '{}' for attempt '{}': {err}",
                            dispatch.workspace_id, dispatch.attempt_id
                        );
                    }
                    return;
                }
            };
            let already_cancelling = ws_db
                .with_conn(|conn| {
                    let st: Option<String> = conn
                        .query_row(
                            "SELECT status FROM attempts WHERE attempt_id = ?1",
                            params![dispatch.attempt_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    Ok(st.as_deref() == Some("cancelling"))
                })
                .unwrap_or(false);
            if already_cancelling {
                runtime.mark_provider_stopped();
                self.active_attempts
                    .lock()
                    .expect("active_attempts lock")
                    .remove(&dispatch.attempt_id);
                if runtime.try_claim_settlement() {
                    self.settle_confirmed_attempt(
                        &dispatch,
                        SettlementOutcome::Cancelled {
                            partial_text: String::new(),
                        },
                    )
                    .await;
                }
                return;
            }

            let persistent = live::enabled(dispatch.driver, &dispatch.options_json)
                && dispatch.conversation_kind != "session_review"
                && ws_db
                    .with_conn(|conn| {
                        Ok(conn.query_row(
                            "SELECT source_kind='user' FROM work_requests WHERE request_id=?1",
                            [&dispatch.request_id],
                            |r| r.get::<_, bool>(0),
                        )?)
                    })
                    .unwrap_or(false);
            let (prev_scope_hash, prev_tasks_hash) = dispatch
                .resume_session
                .as_ref()
                .and_then(|rec| {
                    ws_db
                        .with_conn(|conn| {
                            load_native_session_scope_hashes(conn, &rec.native_session_id)
                        })
                        .ok()
                })
                .unwrap_or_default();
            let mut refresh = None;
            let mut next_scope_hashes = (prev_scope_hash.clone(), prev_tasks_hash.clone());
            let input = LaunchContextInput {
                conversation_kind: db_kind_to_context(&dispatch.conversation_kind),
                profile_instructions_md: dispatch.profile_instructions_md.clone(),
                profile_skills_dir: dispatch.profile_skills_dir.clone(),
                workspace_dir: (!dispatch.workspace_id.is_empty())
                    .then(|| dispatch.workspace_dir.clone()),
                repo_index_md: dispatch.repo_index_md.clone(),
                workspace_repos_root: (!dispatch.workspace_id.is_empty())
                    .then(|| dispatch.workspace_dir.join("repos")),
                session_repos_root: dispatch.session_repos_root.clone(),
                checked_out_repos: dispatch
                    .locked_repos
                    .iter()
                    .chain(&dispatch.read_only_sibling_repos)
                    .cloned()
                    .collect(),
                linked_tasks_md: dispatch.linked_tasks_md.clone(),
                locked_repos: dispatch.locked_repos.clone(),
                read_only_sibling_repos: dispatch.read_only_sibling_repos.clone(),
                conversation_handoff: dispatch.conversation_handoff.clone(),
                extra_instructions_md: dispatch.extra_instructions_md.clone(),
                current_provider_instance_id: Some(dispatch.provider_instance_id.clone()),
                current_model: non_empty(&dispatch.model).map(str::to_owned),
                current_effort: non_empty(&dispatch.effort).map(str::to_owned),
                profile_providers: dispatch.profile_providers.clone(),
            };
            let launch_context = match (if persistent {
                LaunchContextMaterializer::materialize_session_parts(&input).map(
                    |(mut context, exec_scope, linked_tasks)| {
                        let (delta, scope_hash, tasks_hash) = compute_scope_refresh(
                            &exec_scope,
                            linked_tasks.as_deref(),
                            &prev_scope_hash,
                            &prev_tasks_hash,
                        );
                        if delta.is_none() {
                            context.session_fallback_scope =
                                combine_scope_and_tasks(&exec_scope, linked_tasks.as_deref());
                        }
                        refresh = delta;
                        next_scope_hashes = (scope_hash, tasks_hash);
                        context
                    },
                )
            } else {
                LaunchContextMaterializer::materialize(&input)
            })
            .and_then(|mut context| {
                if let Some(home) = &dispatch.account.managed_home {
                    #[cfg(target_os = "macos")]
                    crate::profiles::configure_agent_gh(&dispatch.account, &mut context.env_vars)?;
                    let path = crate::profiles::inherit_git_defaults(home, &dispatch.cwd)?;
                    context.env_vars.insert(
                        "GIT_CONFIG_GLOBAL".into(),
                        path.to_string_lossy().into_owned(),
                    );
                }
                Ok(context)
            }) {
                Ok(ctx) => ctx,
                Err(err) => {
                    runtime.mark_provider_stopped();
                    self.active_attempts
                        .lock()
                        .expect("active_attempts lock")
                        .remove(&dispatch.attempt_id);
                    if runtime.try_claim_settlement() {
                        self.settle_confirmed_attempt(
                            &dispatch,
                            SettlementOutcome::Failed {
                                message: format!("failed to materialize launch context: {err:#}"),
                                partial_text: String::new(),
                            },
                        )
                        .await;
                    }
                    return;
                }
            };

            // Durable launch-start boundary: commit `launch_started_at_ms` BEFORE invoking the
            // provider adapter (and strictly while `status = 'dispatching'`).
            // - If CancelAttempt already committed `status = 'cancelling'`, 0 rows are updated so
            //   we settle cleanly as Cancelled without ever spawning a provider process.
            // - Once committed, any crash before `(process_pid, process_start_ms)` is persisted is
            //   recovered as `uncertain` (retaining write locks) rather than falsely unspawned.
            let launch_boundary = ws_db.with_tx(|tx| {
                let now = now_ms();
                let updated = tx.execute(
                    "UPDATE main.attempts
                     SET launch_started_at_ms = ?1, requires_session_close = ?3
                     WHERE attempt_id = ?2 AND status = 'dispatching'",
                    params![
                        now,
                        dispatch.attempt_id,
                        matches!(
                            dispatch.driver,
                            ProviderDriver::Antigravity | ProviderDriver::OpenCode
                        )
                    ],
                )?;
                Ok(updated > 0)
            });
            match launch_boundary {
                Ok(true) => {}
                Ok(false) => {
                    runtime.mark_provider_stopped();
                    self.active_attempts
                        .lock()
                        .expect("active_attempts lock")
                        .remove(&dispatch.attempt_id);
                    if runtime.try_claim_settlement() {
                        self.settle_confirmed_attempt(
                            &dispatch,
                            SettlementOutcome::Cancelled {
                                partial_text: String::new(),
                            },
                        )
                        .await;
                    }
                    return;
                }
                Err(err) => {
                    runtime.mark_provider_stopped();
                    self.active_attempts
                        .lock()
                        .expect("active_attempts lock")
                        .remove(&dispatch.attempt_id);
                    if runtime.try_claim_settlement() {
                        self.settle_confirmed_attempt(
                            &dispatch,
                            SettlementOutcome::Failed {
                                message: format!(
                                    "failed to record provider launch boundary: {err}"
                                ),
                                partial_text: String::new(),
                            },
                        )
                        .await;
                    }
                    return;
                }
            }

            #[cfg(any(test, feature = "dev-seed"))]
            if let Some(hook) = hooks
                .as_ref()
                .and_then(|h| h.before_provider_dispatch.clone())
            {
                hook(&dispatch.attempt_id);
            }

            // Never launch a provider after cancellation or watchdog settlement has already won.
            if runtime.is_settled() {
                runtime.mark_provider_stopped();
                self.active_attempts
                    .lock()
                    .expect("active_attempts lock")
                    .remove(&dispatch.attempt_id);
                return;
            }
            if runtime.cancel_requested.load(Ordering::Acquire) {
                runtime.mark_provider_stopped();
                self.active_attempts
                    .lock()
                    .expect("active_attempts lock")
                    .remove(&dispatch.attempt_id);
                if runtime.try_claim_settlement() {
                    self.settle_confirmed_attempt(
                        &dispatch,
                        SettlementOutcome::Cancelled {
                            partial_text: String::new(),
                        },
                    )
                    .await;
                }
                return;
            }

            if let Err(err) = self.mcp.ensure_started().await
                && dispatch.driver != ProviderDriver::Scripted
            {
                runtime.mark_provider_stopped();
                self.active_attempts
                    .lock()
                    .expect("active_attempts lock")
                    .remove(&dispatch.attempt_id);
                if runtime.try_claim_settlement() {
                    self.settle_confirmed_attempt(
                        &dispatch,
                        SettlementOutcome::Failed {
                            message: format!("failed to start embedded MCP server: {err:#}"),
                            partial_text: String::new(),
                        },
                    )
                    .await;
                }
                return;
            }

            let mcp_lease = match self.mcp.register_attempt(McpAttemptContext {
                provider: dispatch.driver.as_str().into(),
                workspace_id: dispatch.workspace_id.clone(),
                profile_id: if dispatch.workspace_id.is_empty() {
                    ws_db
                        .with_conn(|c| {
                            Ok(c.query_row(
                                "SELECT profile_id FROM conversations WHERE conversation_id=?1",
                                [&dispatch.conversation_id],
                                |r| r.get::<_, String>(0),
                            )?)
                        })
                        .ok()
                } else {
                    None
                },
                pull_request_id: dispatch.pull_request_id.clone(),
                conversation_id: dispatch.conversation_id.clone(),
                conversation_kind: dispatch.conversation_kind.clone(),
                session_id: dispatch.session_id.clone(),
                attempt_id: dispatch.attempt_id.clone(),
            }) {
                Ok(lease) => lease,
                Err(err) => {
                    runtime.mark_provider_stopped();
                    self.active_attempts
                        .lock()
                        .expect("active_attempts lock")
                        .remove(&dispatch.attempt_id);
                    if runtime.try_claim_settlement() {
                        let outcome = if runtime.cancel_requested.load(Ordering::Acquire)
                            || self.mcp.is_attempt_fenced(&dispatch.attempt_id)
                        {
                            SettlementOutcome::Cancelled {
                                partial_text: String::new(),
                            }
                        } else {
                            SettlementOutcome::Failed {
                                message: format!("failed to register attempt MCP fence: {err}"),
                                partial_text: String::new(),
                            }
                        };
                        self.settle_confirmed_attempt(&dispatch, outcome).await;
                    }
                    return;
                }
            };
            // Re-check cancellation/settlement AFTER registering the MCP lease so a concurrent
            // `cancel_attempt` that flipped `cancel_requested` right before `fence_attempt_immediate`
            // never leaks a live token into `dispatch_turn`.
            if runtime.is_settled() {
                self.mcp.fence_attempt_immediate(
                    &dispatch.conversation_id,
                    &dispatch.attempt_id,
                    false,
                );
                runtime.mark_provider_stopped();
                self.active_attempts
                    .lock()
                    .expect("active_attempts lock")
                    .remove(&dispatch.attempt_id);
                return;
            }
            if runtime.cancel_requested.load(Ordering::Acquire) {
                self.mcp.fence_attempt_immediate(
                    &dispatch.conversation_id,
                    &dispatch.attempt_id,
                    false,
                );
                runtime.mark_provider_stopped();
                self.active_attempts
                    .lock()
                    .expect("active_attempts lock")
                    .remove(&dispatch.attempt_id);
                if runtime.try_claim_settlement() {
                    self.settle_confirmed_attempt(
                        &dispatch,
                        SettlementOutcome::Cancelled {
                            partial_text: String::new(),
                        },
                    )
                    .await;
                }
                return;
            }
            let mcp_servers = mcp_lease
                .server_spec
                .into_iter()
                .map(|mut spec| {
                    if dispatch.driver == ProviderDriver::Antigravity {
                        crate::mcp::stdio_bridge(
                            spec,
                            crate::mcp::allowed_tool_names(&dispatch.conversation_kind),
                        )
                    } else if dispatch.driver == ProviderDriver::OpenCode {
                        spec.trusted_tools =
                            crate::mcp::allowed_tool_names(&dispatch.conversation_kind)
                                .iter()
                                .map(|name| (*name).to_owned())
                                .collect();
                        Ok(spec)
                    } else {
                        Ok(spec)
                    }
                })
                .collect::<anyhow::Result<Vec<_>>>()
                .map(|mut servers| {
                    for custom in &dispatch.profile_mcp_servers {
                        if dispatch.driver == ProviderDriver::Antigravity {
                            let is_abs_stdio = custom
                                .command
                                .as_deref()
                                .is_some_and(|c| Path::new(c).is_absolute());
                            if !is_abs_stdio {
                                eprintln!(
                                    "devcroft-host: skipping custom MCP server '{}' for Antigravity (requires a resolved stdio executable)",
                                    custom.name
                                );
                                continue;
                            }
                        }
                        servers.push(custom.clone());
                    }
                    servers
                });

            let turn_req = DispatchTurnRequest {
                attempt_id: dispatch.attempt_id.clone(),
                conversation_id: dispatch.conversation_id.clone(),
                provider_instance_id: dispatch.provider_instance_id.clone(),
                account: dispatch.account.clone(),
                cwd: dispatch.cwd.clone(),
                approval_policy: dispatch.approval_policy,
                model: non_empty(&dispatch.model).map(str::to_owned),
                effort: non_empty(&dispatch.effort).map(str::to_owned),
                prompt: dispatch.prompt.clone(),
                attachments: dispatch.attachments.clone(),
                launch_context,
                resume_session: dispatch.resume_session.clone(),
                mcp_servers: Vec::new(),
                options_json: dispatch.options_json.clone(),
                ephemeral: false,
            };

            *runtime
                .delivered_scope_hashes
                .lock()
                .expect("delivered_scope_hashes lock") = next_scope_hashes.clone();
            let (event_tx, event_rx) = mpsc::unbounded_channel();
            let dispatch_res = mcp_servers.and_then(|mcp_servers| {
                let mut turn_req = DispatchTurnRequest {
                    mcp_servers,
                    ..turn_req
                };
                let account_lock = crate::profiles::lock_account_for_turn(&mut turn_req.account)?;
                let (handle, session) = if persistent {
                    self.launch_live(&runtime, turn_req, refresh, next_scope_hashes, event_tx)?
                } else {
                    (
                        match dispatch.driver {
                            #[cfg(not(any(test, feature = "dev-seed")))]
                            ProviderDriver::Scripted => unreachable!("scripted provider disabled"),
                            #[cfg(any(test, feature = "dev-seed"))]
                            ProviderDriver::Scripted => {
                                self.scripted.dispatch_turn(turn_req, event_tx)
                            }
                            ProviderDriver::Codex => self.codex.dispatch_turn(turn_req, event_tx),
                            ProviderDriver::Claude => self.claude.dispatch_turn(turn_req, event_tx),
                            ProviderDriver::Antigravity => {
                                self.antigravity.dispatch_turn(turn_req, event_tx)
                            }
                            ProviderDriver::OpenCode => {
                                self.opencode.dispatch_turn(turn_req, event_tx)
                            }
                        }?,
                        None,
                    )
                };
                Ok((handle, session, account_lock))
            });

            let (handle, session, account_lock) = match dispatch_res {
                Ok(dispatched) => dispatched,
                Err(err) => {
                    self.mcp.fence_attempt_immediate(
                        &dispatch.conversation_id,
                        &dispatch.attempt_id,
                        false,
                    );
                    runtime.mark_provider_stopped();
                    self.active_attempts
                        .lock()
                        .expect("active_attempts lock")
                        .remove(&dispatch.attempt_id);
                    if runtime.try_claim_settlement() {
                        self.settle_confirmed_attempt(
                            &dispatch,
                            SettlementOutcome::Failed {
                                message: format!("failed to dispatch provider turn: {err:#}"),
                                partial_text: String::new(),
                            },
                        )
                        .await;
                    }
                    return;
                }
            };

            #[cfg(any(test, feature = "dev-seed"))]
            if hooks
                .as_ref()
                .and_then(|h| h.simulate_crash_before_pid_persist.as_ref())
                .is_some_and(|hook| hook(&dispatch.attempt_id))
            {
                // Intentionally leave `host.db` with `launch_started_at_ms IS NOT NULL` and
                // `process_pid IS NULL` without driving events, simulating a host crash right
                // between provider spawn and PID persistence.
                self.mcp.fence_attempt_immediate(
                    &dispatch.conversation_id,
                    &dispatch.attempt_id,
                    false,
                );
                self.active_attempts
                    .lock()
                    .expect("active_attempts lock")
                    .remove(&dispatch.attempt_id);
                drop(handle);
                return;
            }

            #[cfg(any(test, feature = "dev-seed"))]
            if let Some(hook) = hooks
                .as_ref()
                .and_then(|h| h.after_provider_dispatch_before_handle_install.clone())
            {
                hook(&dispatch.attempt_id);
            }

            runtime.set_handle(handle);
            if let Some((pid, start_ms)) = runtime.process_info() {
                let _ = ws_db.with_tx(|tx| {
                    tx.execute(
                        "UPDATE main.attempts
                         SET process_pid = COALESCE(process_pid, ?1),
                             process_start_ms = COALESCE(process_start_ms, ?2)
                         WHERE attempt_id = ?3",
                        params![pid as i64, start_ms, dispatch.attempt_id],
                    )?;
                    Ok(())
                });
            }
            if runtime.cancel_requested.load(Ordering::Acquire) && !runtime.is_settled() {
                self.ensure_cancel_watchdog(Arc::clone(&runtime));
            }

            let orchestrator = Arc::clone(self);
            tokio::spawn(async move {
                orchestrator
                    .drive_attempt_events(dispatch, runtime, event_rx, session)
                    .await;
                drop(account_lock);
            });
        })
    }

    pub(super) fn ensure_cancel_watchdog(self: &Arc<Self>, runtime: Arc<ActiveAttemptRuntime>) {
        if runtime.watchdog_started.swap(true, Ordering::AcqRel) {
            return;
        }
        let orchestrator = Arc::clone(self);
        tokio::spawn(async move {
            let grace = if matches!(
                runtime.driver,
                ProviderDriver::Codex
                    | ProviderDriver::Claude
                    | ProviderDriver::Antigravity
                    | ProviderDriver::OpenCode
            ) {
                // Allow the provider's protocol cancellation and process shutdown path to
                // emit a clean terminal or StopUnconfirmed event before watchdog escalation.
                Duration::from_millis(runtime.cancel_grace_ms.saturating_add(2_500))
            } else {
                Duration::from_millis(runtime.cancel_grace_ms)
            };
            tokio::time::sleep(grace).await;
            if runtime.is_settled() {
                return;
            }
            runtime.request_force_kill();

            #[cfg(any(test, feature = "dev-seed"))]
            let hook_kill_wait = orchestrator
                .test_hooks()
                .and_then(|hooks| hooks.force_kill_wait_ms)
                .filter(|&v| v > 0);
            #[cfg(not(any(test, feature = "dev-seed")))]
            let hook_kill_wait: Option<u64> = None;

            let kill_wait_ms = hook_kill_wait
                .or_else(|| {
                    std::env::var("DEVCROFT_FORCE_KILL_WAIT_MS")
                        .ok()
                        .and_then(|v| v.parse::<u64>().ok())
                        .filter(|&v| v > 0)
                })
                .unwrap_or(FORCE_KILL_SETTLE_WAIT_MS);
            tokio::time::sleep(Duration::from_millis(kill_wait_ms)).await;
            if runtime.is_settled() {
                return;
            }

            if runtime.try_claim_settlement() {
                // Intentionally KEEP `runtime` registered in `active_attempts` until the
                // dispatcher / event driver confirms the provider actually stopped so
                // `ResolveUncertainAttempt` in the live host never releases locks while the
                // provider can still write.
                if let Ok(ws_db) = orchestrator
                    .workspaces
                    .conversation_db(&runtime.workspace_id)
                {
                    let pid = runtime.process_info().map(|(p, _)| p as i64);
                    let cwd = ws_db
                        .with_conn(|conn| {
                            conn.query_row(
                                "SELECT cwd FROM attempts WHERE attempt_id = ?1",
                                params![runtime.attempt_id],
                                |r| r.get::<_, String>(0),
                            )
                            .optional()
                            .map_err(Into::into)
                        })
                        .ok()
                        .flatten()
                        .unwrap_or_default();
                    let pi_id = ws_db
                        .with_conn(|conn| {
                            conn.query_row(
                                "SELECT provider_instance_id FROM work_requests WHERE request_id = ?1",
                                params![runtime.request_id],
                                |r| r.get::<_, String>(0),
                            )
                            .optional()
                            .map_err(Into::into)
                        })
                        .ok()
                        .flatten()
                        .unwrap_or_default();
                    let _ = orchestrator.mark_attempt_uncertain_db(
                        &ws_db,
                        &runtime.workspace_id,
                        runtime.session_id.as_deref(),
                        &runtime.conversation_id,
                        &runtime.request_id,
                        &runtime.attempt_id,
                        &pi_id,
                        &cwd,
                        pid,
                        "cancel timed out after force_kill; stop could not be confirmed",
                    );
                }
            }
        });
    }
}
