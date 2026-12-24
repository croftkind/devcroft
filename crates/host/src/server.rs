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
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use devcroft_next_client::{Paths, file_sha256_hex, save_data_dir_selection};
use devcroft_next_protocol::{
    CHANNEL, HostInfo, ProtocolVersion,
    v1::{
        AddWorkspaceRepoRequest, AnswerRequestRequest, AnswerRequestResponse,
        ArchiveArtifactRequest, ArtifactRecord, ArtifactUploadPart, CancelAttemptRequest,
        CancelAttemptResponse, CleanupSessionRequest, CleanupSessionResponse, CloseTerminalRequest,
        CloseTerminalResponse, ConversationSnapshot, CreateConversationRequest, CreateEntryRequest,
        CreateEntryResponse, CreatePullRequestRequest, CreateSessionRequest,
        CreateWorkspaceRequest, DataDirectoryInfo, DelegateChildRequest, DelegateChildResponse,
        DeleteEntryRequest, DeleteEntryResponse, DeleteGeneralChatRequest,
        DeleteGeneralChatResponse, DeleteProfileRequest, DeleteProfileResponse,
        DeleteWorkspaceRequest, DeleteWorkspaceResponse, DiscardPrDraftCommentRequest,
        DiscardSessionChangesRequest, DiscardSessionChangesResponse, EnqueueWorkRequest,
        EnqueueWorkResponse, EventEnvelope, GetArtifactAssetRequest, GetArtifactAssetResponse,
        GetArtifactRequest, GetArtifactResponse, GetConversationRequest, GetDataDirectoryRequest,
        GetGitHubAccountRequest, GetGitHubAccountResponse, GetProfileRequest,
        GetPullRequestDiffRequest, GetPullRequestDiffResponse, GetPullRequestRequest,
        GetSessionDiffRequest, GetSessionDiffResponse, GetSessionRequest, GetUsageSummaryRequest,
        GetWorkspaceRequest, HealthRequest, HealthResponse, InboxItem, ListAgentSessionsRequest,
        ListAgentSessionsResponse, ListArtifactRevisionsRequest, ListArtifactRevisionsResponse,
        ListArtifactsRequest, ListArtifactsResponse, ListConversationsRequest,
        ListConversationsResponse, ListDirtySessionsResponse, ListFilesRequest, ListFilesResponse,
        ListInboxRequest, ListInboxResponse, ListPrDraftCommentsRequest,
        ListPrDraftCommentsResponse, ListProfilesRequest, ListProfilesResponse,
        ListProviderModelsRequest, ListProviderModelsResponse, ListPullRequestCommentsRequest,
        ListPullRequestCommentsResponse, ListPullRequestsRequest, ListPullRequestsResponse,
        ListTerminalsRequest, ListTerminalsResponse, ListWorkspacesRequest, ListWorkspacesResponse,
        MarkInboxReadRequest, MaterializePrCheckoutRequest, MaterializePrCheckoutResponse,
        MergePullRequestRequest, OpenGitHubLoginRequest, OpenProviderLoginRequest,
        OpenTerminalRequest, PrDraftCommentRecord, Profile, PullRequestRecord, ReadFileRequest,
        ReadFileResponse, RefreshRepoIndexRequest, RemoveWorkspaceRepoRequest,
        RenameConversationRequest, RenameEntryRequest, RenameEntryResponse, RenameSessionRequest,
        ReplyToPrCommentRequest, ReplyToPrCommentResponse, RerunPrChecksRequest,
        RerunPrChecksResponse, ResolveUncertainAttemptRequest, ResolveUncertainAttemptResponse,
        RetryAttemptRequest, RetryAttemptResponse, SaveFileRequest, SaveFileResponse,
        SearchFilesRequest, SearchFilesResponse, Session, SetDataDirectoryRequest,
        SetPrThreadResolvedRequest, SetPrThreadResolvedResponse, SetPullRequestWatchedRequest,
        StartReviewRequest, StartReviewResponse, SubmitPrReviewRequest, SubmitPrReviewResponse,
        SubscribeEventsRequest, SubscribeInboxRequest, SyncPullRequestsRequest,
        SyncPullRequestsResponse, TerminalInfo, TerminalInput, TerminalOutput,
        UpdateWorkspaceRequest, UpsertArtifactRequest, UpsertPrDraftCommentRequest,
        UpsertProfileRequest, UsageSummaryResponse, Workspace,
        host_service_server::{HostService, HostServiceServer},
        inbox_service_server::{InboxService, InboxServiceServer},
        profile_service_server::{ProfileService, ProfileServiceServer},
        terminal_input::Payload as InputPayload,
        terminal_output::Payload as OutputPayload,
        terminal_service_server::{TerminalService, TerminalServiceServer},
        thread_service_server::{ThreadService, ThreadServiceServer},
        wiki_service_server::WikiServiceServer,
        workspace_content_service_server::{
            WorkspaceContentService, WorkspaceContentServiceServer,
        },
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
    checkouts::{CheckoutIoLocks, DEFAULT_CHECKOUT_STRATEGY_ID},
    content::{ContentManager, receive_artifact_upload},
    db::{EventBus, HostDb, WorkspaceRegistry},
    error::HostError,
    inbox::InboxManager,
    mcp::McpServer,
    orchestrator::Orchestrator,
    profiles::ProfileManager,
    pull_requests::PullRequestManager,
    tasks::TaskManager,
    terminal::{TerminalManager, broadcast_to_output},
    threads::ThreadManager,
    wiki::{WikiManager, service::WikiServiceImpl},
    workspaces::WorkspaceManager,
};
use devcroft_next_protocol::v1::{
    AddPullRequestRequest, DeletePrWatchRuleRequest, DeletePrWatchRuleResponse,
    DiscoverOpenPullRequestsRequest, DiscoverOpenPullRequestsResponse, ListPrWatchRulesRequest,
    ListPrWatchRulesResponse, PrWatchRuleRecord, SyncPrWatchRulesRequest, SyncPrWatchRulesResponse,
    UpsertPrWatchRuleRequest,
};

pub fn serve(paths: &Paths) -> Result<()> {
    let started_at = Instant::now();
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
    let host_db = Arc::new(HostDb::open(&paths.root)?);
    let event_bus = EventBus::new();
    let registry = Arc::new(WorkspaceRegistry::new(
        paths.root.clone(),
        Arc::clone(&host_db),
    ));
    let profile_manager = Arc::new(ProfileManager::new(
        Arc::clone(&host_db),
        Arc::clone(&registry),
        Arc::clone(&event_bus),
    ));
    profile_manager.sync_all_profile_git_configs();
    let inbox_manager = InboxManager::new(
        Arc::clone(&host_db),
        Arc::clone(&registry),
        Arc::clone(&event_bus),
    );
    let terminal_cwd = std::env::current_dir().unwrap_or_else(|_| paths.root.clone());
    let terminal_manager = TerminalManager::new(terminal_cwd, Arc::clone(&registry));
    let checkout_io_locks = CheckoutIoLocks::new();
    let workspace_manager = Arc::new(WorkspaceManager::new(
        Arc::clone(&host_db),
        Arc::clone(&registry),
        Arc::clone(&profile_manager),
        Arc::clone(&terminal_manager),
        Arc::clone(&event_bus),
        Arc::clone(&checkout_io_locks),
    ));
    let content_manager = ContentManager::new(
        Arc::clone(&registry),
        Arc::clone(&workspace_manager),
        Arc::clone(&event_bus),
        Arc::clone(&checkout_io_locks),
    );
    let wiki = WikiManager::new(paths.wiki_dir(), Arc::clone(&event_bus));
    let pull_request_manager = Arc::new(PullRequestManager::new(
        Arc::clone(&registry),
        Arc::clone(&profile_manager),
        Arc::clone(&inbox_manager),
        Arc::clone(&event_bus),
    ));
    let task_manager = Arc::new(TaskManager::new(
        Arc::clone(&registry),
        Arc::clone(&event_bus),
    ));
    let mcp_server = McpServer::new(
        Arc::clone(&workspace_manager),
        Arc::clone(&content_manager),
        Arc::clone(&wiki),
        Arc::clone(&pull_request_manager),
        Arc::clone(&task_manager),
    );
    let orchestrator = Orchestrator::new(
        Arc::clone(&host_db),
        Arc::clone(&registry),
        Arc::clone(&profile_manager),
        Arc::clone(&workspace_manager),
        Arc::clone(&inbox_manager),
        Arc::clone(&event_bus),
        Arc::clone(&checkout_io_locks),
        Arc::clone(&mcp_server),
    );
    let thread_manager = ThreadManager::new(
        Arc::clone(&host_db),
        Arc::clone(&registry),
        Arc::clone(&profile_manager),
        Arc::clone(&event_bus),
        Arc::clone(&orchestrator),
    );

    if let Err(error) = workspace_manager.recover_interrupted_operations() {
        eprintln!("Recover interrupted workspace setup: {error:#}");
    }
    if let Err(error) = content_manager.recover_artifact_storage() {
        eprintln!("Recover artifact storage on startup: {error:#}");
    }
    if let Err(error) = thread_manager.recover_attempts_on_startup() {
        eprintln!("Recover interrupted attempts on startup: {error:#}");
    }
    if let Err(error) = inbox_manager.reconcile_on_startup() {
        eprintln!("Reconcile inbox on startup: {error:#}");
    }
    if let Err(error) = pull_request_manager.reconcile_orphaned_pr_checkouts_on_startup() {
        eprintln!("Skipped orphaned PR checkout cleanup: {error:#}");
    }

    let active_data_dir = paths.root.clone();
    let overridden_by_env = std::env::var_os("DEVCROFT_NEXT_DATA_DIR")
        .filter(|value| !value.is_empty())
        .is_some();
    let host_binary_sha256 = std::env::current_exe()
        .ok()
        .and_then(|exe| file_sha256_hex(&exe))
        .unwrap_or_default();
    eprintln!(
        "Starting devcroft-next-host (pid={}, host_id={}, data_dir={}, sha256={})",
        std::process::id(),
        host_id,
        active_data_dir.display(),
        &host_binary_sha256[..host_binary_sha256.len().min(12)]
    );

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("create host Tokio runtime")?;

    runtime.block_on(async move {
        let (listener, _socket_guard) = bind_unix_listener(&paths.socket)?;
        mcp_server
            .start()
            .await
            .context("start embedded local MCP server")?;
        let shutdown = Arc::new(Notify::new());

        let startup_threads = Arc::clone(&thread_manager);
        tokio::spawn(async move {
            let _ = startup_threads.schedule_queued_work_after_startup().await;
        });
        let startup_prs = Arc::clone(&pull_request_manager);
        tokio::spawn(async move {
            if let Err(error) = startup_prs.reconcile_submitting_drafts_on_startup().await {
                eprintln!("Skipped PR submitting-draft reconciliation on startup: {error}");
            }
        });
        pull_request_manager.spawn_watched_pr_poller(Arc::clone(&shutdown));

        let host_svc = HostServiceImpl {
            host_id,
            started_at,
            active_data_dir,
            overridden_by_env,
            host_binary_sha256,
            shutdown: Arc::clone(&shutdown),
        };
        let profile_svc = ProfileServiceImpl {
            manager: Arc::clone(&profile_manager),
        };
        let inbox_svc = InboxServiceImpl {
            manager: Arc::clone(&inbox_manager),
        };
        let workspace_svc = WorkspaceServiceImpl {
            manager: Arc::clone(&workspace_manager),
            orchestrator: Arc::clone(&orchestrator),
        };
        let task_svc = TaskServiceImpl {
            manager: Arc::clone(&task_manager),
        };
        let thread_svc = ThreadServiceImpl {
            manager: Arc::clone(&thread_manager),
        };
        let terminal_svc = TerminalServiceImpl {
            manager: Arc::clone(&terminal_manager),
            profiles: Arc::clone(&profile_manager),
        };
        let content_svc = WorkspaceContentServiceImpl {
            manager: Arc::clone(&content_manager),
            pull_requests: Arc::clone(&pull_request_manager),
        };

        let server_shutdown = Arc::clone(&shutdown);
        let server_future = Server::builder()
            .add_service(HostServiceServer::new(host_svc))
            .add_service(ProfileServiceServer::new(profile_svc))
            .add_service(InboxServiceServer::new(inbox_svc))
            .add_service(WorkspaceServiceServer::new(workspace_svc))
            .add_service(
                devcroft_next_protocol::v1::task_service_server::TaskServiceServer::new(task_svc),
            )
            .add_service(ThreadServiceServer::new(thread_svc))
            .add_service(TerminalServiceServer::new(terminal_svc))
            .add_service(WorkspaceContentServiceServer::new(content_svc))
            .add_service(WikiServiceServer::new(WikiServiceImpl(wiki)))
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
        mcp_server.shutdown();
        thread_manager.terminate_in_memory_handles();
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
            "Incompatible preview host. Restart the preview host before reopening Devcroft Next.",
        ));
    }
    Ok(())
}

