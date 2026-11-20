mod paths;

use std::{
    io,
    os::unix::{net::UnixStream, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use devcroft_next_protocol::{
    HostInfo, Outcome, ProtocolVersion, Reply, Request, read_frame, write_frame,
};

pub use paths::Paths;

pub const IO_TIMEOUT: Duration = Duration::from_secs(2);
const START_TIMEOUT: Duration = Duration::from_secs(5);

pub fn probe(paths: &Paths) -> Result<Option<HostInfo>> {
    call(paths, "hello")
}

pub fn stop(paths: &Paths) -> Result<Option<HostInfo>> {
    let info = call(paths, "stop")?;
    if info.is_some() {
        let deadline = Instant::now() + START_TIMEOUT;
        loop {
            match std::fs::symlink_metadata(&paths.socket) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => break,
                Err(error) => return Err(error.into()),
                Ok(_) => {}
            }
            ensure!(
                Instant::now() < deadline,
                "preview host did not stop within five seconds"
            );
            thread::sleep(Duration::from_millis(25));
        }
    }
    Ok(info)
}

fn call(paths: &Paths, method: &str) -> Result<Option<HostInfo>> {
    let mut stream = match UnixStream::connect(&paths.socket) {
        Ok(stream) => stream,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            return Ok(None);
        }
        Err(error) => {
            return Err(error).with_context(|| format!("connect to {}", paths.socket.display()));
        }
    };
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    let request = Request {
        id: method.to_owned(),
        method: method.to_owned(),
        params: ProtocolVersion::default(),
    };
    write_frame(&mut stream, &request).context("send preview host request")?;
    let reply: Reply = read_frame(&mut stream).context("read preview host reply")?;
    ensure!(
        reply.id == request.id,
        "preview host returned a mismatched request ID"
    );
    match reply.outcome {
        Outcome::Error(error) => bail!("{}", error.message),
        Outcome::Result(info) => {
            ensure!(
                info.version.is_compatible(),
                "incompatible preview host; stop it before opening this build"
            );
            Ok(Some(info))
        }
    }
}

pub fn connect_or_start() -> Result<HostInfo> {
    let paths = Paths::from_environment()?;
    if let Some(info) = probe(&paths)? {
        return Ok(info);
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
        if let Some(info) = probe(&paths)? {
            return Ok(info);
        }
        ensure!(
            Instant::now() < deadline,
            "preview host did not become ready; run devcroft-next-host serve to diagnose startup"
        );
        thread::sleep(Duration::from_millis(50));
    }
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
