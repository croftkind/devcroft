mod paths;

use std::{
    fs, io,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use devcroft_next_protocol::{
    CHANNEL, HostInfo, ProtocolVersion,
    v1::{
        host_service_client::HostServiceClient, inbox_service_client::InboxServiceClient,
        profile_service_client::ProfileServiceClient,
        terminal_service_client::TerminalServiceClient, thread_service_client::ThreadServiceClient,
        wiki_service_client::WikiServiceClient,
        workspace_content_service_client::WorkspaceContentServiceClient,
        workspace_service_client::WorkspaceServiceClient,
    },
};
use hyper_util::rt::TokioIo;
use tokio::net::UnixStream;
use tonic::transport::{Channel, Endpoint, Uri};
use tower::service_fn;

pub use paths::{DataDirResolution, Paths, save_data_dir_selection, save_data_dir_selection_at};

pub const IO_TIMEOUT: Duration = Duration::from_secs(2);
const START_TIMEOUT: Duration = Duration::from_secs(5);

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

    pub fn thread_service(&self) -> ThreadServiceClient<Channel> {
        ThreadServiceClient::new(self.channel.clone())
    }

    pub fn terminal_service(&self) -> TerminalServiceClient<Channel> {
        TerminalServiceClient::new(self.channel.clone())
    }

    pub fn wiki_service(&self) -> WikiServiceClient<Channel> {
        WikiServiceClient::new(self.channel.clone())
    }

    pub fn content_service(&self) -> WorkspaceContentServiceClient<Channel> {
        WorkspaceContentServiceClient::new(self.channel.clone())
    }

    /// Connects to an already-running preview host over the private UDS.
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
            .connect_timeout(IO_TIMEOUT);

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
            "unexpected preview host channel"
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
        "incompatible preview host; stop it before opening this build"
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
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        match fs::symlink_metadata(&paths.socket) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => break,
            Err(error) => return Err(error.into()),
            Ok(_) => {}
        }
        ensure!(
            Instant::now() < deadline,
            "preview host did not stop within five seconds"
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
    let mut child = Command::new(&helper)
        .arg("serve")
        .env("DEVCROFT_NEXT_DATA_DIR", &paths.root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .with_context(|| format!("start preview host at {}", helper.display()))?;
    thread::spawn(move || {
        let _ = child.wait();
    });

    let deadline = Instant::now() + START_TIMEOUT;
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
            Instant::now() < deadline,
            "preview host did not become ready; run devcroft-next-host serve to diagnose startup"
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

fn host_executable() -> Result<PathBuf> {
    if let Some(explicit) = std::env::var_os("DEVCROFT_NEXT_HOST") {
        let path = PathBuf::from(explicit);
        ensure!(
            path.is_absolute(),
            "DEVCROFT_NEXT_HOST must be an absolute executable path"
        );
        return Ok(path);
    }
    let executable = std::env::current_exe()?;
    let directory = executable
        .parent()
        .context("desktop executable has no parent directory")?;
    Ok(Path::join(directory, "devcroft-next-host"))
}
