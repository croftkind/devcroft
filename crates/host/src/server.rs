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
use devcroft_client::{Paths, file_sha256_hex, save_data_dir_selection};
use devcroft_protocol::{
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
        SearchFilesRequest, SearchFilesResponse, Session, SessionSummary, SetDataDirectoryRequest,
        SetPrThreadResolvedRequest, SetPrThreadResolvedResponse, SetPullRequestWatchedRequest,
        SetSessionPinnedRequest, StartReviewRequest, StartReviewResponse, SubmitPrReviewRequest,
        SubmitPrReviewResponse, SubscribeEventsRequest, SubscribeInboxRequest,
        SyncPullRequestsRequest, SyncPullRequestsResponse, TerminalInfo, TerminalInput,
        TerminalOutput, UpdateWorkspaceRequest, UpsertArtifactRequest, UpsertPrDraftCommentRequest,
        UpsertProfileRequest, UsageSummaryResponse, Workspace,
        artifact_service_server::{ArtifactService, ArtifactServiceServer},
        file_service_server::{FileService, FileServiceServer},
        host_service_server::{HostService, HostServiceServer},
        inbox_service_server::{InboxService, InboxServiceServer},
        profile_service_server::{ProfileService, ProfileServiceServer},
        pull_request_service_server::{PullRequestService, PullRequestServiceServer},
        terminal_input::Payload as InputPayload,
        terminal_output::Payload as OutputPayload,
        terminal_service_server::{TerminalService, TerminalServiceServer},
        thread_service_server::{ThreadService, ThreadServiceServer},
        wiki_service_server::WikiServiceServer,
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
use devcroft_protocol::v1::{
    AddPullRequestRequest, DeletePrWatchRuleRequest, DeletePrWatchRuleResponse,
    DiscoverOpenPullRequestsRequest, DiscoverOpenPullRequestsResponse, ListPrWatchRulesRequest,
    ListPrWatchRulesResponse, PrWatchRuleRecord, SyncPrWatchRulesRequest, SyncPrWatchRulesResponse,
    UpsertPrWatchRuleRequest,
};

// GUI launches on macOS commonly inherit just 256 descriptors. Leave room
// for PTYs while repository scans and agent processes have files open.
#[cfg(target_os = "macos")]
fn raise_file_limit() -> std::io::Result<()> {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: both calls use a valid rlimit and affect only this process.
    unsafe {
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        let target = 4096.min(limit.rlim_max);
        if limit.rlim_cur < target {
            limit.rlim_cur = target;
            if libc::setrlimit(libc::RLIMIT_NOFILE, &limit) != 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
    }
    Ok(())
}

pub fn serve(paths: &Paths) -> Result<()> {
    #[cfg(target_os = "macos")]
    if let Err(error) = raise_file_limit() {
        eprintln!("Could not raise host file descriptor limit: {error}");
    }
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
        "data root must be owned by the current user and writable only by that user"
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
        "host lock is not a regular file"
    );
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            bail!("a host already owns {}", paths.root.display())
        }
        Err(error) => return Err(error).context("acquire host lock"),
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
    if let Err(error) = content_manager.recover_media_storage() {
        eprintln!("Recover media storage: {error}");
    }
    if let Err(error) = content_manager.recover_artifact_storage() {
        eprintln!("Recover artifact storage on startup: {error:#}");
    }
    if let Err(error) = orchestrator.recover_attempts_on_startup() {
        eprintln!("Recover interrupted attempts on startup: {error:#}");
    }
    if let Err(error) = inbox_manager.reconcile_on_startup() {
        eprintln!("Reconcile inbox on startup: {error:#}");
    }
    if let Err(error) = pull_request_manager.reconcile_orphaned_pr_checkouts_on_startup() {
        eprintln!("Skipped orphaned PR checkout cleanup: {error:#}");
    }

    let active_data_dir = paths.root.clone();
    let overridden_by_env = std::env::var_os("DEVCROFT_DATA_DIR")
        .filter(|value| !value.is_empty())
        .is_some();
    let host_binary_sha256 = std::env::current_exe()
        .ok()
        .and_then(|exe| file_sha256_hex(&exe))
        .unwrap_or_default();
    eprintln!(
        "Starting devcroft-host (pid={}, host_id={}, data_dir={}, sha256={})",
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

        let server_shutdown = shutdown.clone().notified_owned();
        let stopping = shutdown.clone().notified_owned();
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        let mut interrupt =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;
        let signal_shutdown = shutdown.clone();
        tokio::spawn(async move {
            tokio::select! {
                _ = terminate.recv() => {},
                _ = interrupt.recv() => {},
            }
            signal_shutdown.notify_waiters();
        });

        let startup_orchestrator = Arc::clone(&orchestrator);
        tokio::spawn(async move {
            let _ = startup_orchestrator
                .schedule_queued_work_after_startup()
                .await;
        });
        pull_request_manager.release_interrupted_drafts()?;
        pull_request_manager.spawn_watched_pr_poller(Arc::clone(&shutdown));
        workspace_manager.spawn_retention_sweeper(Arc::clone(&shutdown));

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
            manager: thread_manager,
            orchestrator: Arc::clone(&orchestrator),
        };
        let terminal_svc = TerminalServiceImpl {
            manager: Arc::clone(&terminal_manager),
            profiles: Arc::clone(&profile_manager),
        };
        let content_svc = ContentServices {
            manager: Arc::clone(&content_manager),
            pull_requests: Arc::clone(&pull_request_manager),
        };

        let server_future = Server::builder()
            .add_service(HostServiceServer::new(host_svc))
            .add_service(ProfileServiceServer::new(profile_svc))
            .add_service(InboxServiceServer::new(inbox_svc))
            .add_service(WorkspaceServiceServer::new(workspace_svc))
            .add_service(
                devcroft_protocol::v1::task_service_server::TaskServiceServer::new(task_svc),
            )
            .add_service(ThreadServiceServer::new(thread_svc))
            .add_service(TerminalServiceServer::new(terminal_svc))
            .add_service(FileServiceServer::new(content_svc.clone()))
            .add_service(
                devcroft_protocol::v1::media_service_server::MediaServiceServer::new(
                    content_svc.clone(),
                )
                .max_encoding_message_size(16 * 1024 * 1024),
            )
            .add_service(ArtifactServiceServer::new(content_svc.clone()))
            .add_service(PullRequestServiceServer::new(content_svc))
            .add_service(WikiServiceServer::new(WikiServiceImpl(wiki)))
            .serve_with_incoming_shutdown(UnixListenerStream::new(listener), async move {
                server_shutdown.await;
            });

        tokio::pin!(server_future);
        let force_deadline = async {
            stopping.await;
            tokio::time::sleep(Duration::from_millis(100)).await;
        };

        let result = tokio::select! {
            res = &mut server_future => res.context("serve host gRPC server"),
            _ = force_deadline => Ok(()),
        };
        tokio::task::spawn_blocking(move || {
            orchestrator.terminate_in_memory_handles();
            terminal_manager.close_all();
        })
        .await
        .context("shut down host services")?;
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
        Err(error) => Err(error).context("read persistent host ID"),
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
                "endpoint is not a socket: {}",
                path.display()
            );
            match StdUnixStream::connect(path) {
                Ok(_) => bail!("a live listener already owns {}", path.display()),
                Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => {
                    fs::remove_file(path)?
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error).context("inspect existing socket"),
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error).context("inspect socket path"),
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
            "Incompatible host. Restart the host before reopening Devcroft.",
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