struct HostServiceImpl {
    host_id: String,
    started_at: Instant,
    active_data_dir: PathBuf,
    overridden_by_env: bool,
    host_binary_sha256: String,
    shutdown: Arc<Notify>,
}

impl HostServiceImpl {
    fn host_info(&self) -> HostInfo {
        HostInfo {
            version: Some(ProtocolVersion::current()),
            host_id: self.host_id.clone(),
            checkout_strategy: DEFAULT_CHECKOUT_STRATEGY_ID.to_owned(),
            data_dir: self.active_data_dir.to_string_lossy().into_owned(),
            data_dir_overridden_by_env: self.overridden_by_env,
            host_binary_sha256: self.host_binary_sha256.clone(),
        }
    }
}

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

async fn run_blocking<T: Send + 'static>(
    worker: &'static str,
    action: impl FnOnce() -> Result<T, HostError> + Send + 'static,
) -> Result<Response<T>, Status> {
    tokio::task::spawn_blocking(action)
        .await
        .map_err(|error| Status::internal(format!("{worker}: {error}")))?
        .map(Response::new)
        .map_err(Status::from)
}

struct ProfileServiceImpl {
    manager: Arc<ProfileManager>,
}

#[tonic::async_trait]
impl ProfileService for ProfileServiceImpl {
    async fn list_profiles(
        &self,
        _request: Request<ListProfilesRequest>,
    ) -> Result<Response<ListProfilesResponse>, Status> {
        let manager = Arc::clone(&self.manager);
        run_blocking("Profile worker", move || {
            Ok(ListProfilesResponse {
                profiles: manager.list()?,
            })
        })
        .await
    }

