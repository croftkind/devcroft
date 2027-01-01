//! One session reader serializes visible turn boundaries. Only the final
//! process-group confirmation reaches the checkpoint/lock settlement path.
use super::*;
use devcroft_agent_runtime::{
    ProviderSession, ProviderSessionHandle, SendTurnRequest, StartSessionRequest,
};
use rusqlite::Transaction;

const MAX_PROACTIVE_CHAIN_DEPTH: usize = 5;

pub(crate) fn enabled(driver: ProviderDriver, options: &str) -> bool {
    matches!(
        driver,
        ProviderDriver::Claude
            | ProviderDriver::Codex
            | ProviderDriver::Antigravity
            | ProviderDriver::OpenCode
    ) || (driver == ProviderDriver::Scripted
        && serde_json::from_str::<Value>(options).is_ok_and(|v| {
            v.get("script_spec").unwrap_or(&v)["background_tasks"]
                .as_array()
                .is_some_and(|a| !a.is_empty())
        }))
}

struct OwnerHandle(Arc<ProviderSessionHandle>, ProviderDriver);
impl ProviderTurnHandle for OwnerHandle {
    fn cancel(&self) -> anyhow::Result<()> {
        match self.1 {
            ProviderDriver::Codex | ProviderDriver::Antigravity | ProviderDriver::OpenCode => {
                self.0.cancel_turn()
            }
            _ => self.0.shutdown(true),
        }
    }
    fn force_kill(&self) -> anyhow::Result<()> {
        self.0.shutdown(true)
    }
    fn process_pid(&self) -> Option<u32> {
        self.0.process_pid()
    }
    fn answer_request(&self, id: &str, decision: &str, answer: &str) -> anyhow::Result<()> {
        self.0.answer_request(id, decision, answer)
    }
}

#[derive(Clone)]
pub(crate) struct LiveProviderSession {
    handle: Arc<ProviderSessionHandle>,
    policy: ApprovalPolicy,
    config: String,
    cwd: PathBuf,
    scratch_dir: Option<PathBuf>,
    last_scope_hash: String,
    last_tasks_hash: String,
    tasks: HashSet<String>,
    idle: bool,
    waiting_for_replay: bool,
    depth: usize,
    terminal: Option<ProviderEvent>,
}

impl Orchestrator {
    pub(crate) fn notify_live(&self, conversation: &str) {
        for rt in self.active_attempts.lock().unwrap().values() {
            if rt.conversation_id == conversation {
                rt.queued.notify_one();
            }
        }
    }

    pub(crate) fn launch_live(
        &self,
        rt: &ActiveAttemptRuntime,
        req: DispatchTurnRequest,
        refresh: Option<String>,
        scope_hashes: (String, String),
        events: mpsc::UnboundedSender<ProviderEvent>,
    ) -> anyhow::Result<(Box<dyn ProviderTurnHandle>, Option<LiveProviderSession>)> {
        let config = req.account.config_json.clone().unwrap_or_default();
        let scratch_dir = req
            .launch_context
            .env_vars
            .get("DEVCROFT_SCRATCH_DIR")
            .map(PathBuf::from);
        let start = StartSessionRequest {
            owner_attempt_id: req.attempt_id,
            conversation_id: req.conversation_id,
            provider_instance_id: req.provider_instance_id,
            account: req.account,
            cwd: req.cwd.clone(),
            model: req.model,
            effort: req.effort,
            approval_policy: req.approval_policy,
            launch_context: req.launch_context,
            resume_session: req.resume_session,
            mcp_servers: req.mcp_servers,
            options_json: String::new(),
        };
        #[cfg(any(test, feature = "dev-seed"))]
        let claude_override = self
            .test_hooks()
            .and_then(|h| h.claude_binary.clone())
            .map(ClaudeAdapter::with_binary);
        let adapter: &dyn ProviderSession = match rt.driver {
            #[cfg(any(test, feature = "dev-seed"))]
            ProviderDriver::Claude => claude_override.as_ref().unwrap_or(&self.claude),
            #[cfg(not(any(test, feature = "dev-seed")))]
            ProviderDriver::Claude => &self.claude,
            ProviderDriver::Codex => &self.codex,
            ProviderDriver::Antigravity => &self.antigravity,
            ProviderDriver::OpenCode => &self.opencode,
            #[cfg(not(any(test, feature = "dev-seed")))]
            ProviderDriver::Scripted => unreachable!("scripted provider disabled"),
            #[cfg(any(test, feature = "dev-seed"))]
            ProviderDriver::Scripted => &self.scripted,
        };
        let handle = Arc::new(adapter.start_session(start, events)?);
        handle.send_turn(SendTurnRequest {
            request_id: rt.request_id.clone(),
            prompt: req.prompt,
            attachments: req.attachments,
            turn_scope_refresh_md: refresh,
            options_json: req.options_json,
        })?;
        Ok((
            Box::new(OwnerHandle(handle.clone(), rt.driver)),
            Some(LiveProviderSession {
                handle,
                config,
                policy: req.approval_policy,
                cwd: req.cwd,
                scratch_dir,
                last_scope_hash: scope_hashes.0,
                last_tasks_hash: scope_hashes.1,
                tasks: HashSet::new(),
                idle: false,
                waiting_for_replay: false,
                depth: 0,
                terminal: None,
            }),
        ))
    }
}

