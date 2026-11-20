use std::{
    fs,
    io::Write,
    os::unix::{fs::symlink, net::UnixStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use devcroft_next_protocol::{Outcome, ProtocolVersion, Reply, Request, read_frame, write_frame};

const HOST: &str = env!("CARGO_BIN_EXE_devcroft-next-host");

struct Fixture {
    temporary: tempfile::TempDir,
    preview: PathBuf,
    stable: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temporary = tempfile::tempdir().unwrap();
        let stable = temporary.path().join("stable");
        fs::create_dir(&stable).unwrap();
        fs::write(stable.join("device.json"), "stable settings").unwrap();
        Self {
            preview: temporary.path().join("p".repeat(140)),
            temporary,
            stable,
        }
    }

    fn command(&self, root: &Path) -> Command {
        let mut command = Command::new(HOST);
        command
            .env("DEVCROFT_NEXT_DATA_DIR", root)
            .env("DEVCROFT_DATA_DIR", &self.stable);
        command
    }

    fn start(&self, root: &Path) -> RunningHost {
        RunningHost(
            self.command(root)
                .arg("serve")
                .stdin(Stdio::null())
                .spawn()
                .unwrap(),
        )
    }

    fn status(&self, root: &Path) -> serde_json::Value {
        let output = self
            .command(root)
            .args(["status", "--json"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }

    fn wait_until_online(&self, root: &Path) -> String {
        let cutoff = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(id) = self.status(root)["host_id"].as_str() {
                return id.to_owned();
            }
            assert!(Instant::now() < cutoff, "preview host never became ready");
            thread::sleep(Duration::from_millis(25));
        }
    }

    fn stop(&self, root: &Path) {
        assert!(
            self.command(root)
                .arg("stop")
                .output()
                .unwrap()
                .status
                .success()
        );
    }
}

struct RunningHost(Child);

impl Drop for RunningHost {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn independent_roots_and_stale_socket_recovery_leave_stable_data_intact() {
    let fixture = Fixture::new();
    let root = &fixture.preview;
    assert_eq!(fixture.status(root)["connected"], false);
    assert!(!root.exists(), "status created a data root");

    let mut first = fixture.start(root);
    let host_id = fixture.wait_until_online(root);
    assert_eq!(fixture.status(root)["host_id"], host_id);

    let other = fixture.temporary.path().join("next-second");
    let mut second = fixture.start(&other);
    assert_ne!(fixture.wait_until_online(&other), host_id);
    fixture.stop(&other);
    assert!(second.0.wait().unwrap().success());

    first.0.kill().unwrap();
    first.0.wait().unwrap();
    assert_eq!(fixture.status(root)["connected"], false);
    let mut replacement = fixture.start(root);
    assert_eq!(fixture.wait_until_online(root), host_id);
    fixture.stop(root);
    assert!(replacement.0.wait().unwrap().success());
    assert_eq!(fixture.status(root)["connected"], false);
    assert_eq!(
        fs::read_to_string(fixture.stable.join("device.json")).unwrap(),
        "stable settings"
    );
    assert_eq!(fixture.stable.read_dir().unwrap().count(), 1);
}

#[test]
fn concurrent_launch_and_overlapping_alias() {
    let fixture = Fixture::new();
    let root = &fixture.preview;
    let mut candidates = [fixture.start(root), fixture.start(root)];
    fixture.wait_until_online(root);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = candidates
            .iter_mut()
            .find_map(|host| host.0.try_wait().unwrap())
        {
            assert!(
                !status.success(),
                "second host did not report a lock conflict"
            );
            break;
        }
        assert!(Instant::now() < deadline, "both hosts remained live");
        thread::sleep(Duration::from_millis(25));
    }
    fixture.stop(root);

    let alias = fixture.temporary.path().join("alias");
    symlink(&fixture.stable, &alias).unwrap();
    let attempted = fixture
        .command(&alias.join("preview"))
        .arg("serve")
        .output()
        .unwrap();
    assert!(!attempted.status.success());
    assert!(String::from_utf8_lossy(&attempted.stderr).contains("overlaps"));
    assert!(!fixture.stable.join("preview").exists());
}

#[test]
fn a_partial_client_does_not_block_other_requests() {
    let fixture = Fixture::new();
    let root = &fixture.preview;
    let mut host = fixture.start(root);
    fixture.wait_until_online(root);
    let socket = devcroft_next_client::Paths::resolve(root, &fixture.stable, None)
        .unwrap()
        .socket;
    let mut stalled = UnixStream::connect(&socket).unwrap();
    stalled.write_all(&[0, 0]).unwrap();
    let mut later = UnixStream::connect(&socket).unwrap();
    later
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    let mut request = Request {
        id: "later".into(),
        method: "missing".into(),
        params: ProtocolVersion::default(),
    };
    write_frame(&mut later, &request).unwrap();
    let reply: Reply = read_frame(&mut later).unwrap();
    assert_eq!(reply.id, request.id);
    assert!(matches!(reply.outcome, Outcome::Error(error) if error.code == "unknown_method"));
    drop(stalled);

    let mut stream = UnixStream::connect(&socket).unwrap();
    request.method = "hello".into();
    request.params.protocol_major += 1;
    write_frame(&mut stream, &request).unwrap();
    let reply: Reply = read_frame(&mut stream).unwrap();
    assert!(matches!(reply.outcome, Outcome::Error(error) if error.code == "incompatible_version"));
    fixture.stop(root);
    assert!(host.0.wait().unwrap().success());
}