    async fn get_profile(
        &self,
        request: Request<GetProfileRequest>,
    ) -> Result<Response<Profile>, Status> {
        let manager = Arc::clone(&self.manager);
        let profile_id = request.into_inner().profile_id;
        run_blocking("Profile worker", move || manager.get(&profile_id)).await
    }

    async fn upsert_profile(
        &self,
        request: Request<UpsertProfileRequest>,
    ) -> Result<Response<Profile>, Status> {
        let manager = Arc::clone(&self.manager);
        let req = request.into_inner();
        run_blocking("Profile worker", move || manager.upsert(req)).await
    }

    async fn get_git_hub_account(
        &self,
        request: Request<GetGitHubAccountRequest>,
    ) -> Result<Response<GetGitHubAccountResponse>, Status> {
        let login = self
            .manager
            .github_account(&request.into_inner().profile_id)
            .await?;
        Ok(Response::new(GetGitHubAccountResponse { login }))
    }

    async fn delete_profile(
        &self,
        request: Request<DeleteProfileRequest>,
    ) -> Result<Response<DeleteProfileResponse>, Status> {
        let manager = Arc::clone(&self.manager);
        let req = request.into_inner();
        run_blocking("Profile worker", move || manager.delete(req)).await
    }

    async fn get_usage_summary(
        &self,
        request: Request<GetUsageSummaryRequest>,
    ) -> Result<Response<UsageSummaryResponse>, Status> {
        let request = request.into_inner();
        self.manager
            .usage_summary(&request.profile_id, request.refresh_codex)
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn list_provider_models(
        &self,
        request: Request<ListProviderModelsRequest>,
    ) -> Result<Response<ListProviderModelsResponse>, Status> {
        self.manager
            .list_provider_models(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }
}

struct InboxServiceImpl {
    manager: Arc<InboxManager>,
}

#[tonic::async_trait]
impl InboxService for InboxServiceImpl {
    type SubscribeInboxFeedStream =
        Pin<Box<dyn Stream<Item = Result<EventEnvelope, Status>> + Send + 'static>>;

    async fn list_inbox_feed(
        &self,
        request: Request<ListInboxRequest>,
    ) -> Result<Response<ListInboxResponse>, Status> {
        let manager = Arc::clone(&self.manager);
        let req = request.into_inner();
        run_blocking("Inbox worker", move || manager.list(&req)).await
    }

    async fn mark_inbox_read(
        &self,
        request: Request<MarkInboxReadRequest>,
    ) -> Result<Response<InboxItem>, Status> {
        let manager = Arc::clone(&self.manager);
        let req = request.into_inner();
        run_blocking("Inbox worker", move || manager.mark_read(&req)).await
    }

    async fn list_agent_sessions(
        &self,
        _request: Request<ListAgentSessionsRequest>,
    ) -> Result<Response<ListAgentSessionsResponse>, Status> {
        let manager = Arc::clone(&self.manager);
        run_blocking("Agent sessions worker", move || {
            manager.list_agent_sessions()
        })
        .await
    }

    async fn subscribe_inbox_feed(
        &self,
        request: Request<SubscribeInboxRequest>,
    ) -> Result<Response<Self::SubscribeInboxFeedStream>, Status> {
        let manager = Arc::clone(&self.manager);
        let req = request.into_inner();
        let stream = tokio::task::spawn_blocking(move || manager.subscribe(req))
            .await
            .map_err(|error| Status::internal(format!("Inbox subscribe worker: {error}")))?
            .map_err(Status::from)?;
        Ok(Response::new(Box::pin(stream)))
    }
}

struct WorkspaceServiceImpl {
    manager: Arc<WorkspaceManager>,
    orchestrator: Arc<Orchestrator>,
}

impl WorkspaceServiceImpl {
    async fn execute<T: Send + 'static>(
        &self,
        action: impl FnOnce(&WorkspaceManager) -> Result<T, HostError> + Send + 'static,
    ) -> Result<Response<T>, Status> {
        let manager = Arc::clone(&self.manager);
        tokio::task::spawn_blocking(move || action(&manager))
            .await
            .map_err(|error| Status::internal(format!("Workspace worker: {error}")))?
            .map(Response::new)
            .map_err(Status::from)
    }
}

#[tonic::async_trait]
impl WorkspaceService for WorkspaceServiceImpl {
    async fn list_workspaces(
        &self,
        request: Request<ListWorkspacesRequest>,
    ) -> Result<Response<ListWorkspacesResponse>, Status> {
        let profile_id = request.into_inner().profile_id;
        self.execute(move |manager| {
            Ok(ListWorkspacesResponse {
                workspaces: manager.list(&profile_id)?,
            })
        })
        .await
    }