impl ActiveAttemptRuntime {
    fn tx<T>(
        &self,
        host: &Orchestrator,
        f: impl FnOnce(&Transaction<'_>) -> Result<T, HostError>,
    ) -> Result<T, HostError> {
        if self.workspace_id.is_empty() {
            host.host_db.with_tx(f)
        } else {
            host.workspaces.open(&self.workspace_id)?.with_tx(f)
        }
    }
    fn publish(&self, host: &Orchestrator, event: EventEnvelope) {
        if self.workspace_id.is_empty() {
            host.events.publish_host(event)
        } else {
            host.events.publish_workspace(&self.workspace_id, event)
        }
    }
    fn task_event(&self, host: &Orchestrator, event: &ProviderEvent) -> Result<(), HostError> {
        let id = &self.conversation_id;
        let event = self.tx(host, |tx| background_event(tx, id, &self.attempt_id, event))?;
        self.publish(host, event);
        Ok(())
    }

    fn background(
        &self,
        host: &Orchestrator,
        request: &str,
        text: &str,
        progress: &str,
        steps: &[trace::TurnStep],
    ) -> Result<(), HostError> {
        let id = &self.conversation_id;
        let owner = &self.attempt_id;
        let now = now_ms();
        let scope = format!("conversation:{id}");
        let (item, transition, proactive) = self.tx(host, |tx| {
            let changed = tx.execute(
                "UPDATE main.attempts SET status='background_running'
                 WHERE attempt_id=?1 AND status='running'",
                [owner],
            )?;
            if changed != 1 {
                return Err(HostError::FailedPrecondition(
                    "owner no longer running".into(),
                ));
            }
            let proactive: bool = tx.query_row(
                "UPDATE main.work_requests SET status='completed',updated_at_ms=?2
                 WHERE request_id=?3 AND owner_attempt_id=?1 AND status='running'
                 RETURNING source_kind='provider_proactive'",
                params![owner, now, request],
                |r| r.get(0),
            )?;
            let item_id = format!("item-{}", Uuid::new_v4());
            let kind = "message";
            let mut metadata =
                json!({"request_id":request,"status":"completed","progress":progress});
            if !steps.is_empty() {
                metadata["steps"] = json!(steps);
                metadata["observed_exit_codes"] = json!(true);
            }
            let seq: i64 = tx.query_row(
                "INSERT INTO main.timeline_items(item_id,conversation_id,item_seq,role,kind,
                    content,anchors_json,attempt_id,metadata_json,created_at_ms)
                 SELECT ?1,?2,COALESCE(MAX(item_seq),0)+1,'assistant',?3,?4,'[]',?5,?6,?7
                 FROM timeline_items WHERE conversation_id=?2 RETURNING item_seq",
                params![item_id, id, kind, text, owner, metadata.to_string(), now],
                |r| r.get(0),
            )?;
            tx.execute(
                "UPDATE main.conversations SET revision=revision+1,updated_at_ms=?1
                        WHERE conversation_id=?2",
                params![now, id],
            )?;
            let item = append_stream_event(
                tx,
                &scope,
                "timeline_item_added",
                &json!({
                    "conversation_id":id,"item_id":item_id,"item_seq":seq,"role":"assistant",
                    "kind":kind,"attempt_id":owner,"request_id":request
                }),
            )?;
            let transition = append_stream_event(
                tx,
                &scope,
                "attempt_background_running",
                &json!({
                    "conversation_id":id,"attempt_id":owner,"request_id":request
                }),
            )?;
            Ok((item, transition, proactive))
        })?;
        self.publish(host, item);
        self.publish(host, transition);
        let _ = host.inbox.upsert_live_item(
            &self.workspace_id,
            self.session_id.as_deref().unwrap_or_default(),
            id,
            COMPLETION_SOURCE,
            request,
            "info",
            if proactive {
                crate::inbox::BACKGROUND_TITLE
            } else {
                COMPLETION_TITLE
            },
            &truncate_summary(text),
        );
        Ok(())
    }
}

