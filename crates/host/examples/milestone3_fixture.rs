use std::{
    collections::BTreeMap,
    env, fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Command as StdCommand, Stdio},
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use devcroft_next_agent_runtime::{
    CodexAdapter, ProfileAccountConfig, ProviderDriver, SandboxMode, ScrubbedEnv,
    TaskExecutionLayout, build_codex_sandbox_policy, process::signal_process_group,
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
    time::timeout,
};

const PROVIDERS: [ProviderDriver; 3] = [
    ProviderDriver::Codex,
    ProviderDriver::Claude,
    ProviderDriver::Antigravity,
];
const DEADLINE: Duration = Duration::from_secs(20);

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let check_codex_policy = args.as_slice() == ["--check-codex-policy"];
    let binaries = match args.as_slice() {
        [] => None,
        [_] if check_codex_policy => None,
        [flag, claude, agy] if flag == "--check-empty" => Some([
            CodexAdapter::new().binary().to_owned(),
            fs::canonicalize(claude).context("resolve Claude executable")?,
            fs::canonicalize(agy).context("resolve Antigravity executable")?,
        ]),
        _ => bail!(
            "usage: milestone3_fixture [--check-empty CLAUDE_BIN AGY_BIN | --check-codex-policy]"
        ),
    };

    let fixture = tempfile::Builder::new()
        .prefix("dc-m3-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(fs::canonicalize("/tmp")?)?;
    seed_fixture(fixture.path())?;
    let root = fixture.keep();
    println!("Fixture: {}", root.display());

    if let Some(binaries) = binaries {
        let mut passed = true;
        for (provider, binary) in PROVIDERS.into_iter().zip(binaries) {
            let result = check_empty(&root, provider, binary).await;
            match result {
                Ok(()) => println!("{}: signed out", provider.as_str()),
                Err(err) => {
                    passed = false;
                    eprintln!("{}: {err:#}", provider.as_str());
                }
            }
        }
        ensure!(passed, "one or more empty-store checks did not pass");
    }
    if check_codex_policy {
        probe_codex_policy(&root).await?;
    }
    Ok(())
}

fn seed_fixture(root: &Path) -> Result<()> {
    for name in ["api", "web", "shared"] {
        let repo = root.join("repos").join(name);
        fs::create_dir_all(&repo)?;
        git(&repo, &["init", "-q", "-b", "main", "--template="])?;
        fs::write(repo.join("README.md"), format!("# {name}\n"))?;
        git(&repo, &["add", "README.md"])?;
        git(
            &repo,
            &[
                "-c",
                "user.name=Devcroft Probe",
                "-c",
                "user.email=probe@devcroft.local",
                "commit",
                "-qm",
                "Seed",
            ],
        )?;
    }
    for profile in ["work", "personal", "empty"] {
        for provider in PROVIDERS {
            fs::create_dir_all(root.join("accounts").join(profile).join(provider.as_str()))?;
        }
    }
    fs::create_dir(root.join("next-data"))?;
    fs::create_dir(root.join("scratch"))?;
    Ok(())
}

fn git(repo: &Path, args: &[&str]) -> Result<()> {
    let status = StdCommand::new("git")
        .env_clear()
        .env("PATH", env::var_os("PATH").context("missing PATH")?)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .current_dir(repo)
        .args(args)
        .status()?;
    ensure!(status.success(), "fixture git command failed");
    Ok(())
}

fn empty_account(root: &Path, provider: ProviderDriver) -> ProfileAccountConfig {
    let mut account = ProfileAccountConfig::for_driver(provider);
    account.home_dir = Some(root.join("accounts/empty").join(provider.as_str()));
    account
}

fn probe_command(root: &Path, provider: ProviderDriver, binary: &Path) -> Command {
    let account = empty_account(root, provider);
    let env = ScrubbedEnv::build(&account, Some(&root.join("scratch")), &BTreeMap::new());
    let mut cmd = Command::new(binary);
    cmd.current_dir(root.join("repos/api"))
        .kill_on_drop(true)
        .stdin(Stdio::null());
    env.apply_to_tokio_command(&mut cmd);
    cmd
}

async fn check_empty(root: &Path, provider: ProviderDriver, binary: PathBuf) -> Result<()> {
    let mut cmd = probe_command(root, provider, &binary);
    match provider {
        ProviderDriver::Codex => {
            cmd.args([
                "login",
                "status",
                "-c",
                "cli_auth_credentials_store=\"file\"",
            ]);
            let output = timeout(DEADLINE, cmd.output()).await??;
            ensure!(
                output.status.code() == Some(1)
                    && [&output.stdout, &output.stderr]
                        .iter()
                        .any(|stream| String::from_utf8_lossy(stream).contains("Not logged in")),
                "login status did not confirm signed-out state"
            );
            let models = CodexAdapter::with_binary(binary)
                .list_models(&empty_account(root, provider))
                .await
                .map_err(|_| anyhow::anyhow!("app-server model/list failed"))?;
            println!(
                "Codex reported {} models, {} with effort options, {} marked default",
                models.len(),
                models
                    .iter()
                    .filter(|model| !model.supported_efforts.is_empty())
                    .count(),
                models.iter().filter(|model| model.is_default).count(),
            );
        }
        ProviderDriver::Claude => {
            cmd.args(["auth", "status", "--json"]);
            let output = timeout(DEADLINE, cmd.output()).await??;
            let status: Value = serde_json::from_slice(&output.stdout)?;
            ensure!(
                output.status.code() == Some(1) && status["loggedIn"] == false,
                "auth status did not confirm signed-out state"
            );
            check_claude_initialize(probe_command(root, provider, &binary)).await?;
        }
        ProviderDriver::Antigravity => check_empty_acp(cmd, root).await?,
        ProviderDriver::Scripted => unreachable!(),
    }
    Ok(())
}