    async fn get_workspace(
        &self,
        request: Request<GetWorkspaceRequest>,
    ) -> Result<Response<Workspace>, Status> {
        let workspace_id = request.into_inner().workspace_id;
        self.execute(move |manager| manager.get(&workspace_id))
            .await
    }

    async fn list_dirty_sessions(
        &self,
        request: Request<GetWorkspaceRequest>,
    ) -> Result<Response<ListDirtySessionsResponse>, Status> {
        let workspace_id = request.into_inner().workspace_id;
        self.execute(move |manager| {
            Ok(ListDirtySessionsResponse {
                session_ids: manager.list_dirty_sessions(&workspace_id)?,
            })
        })
        .await
    }

    async fn create_workspace(
        &self,
        request: Request<CreateWorkspaceRequest>,
    ) -> Result<Response<Workspace>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.create(req)).await
    }

    async fn update_workspace(
        &self,
        request: Request<UpdateWorkspaceRequest>,
    ) -> Result<Response<Workspace>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.update(req)).await
    }

    async fn delete_workspace(
        &self,
        request: Request<DeleteWorkspaceRequest>,
    ) -> Result<Response<DeleteWorkspaceResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.delete(req)).await
    }

    async fn add_workspace_repo(
        &self,
        request: Request<AddWorkspaceRepoRequest>,
    ) -> Result<Response<Workspace>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.add_repo(req)).await
    }

    async fn remove_workspace_repo(
        &self,
        request: Request<RemoveWorkspaceRepoRequest>,
    ) -> Result<Response<Workspace>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.remove_repo(req)).await
    }

    async fn refresh_repo_index(
        &self,
        request: Request<RefreshRepoIndexRequest>,
    ) -> Result<Response<Workspace>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.refresh_repo_index(req))
            .await
    }

    async fn create_session(
        &self,
        request: Request<CreateSessionRequest>,
    ) -> Result<Response<Session>, Status> {
        self.orchestrator
            .create_session(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn get_session(
        &self,
        request: Request<GetSessionRequest>,
    ) -> Result<Response<Session>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.get_session(&req)).await
    }

    async fn checkout_session_repos(
        &self,
        request: Request<devcroft_next_protocol::v1::CheckoutSessionReposRequest>,
    ) -> Result<Response<Session>, Status> {
        self.execute(move |manager| manager.checkout_session_repos(request.into_inner()))
            .await
    }

    async fn update_session_repo_base(
        &self,
        request: Request<devcroft_next_protocol::v1::UpdateSessionRepoBaseRequest>,
    ) -> Result<Response<Session>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.update_session_repo_base(&req))
            .await
    }

    async fn retry_session_checkouts(
        &self,
        request: Request<GetSessionRequest>,
    ) -> Result<Response<Session>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.retry_session_checkouts(&req))
            .await
    }

    async fn rename_session(
        &self,
        request: Request<RenameSessionRequest>,
    ) -> Result<Response<Session>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.rename_session(req))
            .await
    }

    async fn archive_session(
        &self,
        request: Request<CleanupSessionRequest>,
    ) -> Result<Response<CleanupSessionResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.archive_session(req))
            .await
    }

    async fn delete_session(
        &self,
        request: Request<CleanupSessionRequest>,
    ) -> Result<Response<CleanupSessionResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.delete_session(req))
            .await
    }

    async fn cancel_session_cleanup(
        &self,
        request: Request<GetSessionRequest>,
    ) -> Result<Response<Session>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.cancel_session_cleanup(&req))
            .await
    }

    async fn get_session_diff(
        &self,
        request: Request<GetSessionDiffRequest>,
    ) -> Result<Response<GetSessionDiffResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.get_session_diff(&req))
            .await
    }

    async fn discard_session_changes(
        &self,
        request: Request<DiscardSessionChangesRequest>,
    ) -> Result<Response<DiscardSessionChangesResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.discard_session_changes(&req))
            .await
    }
}

