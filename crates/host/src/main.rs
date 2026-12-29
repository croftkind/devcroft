use std::{
    collections::HashSet,
    ffi::OsString,
    io::Read,
    os::{fd::OwnedFd, unix::net::UnixStream},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Result, bail};
use devcroft_client::{Paths, probe, restart, stop};
use devcroft_host::server;

const LOGIN_PATH_PROBE_TIMEOUT: Duration = Duration::from_secs(2);

fn main() {
    if let Err(error) = run() {
        eprintln!("devcroft-host: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [command] if command == "--version" => {
            println!("devcroft-host {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        [command] if command == "mcp-stdio" => devcroft_host::mcp::run_stdio_bridge(),
        [command] if command == "serve" => {
            hydrate_gui_path();
            server::serve(&Paths::from_environment()?)
        }
        [command, flag, dir] if command == "serve" && flag == "--data-dir" => {
            hydrate_gui_path();
            server::serve(&Paths::resolve(Path::new(dir))?)
        }
        [command, flag] if command == "status" && flag == "--json" => {
            let resolved = Paths::resolve_from_environment()?;
            let info = probe(&resolved.paths)?;
            let mut status = serde_json::json!({
                "channel": devcroft_protocol::CHANNEL,
                "protocol_major": devcroft_protocol::PROTOCOL_MAJOR,
                "connected": info.is_some(),
                "host_id": null,
                "checkout_strategy": null,
                "host_binary_sha256": null,
                "data_dir": resolved.paths.root.to_string_lossy(),
                "log_file": resolved.paths.log_file().to_string_lossy(),
                "data_dir_overridden_by_env": resolved.overridden_by_env,
            });
            if let Some(info) = info {
                status["host_id"] = info.host_id.into();
                status["checkout_strategy"] = info.checkout_strategy.into();
                status["host_binary_sha256"] = info.host_binary_sha256.into();
            }
            println!("{status}");
            Ok(())
        }
        [command] if command == "stop" => {
            if let Some(info) = stop(&Paths::from_environment()?)? {
                println!("Stopped host {}", info.host_id);
            }
            Ok(())
        }
        [command] if command == "restart" => {
            let info = restart(&Paths::from_environment()?)?;
            println!("Started host {}", info.host_id);
            Ok(())
        }
        #[cfg(feature = "dev-seed")]
        [command, dir] if command == "check-dev-dir" => {
            devcroft_host::seed::check_dev_dir(Path::new(dir))
        }
        #[cfg(feature = "dev-seed")]
        [command] if command == "seed" => devcroft_host::seed::seed_dev_data(false),
        #[cfg(feature = "dev-seed")]
        [command, flag] if command == "seed" && flag == "--reset" => {
            devcroft_host::seed::seed_dev_data(true)
        }
        _ => {
            bail!(
                "usage: devcroft-host --version | serve [--data-dir <path>] | status --json | stop | restart | mcp-stdio"
            )
        }
    }
}

/// When launched from macOS Finder/Spotlight/Dock, `PATH` contains only system directories
/// (`/usr/bin:/bin:/usr/sbin:/sbin`). Hydrate `PATH` from the user's login shell plus standard
/// developer tool directories before any worker threads spawn so `gh`, `mise`, `cargo`, and agent
/// CLIs work identically to terminal launches.
fn hydrate_gui_path() {
    if std::env::var_os("DEVCROFT_NO_PATH_HYDRATION").is_some() {
        return;
    }
    let current_path = std::env::var_os("PATH");
    let current_dirs: Vec<PathBuf> = current_path
        .as_deref()
        .map(|raw| std::env::split_paths(raw).collect())
        .unwrap_or_default();
    if !is_stripped_system_path(&current_dirs) {
        return;
    }

    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let probed = probe_login_shell_path();
    let merged = merge_hydrated_path(&current_dirs, probed.as_deref(), home.as_deref(), |dir| {
        dir.is_dir()
    });
    if let Ok(joined) = std::env::join_paths(&merged) {
        // SAFETY: Called at process startup inside `main()` before spawning any threads.
        unsafe {
            std::env::set_var("PATH", joined);
        }
    }
}

fn is_stripped_system_path(dirs: &[PathBuf]) -> bool {
    dirs.iter().all(|dir| {
        let s = dir.to_string_lossy();
        matches!(
            s.as_ref(),
            "" | "/usr/bin" | "/bin" | "/usr/sbin" | "/sbin" | "/Library/Apple/usr/bin"
        ) || s.starts_with("/System/")
            || s.starts_with("/var/run/")
    })
}

fn probe_login_shell_path() -> Option<OsString> {
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "/bin/zsh".to_owned());
    probe_shell(Path::new(&shell))
}

fn probe_shell(shell: &Path) -> Option<OsString> {
    // Drain output while the shell runs. A socket read deadline also covers
    // startup scripts that leave a descendant holding stdout open.
    let (mut output, writer) = UnixStream::pair().ok()?;
    let mut child = Command::new(shell)
        .args(["-lc", r#"printf "%s" "$PATH""#])
        .stdin(Stdio::null())
        .stdout(OwnedFd::from(writer))
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + LOGIN_PATH_PROBE_TIMEOUT;
    let mut stdout = Vec::new();
    let mut buf = [0; 8192];
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() || output.set_read_timeout(Some(remaining)).is_err() {
            break;
        }
        match output.read(&mut buf) {
            Ok(0) => {
                while Instant::now() < deadline {
                    match child.try_wait() {
                        Ok(Some(status)) => {
                            let path = std::str::from_utf8(&stdout).ok()?.trim();
                            return (status.success() && !path.is_empty())
                                .then(|| OsString::from(path));
                        }
                        Ok(None) => thread::sleep(Duration::from_millis(10)),
                        Err(_) => break,
                    }
                }
                break;
            }
            Ok(n) if stdout.len() + n <= 1024 * 1024 => stdout.extend_from_slice(&buf[..n]),
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            _ => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

fn merge_hydrated_path(
    current: &[PathBuf],
    probed: Option<&std::ffi::OsStr>,
    home: Option<&Path>,
    dir_exists: impl Fn(&Path) -> bool,
) -> Vec<PathBuf> {
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    let mut push_unique = |dir: PathBuf| {
        if !dir.as_os_str().is_empty() && seen.insert(dir.clone()) {
            result.push(dir);
        }
    };

    if let Some(probed) = probed {
        for dir in std::env::split_paths(probed) {
            push_unique(dir);
        }
    }
    for dir in current {
        push_unique(dir.clone());
    }

    let mut fallbacks = Vec::new();
    if let Some(home) = home {
        fallbacks.extend([
            home.join(".local/share/mise/shims"),
            home.join(".local/bin"),
            home.join(".cargo/bin"),
            home.join(".bun/bin"),
            home.join(".npm-global/bin"),
        ]);
    }
    fallbacks.extend([
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/opt/homebrew/sbin"),
        PathBuf::from("/usr/local/bin"),
    ]);
    for dir in fallbacks {
        if dir_exists(&dir) {
            push_unique(dir);
        }
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_probe_drains_more_than_a_pipe_buffer() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let shell = dir.path().join("shell");
        std::fs::write(&shell, "#!/bin/sh\nprintf '%262144s' ''\nprintf /opt/bin").unwrap();
        std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(probe_shell(&shell), Some(OsString::from("/opt/bin")));
    }

    #[test]
    fn stripped_system_path_detection_matches_macos_gui_defaults_only() {
        assert!(is_stripped_system_path(&[]));
        assert!(is_stripped_system_path(&[
            PathBuf::from("/usr/bin"),
            PathBuf::from("/bin"),
            PathBuf::from("/usr/sbin"),
            PathBuf::from("/sbin"),
        ]));
        assert!(!is_stripped_system_path(&[
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/bin"),
        ]));
        assert!(!is_stripped_system_path(&[
            PathBuf::from("/tmp/fake-bin"),
            PathBuf::from("/usr/bin"),
        ]));
    }

    #[test]
    fn merge_hydrated_path_deduplicates_and_appends_existing_fallbacks() {
        let home = Path::new("/Users/ada");
        let current = vec![PathBuf::from("/usr/bin"), PathBuf::from("/bin")];
        let probed = std::env::join_paths([
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/bin"),
        ])
        .unwrap();
        let merged = merge_hydrated_path(&current, Some(&probed), Some(home), |dir| {
            dir == Path::new("/Users/ada/.local/share/mise/shims")
                || dir == Path::new("/opt/homebrew/bin")
        });
        assert_eq!(
            merged,
            vec![
                PathBuf::from("/opt/homebrew/bin"),
                PathBuf::from("/usr/bin"),
                PathBuf::from("/bin"),
                PathBuf::from("/Users/ada/.local/share/mise/shims"),
            ]
        );
    }
}