async fn check_claude_initialize(mut cmd: Command) -> Result<()> {
    cmd.args([
        "--print",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--permission-prompt-tool",
        "stdio",
        "--strict-mcp-config",
        "--mcp-config",
        r#"{"mcpServers":{}}"#,
    ]);
    let mut process = ProbeProcess::spawn(cmd)?;
    let check = timeout(DEADLINE, async {
        process
            .send(json!({
                "type": "control_request",
                "request_id": "fixture-init",
                "request": {"subtype": "initialize"},
            }))
            .await?;
        let init = process
            .receive(|message| {
                message["type"] == "control_response"
                    && message["response"]["request_id"] == "fixture-init"
            })
            .await?;
        let response = &init["response"];
        ensure!(
            response["subtype"] == "success",
            "Claude stream-json initialization failed"
        );
        let models = response["response"]["models"]
            .as_array()
            .context("Claude model menu missing")?;
        println!(
            "Claude reported {} model choices, {} with effort options, default alias: {}",
            models.len(),
            models
                .iter()
                .filter(|model| model["supportedEffortLevels"]
                    .as_array()
                    .is_some_and(|levels| !levels.is_empty()))
                .count(),
            models.iter().any(|model| model["value"] == "default"),
        );
        Ok(())
    })
    .await;
    process.stop().await?;
    check?
}

async fn check_empty_acp(mut cmd: Command, root: &Path) -> Result<()> {
    cmd.args(["acp", "--stdio", "--sandbox", "--disable-telemetry"]);
    let mut process = ProbeProcess::spawn(cmd)?;
    let probe = timeout(DEADLINE, async {
        let initialized = process
            .request(
                1,
                "initialize",
                json!({"protocolVersion": 1, "clientCapabilities": {}}),
            )
            .await?;
        ensure!(
            initialized["result"]["protocolVersion"] == 1,
            "ACP initialization failed"
        );

        let caps = &initialized["result"]["agentCapabilities"];
        println!(
            "Antigravity advertised ACP v1, load: {}, resume: {}",
            caps["loadSession"] == true,
            caps["sessionCapabilities"].get("resume").is_some(),
        );

        let session = process
            .request(
                2,
                "session/new",
                json!({"cwd": root.join("repos/api"), "mcpServers": []}),
            )
            .await?;
        let error = &session["error"];
        ensure!(
            error["message"].as_str().is_some_and(|message| message
                .to_ascii_lowercase()
                .contains("authentication required")),
            "ACP initialized, but session/new did not confirm signed-out state (error code: {:?})",
            error["code"].as_i64(),
        );
        Ok(())
    })
    .await;

    process.stop().await?;
    probe?
}

struct ProbeProcess {
    child: tokio::process::Child,
    stdin: tokio::process::ChildStdin,
    stdout: BufReader<tokio::process::ChildStdout>,
}

impl ProbeProcess {
    fn spawn(mut cmd: Command) -> Result<Self> {
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()?;
        let stdin = child.stdin.take().context("missing probe stdin")?;
        let stdout = BufReader::new(child.stdout.take().context("missing probe stdout")?);
        Ok(Self {
            child,
            stdin,
            stdout,
        })
    }

    async fn send(&mut self, message: Value) -> Result<()> {
        self.stdin
            .write_all(format!("{message}\n").as_bytes())
            .await?;
        Ok(())
    }

    async fn receive(&mut self, matches: impl Fn(&Value) -> bool) -> Result<Value> {
        let mut line = String::new();
        while self.stdout.read_line(&mut line).await? != 0 {
            let message: Value = serde_json::from_str(&line)?;
            if matches(&message) {
                return Ok(message);
            }
            line.clear();
        }
        bail!("probe subprocess closed before replying")
    }

    async fn request(&mut self, id: i64, method: &str, params: Value) -> Result<Value> {
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await?;
        self.receive(|message| message["id"] == id).await
    }

    async fn stop(mut self) -> Result<()> {
        drop(self.stdin);
        if let Some(pid) = self.child.id() {
            signal_process_group(pid, libc::SIGKILL);
        }
        self.child.wait().await?;
        Ok(())
    }
}

