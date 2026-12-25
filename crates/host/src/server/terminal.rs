use super::*;

#[tonic::async_trait]
impl TerminalService for TerminalServiceImpl {
    type AttachTerminalStream =
        Pin<Box<dyn Stream<Item = Result<TerminalOutput, Status>> + Send + 'static>>;

    async fn open_terminal(
        &self,
        request: Request<OpenTerminalRequest>,
    ) -> Result<Response<TerminalInfo>, Status> {
        let manager = Arc::clone(&self.manager);
        let profiles = Arc::clone(&self.profiles);
        let req = request.into_inner();
        tokio::task::spawn_blocking(move || manager.open_with_profiles(&req, &profiles))
            .await
            .map_err(|error| Status::internal(format!("Terminal worker: {error}")))?
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn open_provider_login(
        &self,
        request: Request<OpenProviderLoginRequest>,
    ) -> Result<Response<TerminalInfo>, Status> {
        let manager = Arc::clone(&self.manager);
        let profiles = Arc::clone(&self.profiles);
        let req = request.into_inner();
        tokio::task::spawn_blocking(move || {
            let (home, command, env, login_lock) =
                profiles.provider_login(&req.profile_id, &req.provider_instance_id)?;
            manager.open_with_env(
                &OpenTerminalRequest {
                    cwd: home.to_string_lossy().into_owned(),
                    command,
                    label: "Provider sign-in".into(),
                    ..Default::default()
                },
                Some(&env),
                Some(login_lock),
            )
        })
        .await
        .map_err(|error| Status::internal(format!("Provider sign-in worker: {error}")))?
        .map(Response::new)
        .map_err(Status::from)
    }

    async fn open_git_hub_login(
        &self,
        request: Request<OpenGitHubLoginRequest>,
    ) -> Result<Response<TerminalInfo>, Status> {
        let manager = Arc::clone(&self.manager);
        let profiles = Arc::clone(&self.profiles);
        let req = request.into_inner();
        tokio::task::spawn_blocking(move || {
            let (home, command, env) = profiles.github_login(&req.profile_id)?;
            manager.open_with_env(
                &OpenTerminalRequest {
                    cwd: home.to_string_lossy().into_owned(),
                    command,
                    label: "GitHub sign-in".into(),
                    ..Default::default()
                },
                Some(&env),
                None,
            )
        })
        .await
        .map_err(|error| Status::internal(format!("GitHub sign-in worker: {error}")))?
        .map(Response::new)
        .map_err(Status::from)
    }

    async fn list_terminals(
        &self,
        request: Request<ListTerminalsRequest>,
    ) -> Result<Response<ListTerminalsResponse>, Status> {
        let req = request.into_inner();
        Ok(Response::new(ListTerminalsResponse {
            terminals: self.manager.list(&req.workspace_id, &req.session_id),
        }))
    }

    async fn close_terminal(
        &self,
        request: Request<CloseTerminalRequest>,
    ) -> Result<Response<CloseTerminalResponse>, Status> {
        let manager = Arc::clone(&self.manager);
        let terminal_id = request.into_inner().terminal_id;
        let closed = tokio::task::spawn_blocking(move || manager.close(&terminal_id))
            .await
            .map_err(|error| Status::internal(format!("Terminal worker: {error}")))?;
        Ok(Response::new(CloseTerminalResponse { closed }))
    }

    async fn attach_terminal(
        &self,
        request: Request<Streaming<TerminalInput>>,
    ) -> Result<Response<Self::AttachTerminalStream>, Status> {
        let mut inbound = request.into_inner();
        let Some(first) = inbound.next().await else {
            return Err(Status::invalid_argument(
                "attach stream ended before initial attach frame",
            ));
        };
        let first = first?;
        let Some(InputPayload::Attach(init)) = first.payload else {
            return Err(Status::invalid_argument(
                "first TerminalInput frame must be attach",
            ));
        };

        let attach_state = self
            .manager
            .attach(&init.terminal_id, init.cols, init.rows)
            .await
            .map_err(Status::from)?;

        let manager_in = Arc::clone(&self.manager);
        let term_id = init.terminal_id.clone();
        tokio::spawn(async move {
            while let Some(Ok(frame)) = inbound.next().await {
                match frame.payload {
                    Some(InputPayload::Data(bytes)) => {
                        let manager = Arc::clone(&manager_in);
                        let tid = term_id.clone();
                        let _ =
                            tokio::task::spawn_blocking(move || manager.write_input(&tid, &bytes))
                                .await;
                    }
                    Some(InputPayload::Resize(resize)) => {
                        let manager = Arc::clone(&manager_in);
                        let tid = term_id.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            manager.resize(&tid, resize.cols, resize.rows)
                        })
                        .await;
                    }
                    Some(InputPayload::Attach(_)) | None => {}
                }
            }
        });

        let (tx, rx) = mpsc::channel(256);
        let mut stream_rx = attach_state.stream_rx;
        let snapshot = attach_state.snapshot;
        let mut min_offset = snapshot.stream_offset;
        let already_exited = attach_state.exit;
        let manager_out = Arc::clone(&self.manager);
        let term_id_out = init.terminal_id;

        tokio::spawn(async move {
            if tx
                .send(Ok(TerminalOutput {
                    payload: Some(OutputPayload::Snapshot(snapshot)),
                }))
                .await
                .is_err()
            {
                return;
            }
            if let Some(exit) = already_exited {
                let _ = tx
                    .send(Ok(TerminalOutput {
                        payload: Some(OutputPayload::Exit(exit)),
                    }))
                    .await;
                return;
            }

            loop {
                match stream_rx.recv().await {
                    Ok(evt) => {
                        if let Some(out) = broadcast_to_output(evt, min_offset) {
                            let is_exit = matches!(out.payload, Some(OutputPayload::Exit(_)));
                            if tx.send(Ok(out)).await.is_err() || is_exit {
                                break;
                            }
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        // Resynchronize from the host VT actor so dropped raw PTY chunks
                        // never corrupt the client's local `libghostty-vt` emulator state.
                        match manager_out.attach(&term_id_out, 0, 0).await {
                            Ok(resync) => {
                                stream_rx = resync.stream_rx;
                                min_offset = resync.snapshot.stream_offset;
                                if tx
                                    .send(Ok(TerminalOutput {
                                        payload: Some(OutputPayload::Snapshot(resync.snapshot)),
                                    }))
                                    .await
                                    .is_err()
                                {
                                    break;
                                }
                                if let Some(exit) = resync.exit {
                                    let _ = tx
                                        .send(Ok(TerminalOutput {
                                            payload: Some(OutputPayload::Exit(exit)),
                                        }))
                                        .await;
                                    break;
                                }
                            }
                            Err(_) => break,
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });

        Ok(Response::new(Box::pin(ReceiverStream::new(rx))))
    }
}
