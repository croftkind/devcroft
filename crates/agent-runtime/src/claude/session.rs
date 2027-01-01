use super::*;
use crate::{ProviderSession, ProviderSessionHandle, SessionCommand, StartSessionRequest};
use std::collections::HashSet;
use tokio::time::Instant;

impl ProviderSession for ClaudeAdapter {
    fn start_session(
        &self,
        start: StartSessionRequest,
        events: mpsc::UnboundedSender<ProviderEvent>,
    ) -> Result<ProviderSessionHandle> {
        ensure!(
            !start
                .launch_context
                .developer_instructions
                .lines()
                .any(|line| line == "## Devcroft Session Execution Scope"),
            "use materialize_session for resident Claude"
        );
        let (mut cmd, key, resume, launch_files) =
            build_turn_command(&self.resolve_binary()?, &start.dispatch(Default::default()))?;
        let mut child = cmd
            .args(["--replay-user-messages", "--system-prompt-snapshot", "off"])
            .spawn()?;
        let pid = child.id().context("Claude has no PID")?;
        let stderr = Arc::default();
        let reader = tokio::spawn(collect_stderr(
            child.stderr.take().expect("piped stderr"),
            Arc::clone(&stderr),
        ));
        let (handle, commands) = ProviderSessionHandle::channel(Some(pid));
        let stream = ClaudeStream::new(child.stdin.take().unwrap(), child.stdout.take().unwrap());
        let _ = events.send(ProviderEvent::ProcessStarted {
            process_pid: pid,
            process_start_ms: process_start_time_ms(pid).unwrap_or_default(),
        });
        tokio::spawn(async move {
            let mut session = ClaudeSession {
                start,
                stream,
                commands,
                events,
                key,
                resume,
                _launch_files: launch_files,
            };
            let outcome = session.run().await;
            let force = !matches!(outcome, Ok(false));
            let stopped = shutdown_child(
                Some(session.stream.stdin),
                &mut child,
                pid,
                &AtomicBool::new(false),
                &AtomicBool::new(true),
                force,
            )
            .await;
            let stderr = drain_stderr_bounded(reader, &stderr).await;
            if let Err(err) = outcome {
                let _ = session.events.send(ProviderEvent::TurnFailed {
                    message: append_stderr_context(format!("{err:#}"), &stderr),
                });
            }
            let _ = session.events.send(if stopped {
                ProviderEvent::SessionClosed
            } else {
                ProviderEvent::SessionStopUnconfirmed {
                    process_pid: pid,
                    message: "Claude process group still alive".into(),
                }
            });
        });
        Ok(handle)
    }
}

struct ClaudeSession {
    start: StartSessionRequest,
    stream: ClaudeStream,
    commands: mpsc::UnboundedReceiver<SessionCommand>,
    events: mpsc::UnboundedSender<ProviderEvent>,
    key: String,
    resume: Option<String>,
    _launch_files: Vec<tempfile::NamedTempFile>,
}

fn task_event(msg: &Value) -> Option<ProviderEvent> {
    let task_id = msg["task_id"].as_str()?.to_owned();
    let field = |name: &str| crate::redaction::bounded(msg[name].as_str().unwrap_or_default(), 500);
    Some(match msg["subtype"].as_str()? {
        "task_started" if msg["is_backgrounded"] != false => ProviderEvent::BackgroundTaskStarted {
            task_id,
            kind: field("task_type"),
            title: field("description"),
        },
        "task_updated" | "task_progress" => ProviderEvent::BackgroundTaskUpdated {
            task_id,
            detail: ["description", "status", "summary", "progress"]
                .into_iter()
                .find_map(|key| msg["patch"][key].as_str())
                .map(|value| crate::redaction::bounded(value, 500))
                .unwrap_or_else(|| field("description")),
        },
        "task_notification" => ProviderEvent::BackgroundTaskCompleted {
            task_id,
            status: field("status"),
            summary: field("summary"),
        },
        _ => return None,
    })
}