struct ClaimedTurn {
    request: SendTurnRequest,
    event: EventEnvelope,
    scope_hashes: Option<(String, String)>,
}

impl LiveProviderSession {
    // Claim a visible request under the same SQLite transaction as the cleanup
    // and owner checks. A queued request that cannot reuse this scope stays put.
    async fn admit(
        &mut self,
        host: &Arc<Orchestrator>,
        rt: &Arc<ActiveAttemptRuntime>,
        current: &mut String,
        trigger: Option<&str>,
    ) -> Result<(), HostError> {
        let mut live = self.clone();
        let rt = rt.clone();
        let trigger = trigger.map(str::to_owned);
        let mut request = current.clone();
        let (updated, next, result) = host
            .worker(move |host| {
                let result = live.admit_blocking(host, &rt, &mut request, trigger.as_deref());
                Ok((live, request, result))
            })
            .await?;
        *self = updated;
        *current = next;
        result
    }

    fn admit_blocking(
        &mut self,
        host: &Orchestrator,
        rt: &ActiveAttemptRuntime,
        current: &mut String,
        trigger: Option<&str>,
    ) -> Result<(), HostError> {
        let proactive = trigger.is_some();
        let owner = &rt.attempt_id;
        let id = &rt.conversation_id;
        if !self.idle
            || rt.cancel_requested.load(Ordering::Acquire)
            || (proactive && self.depth >= MAX_PROACTIVE_CHAIN_DEPTH)
        {
            return Err(HostError::FailedPrecondition(
                "proactive admission denied".into(),
            ));
        }
        let ws = host.workspaces.conversation_db(&rt.workspace_id)?;
        let prepared = if proactive {
            None
        } else {
            loop {
                let next = ws.with_conn(|conn| {
                    Ok(conn.query_row(
                        "SELECT request_id,anchors_json,prompt FROM work_requests
                         WHERE conversation_id=?1 AND status='queued' ORDER BY created_at_ms,rowid LIMIT 1",
                        [id], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?)),
                    ).optional()?)
                })?;
                let Some((request, anchors, prompt)) = next else {
                    return Ok(());
                };
                if let Some(files) =
                    super::admission::resolve_queued(&ws, &host.events, id, &request, &anchors)?
                {
                    let mut prompt = prompt_with_artifact_anchors(prompt, &anchors);
                    ws.with_conn(|conn| {
                        briefing::recheck_wake(conn, id, &request, &mut prompt)?;
                        super::warm::restore_after_compact(conn, id, &request, &mut prompt)
                    })?;
                    break Some(SendTurnRequest {
                        request_id: request,
                        prompt,
                        attachments: files,
                        ..Default::default()
                    });
                }
            }
        };
        let claim = {
            let _admission = host.workspaces.admission.read().unwrap();
            rt.tx(host, |tx| self.claim(tx, rt, trigger, prepared))?
        };
        if let Some(ClaimedTurn {
            request: turn,
            event,
            scope_hashes: next_hashes,
        }) = claim
        {
            *current = turn.request_id.clone();
            rt.publish(host, event);
            if proactive && !host.mcp.resume_turn_calls(id, owner) {
                return Err(HostError::FailedPrecondition("MCP owner fenced".into()));
            }
            self.idle = false;
            if proactive {
                self.depth += 1;
                self.handle.admit_proactive_turn()?;
            } else {
                if let Some((scope_hash, tasks_hash)) = next_hashes {
                    self.last_scope_hash = scope_hash.clone();
                    self.last_tasks_hash = tasks_hash.clone();
                    *rt.delivered_scope_hashes
                        .lock()
                        .expect("delivered_scope_hashes lock") = (scope_hash, tasks_hash);
                }
                self.waiting_for_replay = true;
                self.depth = 0;
                self.handle.send_turn(turn)?;
            }
        }
        Ok(())
    }
    fn claim(
        &self,
        tx: &Transaction<'_>,
        rt: &ActiveAttemptRuntime,
        trigger: Option<&str>,
        prepared: Option<SendTurnRequest>,
    ) -> Result<Option<ClaimedTurn>, HostError> {
        let proactive = trigger.is_some();
        let owner = &rt.attempt_id;
        let id = &rt.conversation_id;

        let running: bool = tx.query_row(
            "SELECT status='background_running' AND cwd=?2 FROM attempts WHERE attempt_id=?1",
            params![owner, self.cwd.to_string_lossy()],
            |r| r.get(0),
        )?;
        if !running {
            return Err(HostError::FailedPrecondition(
                "inactive execution owner".into(),
            ));
        }
        let mut locked = Vec::new();
        let mut refresh = None;
        let mut next_hashes = None;
        if let Some(session) = &rt.session_id {
            let phase: String = tx.query_row(
                "SELECT cleanup_phase FROM sessions WHERE session_id=?1",
                [session],
                |r| r.get(0),
            )?;
            if phase != "active" {
                return Err(HostError::FailedPrecondition("session cleanup".into()));
            }
            let mut repos = tx.prepare(
                "SELECT w.repo_name,s.write_lock_attempt_id FROM session_repos s
                     JOIN checkout_repos w USING(workspace_repo_id)
                     WHERE s.session_id=?1 AND s.checkout_phase='ready' ORDER BY w.repo_name",
            )?;
            let mut sibling = Vec::new();
            for row in repos.query_map([session], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
            })? {
                let (name, lock) = row?;
                if lock.as_ref() == Some(owner) {
                    locked.push(name)
                } else {
                    sibling.push(name)
                }
            }
            let input = LaunchContextInput {
                execution_cwd: Some(self.cwd.clone()),
                scratch_dir: self.scratch_dir.clone(),
                session_repos_root: Some(self.cwd.clone()),
                checked_out_repos: locked.iter().chain(&sibling).cloned().collect(),
                locked_repos: locked.clone(),
                read_only_sibling_repos: sibling,
                linked_tasks_md: crate::tasks::launch_context(tx, session)?,
                ..Default::default()
            };
            let (_, exec_scope, linked_tasks) =
                LaunchContextMaterializer::materialize_session_parts(&input)?;
            let (delta, scope_hash, tasks_hash) = compute_scope_refresh(
                &exec_scope,
                linked_tasks.as_deref(),
                &self.last_scope_hash,
                &self.last_tasks_hash,
            );
            refresh = delta;
            next_hashes = Some((scope_hash, tasks_hash));
        }
        let now = now_ms();
        let turn = if let Some(task_id) = trigger {
            let request_id = format!("wr-{}", Uuid::new_v4());
            let clean_task_id = trace::provider_id(task_id);
            tx.execute("INSERT INTO main.work_requests(request_id,command_id,conversation_id,source_kind,
                        provider_instance_id,model,effort,options_json,prompt,status,owner_attempt_id,created_at_ms,updated_at_ms)
                     SELECT ?1,?1,conversation_id,'provider_proactive',provider_instance_id,model,effort,
                        ?5,'','running',?2,?3,?3 FROM work_requests WHERE request_id=?4",
                    params![request_id,owner,now,rt.request_id,json!({"trigger_task_id":clean_task_id}).to_string()])?;
            SendTurnRequest {
                request_id,
                ..Default::default()
            }
        } else {
            let targets = if !rt.workspace_id.is_empty() {
                "w.target_repos_json"
            } else {
                "'[]'"
            };
            let candidate = tx
                .query_row(
                    &format!(
                        "SELECT w.request_id,w.options_json,{targets},
                            w.source_kind='user' AND w.provider_instance_id=o.provider_instance_id
                            AND w.model=o.model AND w.effort=o.effort
                     FROM work_requests w JOIN work_requests o ON o.request_id=?1
                     WHERE w.conversation_id=?2 AND w.status='queued'
                     ORDER BY w.created_at_ms,w.rowid LIMIT 1"
                    ),
                    params![rt.request_id, id],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, bool>(3)?,
                        ))
                    },
                )
                .optional()?;
            let Some((request_id, options_json, targets, true)) = candidate else {
                return Ok(None);
            };
            let Some(prepared) = prepared.filter(|turn| turn.request_id == request_id) else {
                rt.queued.notify_one();
                return Ok(None);
            };
            let instance = ProviderInstance {
                config_json: self.config.clone(),
                ..Default::default()
            };
            if resolve_approval_policy(&options_json, &instance) != self.policy
                || serde_json::from_str::<Vec<String>>(&targets)?
                    .iter()
                    .any(|repo| !locked.contains(repo))
            {
                return Ok(None);
            }
            tx.execute("UPDATE main.work_requests SET status='running',owner_attempt_id=?1,updated_at_ms=?2
                     WHERE request_id=?3",params![owner,now,request_id])?;
            promote_admitted_user_item_in_tx(tx, id, &request_id, now)?;
            if prepared.prompt.trim() == "/compact" {
                // Recompute against the last delivered hashes on the next ordinary turn.
                next_hashes = None;
                refresh = None;
            }
            SendTurnRequest {
                options_json,
                turn_scope_refresh_md: refresh,
                ..prepared
            }
        };
        tx.execute(
            "UPDATE main.attempts SET status='running' WHERE attempt_id=?1",
            [owner],
        )?;
        let event = append_stream_event(
            tx,
            &format!("conversation:{id}"),
            "attempt_running",
            &json!({
                "conversation_id":id,"attempt_id":owner,"request_id":turn.request_id,
                "provider_proactive":proactive
            }),
        )?;
        Ok(Some(ClaimedTurn {
            request: turn,
            event,
            scope_hashes: next_hashes,
        }))
    }
}