struct TaskServiceImpl {
    manager: Arc<TaskManager>,
}

impl TaskServiceImpl {
    async fn execute<T: Send + 'static>(
        &self,
        action: impl FnOnce(&TaskManager) -> Result<T, HostError> + Send + 'static,
    ) -> Result<Response<T>, Status> {
        let manager = Arc::clone(&self.manager);
        tokio::task::spawn_blocking(move || action(&manager))
            .await
            .map_err(|error| Status::internal(format!("Task worker: {error}")))?
            .map(Response::new)
            .map_err(Status::from)
    }
}

#[tonic::async_trait]
impl devcroft_next_protocol::v1::task_service_server::TaskService for TaskServiceImpl {
    async fn list_tasks(
        &self,
        request: Request<devcroft_next_protocol::v1::ListTasksRequest>,
    ) -> Result<Response<devcroft_next_protocol::v1::ListTasksResponse>, Status> {
        self.execute(move |manager| manager.list_tasks(request.into_inner()))
            .await
    }

    async fn get_task(
        &self,
        request: Request<devcroft_next_protocol::v1::GetTaskRequest>,
    ) -> Result<Response<devcroft_next_protocol::v1::TaskDetail>, Status> {
        self.execute(move |manager| manager.get_task(request.into_inner()))
            .await
    }

    async fn create_task(
        &self,
        request: Request<devcroft_next_protocol::v1::CreateTaskRequest>,
    ) -> Result<Response<devcroft_next_protocol::v1::TaskDetail>, Status> {
        self.execute(move |manager| manager.create_task(request.into_inner()))
            .await
    }

    async fn update_task(
        &self,
        request: Request<devcroft_next_protocol::v1::UpdateTaskRequest>,
    ) -> Result<Response<devcroft_next_protocol::v1::TaskDetail>, Status> {
        self.execute(move |manager| manager.update_task(request.into_inner()))
            .await
    }

    async fn archive_task(
        &self,
        request: Request<devcroft_next_protocol::v1::ArchiveTaskRequest>,
    ) -> Result<Response<devcroft_next_protocol::v1::TaskDetail>, Status> {
        self.execute(move |manager| manager.archive_task(request.into_inner()))
            .await
    }

    async fn delete_task(
        &self,
        request: Request<devcroft_next_protocol::v1::DeleteTaskRequest>,
    ) -> Result<Response<devcroft_next_protocol::v1::DeleteTaskResponse>, Status> {
        self.execute(move |manager| manager.delete_task(request.into_inner()))
            .await
    }

    async fn add_task_comment(
        &self,
        request: Request<devcroft_next_protocol::v1::AddTaskCommentRequest>,
    ) -> Result<Response<devcroft_next_protocol::v1::TaskComment>, Status> {
        self.execute(move |manager| manager.add_task_comment(request.into_inner()))
            .await
    }

    async fn update_task_comment(
        &self,
        request: Request<devcroft_next_protocol::v1::UpdateTaskCommentRequest>,
    ) -> Result<Response<devcroft_next_protocol::v1::TaskComment>, Status> {
        self.execute(move |manager| manager.update_task_comment(request.into_inner()))
            .await
    }

    async fn delete_task_comment(
        &self,
        request: Request<devcroft_next_protocol::v1::DeleteTaskCommentRequest>,
    ) -> Result<Response<devcroft_next_protocol::v1::DeleteTaskCommentResponse>, Status> {
        self.execute(move |manager| manager.delete_task_comment(request.into_inner()))
            .await
    }

    async fn link_session_task(
        &self,
        request: Request<devcroft_next_protocol::v1::LinkSessionTaskRequest>,
    ) -> Result<Response<devcroft_next_protocol::v1::LinkSessionTaskResponse>, Status> {
        self.execute(move |manager| manager.link_session_task(request.into_inner()))
            .await
    }