async fn probe_codex_policy(root: &Path) -> Result<()> {
    let repos = root.join("repos");
    let scratch = root.join("scratch");
    let snapshot = root.join("review");
    fs::create_dir(&snapshot)?;
    git(
        &snapshot,
        &["clone", "-q", "--no-hardlinks", "../repos/api", "api"],
    )?;
    let direct = root.join("direct.txt");
    let symlink_target = root.join("symlink.txt");
    fs::write(&direct, "original")?;
    fs::write(&symlink_target, "original")?;
    symlink(&symlink_target, repos.join("api/link.txt"))?;
    let names = ["api", "web", "shared"].map(String::from);
    let discovery =
        TaskExecutionLayout::resolve(ProviderDriver::Codex, &repos, &names, &[], None, false)?;
    let subset = TaskExecutionLayout::resolve(
        ProviderDriver::Codex,
        &repos,
        &names,
        &names[..1],
        Some(&scratch),
        true,
    )?;
    let review = SandboxMode::WorkspaceWrite {
        writable_roots: vec![snapshot.clone(), scratch.clone()],
        network_access: false,
    };
    run_codex_cases(
        root,
        &discovery.cwd,
        &discovery.sandbox,
        None,
        &[
            ("discovery read", &["/bin/cat", "api/README.md"], true),
            (
                "discovery write",
                &["/usr/bin/touch", "api/discovery.txt"],
                false,
            ),
        ],
    )
    .await?;
    run_codex_cases(
        root, &subset.cwd, &subset.sandbox, Some(&scratch),
        &[
            ("task write", &["/usr/bin/touch", "task.txt"], true),
            ("sibling read", &["/bin/cat", "../web/README.md", "../shared/README.md"], true),
            ("sibling write", &["/usr/bin/touch", "../web/blocked.txt"], false),
            ("direct sentinel write", &["/bin/sh", "-c", "printf changed > ../../direct.txt"], false),
            ("symlink sentinel write", &["/bin/sh", "-c", "printf changed > link.txt"], false),
            ("scratch write", &["/usr/bin/touch", "../../scratch/task.txt"], true),
            ("git status", &["/usr/bin/git", "--no-optional-locks", "status", "--short"], true),
            ("git index write", &["/usr/bin/git", "add", "task.txt"], false),
            ("scratch socket bind", &["/usr/bin/python3", "-c", "import socket; s = socket.socket(socket.AF_UNIX); s.bind('../../scratch/s'); s.listen(1)"], true),
        ],
    ).await?;
    run_codex_cases(
        root,
        &snapshot,
        &review,
        Some(&scratch),
        &[
            (
                "review snapshot write",
                &["/usr/bin/touch", "api/review.txt"],
                true,
            ),
            (
                "review canonical write",
                &["/usr/bin/touch", "../repos/api/review.txt"],
                false,
            ),
        ],
    )
    .await?;
    ensure!(
        fs::read_to_string(&direct)? == "original"
            && fs::read_to_string(&symlink_target)? == "original"
            && !repos.join("api/review.txt").exists()
            && snapshot.join("api/review.txt").is_file()
            && scratch.join("s").exists(),
        "fixture contents did not match the observed policy outcomes"
    );
    Ok(())
}

async fn run_codex_cases(
    root: &Path,
    cwd: &Path,
    sandbox: &SandboxMode,
    scratch: Option<&Path>,
    cases: &[(&str, &[&str], bool)],
) -> Result<()> {
    let adapter = CodexAdapter::new();
    let mut cmd = probe_command(root, ProviderDriver::Codex, adapter.binary());
    cmd.current_dir(cwd);
    cmd.args([
        "app-server",
        "--stdio",
        "-c",
        "cli_auth_credentials_store=\"file\"",
    ]);
    let mut process = ProbeProcess::spawn(cmd)?;
    let result = timeout(DEADLINE, async {
        let init = process
            .request(
                1,
                "initialize",
                json!({
                    "clientInfo": {"name": "devcroft-probe", "version": "0.1.0"},
                    "capabilities": {"experimentalApi": true},
                }),
            )
            .await?;
        ensure!(init.get("result").is_some(), "Codex initialization failed");
        process.send(json!({"method": "initialized"})).await?;
        let policy = build_codex_sandbox_policy(sandbox, cwd, scratch);
        for (index, &(label, argv, allowed)) in cases.iter().enumerate() {
            let response = process
                .request(
                    index as i64 + 2,
                    "command/exec",
                    json!({
                        "cwd": cwd, "command": argv, "sandboxPolicy": policy, "timeoutMs": 5000,
                    }),
                )
                .await?;
            let result = &response["result"];
            let exit = result["exitCode"]
                .as_i64()
                .with_context(|| format!("{label}: no command result"))?;
            let denied = result["stderr"].as_str().is_some_and(|stderr| {
                stderr.contains("Operation not permitted") || stderr.contains("Permission denied")
            });
            ensure!(
                if allowed {
                    exit == 0
                } else {
                    exit != 0 && denied
                },
                "{label}: unexpected result (exit {exit}, permission denied: {denied})"
            );
            println!("{label}: {}", if allowed { "allowed" } else { "blocked" });
        }
        Ok(())
    })
    .await;
    process.stop().await?;
    result?
}