impl ClaudeSession {
    async fn run(&mut self) -> Result<bool> {
        use SessionCommand::*;
        let init = json!({"type":"control_request","request_id":"init","request":{"subtype":"initialize",
        "hooks":{"PreToolUse":[{"hookCallbackIds":["guard"],"timeout":60}]}}});
        self.stream.send(&init).await?;
        // Hosts can enqueue the first turn immediately and still cancel a
        // hung initialization without waiting for the setup timeout.
        let mut queued = None;
        let res = {
            let init = tokio::time::timeout(
                SETUP_TIMEOUT,
                wait_for_control_response(&mut self.stream, "init"),
            );
            tokio::pin!(init);
            loop {
                tokio::select! {
                    _ = self.events.closed() => return Ok(true),
                    res = &mut init => break res??,
                    cmd = self.commands.recv() => match cmd {
                        Some(Send(turn)) if queued.is_none() => queued=Some(turn),
                        Some(Cancel) => {
                            self.events.send(ProviderEvent::TurnCancelled)?;
                            return Ok(true)
                        }
                        None | Some(Shutdown(_)) => return Ok(true),
                        _ => bail!("unexpected command during Claude setup"),
                    }
                }
            }
        };
        crate::usage::report(&self.events, crate::usage::claude_plan(&res));
        let mut tasks = HashSet::new();
        let mut pending = HashMap::<String, PendingRequest>::new();
        let mut trigger = None;
        let mut active = false;
        let mut waiting = None;
        let mut output = ClaudeOutput::default();
        let mut cancelled = None;
        let mut first = self.resume.is_none();
        let mut deferred_scope = String::new();
        let mut sid = self.resume.clone().unwrap_or_default();
        // Keep the first unsolicited frame here and leave following frames in the
        // bounded pipe. Never enter permission evaluation before admission.
        let mut held: Option<Value> = None;
        let mut admission_deadline = None;
        loop {
            let deadline = cancelled.or(admission_deadline);
            enum Input {
                Command(Option<SessionCommand>),
                Frame(Value),
            }
            let input = if let Some(turn) = queued.take() {
                Input::Command(Some(Send(turn)))
            } else {
                tokio::select! {
                    biased;
                    _ = self.events.closed() => return Ok(true),
                    _ = async { if let Some(t) = deadline { tokio::time::sleep_until(t).await } }, if deadline.is_some() => {
                        if cancelled.is_some() { self.events.send(ProviderEvent::TurnCancelled)?; }
                        return Ok(true)
                    }
                    cmd = self.commands.recv() => Input::Command(cmd),
                    next = self.stream.next(), if held.is_none() => Input::Frame(next?.context("unexpected Claude EOF")?),
                }
            };
            let msg = match input {
                Input::Frame(msg) => msg,
                Input::Command(cmd) => match cmd {
                    None | Some(Shutdown(true)) => return Ok(true),
                    Some(Shutdown(false)) => return Ok(held.is_some()),
                    Some(DenyProactiveTurn) if held.is_some() => {
                        let frame = held.take().unwrap();
                        if frame["request"]["subtype"] == "can_use_tool"
                            && let Some(id) = frame["request_id"].as_str()
                        {
                            let _ = self
                                .stream
                                .send(&build_deny_response(id, "Proactive turn denied"))
                                .await;
                        }
                        return Ok(true);
                    }
                    Some(AdmitProactiveTurn) if held.is_some() => {
                        active = true;
                        admission_deadline = None;
                        held.take().unwrap()
                    }
                    Some(Send(mut turn)) => {
                        let compact = turn.prompt.trim() == "/compact";
                        if let Some(scope) = turn
                            .turn_scope_refresh_md
                            .take()
                            .filter(|s| !s.trim().is_empty())
                        {
                            deferred_scope = scope;
                        }
                        ensure!(
                            !active && waiting.is_none() && held.is_none(),
                            "overlapping Claude turn"
                        );
                        ensure!(!compact || !first, "No resumable Claude session to compact");
                        ensure!(
                            !first
                                || self.resume.is_some()
                                || !self
                                    .start
                                    .launch_context
                                    .env_vars
                                    .contains_key("DEVCROFT_SESSION_ROOT")
                                || !deferred_scope.trim().is_empty(),
                            "missing current execution scope"
                        );
                        let request_id = std::mem::take(&mut turn.request_id);
                        let req = self.start.dispatch(turn);
                        let fresh_session = first;
                        let handoff = if fresh_session {
                            req.launch_context
                                .conversation_handoff
                                .as_deref()
                                .map(str::trim)
                                .unwrap_or_default()
                        } else {
                            ""
                        };
                        let refresh = if compact { "" } else { deferred_scope.trim() };
                        let mut parts = Vec::new();
                        if !handoff.is_empty() {
                            parts.push(handoff.to_owned());
                        }
                        if !refresh.is_empty() {
                            parts.push(format!(
                                "## Updated Session Execution Scope (Current Turn)\n{refresh}"
                            ));
                        }
                        if compact {
                            ensure!(
                                req.attachments.is_empty(),
                                "Cannot compact with attachments"
                            );
                            parts.push("/compact".into());
                        } else {
                            first = false;
                            deferred_scope.clear();
                            parts.push(req.prompt.clone());
                        }
                        let prompt = parts.join("\n\n");
                        let uuid = Uuid::new_v4().to_string();
                        let frame=image_frame(json!({"type":"user","uuid":uuid,"session_id":sid,"parent_tool_use_id":null,"message":{"role":"user","content":null}}),&prompt,&req.attachments).await?;
                        self.stream.send(&frame).await?;
                        waiting = Some((uuid, request_id, fresh_session));
                        continue;
                    }
                    Some(Stop(id)) => {
                        if tasks.contains(&id) {
                            self.stream.send(&json!({"type":"control_request","request_id":Uuid::new_v4().to_string(),"request":{"subtype":"stop_task","task_id":id}})).await?;
                        }
                        continue;
                    }
                    Some(Cancel) if active || waiting.is_some() => {
                        if !active || held.is_some() {
                            self.events.send(ProviderEvent::TurnCancelled)?;
                            return Ok(true);
                        }
                        for (id, _) in pending.drain() {
                            self.stream
                                .send(&build_deny_response(&id, "Cancelled"))
                                .await?;
                        }
                        self.stream.send(&json!({"type":"control_request","request_id":Uuid::new_v4().to_string(),"request":{"subtype":"interrupt"}})).await?;
                        cancelled = Some(Instant::now() + CANCEL_GRACE);
                        continue;
                    }
                    Some(Answer(id, decision, answer)) => {
                        if let Some(r) = pending.remove(&id) {
                            self.stream
                                .send(&r.build_response(&decision, &answer))
                                .await?;
                        }
                        continue;
                    }
                    _ => continue,
                },
            };
            let kind = msg["type"].as_str().unwrap_or_default();
            match kind {
                "system" => {
                    if msg["subtype"] == "init"
                        && let Some(id) = msg["session_id"].as_str()
                    {
                        sid = id.into();
                    }
                    if let Some(event) = task_event(&msg) {
                        match &event {
                            ProviderEvent::BackgroundTaskStarted { task_id, .. } => {
                                tasks.insert(task_id.clone());
                            }
                            ProviderEvent::BackgroundTaskCompleted {
                                task_id, summary, ..
                            } => {
                                tasks.remove(task_id);
                                trigger = Some((task_id.clone(), summary.clone()));
                            }
                            _ => {}
                        }
                        self.events.send(event)?;
                    }
                    continue;
                }
                "user" if msg["isReplay"] == true => {
                    if let Some((uuid, _, _)) = &waiting
                        && msg["uuid"] == *uuid
                    {
                        ensure!(!active, "user replay during proactive turn");
                        active = true;
                        let (_, native_turn_id, fresh_session) = waiting.take().unwrap();
                        self.events.send(ProviderEvent::Acknowledged {
                            fresh_session,
                            native_conversation_id: encode_native_ref(&sid, &self.key),
                            native_turn_id,
                            cwd: canonical_or_normalized(&self.start.cwd),
                        })?;
                    }
                    continue;
                }
                "rate_limit_event" => {
                    crate::usage::report(
                        &self.events,
                        crate::usage::claude_limits(&msg["rate_limit_info"]),
                    );
                    continue;
                }
                "assistant" | "stream_event" | "user" if !msg["parent_tool_use_id"].is_null() => {
                    continue;
                }
                "user" if !active => continue,
                "assistant" | "stream_event" | "user" | "control_request" | "result" => {}
                _ => continue,
            }
            if !active {
                held = Some(msg);
                admission_deadline = Some(Instant::now() + Duration::from_secs(15));
                let (trigger_task_id, summary) = trigger
                    .take()
                    .map(|(id, text)| (Some(id), text))
                    .unwrap_or_default();
                self.events.send(ProviderEvent::ProactiveTurnPending {
                    trigger_task_id,
                    summary,
                })?;
                continue;
            }
            match kind {
                "control_request" => {
                    let id = msg["request_id"].as_str().context("missing control id")?;
                    let r = &msg["request"];
                    match r["subtype"].as_str() {
                        Some("hook_callback") if r["callback_id"] == "guard" => {
                            ensure!(cancelled.is_none(), "tool during cancellation");
                            self.stream.send(&json!({"type":"control_response","response":{"subtype":"success","request_id":id,"response":{}}})).await?;
                        }
                        Some("can_use_tool") if cancelled.is_some() => {
                            self.stream
                                .send(&build_deny_response(id, "Cancelled"))
                                .await?
                        }
                        Some("can_use_tool") => {
                            match evaluate_can_use_tool(id, r, self.start.approval_policy) {
                                ToolPermissionAction::AutoAllow => {
                                    self.stream
                                        .send(&build_allow_response(id, &r["input"]))
                                        .await?
                                }
                                ToolPermissionAction::AskUser(request, event) => {
                                    pending.insert(id.into(), request);
                                    self.events.send(event)?;
                                }
                            }
                        }
                        _ => bail!("unsupported Claude control request"),
                    }
                }
                "result" => {
                    let last = output
                        .last_context_input
                        .as_ref()
                        .map(|(m, n)| (m.as_str(), *n));
                    crate::usage::report(&self.events, crate::usage::claude_turn(&msg, last));
                    let finished = std::mem::take(&mut output);
                    let event = if cancelled.take().is_some() {
                        ProviderEvent::TurnCancelled
                    } else {
                        match finished.finish(&msg) {
                            Ok(final_text) => ProviderEvent::TurnCompleted { final_text },
                            Err(message) => ProviderEvent::TurnFailed { message },
                        }
                    };
                    active = false;
                    pending.clear();
                    self.events.send(event)?;
                }
                _ => output.observe(&msg, &self.events),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_agent_failure_trace_keeps_nested_task_status_separate() {
        let trace = include_str!(
            "../../../host/tests/fixtures/providers/claude-background/agentfail.jsonl"
        );
        let mut tasks = HashMap::new();
        let mut results = HashMap::new();
        for event in trace
            .lines()
            .filter_map(|line| task_event(&serde_json::from_str(line).unwrap()))
        {
            match event {
                ProviderEvent::BackgroundTaskStarted { task_id, kind, .. } => {
                    tasks.insert(task_id, kind);
                }
                ProviderEvent::BackgroundTaskCompleted {
                    task_id, status, ..
                } => {
                    results.insert(tasks.remove(&task_id).unwrap(), status);
                }
                ProviderEvent::BackgroundTaskUpdated { task_id, .. } => {
                    assert!(tasks.contains_key(&task_id))
                }
                _ => unreachable!(),
            }
        }
        assert!(tasks.is_empty());
        assert_eq!(results["local_agent"], "completed");
        assert_eq!(results["local_bash"], "failed");
    }
}