    async fn unlink_session_task(
        &self,
        request: Request<devcroft_next_protocol::v1::UnlinkSessionTaskRequest>,
    ) -> Result<Response<devcroft_next_protocol::v1::UnlinkSessionTaskResponse>, Status> {
        self.execute(move |manager| manager.unlink_session_task(request.into_inner()))
            .await
    }

    async fn link_task_artifact(
        &self,
        request: Request<devcroft_next_protocol::v1::LinkTaskArtifactRequest>,
    ) -> Result<Response<devcroft_next_protocol::v1::LinkTaskArtifactResponse>, Status> {
        self.execute(move |manager| manager.link_task_artifact(request.into_inner()))
            .await
    }

    async fn unlink_task_artifact(
        &self,
        request: Request<devcroft_next_protocol::v1::UnlinkTaskArtifactRequest>,
    ) -> Result<Response<devcroft_next_protocol::v1::UnlinkTaskArtifactResponse>, Status> {
        self.execute(move |manager| manager.unlink_task_artifact(request.into_inner()))
            .await
    }

    async fn link_task_pull_request(
        &self,
        request: Request<devcroft_next_protocol::v1::LinkTaskPullRequestRequest>,
    ) -> Result<Response<devcroft_next_protocol::v1::LinkTaskPullRequestResponse>, Status> {
        self.execute(move |manager| manager.link_task_pull_request(request.into_inner()))
            .await
    }

    async fn unlink_task_pull_request(
        &self,
        request: Request<devcroft_next_protocol::v1::UnlinkTaskPullRequestRequest>,
    ) -> Result<Response<devcroft_next_protocol::v1::UnlinkTaskPullRequestResponse>, Status> {
        self.execute(move |manager| manager.unlink_task_pull_request(request.into_inner()))
            .await
    }
}

struct ThreadServiceImpl {
    manager: Arc<ThreadManager>,
}

#[tonic::async_trait]
impl ThreadService for ThreadServiceImpl {
    type SubscribeEventsStream =
        Pin<Box<dyn Stream<Item = Result<EventEnvelope, Status>> + Send + 'static>>;

    async fn list_conversations(
        &self,
        request: Request<ListConversationsRequest>,
    ) -> Result<Response<ListConversationsResponse>, Status> {
        let manager = Arc::clone(&self.manager);
        let req = request.into_inner();
        run_blocking("Thread worker", move || manager.list_conversations(&req)).await
    }

    async fn get_conversation(
        &self,
        request: Request<GetConversationRequest>,
    ) -> Result<Response<ConversationSnapshot>, Status> {
        let manager = Arc::clone(&self.manager);
        let req = request.into_inner();
        run_blocking("Thread worker", move || manager.get_conversation(&req)).await
    }

    async fn create_conversation(
        &self,
        request: Request<CreateConversationRequest>,
    ) -> Result<Response<ConversationSnapshot>, Status> {
        let manager = Arc::clone(&self.manager);
        let req = request.into_inner();
        run_blocking("Thread worker", move || manager.create_conversation(req)).await
    }

    async fn delete_general_chat(
        &self,
        request: Request<DeleteGeneralChatRequest>,
    ) -> Result<Response<DeleteGeneralChatResponse>, Status> {
        let manager = Arc::clone(&self.manager);
        let req = request.into_inner();
        run_blocking("Thread worker", move || manager.delete_general_chat(req)).await
    }

    async fn rename_conversation(
        &self,
        request: Request<RenameConversationRequest>,
    ) -> Result<Response<devcroft_next_protocol::v1::ConversationSummary>, Status> {
        let manager = Arc::clone(&self.manager);
        let req = request.into_inner();
        run_blocking("Thread worker", move || manager.rename_conversation(req)).await
    }

