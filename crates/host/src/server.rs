use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Read, Write},
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        net::UnixStream as StdUnixStream,
    },
    path::{Path, PathBuf},
    pin::Pin,
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use devcroft_next_client::Paths;
use devcroft_next_protocol::{
    HostInfo, ProtocolVersion,
    v1::{
        AnswerRequestRequest, AnswerRequestResponse, CancelRunRequest, CancelRunResponse,
        CloseTerminalRequest, CloseTerminalResponse, CreateTaskRequest, CreateWorkspaceRequest,
        EventEnvelope, GetTaskRequest, GetThreadRequest, GetWorkspaceRequest, ListTerminalsRequest,
        ListTerminalsResponse, ListWorkspacesRequest, ListWorkspacesResponse, OpenTerminalRequest,
        SampleDiffRequest, SampleDiffResponse, StartRunRequest, StartRunResponse,
        SubscribeEventsRequest, Task, TerminalInfo, TerminalInput, TerminalOutput, ThreadSnapshot,
        Workspace,
        host_service_server::{HostService, HostServiceServer},
        terminal_input::Payload as InputPayload,
        terminal_output::Payload as OutputPayload,
        terminal_service_server::{TerminalService, TerminalServiceServer},
        thread_service_server::{ThreadService, ThreadServiceServer},
        workspace_service_server::{WorkspaceService, WorkspaceServiceServer},
    },
};
use futures_core::Stream;
use tokio::net::UnixListener;
use tokio::sync::{Notify, mpsc};
use tokio_stream::{
    StreamExt,
    wrappers::{ReceiverStream, UnixListenerStream},
};
use tonic::{Request, Response, Status, Streaming, transport::Server};
use uuid::Uuid;

use crate::{
    checkouts::DEFAULT_CHECKOUT_STRATEGY_ID,
    runs::RunOrchestrator,
    store::{Store, StoreError},
    terminal::{TerminalManager, broadcast_to_output},
    workspaces::WorkspaceManager,
};

pub fn serve(paths: &Paths) -> Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&paths.root)?;
    let metadata = fs::symlink_metadata(&paths.root)?;
    ensure!(
        paths.root.canonicalize()? == paths.root
            && metadata.is_dir()
            && metadata.uid() == unsafe { libc::geteuid() }
            && metadata.permissions().mode() & 0o022 == 0,
        "preview data root must be owned by the current user and writable only by that user"
    );
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(paths.root.join("host.lock"))?;
    ensure!(
        lock.metadata()?.is_file(),
        "preview host lock is not a regular file"
    );
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            bail!("a preview host already owns {}", paths.root.display())
        }
        Err(error) => return Err(error).context("acquire preview host lock"),
    }

    paths.create_runtime()?;
    let host_id = load_host_id(&paths.root)?;
    let store = Arc::new(Store::open(&paths.root)?);
    let orchestrator = RunOrchestrator::new(Arc::clone(&store));
    let workspace_manager = WorkspaceManager::new(store, paths.root.clone());
    if let Err(error) = workspace_manager.recover_interrupted_creations() {
        eprintln!("Recover interrupted workspace setup: {error:#}");
    }
    let terminal_cwd = std::env::current_dir().unwrap_or_else(|_| paths.root.clone());
    let terminal_manager = TerminalManager::new(terminal_cwd);

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("create host Tokio runtime")?;

    runtime.block_on(async move {
        orchestrator
            .reconcile_and_resume()
            .context("reconcile persisted runs on host startup")?;

        let (listener, _socket_guard) = bind_unix_listener(&paths.socket)?;
        let shutdown = Arc::new(Notify::new());

        let host_svc = HostServiceImpl {
            host_id,
            shutdown: Arc::clone(&shutdown),
        };
        let thread_svc = ThreadServiceImpl {
            orchestrator: Arc::clone(&orchestrator),
        };
        let terminal_svc = TerminalServiceImpl {
            manager: Arc::clone(&terminal_manager),
        };
        let workspace_svc = WorkspaceServiceImpl {
            manager: Arc::new(workspace_manager),
        };

        let server_shutdown = Arc::clone(&shutdown);
        let server_future = Server::builder()
            .add_service(HostServiceServer::new(host_svc))
            .add_service(ThreadServiceServer::new(thread_svc))
            .add_service(TerminalServiceServer::new(terminal_svc))
            .add_service(WorkspaceServiceServer::new(workspace_svc))
            .serve_with_incoming_shutdown(UnixListenerStream::new(listener), async move {
                server_shutdown.notified().await;
            });

        tokio::pin!(server_future);
        let force_deadline = async {
            shutdown.notified().await;
            tokio::time::sleep(Duration::from_millis(100)).await;
        };

        let result = tokio::select! {
            res = &mut server_future => res.context("serve preview host gRPC server"),
            _ = force_deadline => Ok(()),
        };
        terminal_manager.close_all();
        result
    })
}

