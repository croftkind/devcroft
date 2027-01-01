pub mod local_fs;
mod paths;

use std::{
    fs,
    io::{self, Read},
    os::unix::{
        fs::{DirBuilderExt, OpenOptionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex, OnceLock},
    thread,
    time::{Duration, Instant, SystemTime},
};

use anyhow::{Context, Result, ensure};
use devcroft_protocol::{
    CHANNEL, HostInfo, ProtocolVersion,
    v1::{
        artifact_service_client::ArtifactServiceClient, file_service_client::FileServiceClient,
        host_service_client::HostServiceClient, inbox_service_client::InboxServiceClient,
        profile_service_client::ProfileServiceClient,
        pull_request_service_client::PullRequestServiceClient,
        task_service_client::TaskServiceClient, terminal_service_client::TerminalServiceClient,
        thread_service_client::ThreadServiceClient, wiki_service_client::WikiServiceClient,
        workspace_service_client::WorkspaceServiceClient,
    },
};
use hyper_util::rt::TokioIo;
use sha2::{Digest, Sha256};
use tokio::net::UnixStream;
use tonic::transport::{Channel, Endpoint, Uri};
use tower::service_fn;

pub use paths::{DataDirResolution, Paths, save_data_dir_selection, save_data_dir_selection_at};

pub const IO_TIMEOUT: Duration = Duration::from_secs(2);
pub const DEFAULT_RPC_TIMEOUT: Duration = Duration::from_secs(60);
const STOP_TIMEOUT: Duration = Duration::from_secs(5);
const START_TIMEOUT: Duration = Duration::from_secs(30);
const HTTP2_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(30);
const HTTP2_KEEPALIVE_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_HOST_LOG_BYTES: u64 = 5 * 1024 * 1024;

#[derive(Clone)]
pub struct HostClient {
    channel: Channel,
}

impl HostClient {
    pub fn channel(&self) -> Channel {
        self.channel.clone()
    }

    pub fn host_service(&self) -> HostServiceClient<Channel> {
        HostServiceClient::new(self.channel.clone())
    }

    pub fn profile_service(&self) -> ProfileServiceClient<Channel> {
        ProfileServiceClient::new(self.channel.clone())
    }

    pub fn inbox_service(&self) -> InboxServiceClient<Channel> {
        InboxServiceClient::new(self.channel.clone())
    }

    pub fn workspace_service(&self) -> WorkspaceServiceClient<Channel> {
        WorkspaceServiceClient::new(self.channel.clone())
    }

    pub fn task_service(&self) -> TaskServiceClient<Channel> {
        TaskServiceClient::new(self.channel.clone())
    }

    pub async fn rollover_conversation_context(
        &self,
        request: devcroft_protocol::v1::RolloverConversationContextRequest,
    ) -> Result<devcroft_protocol::v1::TimelineItem> {
        Ok(self
            .thread_service()
            .rollover_conversation_context(request)
            .await?
            .into_inner())
    }

    pub async fn stop_background_work(
        &self,
        request: devcroft_protocol::v1::StopBackgroundWorkRequest,
    ) -> Result<devcroft_protocol::v1::StopBackgroundWorkResponse> {
        Ok(self
            .thread_service()
            .stop_background_work(request)
            .await?
            .into_inner())
    }

    pub fn thread_service(&self) -> ThreadServiceClient<Channel> {
        ThreadServiceClient::new(self.channel.clone())
    }

    pub fn terminal_service(&self) -> TerminalServiceClient<Channel> {
        TerminalServiceClient::new(self.channel.clone())
    }

    pub fn wiki_service(&self) -> WikiServiceClient<Channel> {
        WikiServiceClient::new(self.channel.clone())
    }

    pub fn file_service(&self) -> FileServiceClient<Channel> {
        FileServiceClient::new(self.channel.clone())
    }
    pub fn media_service(
        &self,
    ) -> devcroft_protocol::v1::media_service_client::MediaServiceClient<Channel> {
        devcroft_protocol::v1::media_service_client::MediaServiceClient::new(self.channel.clone())
            .max_decoding_message_size(16 * 1024 * 1024)
    }

    pub fn artifact_service(&self) -> ArtifactServiceClient<Channel> {
        ArtifactServiceClient::new(self.channel.clone())
    }
    pub fn pull_request_service(&self) -> PullRequestServiceClient<Channel> {
        PullRequestServiceClient::new(self.channel.clone())
    }

    /// Connects to an already-running host over the private UDS.
    /// Returns `Ok(None)` if no host socket exists or no live listener owns it.
    pub async fn connect_existing(paths: &Paths) -> Result<Option<Self>> {
        match fs::symlink_metadata(&paths.socket) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("inspect socket {}", paths.socket.display()));
            }
            Ok(_) => {}
        }

        let socket_path = paths.socket.clone();
        let last_io_error = Arc::new(Mutex::new(None::<io::ErrorKind>));
        let last_io_error_connector = Arc::clone(&last_io_error);

        let endpoint = Endpoint::try_from("http://[::]:50051")
            .context("construct local gRPC endpoint")?
            .http2_max_header_list_size(2 * 1024 * 1024)
            .connect_timeout(IO_TIMEOUT)
            .http2_keep_alive_interval(HTTP2_KEEPALIVE_INTERVAL)
            .keep_alive_timeout(HTTP2_KEEPALIVE_TIMEOUT)
            .keep_alive_while_idle(true);

        let channel = match endpoint
            .connect_with_connector(service_fn(move |_: Uri| {
                let socket_path = socket_path.clone();
                let last_io_error = Arc::clone(&last_io_error_connector);
                async move {
                    match UnixStream::connect(&socket_path).await {
                        Ok(stream) => Ok(TokioIo::new(stream)),
                        Err(error) => {
                            *last_io_error.lock().expect("io error lock") = Some(error.kind());
                            Err(error)
                        }
                    }
                }
            }))
            .await
        {
            Ok(channel) => channel,
            Err(error) => {
                let kind = *last_io_error.lock().expect("io error lock");
                if matches!(
                    kind,
                    Some(io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused)
                ) {
                    return Ok(None);
                }
                return Err(error)
                    .with_context(|| format!("connect to {}", paths.socket.display()));
            }
        };

        Ok(Some(Self { channel }))
    }

    pub async fn hello(&self) -> Result<HostInfo> {
        let mut req = tonic::Request::new(ProtocolVersion::current());
        req.set_timeout(IO_TIMEOUT);
        let info = self
            .host_service()
            .hello(req)
            .await
            .map_err(map_grpc_status)?
            .into_inner();
        ensure_compatible(&info)?;
        Ok(info)
    }

    pub async fn stop(&self) -> Result<HostInfo> {
        let mut req = tonic::Request::new(ProtocolVersion::current());
        req.set_timeout(IO_TIMEOUT);
        let info = self
            .host_service()
            .stop(req)
            .await
            .map_err(map_grpc_status)?
            .into_inner();
        ensure!(
            info.version
                .as_ref()
                .is_some_and(|version| version.channel == CHANNEL),
            "unexpected host channel"
        );
        Ok(info)
    }
}