mod host;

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

mod profile;

struct InboxServiceImpl {
    manager: Arc<InboxManager>,
}

mod inbox;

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
        run_blocking("Workspace worker", move || action(&manager)).await
    }
}

mod workspace;

struct TaskServiceImpl {
    manager: Arc<TaskManager>,
}

impl TaskServiceImpl {
    async fn execute<T: Send + 'static>(
        &self,
        action: impl FnOnce(&TaskManager) -> Result<T, HostError> + Send + 'static,
    ) -> Result<Response<T>, Status> {
        let manager = Arc::clone(&self.manager);
        run_blocking("Task worker", move || action(&manager)).await
    }
}

mod task;

struct ThreadServiceImpl {
    orchestrator: Arc<Orchestrator>,
    manager: Arc<ThreadManager>,
}

mod thread;

struct TerminalServiceImpl {
    manager: Arc<TerminalManager>,
    profiles: Arc<ProfileManager>,
}

mod terminal;

#[derive(Clone)]
struct ContentServices {
    manager: Arc<ContentManager>,
    pull_requests: Arc<PullRequestManager>,
}

impl ContentServices {
    async fn execute<T: Send + 'static>(
        &self,
        action: impl FnOnce(&ContentManager) -> Result<T, HostError> + Send + 'static,
    ) -> Result<Response<T>, Status> {
        let manager = Arc::clone(&self.manager);
        run_blocking("Content worker", move || action(&manager)).await
    }
}

mod file;

mod artifact;
mod media;

mod pull_request;