fn load_host_id(root: &Path) -> Result<String> {
    let path = root.join("host-id");
    match read_id(&path) {
        Ok(id) => Ok(id),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let id = Uuid::new_v4().to_string();
            let mut file = tempfile::NamedTempFile::new_in(root)?;
            writeln!(file, "{id}")?;
            file.as_file().sync_all()?;
            file.persist_noclobber(&path)?;
            File::open(root)?.sync_all()?;
            Ok(id)
        }
        Err(error) => Err(error).context("read persistent preview host ID"),
    }
}

fn read_id(path: &Path) -> io::Result<String> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "host ID is not a regular file",
        ));
    }
    let mut content = String::new();
    file.take(128).read_to_string(&mut content)?;
    let id = Uuid::parse_str(content.trim()).map_err(io::Error::other)?;
    Ok(id.to_string())
}

fn bind_unix_listener(path: &Path) -> Result<(UnixListener, SocketFile)> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            ensure!(
                metadata.file_type().is_socket(),
                "preview endpoint is not a socket: {}",
                path.display()
            );
            match StdUnixStream::connect(path) {
                Ok(_) => bail!("a live listener already owns {}", path.display()),
                Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => {
                    fs::remove_file(path)?
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error).context("inspect existing preview socket"),
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error).context("inspect preview socket path"),
    }
    let listener = UnixListener::bind(path).with_context(|| format!("bind {}", path.display()))?;
    let socket = SocketFile(path.to_path_buf());
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    Ok((listener, socket))
}

struct SocketFile(PathBuf);

impl Drop for SocketFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn check_client_version(version: &ProtocolVersion) -> Result<(), Status> {
    if !version.is_compatible() {
        return Err(Status::failed_precondition(
            "Incompatible preview host. Stop the old host with its matching build before reopening Devcroft Next.",
        ));
    }
    Ok(())
}

struct HostServiceImpl {
    host_id: String,
    shutdown: Arc<Notify>,
}

impl HostServiceImpl {
    fn host_info(&self) -> HostInfo {
        HostInfo {
            version: Some(ProtocolVersion::current()),
            host_id: self.host_id.clone(),
            checkout_strategy: DEFAULT_CHECKOUT_STRATEGY_ID.to_owned(),
        }
    }
}

#[tonic::async_trait]
impl HostService for HostServiceImpl {
    async fn hello(&self, request: Request<ProtocolVersion>) -> Result<Response<HostInfo>, Status> {
        check_client_version(request.get_ref())?;
        Ok(Response::new(self.host_info()))
    }

    async fn stop(&self, request: Request<ProtocolVersion>) -> Result<Response<HostInfo>, Status> {
        check_client_version(request.get_ref())?;
        let info = self.host_info();
        let shutdown = Arc::clone(&self.shutdown);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            shutdown.notify_waiters();
        });
        Ok(Response::new(info))
    }
}

struct ThreadServiceImpl {
    orchestrator: Arc<RunOrchestrator>,
}

#[tonic::async_trait]
impl ThreadService for ThreadServiceImpl {
    type SubscribeEventsStream =
        Pin<Box<dyn Stream<Item = Result<EventEnvelope, Status>> + Send + 'static>>;

