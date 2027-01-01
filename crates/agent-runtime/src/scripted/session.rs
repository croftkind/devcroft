use super::*;
use crate::{
    McpServerSpec, ProviderSession, ProviderSessionHandle, SessionCommand, StartSessionRequest,
};
use anyhow::ensure;
use std::collections::{BTreeMap, VecDeque};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::Instant,
};

impl ProviderSession for ScriptedProvider {
    fn start_session(
        &self,
        start: StartSessionRequest,
        events: mpsc::UnboundedSender<ProviderEvent>,
    ) -> Result<ProviderSessionHandle> {
        let (handle, rx) = ProviderSessionHandle::channel(None);
        tokio::spawn(async move {
            let mut uncertain = false;
            if let Err(err) = run(start, rx, &events, &mut uncertain).await {
                let _ = events.send(ProviderEvent::TurnFailed {
                    message: err.to_string(),
                });
            }
            let _ = events.send(if uncertain {
                ProviderEvent::SessionStopUnconfirmed {
                    process_pid: 0,
                    message: "scripted unconfirmed stop".into(),
                }
            } else {
                ProviderEvent::SessionClosed
            });
        });
        Ok(handle)
    }
}

async fn run(
    start: StartSessionRequest,
    mut commands: mpsc::UnboundedReceiver<SessionCommand>,
    events: &mpsc::UnboundedSender<ProviderEvent>,
    uncertain: &mut bool,
) -> Result<()> {
    use SessionCommand::*;
    let mut tasks = BTreeMap::<String, (Instant, ScriptBackgroundTask)>::new();
    let mut wakes = VecDeque::<(String, String)>::new();
    let mut offered = false;
    let mut first = true;
    let mut active: Option<ScriptedTurnHandle> = None;
    let mut rx = mpsc::unbounded_channel().1;
    let mut scheduled = Vec::new();
    let outcome = async {
        loop {
            if active.is_none()
                && !offered
                && let Some((id, _)) = wakes.front()
            {
                events.send(ProviderEvent::ProactiveTurnPending {
                    trigger_task_id: Some(id.clone()),
                    summary: format!("Background task {id} finished"),
                })?;
                offered = true;
            }
            let due = tasks.values().map(|(time, _)| *time).min();
            enum Input {
                Command(Option<SessionCommand>),
                Foreground(ProviderEvent),
                Due,
            }
            let input = tokio::select! {
                biased;
                _ = events.closed() => break,
                command = commands.recv() => Input::Command(command),
                event = rx.recv(), if active.is_some() => Input::Foreground(event.context("script ended without result")?),
                _ = async { tokio::time::sleep_until(due.unwrap()).await }, if due.is_some() => Input::Due,
            };
            match input {
                Input::Command(command) => match command {
                    None | Some(Shutdown(_)) => break,
                    Some(Send(turn)) => {
                        ensure!(active.is_none() && !offered, "overlapping scripted turn");
                        let request_id=turn.request_id.clone();
                        let req = start.dispatch(turn);
                        let mut spec = ScriptSpec::parse_or_default_with_config(
                            &req.options_json,
                            &req.prompt,
                            req.model.as_deref(),
                            req.effort.as_deref(),
                            req.account.parsed_config_object().as_ref(),
                        )?;
                        spec.native_turn_id.get_or_insert(request_id);
                        *uncertain |= std::mem::take(&mut spec.emit_stop_unconfirmed);
                        scheduled = std::mem::take(&mut spec.background_tasks);
                        let (tx, next) = mpsc::unbounded_channel();
                        active = Some(dispatch_spec(req,spec,tx));
                        rx = next;
                    }
                    Some(Cancel) => {
                        if let Some(handle) = &active {
                            handle.cancel()?
                        }
                    }
                    Some(Answer(id, decision, answer)) => {
                        if let Some(handle) = &active {
                            handle.answer_request(&id, &decision, &answer)?
                        }
                    }
                    Some(Stop(id)) => {
                        if tasks.remove(&id).is_some() {
                            events.send(ProviderEvent::BackgroundTaskCompleted {
                                task_id: id,
                                status: "stopped".into(),
                                summary: String::new(),
                            })?;
                        }
                    }
                    Some(DenyProactiveTurn) if offered => break,
                    Some(AdmitProactiveTurn) if offered => {
                        offered = false;
                        let (_, text) = wakes.pop_front().unwrap();
                        events.send(ProviderEvent::TextDelta { text: text.clone() })?;
                        events.send(ProviderEvent::TurnCompleted { final_text: text })?;
                    }
                    _ => {}
                },
                Input::Foreground(mut event) => {
                    if let ProviderEvent::Acknowledged { fresh_session, .. } = &mut event {
                        *fresh_session &= first;
                        first = false;
                    }
                    let event = match event {
                        ProviderEvent::Completed { final_text } => {
                            active = None;
                            for task in scheduled.drain(..) {
                                let id = task.task_id.clone();
                                ensure!(!tasks.contains_key(&id), "duplicate task ID");
                                events.send(ProviderEvent::BackgroundTaskStarted {
                                    task_id: id.clone(),
                                    kind: "scripted".into(),
                                    title: id.clone(),
                                })?;
                                tasks.insert(
                                    id,
                                    (Instant::now() + Duration::from_millis(task.delay_ms), task),
                                );
                            }
                            ProviderEvent::TurnCompleted { final_text }
                        }
                        ProviderEvent::Cancelled => {
                            active = None;
                            ProviderEvent::TurnCancelled
                        }
                        ProviderEvent::Failed { message } => {
                            active = None;
                            ProviderEvent::TurnFailed { message }
                        }
                        other => other,
                    };
                    events.send(event)?;
                }
                Input::Due => {
                    let id = tasks
                        .iter()
                        .find(|(_, (t, _))| Some(*t) == due)
                        .unwrap()
                        .0
                        .clone();
                    let (_, task) = tasks.remove(&id).unwrap();
                    events.send(ProviderEvent::BackgroundTaskUpdated {
                        task_id: id.clone(),
                        detail: "running".into(),
                    })?;
                    let result = execute(&start, &task).await;
                    events.send(ProviderEvent::BackgroundTaskCompleted {
                        task_id: id.clone(),
                        status: if result.is_ok() {
                            "completed"
                        } else {
                            "failed"
                        }
                        .into(),
                        summary: result.err().map(|e| e.to_string()).unwrap_or_default(),
                    })?;
                    if let Some(text) = task.proactive_text {
                        wakes.push_back((id, text));
                    }
                }
            }
        }
        Ok(())
    }.await;
    if let Some(handle) = active {
        handle.force_kill()?;
        while rx.recv().await.is_some() {}
    }
    outcome
}

