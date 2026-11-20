use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Read, Write},
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use devcroft_next_client::{IO_TIMEOUT, Paths};
use devcroft_next_protocol::{
    HostInfo, Outcome, ProtocolVersion, Reply, Request, RpcError, read_frame, write_frame,
};
use uuid::Uuid;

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
    let (listener, _socket) = bind(&paths.socket)?;
    listener.set_nonblocking(true)?;
    let stopping = AtomicBool::new(false);
    thread::scope(|scope| {
        let mut workers: Vec<thread::ScopedJoinHandle<'_, ()>> = Vec::new();
        while !stopping.load(Ordering::Acquire) {
            workers.retain(|worker| !worker.is_finished());
            match listener.accept() {
                Ok((stream, _)) if workers.len() < 16 => {
                    let stopping = &stopping;
                    let host_id = &host_id;
                    workers.push(scope.spawn(move || {
                        if let Err(error) = handle_connection(stream, host_id, stopping) {
                            eprintln!("preview connection: {error:#}");
                        }
                    }));
                }
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(20));
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error).context("accept preview connection"),
            }
        }
        Ok(())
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

fn bind(path: &Path) -> Result<(UnixListener, SocketFile)> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            ensure!(
                metadata.file_type().is_socket(),
                "preview endpoint is not a socket: {}",
                path.display()
            );
            match UnixStream::connect(path) {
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

fn handle_connection(mut stream: UnixStream, host_id: &str, stopping: &AtomicBool) -> Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    let request: Request = read_frame(&mut stream)?;
    let mut shutdown = false;
    let outcome = if !request.params.is_compatible() {
        rpc_error(
            "incompatible_version",
            "Incompatible preview host. Stop the old host with its matching build before reopening Devcroft Next.",
        )
    } else {
        match request.method.as_str() {
            "hello" | "stop" => {
                shutdown = request.method == "stop";
                Outcome::Result(HostInfo {
                    version: ProtocolVersion::default(),
                    host_id: host_id.to_owned(),
                })
            }
            _ => rpc_error("unknown_method", "Unknown preview host method."),
        }
    };
    write_frame(
        &mut stream,
        &Reply {
            id: request.id,
            outcome,
        },
    )?;
    if shutdown {
        stopping.store(true, Ordering::Release);
    }
    Ok(())
}

fn rpc_error(code: &str, message: &str) -> Outcome {
    Outcome::Error(RpcError {
        code: code.to_owned(),
        message: message.to_owned(),
    })
}
