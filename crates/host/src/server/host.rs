use super::*;

#[tonic::async_trait]
impl HostService for HostServiceImpl {
    async fn hello(&self, request: Request<ProtocolVersion>) -> Result<Response<HostInfo>, Status> {
        check_client_version(request.get_ref())?;
        Ok(Response::new(self.host_info()))
    }

    async fn health(
        &self,
        _request: Request<HealthRequest>,
    ) -> Result<Response<HealthResponse>, Status> {
        Ok(Response::new(HealthResponse {
            ok: true,
            host_id: self.host_id.clone(),
            uptime_ms: self.started_at.elapsed().as_millis() as i64,
        }))
    }

    async fn stop(&self, request: Request<ProtocolVersion>) -> Result<Response<HostInfo>, Status> {
        if request.get_ref().channel != CHANNEL {
            return Err(Status::failed_precondition(
                "Unexpected preview host channel.",
            ));
        }
        let info = self.host_info();
        let shutdown = Arc::clone(&self.shutdown);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            shutdown.notify_waiters();
        });
        Ok(Response::new(info))
    }

    async fn get_data_directory(
        &self,
        _request: Request<GetDataDirectoryRequest>,
    ) -> Result<Response<DataDirectoryInfo>, Status> {
        let active_data_dir = self.active_data_dir.clone();
        let resolved = tokio::task::spawn_blocking(Paths::resolve_from_environment)
            .await
            .map_err(|error| Status::internal(format!("Data directory worker: {error}")))?
            .map_err(|error| Status::internal(format!("{error:#}")))?;
        Ok(Response::new(DataDirectoryInfo {
            active_dir: active_data_dir.to_string_lossy().into_owned(),
            saved_dir: resolved
                .saved_dir
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
            default_dir: resolved.default_dir.to_string_lossy().into_owned(),
            overridden_by_env: resolved.overridden_by_env,
            restart_required: resolved.paths.root != active_data_dir,
        }))
    }

    async fn set_data_directory(
        &self,
        request: Request<SetDataDirectoryRequest>,
    ) -> Result<Response<DataDirectoryInfo>, Status> {
        let raw = request.into_inner().data_dir;
        let active_data_dir = self.active_data_dir.clone();
        let resolved = tokio::task::spawn_blocking(move || {
            let trimmed = raw.trim();
            let selected = if trimmed.is_empty() {
                None
            } else {
                Some(Path::new(trimmed))
            };
            save_data_dir_selection(selected)
        })
        .await
        .map_err(|error| Status::internal(format!("Data directory worker: {error}")))?
        .map_err(|error| Status::invalid_argument(format!("{error:#}")))?;
        Ok(Response::new(DataDirectoryInfo {
            active_dir: active_data_dir.to_string_lossy().into_owned(),
            saved_dir: resolved
                .saved_dir
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
            default_dir: resolved.default_dir.to_string_lossy().into_owned(),
            overridden_by_env: resolved.overridden_by_env,
            restart_required: resolved.paths.root != active_data_dir,
        }))
    }
}