async fn persist_task(
    host: &Arc<Orchestrator>,
    rt: &Arc<ActiveAttemptRuntime>,
    event: &ProviderEvent,
) -> Result<(), HostError> {
    let rt = rt.clone();
    let event = event.clone();
    host.worker(move |host| rt.task_event(host, &event)).await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn next(
    host: &Arc<Orchestrator>,
    rt: &Arc<ActiveAttemptRuntime>,
    session: &mut Option<LiveProviderSession>,
    rx: &mut mpsc::UnboundedReceiver<ProviderEvent>,
    current: &mut String,
    stream: &mut String,
    text_sanitizer: &mut devcroft_agent_runtime::redaction::StreamSanitizer,
    thought_sanitizer: &mut devcroft_agent_runtime::redaction::StreamSanitizer,
) -> Option<ProviderEvent> {
    use ProviderEvent::*;
    let Some(live) = session else {
        return rx.recv().await;
    };
    loop {
        let event = tokio::select! {
            biased;
            event=rx.recv()=>event.unwrap_or_else(||SessionStopUnconfirmed{process_pid:live.handle.process_pid().unwrap_or_default(),message:"session channel closed before stop confirmation".into()}),
            _=rt.queued.notified(),if live.idle && live.terminal.is_none() && !live.tasks.is_empty()=>{
                if let Err(err)=live.admit(host,rt,current,None).await{
                    live.terminal=Some(Failed{message:err.to_string()});let _=live.handle.shutdown(true);
                }
                continue
            }
            // Allow the provider to report a wake after its final notification.
            // No synthetic turn is ever injected.
            _=tokio::time::sleep(Duration::from_secs(5)),if live.idle && live.tasks.is_empty() && live.terminal.is_none()=>{
                live.terminal=Some(Completed{final_text:String::new()});let _=live.handle.shutdown(false);continue
            }
        };
        match event {
            SessionClosed | SessionStopUnconfirmed { .. } => {
                let _ = persist_task(host, rt, &event).await;
                if matches!(event, SessionStopUnconfirmed { .. }) {
                    return Some(event);
                }
                return Some(if rt.cancel_requested.load(Ordering::Acquire) {
                    Cancelled
                } else {
                    live.terminal.take().unwrap_or_else(|| Failed {
                        message: "unexpected provider shutdown".into(),
                    })
                });
            }
            _ if live.terminal.is_some() => continue,
            _ => {}
        }
        let result: Result<(), HostError> = match &event {
            BackgroundTaskStarted { task_id, .. } => {
                live.tasks.insert(task_id.clone());
                persist_task(host, rt, &event).await
            }
            BackgroundTaskUpdated { .. } => persist_task(host, rt, &event).await,
            BackgroundTaskCompleted { task_id, .. } => {
                live.tasks.remove(task_id);
                persist_task(host, rt, &event).await
            }
            Acknowledged { .. } if live.waiting_for_replay => {
                live.waiting_for_replay = false;
                if host
                    .mcp
                    .resume_turn_calls(&rt.conversation_id, &rt.attempt_id)
                {
                    return Some(event);
                }
                Err(HostError::FailedPrecondition("MCP owner fenced".into()))
            }
            ProactiveTurnPending {
                trigger_task_id, ..
            } => {
                #[cfg(any(test, feature = "dev-seed"))]
                if let Some((entered, release)) = host
                    .test_hooks()
                    .and_then(|h| h.proactive_admission.clone())
                {
                    entered.notify_one();
                    release.notified().await;
                }
                live.admit(
                    host,
                    rt,
                    current,
                    Some(trigger_task_id.as_deref().unwrap_or_default()),
                )
                .await
            }
            TurnCompleted { final_text } => {
                if !host
                    .mcp
                    .pause_turn_calls(&rt.conversation_id, &rt.attempt_id, mcp_drain_timeout())
                    .await
                {
                    Err(HostError::FailedPrecondition(
                        "MCP turn drain failed".into(),
                    ))
                } else if live.tasks.is_empty() {
                    live.terminal = Some(Completed {
                        final_text: trace::redact_image(final_text.clone()),
                    });
                    let _ = live.handle.shutdown(false);
                    Ok(())
                } else {
                    let now = now_ms();
                    let tail_thought = thought_sanitizer.finish();
                    if !tail_thought.is_empty() {
                        rt.live_trace
                            .lock()
                            .expect("live_trace lock")
                            .push_thought(&tail_thought, now);
                    }
                    let tail_text = text_sanitizer.finish();
                    if !tail_text.is_empty() {
                        stream.push_str(&tail_text);
                        rt.live_trace
                            .lock()
                            .expect("live_trace lock")
                            .push_text(&tail_text, now);
                    }
                    let clean_final = trace::redact_image(final_text.clone());
                    let clean_stream = trace::redact_image(stream.clone());
                    let outcome = SettlementOutcome::completed(&clean_stream, clean_final.clone());
                    let text = if clean_final.is_empty() {
                        clean_stream
                    } else {
                        clean_final
                    };
                    let steps = rt.finalize_trace(&text, now);
                    let rt_bg = rt.clone();
                    let request = current.clone();
                    let result = host
                        .worker(move |host| {
                            rt_bg.background(host, &request, &text, outcome.progress(), &steps)
                        })
                        .await;
                    stream.clear();
                    live.idle = true;
                    rt.queued.notify_one();
                    result
                }
            }
            TurnFailed { message } => Err(HostError::FailedPrecondition(trace::redact_image(
                message.clone(),
            ))),
            TurnCancelled => {
                live.terminal = Some(Cancelled);
                let _ = live.handle.shutdown(true);
                Ok(())
            }
            _ => return Some(event),
        };
        if let Err(err) = result {
            // A wake can beat a submitted user frame to stdout. Never charge
            // its output to that user or open the MCP gate before replay.
            if live.waiting_for_replay
                && matches!(event, ProactiveTurnPending { .. })
                && !rt.cancel_requested.load(Ordering::Acquire)
            {
                let rt = rt.clone();
                let request = current.clone();
                let original = rt.request_id.clone();
                if host
                    .worker(move |host| {
                        rt.tx(host, |tx| {
                            Ok(tx.execute(
                                "UPDATE main.work_requests SET status='queued',owner_attempt_id=NULL
                     WHERE request_id=?1 AND status='running' AND owner_attempt_id=?2",
                                params![request, rt.attempt_id],
                            )?)
                        })
                    })
                    .await
                    .is_ok_and(|n| n == 1)
                {
                    *current = original;
                }
            }
            if matches!(event, ProactiveTurnPending { .. }) {
                let _ = live.handle.deny_proactive_turn();
            }
            live.terminal = Some(Failed {
                message: err.to_string(),
            });
            let _ = live.handle.shutdown(true);
        }
    }
}
fn background_event(
    tx: &Transaction<'_>,
    id: &str,
    attempt_id: &str,
    event: &ProviderEvent,
) -> Result<EventEnvelope, HostError> {
    match event {
        ProviderEvent::BackgroundTaskStarted {
            task_id,
            kind,
            title,
        } => {
            tx.execute(
                "INSERT OR REPLACE INTO background_tasks
                        VALUES (?1,?2,?3,?4,'',?5)",
                params![
                    id,
                    trace::provider_id(task_id),
                    trace::redact_image(kind.clone()),
                    trace::redact_image(title.clone()),
                    now_ms()
                ],
            )?;
        }
        ProviderEvent::BackgroundTaskUpdated { task_id, detail } => {
            tx.execute(
                "UPDATE background_tasks SET detail=?3
                        WHERE conversation_id=?1 AND task_id=?2",
                params![
                    id,
                    trace::provider_id(task_id),
                    trace::redact_image(detail.clone())
                ],
            )?;
        }
        ProviderEvent::BackgroundTaskCompleted { task_id, .. } => {
            tx.execute(
                "DELETE FROM background_tasks
                        WHERE conversation_id=?1 AND task_id=?2",
                params![id, trace::provider_id(task_id)],
            )?;
        }
        _ => {
            tx.execute(
                "DELETE FROM background_tasks WHERE conversation_id=?1",
                [id],
            )?;
        }
    }
    let tasks = crate::threads::load_background_tasks(tx, id)?;
    let tasks: Vec<_> = tasks
        .into_iter()
        .map(|t| {
            json!({
                "task_id":t.task_id,"kind":t.kind,"title":t.title,"status":t.status,
                "detail":t.detail,"started_at_ms":t.started_at_ms
            })
        })
        .collect();
    Ok(EventEnvelope {
        scope: format!("conversation:{id}"),
        kind: "background_tasks_updated".into(),
        payload_json: json!({
            "conversation_id":id,"attempt_id":attempt_id,"background_tasks":tasks
        })
        .to_string(),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn background_images_never_enter_sql_snapshots_or_events() {
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(HostDb::open(dir.path()).unwrap());
        let ws = WorkspaceDb::new(db, "w".into(), dir.path().join("w"));
        ws.with_tx(|tx|{
            tx.execute_batch("INSERT INTO profiles(profile_id,name,created_at_ms,updated_at_ms) VALUES ('p','P',1,1);
            INSERT INTO workspaces(workspace_id,profile_id,name,created_at_ms,updated_at_ms) VALUES ('w','p','W',1,1);
            INSERT INTO main.sessions(session_id,session_rel_path,created_at_ms,updated_at_ms) VALUES ('s','sessions/s',1,1);
            INSERT INTO main.conversations(conversation_id,kind,session_id,created_at_ms,updated_at_ms) VALUES ('c','session_main','s',1,1)")?;
            let prose="Use content_base64 to attach images";
            let sentinel="U0VOVElORUxfUEFZTE9BRA==";
            let nested=json!({"type":"image","data":sentinel}).to_string();
            for event in [
                ProviderEvent::BackgroundTaskStarted{task_id:"job".into(),kind:"shell".into(), title:json!({"description":prose,"content_base64":sentinel}).to_string()},
                ProviderEvent::BackgroundTaskUpdated{task_id:"job".into(),detail:json!({"wrapped":nested}).to_string()}
            ]{
                let payload=background_event(tx,"c","attempt",&event)?.payload_json;
                assert!(!payload.contains(sentinel) && payload.contains(prose));
                let stored:String=tx.query_row("SELECT title||detail FROM background_tasks WHERE conversation_id='c'",[],|r|r.get(0))?;
                assert!(stored.contains(prose) && !stored.contains(sentinel));
                let snapshot=crate::threads::load_workspace_conversation_snapshot(tx,"w","c",10,0)?;
                assert_eq!(snapshot.background_tasks.len(),1);
                assert!(!format!("{snapshot:?}").contains(sentinel));
            }
            Ok(())
        }).unwrap();
    }
}