fn ensure_compatible(info: &HostInfo) -> Result<()> {
    let compatible = info
        .version
        .as_ref()
        .is_some_and(ProtocolVersion::is_compatible);
    ensure!(
        compatible,
        "incompatible host; stop it before opening this build"
    );
    Ok(())
}

fn map_grpc_status(status: tonic::Status) -> anyhow::Error {
    anyhow::anyhow!("{}", status.message())
}

pub async fn probe_async(paths: &Paths) -> Result<Option<HostInfo>> {
    let Some(client) = HostClient::connect_existing(paths).await? else {
        return Ok(None);
    };
    let info = client.hello().await?;
    Ok(Some(info))
}

pub async fn stop_async(paths: &Paths) -> Result<Option<HostInfo>> {
    let Some(client) = HostClient::connect_existing(paths).await? else {
        return Ok(None);
    };
    let info = client.stop().await?;
    drop(client);
    let deadline = Instant::now() + STOP_TIMEOUT;
    loop {
        match fs::symlink_metadata(&paths.socket) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => break,
            Err(error) => return Err(error.into()),
            Ok(_) => {}
        }
        ensure!(
            Instant::now() < deadline,
            "host did not stop within five seconds"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    Ok(Some(info))
}

pub async fn connect_or_start_async(paths: &Paths) -> Result<(HostClient, HostInfo)> {
    if let Some(client) = HostClient::connect_existing(paths).await? {
        let info = client.hello().await?;
        return Ok((client, info));
    }

    let helper = host_executable()?;
    let matches_env = Paths::from_environment()
        .map(|resolved| resolved.root == paths.root)
        .unwrap_or(false);
    let mut command = Command::new(&helper);
    command.arg("serve");
    if !matches_env {
        command.arg("--data-dir").arg(&paths.root);
    }
    let (stdout, stderr) = open_host_log_stdio(paths);
    let mut child = command
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(stderr)
        .process_group(0)
        .spawn()
        .with_context(|| format!("start host at {}", helper.display()))?;
    let child_wait = thread::spawn(move || child.wait());

    // Recovery runs before the socket is bound. Keep following this launch
    // while it is alive. A competing startup can also win the host lock.
    let started = Instant::now();
    let deadline = started + START_TIMEOUT;
    loop {
        if let Some(client) = HostClient::connect_existing(paths).await? {
            match client.hello().await {
                Ok(info) => return Ok((client, info)),
                Err(error) if Instant::now() < deadline => {
                    let _ = error;
                }
                Err(error) => return Err(error),
            }
        }
        ensure!(
            Instant::now() < deadline
                && (!child_wait.is_finished() || started.elapsed() < Duration::from_secs(5)),
            "host did not become ready; run devcroft-host serve to diagnose startup"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

pub fn probe(paths: &Paths) -> Result<Option<HostInfo>> {
    run_blocking(probe_async(paths))
}

pub fn stop(paths: &Paths) -> Result<Option<HostInfo>> {
    run_blocking(stop_async(paths))
}

pub fn restart(paths: &Paths) -> Result<HostInfo> {
    run_blocking(async {
        stop_async(paths).await?;
        let (_, info) = connect_or_start_async(paths).await?;
        Ok(info)
    })
}

pub fn connect_or_start() -> Result<HostInfo> {
    let paths = Paths::from_environment()?;
    let (_, info) = run_blocking(connect_or_start_async(&paths))?;
    Ok(info)
}

fn run_blocking<F, T>(future: F) -> Result<T>
where
    F: std::future::Future<Output = Result<T>>,
{
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("create client Tokio runtime")?;
    runtime.block_on(future)
}

pub fn host_executable() -> Result<PathBuf> {
    if let Some(explicit) = std::env::var_os("DEVCROFT_HOST") {
        let path = PathBuf::from(explicit);
        ensure!(
            path.is_absolute(),
            "DEVCROFT_HOST must be an absolute executable path"
        );
        return Ok(path);
    }
    let executable = std::env::current_exe()?;
    let directory = executable
        .parent()
        .context("desktop executable has no parent directory")?;
    Ok(Path::join(directory, "devcroft-host"))
}

pub fn file_sha256_hex(path: &Path) -> Option<String> {
    let mut file = fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buf).ok()?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Some(hex::encode(hasher.finalize()))
}

struct CachedBinaryHash {
    path: PathBuf,
    len: u64,
    modified: Option<SystemTime>,
    sha256: String,
}

static HOST_BINARY_HASH_CACHE: OnceLock<Mutex<Option<CachedBinaryHash>>> = OnceLock::new();

pub fn expected_host_binary_sha256() -> Option<String> {
    let helper = host_executable().ok()?;
    let meta = fs::metadata(&helper).ok()?;
    let len = meta.len();
    let modified = meta.modified().ok();
    let cache = HOST_BINARY_HASH_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock()
        && let Some(cached) = guard.as_ref()
        && cached.path == helper
        && cached.len == len
        && cached.modified == modified
    {
        return Some(cached.sha256.clone());
    }
    let sha256 = file_sha256_hex(&helper)?;
    if let Ok(mut guard) = cache.lock() {
        *guard = Some(CachedBinaryHash {
            path: helper,
            len,
            modified,
            sha256: sha256.clone(),
        });
    }
    Some(sha256)
}

fn open_host_log_stdio(paths: &Paths) -> (Stdio, Stdio) {
    let Ok(file) = open_host_log_file(paths) else {
        return (Stdio::null(), Stdio::null());
    };
    match file.try_clone() {
        Ok(stderr_file) => (Stdio::from(file), Stdio::from(stderr_file)),
        Err(_) => (Stdio::null(), Stdio::from(file)),
    }
}

fn open_host_log_file(paths: &Paths) -> io::Result<fs::File> {
    let log_path = paths.log_file();
    let log_dir = log_path
        .parent()
        .ok_or_else(|| io::Error::other("host log path has no parent"))?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(log_dir)?;
    if let Ok(meta) = fs::symlink_metadata(&log_path) {
        if !meta.is_file() {
            return Err(io::Error::other("host log path is not a regular file"));
        }
        if meta.len() >= MAX_HOST_LOG_BYTES {
            let rotated = log_dir.join("host.log.1");
            let _ = fs::rename(&log_path, rotated);
        }
    }
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(log_path)
}