    async fn get_thread(
        &self,
        request: Request<GetThreadRequest>,
    ) -> Result<Response<ThreadSnapshot>, Status> {
        self.orchestrator
            .get_thread(request.get_ref())
            .map(Response::new)
            .map_err(store_error_to_status)
    }

    async fn start_run(
        &self,
        request: Request<StartRunRequest>,
    ) -> Result<Response<StartRunResponse>, Status> {
        self.orchestrator
            .start_run(request.get_ref())
            .map(Response::new)
            .map_err(store_error_to_status)
    }

    async fn cancel_run(
        &self,
        request: Request<CancelRunRequest>,
    ) -> Result<Response<CancelRunResponse>, Status> {
        self.orchestrator
            .cancel_run(request.get_ref())
            .map(Response::new)
            .map_err(store_error_to_status)
    }

    async fn answer_request(
        &self,
        request: Request<AnswerRequestRequest>,
    ) -> Result<Response<AnswerRequestResponse>, Status> {
        self.orchestrator
            .answer_request(request.get_ref())
            .map(Response::new)
            .map_err(store_error_to_status)
    }

    async fn subscribe_events(
        &self,
        request: Request<SubscribeEventsRequest>,
    ) -> Result<Response<Self::SubscribeEventsStream>, Status> {
        let req = request.into_inner();
        let stream = self
            .orchestrator
            .subscribe_events(req.scope, req.after_seq)
            .map_err(store_error_to_status)?;
        Ok(Response::new(Box::pin(stream)))
    }
}

struct TerminalServiceImpl {
    manager: Arc<TerminalManager>,
}

#[tonic::async_trait]
impl TerminalService for TerminalServiceImpl {
    type AttachTerminalStream =
        Pin<Box<dyn Stream<Item = Result<TerminalOutput, Status>> + Send + 'static>>;

    async fn open_terminal(
        &self,
        request: Request<OpenTerminalRequest>,
    ) -> Result<Response<TerminalInfo>, Status> {
        self.manager
            .open(request.get_ref())
            .map(Response::new)
            .map_err(|e| Status::invalid_argument(format!("{e:#}")))
    }

    async fn list_terminals(
        &self,
        _request: Request<ListTerminalsRequest>,
    ) -> Result<Response<ListTerminalsResponse>, Status> {
        Ok(Response::new(ListTerminalsResponse {
            terminals: self.manager.list(),
        }))
    }

    async fn close_terminal(
        &self,
        request: Request<CloseTerminalRequest>,
    ) -> Result<Response<CloseTerminalResponse>, Status> {
        let closed = self.manager.close(&request.get_ref().terminal_id);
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
            .map_err(|e| Status::not_found(format!("{e:#}")))?;

        let manager_in = Arc::clone(&self.manager);
        let term_id = init.terminal_id.clone();
        tokio::spawn(async move {
            while let Some(Ok(frame)) = inbound.next().await {
                match frame.payload {
                    Some(InputPayload::Data(bytes)) => {
                        let _ = manager_in.write_input(&term_id, &bytes);
                    }
                    Some(InputPayload::Resize(resize)) => {
                        let _ = manager_in.resize(&term_id, resize.cols, resize.rows);
                    }
                    Some(InputPayload::Attach(_)) | None => {}
                }
            }
        });

        let (tx, rx) = mpsc::channel(256);
        let mut stream_rx = attach_state.stream_rx;
        let snapshot = attach_state.snapshot;
        let min_offset = snapshot.stream_offset;
        let already_exited = attach_state.exit;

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
                        // Continue streaming newer output frames without breaking the pipe.
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });

        Ok(Response::new(Box::pin(ReceiverStream::new(rx))))
    }
}

struct WorkspaceServiceImpl {
    manager: Arc<WorkspaceManager>,
}