async fn execute(start: &StartSessionRequest, task: &ScriptBackgroundTask) -> Result<()> {
    for write in &task.write_files {
        apply_script_file_write(&start.cwd, write)?;
    }
    if let Some(params) = &task.mcp_call {
        let server = start
            .mcp_servers
            .iter()
            .find(|s| s.name == "devcroft")
            .context("missing Devcroft MCP server")?;
        tokio::time::timeout(Duration::from_secs(3), call_mcp(server, params)).await??;
    }
    Ok(())
}

// The scripted fixture only speaks to the host's loopback HTTP endpoint.
async fn call_mcp(server: &McpServerSpec, params: &Value) -> Result<()> {
    let (addr, path) = server
        .url
        .as_deref()
        .and_then(|url| url.strip_prefix("http://"))
        .and_then(|s| s.split_once('/'))
        .context("invalid MCP endpoint")?;
    let socket: std::net::SocketAddr = addr.parse()?;
    ensure!(socket.ip().is_loopback(), "expected loopback MCP");
    let mut conn = TcpStream::connect(socket).await?;
    let body = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":params})
        .to_string();
    let mut headers = String::new();
    for (key, value) in &server.http_headers {
        headers.push_str(&format!("{key}: {value}\r\n"));
    }
    conn.write_all(format!("POST /{path} HTTP/1.1\r\nHost: {addr}\r\n{headers}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await?;
    let mut response = String::new();
    conn.take(1024 * 1024).read_to_string(&mut response).await?;
    let (headers, body) = response
        .split_once("\r\n\r\n")
        .context("missing MCP response")?;
    ensure!(headers.starts_with("HTTP/1.1 200 "), "MCP call rejected");
    let rpc: Value = serde_json::from_str(body)?;
    ensure!(
        rpc["result"].is_object() && rpc["result"]["isError"] != true,
        "MCP tool failed"
    );
    Ok(())
}