    async fn enqueue_work(
        &self,
        request: Request<EnqueueWorkRequest>,
    ) -> Result<Response<EnqueueWorkResponse>, Status> {
        self.manager
            .enqueue_work(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn stop_background_work(
        &self,
        request: Request<devcroft_next_protocol::v1::StopBackgroundWorkRequest>,
    ) -> Result<Response<devcroft_next_protocol::v1::StopBackgroundWorkResponse>, Status> {
        let req = request.into_inner();
        let result = self
            .manager
            .cancel_attempt(CancelAttemptRequest {
                command_id: req.command_id,
                workspace_id: req.workspace_id,
                profile_id: req.profile_id,
                attempt_id: req.owner_attempt_id,
            })
            .await
            .map_err(Status::from)?;
        Ok(Response::new(
            devcroft_next_protocol::v1::StopBackgroundWorkResponse {
                attempt: result.attempt,
                deduplicated: result.deduplicated,
            },
        ))
    }

    async fn cancel_attempt(
        &self,
        request: Request<CancelAttemptRequest>,
    ) -> Result<Response<CancelAttemptResponse>, Status> {
        self.manager
            .cancel_attempt(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn cancel_queued_work(
        &self,
        request: Request<devcroft_next_protocol::v1::CancelQueuedWorkRequest>,
    ) -> Result<Response<devcroft_next_protocol::v1::CancelQueuedWorkResponse>, Status> {
        self.manager
            .cancel_queued_work(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn retry_attempt(
        &self,
        request: Request<RetryAttemptRequest>,
    ) -> Result<Response<RetryAttemptResponse>, Status> {
        self.manager
            .retry_attempt(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn resolve_uncertain_attempt(
        &self,
        request: Request<ResolveUncertainAttemptRequest>,
    ) -> Result<Response<ResolveUncertainAttemptResponse>, Status> {
        self.manager
            .resolve_uncertain_attempt(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn delegate_child(
        &self,
        request: Request<DelegateChildRequest>,
    ) -> Result<Response<DelegateChildResponse>, Status> {
        self.manager
            .delegate_child(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn start_review(
        &self,
        request: Request<StartReviewRequest>,
    ) -> Result<Response<StartReviewResponse>, Status> {
        self.manager
            .start_review(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn answer_request(
        &self,
        request: Request<AnswerRequestRequest>,
    ) -> Result<Response<AnswerRequestResponse>, Status> {
        self.manager
            .answer_request(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn subscribe_events(
        &self,
        request: Request<SubscribeEventsRequest>,
    ) -> Result<Response<Self::SubscribeEventsStream>, Status> {
        let manager = Arc::clone(&self.manager);
        let req = request.into_inner();
        let stream = tokio::task::spawn_blocking(move || manager.subscribe_events(req))
            .await
            .map_err(|error| Status::internal(format!("Event subscribe worker: {error}")))?
            .map_err(Status::from)?;
        Ok(Response::new(Box::pin(stream)))
    }
}

struct TerminalServiceImpl {
    manager: Arc<TerminalManager>,
    profiles: Arc<ProfileManager>,
}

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

struct WorkspaceContentServiceImpl {
    manager: Arc<ContentManager>,
    pull_requests: Arc<PullRequestManager>,
}

impl WorkspaceContentServiceImpl {
    async fn execute<T: Send + 'static>(
        &self,
        action: impl FnOnce(&ContentManager) -> Result<T, HostError> + Send + 'static,
    ) -> Result<Response<T>, Status> {
        let manager = Arc::clone(&self.manager);
        tokio::task::spawn_blocking(move || action(&manager))
            .await
            .map_err(|error| Status::internal(format!("Content worker: {error}")))?
            .map(Response::new)
            .map_err(Status::from)
    }
}

#[tonic::async_trait]
impl WorkspaceContentService for WorkspaceContentServiceImpl {
    async fn read_file(
        &self,
        request: Request<ReadFileRequest>,
    ) -> Result<Response<ReadFileResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.read_file(&req)).await
    }

    async fn save_file(
        &self,
        request: Request<SaveFileRequest>,
    ) -> Result<Response<SaveFileResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.save_file(req)).await
    }

    async fn list_files(
        &self,
        request: Request<ListFilesRequest>,
    ) -> Result<Response<ListFilesResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.list_files(&req)).await
    }

    async fn search_files(
        &self,
        request: Request<SearchFilesRequest>,
    ) -> Result<Response<SearchFilesResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.search_files(&req))
            .await
    }

    async fn create_entry(
        &self,
        request: Request<CreateEntryRequest>,
    ) -> Result<Response<CreateEntryResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.create_entry(req)).await
    }

    async fn rename_entry(
        &self,
        request: Request<RenameEntryRequest>,
    ) -> Result<Response<RenameEntryResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.rename_entry(req)).await
    }

    async fn delete_entry(
        &self,
        request: Request<DeleteEntryRequest>,
    ) -> Result<Response<DeleteEntryResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.delete_entry(req)).await
    }

    async fn list_artifacts(
        &self,
        request: Request<ListArtifactsRequest>,
    ) -> Result<Response<ListArtifactsResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.list_artifacts(&req))
            .await
    }

    async fn get_artifact(
        &self,
        request: Request<GetArtifactRequest>,
    ) -> Result<Response<GetArtifactResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.get_artifact(&req))
            .await
    }

    async fn list_artifact_revisions(
        &self,
        request: Request<ListArtifactRevisionsRequest>,
    ) -> Result<Response<ListArtifactRevisionsResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.list_artifact_revisions(&req))
            .await
    }

    async fn upsert_artifact(
        &self,
        request: Request<UpsertArtifactRequest>,
    ) -> Result<Response<GetArtifactResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.upsert_artifact(req))
            .await
    }

    async fn upsert_artifact_with_assets(
        &self,
        request: Request<tonic::Streaming<ArtifactUploadPart>>,
    ) -> Result<Response<GetArtifactResponse>, Status> {
        let (req, assets) = receive_artifact_upload(request.into_inner()).await?;
        self.execute(move |manager| manager.upsert_artifact_with_assets(req, assets))
            .await
    }

    async fn get_artifact_asset(
        &self,
        request: Request<GetArtifactAssetRequest>,
    ) -> Result<Response<GetArtifactAssetResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.get_artifact_asset(&req))
            .await
    }

    async fn archive_artifact(
        &self,
        request: Request<ArchiveArtifactRequest>,
    ) -> Result<Response<ArtifactRecord>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.archive_artifact(req))
            .await
    }

    async fn list_pull_requests(
        &self,
        request: Request<ListPullRequestsRequest>,
    ) -> Result<Response<ListPullRequestsResponse>, Status> {
        let prs = Arc::clone(&self.pull_requests);
        let req = request.into_inner();
        run_blocking("Pull request worker", move || prs.list(req)).await
    }

    async fn get_pull_request(
        &self,
        request: Request<GetPullRequestRequest>,
    ) -> Result<Response<PullRequestRecord>, Status> {
        let prs = Arc::clone(&self.pull_requests);
        let req = request.into_inner();
        run_blocking("Pull request worker", move || prs.get(req)).await
    }

    async fn get_pull_request_diff(
        &self,
        request: Request<GetPullRequestDiffRequest>,
    ) -> Result<Response<GetPullRequestDiffResponse>, Status> {
        self.pull_requests
            .get_diff(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn list_pull_request_comments(
        &self,
        request: Request<ListPullRequestCommentsRequest>,
    ) -> Result<Response<ListPullRequestCommentsResponse>, Status> {
        self.pull_requests
            .list_comments(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn sync_pull_requests(
        &self,
        request: Request<SyncPullRequestsRequest>,
    ) -> Result<Response<SyncPullRequestsResponse>, Status> {
        self.pull_requests
            .sync(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn set_pull_request_watched(
        &self,
        request: Request<SetPullRequestWatchedRequest>,
    ) -> Result<Response<PullRequestRecord>, Status> {
        let prs = Arc::clone(&self.pull_requests);
        let req = request.into_inner();
        run_blocking("Pull request worker", move || prs.set_watched(req)).await
    }

    async fn add_pull_request(
        &self,
        request: Request<AddPullRequestRequest>,
    ) -> Result<Response<PullRequestRecord>, Status> {
        self.pull_requests
            .add_pull_request(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn discover_open_pull_requests(
        &self,
        request: Request<DiscoverOpenPullRequestsRequest>,
    ) -> Result<Response<DiscoverOpenPullRequestsResponse>, Status> {
        self.pull_requests
            .discover_open_pull_requests(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn list_pr_watch_rules(
        &self,
        request: Request<ListPrWatchRulesRequest>,
    ) -> Result<Response<ListPrWatchRulesResponse>, Status> {
        let prs = Arc::clone(&self.pull_requests);
        let req = request.into_inner();
        run_blocking("Pull request worker", move || prs.list_watch_rules(req)).await
    }

    async fn upsert_pr_watch_rule(
        &self,
        request: Request<UpsertPrWatchRuleRequest>,
    ) -> Result<Response<PrWatchRuleRecord>, Status> {
        let prs = Arc::clone(&self.pull_requests);
        let req = request.into_inner();
        run_blocking("Pull request worker", move || prs.upsert_watch_rule(req)).await
    }

    async fn delete_pr_watch_rule(
        &self,
        request: Request<DeletePrWatchRuleRequest>,
    ) -> Result<Response<DeletePrWatchRuleResponse>, Status> {
        let prs = Arc::clone(&self.pull_requests);
        let req = request.into_inner();
        run_blocking("Pull request worker", move || prs.delete_watch_rule(req)).await
    }

    async fn sync_pr_watch_rules(
        &self,
        request: Request<SyncPrWatchRulesRequest>,
    ) -> Result<Response<SyncPrWatchRulesResponse>, Status> {
        self.pull_requests
            .sync_watch_rules(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn list_pr_draft_comments(
        &self,
        request: Request<ListPrDraftCommentsRequest>,
    ) -> Result<Response<ListPrDraftCommentsResponse>, Status> {
        let prs = Arc::clone(&self.pull_requests);
        let req = request.into_inner();
        run_blocking("Pull request worker", move || prs.list_draft_comments(req)).await
    }

    async fn upsert_pr_draft_comment(
        &self,
        request: Request<UpsertPrDraftCommentRequest>,
    ) -> Result<Response<PrDraftCommentRecord>, Status> {
        let prs = Arc::clone(&self.pull_requests);
        let req = request.into_inner();
        run_blocking("Pull request worker", move || prs.upsert_draft_comment(req)).await
    }

    async fn discard_pr_draft_comment(
        &self,
        request: Request<DiscardPrDraftCommentRequest>,
    ) -> Result<Response<PrDraftCommentRecord>, Status> {
        let prs = Arc::clone(&self.pull_requests);
        let req = request.into_inner();
        run_blocking("Pull request worker", move || {
            prs.discard_draft_comment(req)
        })
        .await
    }

    async fn materialize_pr_checkout(
        &self,
        request: Request<MaterializePrCheckoutRequest>,
    ) -> Result<Response<MaterializePrCheckoutResponse>, Status> {
        self.pull_requests
            .materialize_checkout(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn submit_pr_review(
        &self,
        request: Request<SubmitPrReviewRequest>,
    ) -> Result<Response<SubmitPrReviewResponse>, Status> {
        self.pull_requests
            .submit_review(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn reply_to_pr_comment(
        &self,
        request: Request<ReplyToPrCommentRequest>,
    ) -> Result<Response<ReplyToPrCommentResponse>, Status> {
        self.pull_requests
            .reply_to_comment(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn set_pr_thread_resolved(
        &self,
        request: Request<SetPrThreadResolvedRequest>,
    ) -> Result<Response<SetPrThreadResolvedResponse>, Status> {
        self.pull_requests
            .set_thread_resolved(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn create_pull_request(
        &self,
        request: Request<CreatePullRequestRequest>,
    ) -> Result<Response<PullRequestRecord>, Status> {
        self.pull_requests
            .create_pull_request(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn merge_pull_request(
        &self,
        request: Request<MergePullRequestRequest>,
    ) -> Result<Response<PullRequestRecord>, Status> {
        self.pull_requests
            .merge_pull_request(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn rerun_pr_checks(
        &self,
        request: Request<RerunPrChecksRequest>,
    ) -> Result<Response<RerunPrChecksResponse>, Status> {
        self.pull_requests
            .rerun_pr_checks(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }
}