impl WorkspaceServiceImpl {
    async fn execute<T: Send + 'static>(
        &self,
        action: impl FnOnce(&WorkspaceManager) -> Result<T, StoreError> + Send + 'static,
    ) -> Result<Response<T>, Status> {
        let manager = Arc::clone(&self.manager);
        tokio::task::spawn_blocking(move || action(&manager))
            .await
            .map_err(|error| Status::internal(format!("Workspace worker: {error}")))?
            .map(Response::new)
            .map_err(store_error_to_status)
    }
}

#[tonic::async_trait]
impl WorkspaceService for WorkspaceServiceImpl {
    async fn get_sample_diff(
        &self,
        _request: Request<SampleDiffRequest>,
    ) -> Result<Response<SampleDiffResponse>, Status> {
        Ok(Response::new(SampleDiffResponse {
            title: "Multi-repo task diff preview (api + client)".to_owned(),
            unified_patch: SAMPLE_UNIFIED_PATCH.to_owned(),
        }))
    }

    async fn list_workspaces(
        &self,
        _request: Request<ListWorkspacesRequest>,
    ) -> Result<Response<ListWorkspacesResponse>, Status> {
        self.execute(|manager| {
            Ok(ListWorkspacesResponse {
                workspaces: manager.list()?,
            })
        })
        .await
    }

    async fn get_workspace(
        &self,
        request: Request<GetWorkspaceRequest>,
    ) -> Result<Response<Workspace>, Status> {
        let request = request.into_inner();
        self.execute(move |manager| manager.get(&request.workspace_id))
            .await
    }

    async fn create_workspace(
        &self,
        request: Request<CreateWorkspaceRequest>,
    ) -> Result<Response<Workspace>, Status> {
        let request = request.into_inner();
        self.execute(move |manager| manager.create(request)).await
    }

    async fn create_task(
        &self,
        request: Request<CreateTaskRequest>,
    ) -> Result<Response<Task>, Status> {
        let request = request.into_inner();
        self.execute(move |manager| manager.create_task(request))
            .await
    }

    async fn get_task(&self, request: Request<GetTaskRequest>) -> Result<Response<Task>, Status> {
        let request = request.into_inner();
        self.execute(move |manager| manager.get_task(&request))
            .await
    }

    async fn retry_task_checkouts(
        &self,
        request: Request<GetTaskRequest>,
    ) -> Result<Response<Task>, Status> {
        let request = request.into_inner();
        self.execute(move |manager| manager.prepare_task(&request))
            .await
    }
}

fn store_error_to_status(error: StoreError) -> Status {
    match error {
        StoreError::CommandConflict(msg) | StoreError::InvalidArgument(msg) => {
            Status::invalid_argument(msg)
        }
        StoreError::NotFound(msg) => Status::not_found(msg),
        StoreError::InvalidState(msg) => Status::failed_precondition(msg),
        StoreError::Internal(err) => Status::internal(format!("{err:#}")),
    }
}

const SAMPLE_UNIFIED_PATCH: &str = r#"diff --git a/crates/api/src/routes.rs b/crates/api/src/routes.rs
index 1122334..5566778 100644
--- a/crates/api/src/routes.rs
+++ b/crates/api/src/routes.rs
@@ -12,6 +12,11 @@ pub fn register_routes(router: &mut Router) {
     router.get("/health", health_check);
+    router.post("/tasks/:id/promote", promote_task_handler);
 }
 
+pub async fn promote_task_handler(task_id: String) -> Result<String, &'static str> {
+    Ok(format!("promoted:{task_id}"))
+}
+
 pub async fn health_check() -> &'static str {
     "ok"
 }
diff --git a/crates/client/src/task_view.ts b/crates/client/src/task_view.ts
index 89abcde..fedcba9 100644
--- a/crates/client/src/task_view.ts
+++ b/crates/client/src/task_view.ts
@@ -4,7 +4,8 @@ export interface TaskSummary {
   id: string;
   title: string;
+  checkoutStrategy: "cow_clone" | "linked_worktree";
 }
 
 export function formatTaskBadge(task: TaskSummary): string {
-  return `${task.id}: ${task.title}`;
+  return `${task.id} (${task.checkoutStrategy}): ${task.title}`;
 }
"#;
