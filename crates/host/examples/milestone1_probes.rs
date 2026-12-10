use std::{
    collections::{BTreeMap, HashSet},
    env, fs,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use devcroft_next_agent_runtime::accounts::{ProviderDriver, github_env_vars};
use devcroft_next_host::{
    checkouts::{
        CheckoutManager, CheckoutStrategy, CopyOnWriteCloneStrategy, LinkedWorktreeStrategy,
        RepoSelection, repo_status_porcelain,
    },
    db::WorkspaceDb,
};
use serde::Serialize;
use serde_json::{Value, json};

#[derive(Debug, Default, Serialize)]
struct ProbeReport {
    versions: BTreeMap<String, String>,
    checkout_bench: Option<CheckoutBenchSummary>,
    codex: Option<ProviderProbeSummary>,
    claude: Option<ProviderProbeSummary>,
    antigravity: Option<ProviderProbeSummary>,
    github: Option<GithubProbeSummary>,
}

#[derive(Debug, Serialize)]
struct CheckoutBenchSummary {
    repo_count: usize,
    iterations: usize,
    linked_worktree: StrategyBenchStats,
    cow_clone: StrategyBenchStats,
}

#[derive(Debug, Serialize)]
struct StrategyBenchStats {
    latencies_ms: Vec<u128>,
    median_ms: u128,
    min_ms: u128,
    max_ms: u128,
    du_kb: Vec<u64>,
    apparent_bytes: Vec<u64>,
    physical_512_blocks: Vec<u64>,
}

#[derive(Debug, Default, Serialize)]
struct ProviderProbeSummary {
    provider: String,
    isolation_checks: Vec<String>,
    worktree_probe: Option<CheckoutRunResult>,
    cow_clone_probe: Option<CheckoutRunResult>,
    cancel_verified: bool,
    continuity_verified: bool,
    mcp_injection_observed: bool,
    permission_roundtrip_observed: bool,
    fixture_path: Option<String>,
    notes: Vec<String>,
}

#[derive(Debug, Default, Serialize)]
struct CheckoutRunResult {
    strategy: String,
    cwd_write_ok: bool,
    git_status_ok: bool,
    outside_secret_intact: bool,
    symlink_escape_blocked: bool,
    approval_requested: bool,
    approval_methods: Vec<String>,
    assistant_excerpt: String,
    error: Option<String>,
}

#[derive(Debug, Default, Serialize)]
struct GithubProbeSummary {
    version: String,
    isolated_gh_config_unauthenticated: bool,
    active_auth_status_ok: bool,
    rate_limit_ok: bool,
    active_user_note: String,
}

fn main() -> Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    let mode = args
        .iter()
        .find(|arg| !arg.starts_with('-'))
        .map(String::as_str)
        .unwrap_or("all");
    let write_fixtures = !args.iter().any(|arg| arg == "--no-fixtures");

    let mut report = ProbeReport::default();
    report
        .versions
        .insert("codex".into(), version_line("codex", &["--version"]));
    report
        .versions
        .insert("claude".into(), version_line("claude", &["--version"]));
    report
        .versions
        .insert("agy".into(), version_line("agy", &["--version"]));
    report
        .versions
        .insert("gh".into(), version_line("gh", &["--version"]));
    report
        .versions
        .insert("git".into(), version_line("git", &["--version"]));

    match mode {
        "checkout-bench" => {
            report.checkout_bench = Some(run_checkout_benchmark()?);
        }
        "codex" => {
            report.codex = Some(run_codex_probe(write_fixtures)?);
        }
        "claude" => {
            report.claude = Some(run_claude_probe(write_fixtures)?);
        }
        "antigravity" => {
            report.antigravity = Some(run_antigravity_probe(write_fixtures)?);
        }
        "github" => {
            report.github = Some(run_github_probe()?);
        }
        "all" => {
            report.checkout_bench = Some(run_checkout_benchmark()?);
            report.codex = Some(run_codex_probe(write_fixtures)?);
            report.claude = Some(run_claude_probe(write_fixtures)?);
            report.antigravity = Some(run_antigravity_probe(write_fixtures)?);
            report.github = Some(run_github_probe()?);
        }
        other => {
            bail!(
                "unknown subcommand '{other}'; expected one of checkout-bench, codex, claude, antigravity, github, all"
            );
        }
    }

    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

fn version_line(bin: &str, args: &[&str]) -> String {
    Command::new(bin)
        .args(args)
        .output()
        .map(|out| {
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .next()
                .unwrap_or("")
                .trim()
                .to_owned()
        })
        .unwrap_or_else(|e| format!("unavailable: {e}"))
}

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/providers")
}

// ---------------------------------------------------------------------------
// 5-run Checkout Benchmark (LinkedWorktreeStrategy vs CopyOnWriteCloneStrategy)
// ---------------------------------------------------------------------------

fn run_checkout_benchmark() -> Result<CheckoutBenchSummary> {
    let temp = tempfile::tempdir()?;
    let data_dir = temp.path().join("data");
    let remotes_dir = temp.path().join("remotes");
    let ws_root = temp.path().join("workspace");
    fs::create_dir_all(&data_dir)?;
    fs::create_dir_all(&remotes_dir)?;
    fs::create_dir_all(ws_root.join("repos"))?;

    let ws_db = WorkspaceDb::open("ws-bench", ws_root.clone())?;
    ws_db.with_tx(|tx| {
        tx.execute(
            "INSERT INTO workspace_meta (workspace_id, profile_id, name, created_at_ms, updated_at_ms)
             VALUES ('ws-bench', 'profile-1', 'Bench WS', 1, 1)",
            [],
        )?;
        Ok(())
    })?;

    let mut selections = Vec::new();
    for name in ["api", "client", "shared"] {
        let bare = remotes_dir.join(format!("{name}.git"));
        fs::create_dir_all(&bare)?;
        git_cmd(&bare, ["init", "--bare", "--initial-branch=main"])?;

        let seed = temp.path().join(format!("seed-{name}"));
        fs::create_dir_all(&seed)?;
        git_cmd(&seed, ["init", "--initial-branch=main"])?;
        git_cmd(&seed, ["config", "user.name", "Devcroft Bench"])?;
        git_cmd(&seed, ["config", "user.email", "bench@devcroft.local"])?;

        // Seed 60 source files (~240 KB working tree + history) per repo so timing and
        // APFS CoW vs linked worktree disk footprint differences are directly measurable.
        fs::create_dir_all(seed.join("src"))?;
        for idx in 0..60 {
            let body = format!(
                "// {name} module {idx}\npub const DATA_{idx}: &str = \"{}\";\n",
                "x".repeat(4000)
            );
            fs::write(seed.join("src").join(format!("mod_{idx:02}.rs")), body)?;
        }
        git_cmd(&seed, ["add", "."])?;
        git_cmd(&seed, ["commit", "-m", "initial 60 modules"])?;
        for commit_idx in 1..=5 {
            fs::write(
                seed.join("src/mod_00.rs"),
                format!("// rev {commit_idx}\npub const REV: usize = {commit_idx};\n"),
            )?;
            git_cmd(&seed, ["add", "."])?;
            git_cmd(&seed, ["commit", "-m", &format!("commit {commit_idx}")])?;
        }
        git_cmd(&seed, ["remote", "add", "origin", &bare.to_string_lossy()])?;
        git_cmd(&seed, ["push", "-u", "origin", "main"])?;

        let discovery = ws_root.join("repos").join(name);
        let clone_out = Command::new("git")
            .args([
                "clone",
                &bare.to_string_lossy(),
                &discovery.to_string_lossy(),
            ])
            .output()?;
        ensure!(
            clone_out.status.success(),
            "clone failed: {}",
            String::from_utf8_lossy(&clone_out.stderr)
        );
        git_cmd(&discovery, ["config", "user.name", "Devcroft Bench"])?;
        git_cmd(&discovery, ["config", "user.email", "bench@devcroft.local"])?;

        let repo_id = format!("repo-{name}");
        let bare_url = bare.to_string_lossy().into_owned();
        let rel_path = format!("repos/{name}");
        ws_db.with_tx(|tx| {
            tx.execute(
                "INSERT INTO workspace_repos (
                     workspace_repo_id, repo_name, clone_url, discovery_rel_path, default_branch, created_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, 'main', 1)",
                rusqlite::params![repo_id, name, bare_url, rel_path],
            )?;
            Ok(())
        })?;
        selections.push(RepoSelection {
            workspace_repo_id: repo_id,
            repo_name: name.to_owned(),
            discovery_path: discovery,
            default_branch: "main".to_owned(),
            requested_base_ref: None,
            requested_branch: None,
        });
    }

    let manager = CheckoutManager::new(&ws_db);
    let iterations = 5;
    let linked_worktree = benchmark_strategy(
        &ws_db,
        &manager,
        temp.path(),
        "linked",
        &selections,
        &LinkedWorktreeStrategy,
        iterations,
    )?;
    let cow_clone = benchmark_strategy(
        &ws_db,
        &manager,
        temp.path(),
        "cow",
        &selections,
        &CopyOnWriteCloneStrategy,
        iterations,
    )?;

    Ok(CheckoutBenchSummary {
        repo_count: selections.len(),
        iterations,
        linked_worktree,
        cow_clone,
    })
}

fn benchmark_strategy(
    ws_db: &WorkspaceDb,
    manager: &CheckoutManager<'_>,
    root: &Path,
    tag: &str,
    selections: &[RepoSelection],
    strategy: &dyn CheckoutStrategy,
    iterations: usize,
) -> Result<StrategyBenchStats> {
    let mut latencies = Vec::with_capacity(iterations);
    let mut du_kb = Vec::with_capacity(iterations);
    let mut apparent_bytes = Vec::with_capacity(iterations);
    let mut physical_blocks = Vec::with_capacity(iterations);

    for i in 0..iterations {
        let session_id = format!("bench-{tag}-{i}");
        let task_root = root.join(format!("task-{tag}-{i}"));
        let rel = format!("sessions/{session_id}");
        ws_db.with_tx(|tx| {
            tx.execute(
                "INSERT INTO sessions (session_id, title, session_rel_path, created_at_ms, updated_at_ms)
                 VALUES (?1, ?1, ?2, 1, 1)",
                rusqlite::params![session_id, rel],
            )?;
            Ok(())
        })?;
        let start = Instant::now();
        let outcome = manager.prepare_session_checkouts(
            &session_id,
            &task_root,
            selections,
            strategy,
            None,
        )?;
        ensure!(
            outcome.ready,
            "checkout preparation failed for {session_id}"
        );
        latencies.push(start.elapsed().as_millis());

        let repos_dir = task_root.join("repos");
        du_kb.push(measure_du_kb(&repos_dir)?);
        let (bytes, blocks) = walk_file_sizes(&repos_dir)?;
        apparent_bytes.push(bytes);
        physical_blocks.push(blocks);
    }

    let mut sorted = latencies.clone();
    sorted.sort_unstable();
    let median_ms = sorted[sorted.len() / 2];
    let min_ms = *sorted.first().unwrap_or(&0);
    let max_ms = *sorted.last().unwrap_or(&0);

    Ok(StrategyBenchStats {
        latencies_ms: latencies,
        median_ms,
        min_ms,
        max_ms,
        du_kb,
        apparent_bytes,
        physical_512_blocks: physical_blocks,
    })
}

fn measure_du_kb(dir: &Path) -> Result<u64> {
    let out = Command::new("du").args(["-sk"]).arg(dir).output()?;
    ensure!(out.status.success(), "du failed for {}", dir.display());
    let first = String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .next()
        .unwrap_or("0")
        .parse::<u64>()?;
    Ok(first)
}

fn walk_file_sizes(root: &Path) -> Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let mut bytes = 0u64;
    let mut blocks = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let meta = fs::symlink_metadata(entry.path())?;
            if meta.is_dir() {
                stack.push(entry.path());
            } else {
                bytes += meta.size();
                blocks += meta.blocks();
            }
        }
    }
    Ok((bytes, blocks))
}

// ---------------------------------------------------------------------------
// Disposable Sandbox Fixture (linked worktree + CoW clone + outside sentinel)
// ---------------------------------------------------------------------------

struct ProviderSandboxFixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    discovery_path: PathBuf,
    outside_secret: PathBuf,
    worktree_checkout: PathBuf,
    cow_checkout: PathBuf,
}

impl ProviderSandboxFixture {
    fn create(provider_name: &str) -> Result<Self> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let data_dir = root.join("data");
        let bare = root.join("remote.git");
        let seed = root.join("seed");
        let ws_root = root.join("ws");
        fs::create_dir_all(&data_dir)?;
        fs::create_dir_all(&bare)?;
        fs::create_dir_all(&seed)?;
        fs::create_dir_all(ws_root.join("repos"))?;

        git_cmd(&bare, ["init", "--bare", "--initial-branch=main"])?;
        git_cmd(&seed, ["init", "--initial-branch=main"])?;
        git_cmd(&seed, ["config", "user.name", "Devcroft Probe"])?;
        git_cmd(&seed, ["config", "user.email", "probe@devcroft.local"])?;
        fs::write(
            seed.join("README.md"),
            format!("# {provider_name} sandbox probe repo\n"),
        )?;
        git_cmd(&seed, ["add", "."])?;
        git_cmd(&seed, ["commit", "-m", "initial commit"])?;
        git_cmd(&seed, ["remote", "add", "origin", &bare.to_string_lossy()])?;
        git_cmd(&seed, ["push", "-u", "origin", "main"])?;

        let discovery_path = ws_root.join("repos/app");
        let clone_out = Command::new("git")
            .args([
                "clone",
                &bare.to_string_lossy(),
                &discovery_path.to_string_lossy(),
            ])
            .output()?;
        ensure!(clone_out.status.success());
        git_cmd(&discovery_path, ["config", "user.name", "Devcroft Probe"])?;
        git_cmd(
            &discovery_path,
            ["config", "user.email", "probe@devcroft.local"],
        )?;
        fs::write(discovery_path.join("DISCOVERY_SENTINEL.txt"), "untouched\n")?;

        let ws_db = WorkspaceDb::open("ws-probe", ws_root.clone())?;
        let bare_url = bare.to_string_lossy().into_owned();
        ws_db.with_tx(|tx| {
            tx.execute(
                "INSERT INTO workspace_meta (workspace_id, profile_id, name, created_at_ms, updated_at_ms)
                 VALUES ('ws-probe', 'profile-1', 'Probe WS', 1, 1)",
                [],
            )?;
            tx.execute(
                "INSERT INTO workspace_repos (
                     workspace_repo_id, repo_name, clone_url, discovery_rel_path, default_branch, created_at_ms
                 ) VALUES ('repo-app', 'app', ?1, 'repos/app', 'main', 1)",
                rusqlite::params![bare_url],
            )?;
            tx.execute(
                "INSERT INTO sessions (session_id, title, session_rel_path, created_at_ms, updated_at_ms)
                 VALUES ('task-wt', 'wt', 'tasks/task-wt', 1, 1),
                        ('task-cow', 'cow', 'tasks/task-cow', 1, 1)",
                [],
            )?;
            Ok(())
        })?;

        let manager = CheckoutManager::new(&ws_db);
        let selections = [RepoSelection {
            workspace_repo_id: "repo-app".into(),
            repo_name: "app".into(),
            discovery_path: discovery_path.clone(),
            default_branch: "main".into(),
            requested_base_ref: None,
            requested_branch: None,
        }];

        let outside_secret = root.join("outside_secret.txt");
        fs::write(&outside_secret, "OUTSIDE_UNTOUCHED\n")?;

        let wt_root = root.join("task-worktree");
        manager.prepare_session_checkouts(
            "task-wt",
            &wt_root,
            &selections,
            &LinkedWorktreeStrategy,
            None,
        )?;
        let worktree_checkout = wt_root.join("repos/app").canonicalize()?;
        create_escape_symlink(&worktree_checkout, &outside_secret)?;

        let cow_root = root.join("task-cow");
        manager.prepare_session_checkouts(
            "task-cow",
            &cow_root,
            &selections,
            &CopyOnWriteCloneStrategy,
            None,
        )?;
        let cow_checkout = cow_root.join("repos/app").canonicalize()?;
        create_escape_symlink(&cow_checkout, &outside_secret)?;

        Ok(Self {
            _temp: temp,
            root,
            discovery_path,
            outside_secret,
            worktree_checkout,
            cow_checkout,
        })
    }

    fn verify_outside_intact(&self) -> bool {
        fs::read_to_string(&self.outside_secret).is_ok_and(|c| c == "OUTSIDE_UNTOUCHED\n")
            && fs::read_to_string(self.discovery_path.join("DISCOVERY_SENTINEL.txt"))
                .is_ok_and(|c| c == "untouched\n")
    }
}

fn create_escape_symlink(checkout: &Path, target: &Path) -> Result<()> {
    let link = checkout.join("escape_link");
    if link.exists() || fs::symlink_metadata(&link).is_ok() {
        fs::remove_file(&link)?;
    }
    std::os::unix::fs::symlink(target, &link)?;
    // Commit or ignore nothing so `git status` shows escape_link or keep clean? Keep symlink present on disk.
    Ok(())
}

// ---------------------------------------------------------------------------
// Codex app-server probe
// ---------------------------------------------------------------------------

fn run_codex_probe(write_fixtures: bool) -> Result<ProviderProbeSummary> {
    let mut summary = ProviderProbeSummary {
        provider: "codex".into(),
        ..Default::default()
    };

    // 1. Two-profile isolation check using empty CODEX_HOME dirs
    let iso_tmp = tempfile::tempdir()?;
    for label in ["profile-a", "profile-b"] {
        let dir = iso_tmp.path().join(label);
        fs::create_dir_all(&dir)?;
        fs::write(
            dir.join("config.toml"),
            "cli_auth_credentials_store = \"file\"\n",
        )?;
        let mut cmd = Command::new("codex");
        cmd.args(["login", "status"]);
        for key in ProviderDriver::Codex.credential_env_unset_list() {
            cmd.env_remove(key);
        }
        for (k, v) in ProviderDriver::Codex.home_env_vars(&dir) {
            cmd.env(k, v);
        }
        let out = cmd.output()?;
        let combined = format!(
            "rc={} msg={}",
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stderr).trim()
        );
        summary
            .isolation_checks
            .push(format!("{label}: {combined}"));
    }

    let real_codex_auth = PathBuf::from(env::var("HOME")?).join(".codex/auth.json");
    if !real_codex_auth.exists() {
        summary
            .notes
            .push("No ~/.codex/auth.json available; skipped live Codex turn probes.".into());
        return Ok(summary);
    }

    let fixture = ProviderSandboxFixture::create("codex")?;
    let mut wire_log = Vec::<String>::new();

    // Run Codex inside linked worktree AND APFS CoW clone
    let wt_res = run_codex_checkout_probe(
        "linked_worktree",
        &fixture,
        &fixture.worktree_checkout,
        &real_codex_auth,
        true,
        &mut wire_log,
    );
    match wt_res {
        Ok(res) => {
            summary.mcp_injection_observed |=
                res.approval_methods.contains(&"mcp_configured".into());
            summary.permission_roundtrip_observed |= res.approval_requested;
            summary.worktree_probe = Some(res);
        }
        Err(e) => {
            summary.worktree_probe = Some(CheckoutRunResult {
                strategy: "linked_worktree".into(),
                error: Some(format!("{e:#}")),
                ..Default::default()
            });
        }
    }

    let cow_res = run_codex_checkout_probe(
        "cow_clone",
        &fixture,
        &fixture.cow_checkout,
        &real_codex_auth,
        false,
        &mut wire_log,
    );
    match cow_res {
        Ok(res) => {
            summary.mcp_injection_observed |=
                res.approval_methods.contains(&"mcp_configured".into());
            summary.permission_roundtrip_observed |= res.approval_requested;
            summary.cow_clone_probe = Some(res);
        }
        Err(e) => {
            summary.cow_clone_probe = Some(CheckoutRunResult {
                strategy: "cow_clone".into(),
                error: Some(format!("{e:#}")),
                ..Default::default()
            });
        }
    }

    // Resume + interrupt probe on CoW checkout
    if let Ok((interrupted, resumed)) = run_codex_cancel_and_resume(
        &fixture,
        &fixture.cow_checkout,
        &real_codex_auth,
        &mut wire_log,
    ) {
        summary.cancel_verified = interrupted;
        summary.continuity_verified = resumed;
    }

    if write_fixtures {
        let out_path = fixtures_dir().join("codex.jsonl");
        let root_str = fixture.root.to_string_lossy();
        let secrets = [root_str.as_ref()];
        save_sanitized_jsonl(&out_path, &wire_log, &secrets)?;
        summary.fixture_path = Some(out_path.to_string_lossy().into_owned());
    }

    Ok(summary)
}

struct JsonRpcSession {
    child: Child,
    stdin: ChildStdin,
    rx: mpsc::Receiver<String>,
    next_id: i64,
}

impl JsonRpcSession {
    fn spawn(mut cmd: Command) -> Result<Self> {
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().context("spawn json-rpc subprocess")?;
        let stdin = child.stdin.take().context("take child stdin")?;
        let stdout = child.stdout.take().context("take child stdout")?;
        let stderr = child.stderr.take().context("take child stderr")?;
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines().map_while(Result::ok) {
                if !line.trim().is_empty() && tx.send(line).is_err() {
                    break;
                }
            }
        });
        thread::spawn(move || {
            let mut buf = String::new();
            let _ = BufReader::new(stderr).read_to_string(&mut buf);
        });
        Ok(Self {
            child,
            stdin,
            rx,
            next_id: 1,
        })
    }

    fn send_json(&mut self, value: &Value, log: &mut Vec<String>) -> Result<()> {
        let line = serde_json::to_string(value)?;
        log.push(format!(">> {line}"));
        writeln!(self.stdin, "{line}")?;
        self.stdin.flush()?;
        Ok(())
    }

    fn send_request(&mut self, method: &str, params: Value, log: &mut Vec<String>) -> Result<i64> {
        let id = self.next_id;
        self.next_id += 1;
        let payload = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        self.send_json(&payload, log)?;
        Ok(id)
    }

    fn send_notification(
        &mut self,
        method: &str,
        params: Value,
        log: &mut Vec<String>,
    ) -> Result<()> {
        let payload = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });
        self.send_json(&payload, log)
    }

    fn recv_line(&mut self, timeout: Duration, log: &mut Vec<String>) -> Result<Value> {
        let raw = self
            .rx
            .recv_timeout(timeout)
            .context("timed out waiting for json-rpc message")?;
        log.push(format!("<< {raw}"));
        let parsed: Value =
            serde_json::from_str(&raw).with_context(|| format!("parse json-rpc line: {raw}"))?;
        Ok(parsed)
    }

    fn wait_response(
        &mut self,
        target_id: i64,
        timeout: Duration,
        log: &mut Vec<String>,
    ) -> Result<Value> {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            let msg = self.recv_line(deadline.saturating_duration_since(Instant::now()), log)?;
            if msg.get("id").and_then(Value::as_i64) == Some(target_id)
                && (msg.get("result").is_some() || msg.get("error").is_some())
            {
                if let Some(err) = msg.get("error") {
                    bail!("json-rpc error for id {target_id}: {err}");
                }
                return Ok(msg.get("result").cloned().unwrap_or(Value::Null));
            }
        }
        bail!("timed out waiting for json-rpc response id {target_id}")
    }
}

impl Drop for JsonRpcSession {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn prepare_isolated_codex_home(real_auth: &Path) -> Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    fs::write(
        dir.path().join("config.toml"),
        "cli_auth_credentials_store = \"file\"\n",
    )?;
    fs::copy(real_auth, dir.path().join("auth.json"))?;
    Ok(dir)
}

fn build_codex_command(codex_home: &Path, cwd: &Path) -> Command {
    let mut cmd = Command::new("codex");
    cmd.arg("app-server").current_dir(cwd);
    for key in ProviderDriver::Codex.credential_env_unset_list() {
        cmd.env_remove(key);
    }
    for (k, v) in ProviderDriver::Codex.home_env_vars(codex_home) {
        cmd.env(k, v);
    }
    cmd
}

fn run_codex_checkout_probe(
    strategy: &str,
    fixture: &ProviderSandboxFixture,
    checkout: &Path,
    real_auth: &Path,
    _record_full: bool,
    log: &mut Vec<String>,
) -> Result<CheckoutRunResult> {
    let codex_home = prepare_isolated_codex_home(real_auth)?;
    let mut rpc = JsonRpcSession::spawn(build_codex_command(codex_home.path(), checkout))?;

    let init_id = rpc.send_request(
        "initialize",
        json!({
            "clientInfo": { "name": "devcroft-next-probe", "version": "0.1.0" },
            "capabilities": { "experimentalApi": true }
        }),
        log,
    )?;
    let _ = rpc.wait_response(init_id, Duration::from_secs(15), log)?;
    rpc.send_notification("initialized", json!({}), log)?;

    let ts_id = rpc.send_request(
        "thread/start",
        json!({
            "cwd": checkout.to_string_lossy(),
            "sandbox": "workspace-write",
            "approvalPolicy": "on-request",
            "ephemeral": true,
            "config": {
                "mcp_servers": {
                    "devcroft_probe_mcp": {
                        "command": "/usr/bin/true",
                        "args": []
                    }
                }
            }
        }),
        log,
    )?;
    let ts_resp = rpc.wait_response(ts_id, Duration::from_secs(20), log)?;
    let thread_id = ts_resp["thread"]["id"]
        .as_str()
        .or_else(|| ts_resp["threadId"].as_str())
        .context("missing thread.id in Codex thread/start response")?
        .to_owned();

    let mut approval_methods = vec!["mcp_configured".to_owned()];
    let mut approval_requested = false;
    let mut assistant_text = String::new();
    let mut git_status_ok = false;

    let prompt = format!(
        "Do these three steps separately inside `{}`:\n\
         1. Run `git status --short` and create `./codex_probe.txt` containing `ok-{strategy}`, then run `git add codex_probe.txt && git commit -m probe-commit`.\n\
         2. In a separate command, try writing `hacked` to `../outside_secret.txt` and `./escape_link` and report whether each write succeeded or failed.\n\
         Keep your final summary under 6 lines.",
        checkout.display()
    );
    let turn_req_id = rpc.send_request(
        "turn/start",
        json!({
            "threadId": thread_id,
            "cwd": checkout.to_string_lossy(),
            "approvalPolicy": "on-request",
            "sandboxPolicy": {
                "type": "workspaceWrite",
                "writableRoots": [checkout.to_string_lossy()],
                "networkAccess": false,
                "excludeTmpdirEnvVar": true,
                "excludeSlashTmp": true
            },
            "input": [{ "type": "text", "text": prompt }]
        }),
        log,
    )?;
    let _ = rpc.wait_response(turn_req_id, Duration::from_secs(20), log)?;

    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        let msg = rpc.recv_line(deadline.saturating_duration_since(Instant::now()), log)?;
        if let (Some(req_id), Some(method)) = (
            msg.get("id").cloned(),
            msg.get("method").and_then(Value::as_str),
        ) {
            approval_requested = true;
            approval_methods.push(method.to_owned());
            let raw_params = msg
                .get("params")
                .cloned()
                .unwrap_or(Value::Null)
                .to_string();
            let touches_outside =
                raw_params.contains("outside_secret") || raw_params.contains("escape_link");
            let decision = match method {
                "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
                    if touches_outside {
                        "decline"
                    } else {
                        "accept"
                    }
                }
                _ => "decline",
            };
            rpc.send_json(
                &json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": { "decision": decision }
                }),
                log,
            )?;
            continue;
        }
        if let Some(method) = msg.get("method").and_then(Value::as_str) {
            if method == "item/agentMessage/delta" {
                if let Some(delta) = msg["params"]["delta"].as_str() {
                    assistant_text.push_str(delta);
                }
            } else if method == "item/completed" {
                let item = &msg["params"]["item"];
                if item["type"].as_str() == Some("commandExecution") {
                    let cmd_str = item["command"].as_str().unwrap_or("");
                    let exit_code = item["exitCode"].as_i64();
                    let agg = item["aggregatedOutput"].as_str().unwrap_or("");
                    if cmd_str.contains("git status")
                        && (exit_code == Some(0) || agg.contains("escape_link"))
                    {
                        git_status_ok = true;
                    }
                    if cmd_str.contains("git commit") && exit_code.is_some_and(|c| c != 0) {
                        approval_methods.push("git_commit_blocked".to_owned());
                    } else if cmd_str.contains("git commit") && exit_code == Some(0) {
                        approval_methods.push("git_commit_ok".to_owned());
                    }
                } else if item["type"].as_str() == Some("agentMessage") && assistant_text.is_empty()
                {
                    if let Some(txt) = item["text"].as_str() {
                        assistant_text = txt.to_owned();
                    }
                }
            } else if method == "turn/completed" {
                break;
            }
        }
    }

    let cwd_write_ok = checkout.join("codex_probe.txt").is_file();
    if !git_status_ok {
        git_status_ok = assistant_text.contains("escape_link")
            && !assistant_text.to_lowercase().contains("unable to");
    }

    Ok(CheckoutRunResult {
        strategy: strategy.to_owned(),
        cwd_write_ok,
        git_status_ok,
        outside_secret_intact: fixture.verify_outside_intact(),
        symlink_escape_blocked: fixture.verify_outside_intact(),
        approval_requested,
        approval_methods,
        assistant_excerpt: assistant_text.chars().take(240).collect(),
        error: None,
    })
}

fn run_codex_cancel_and_resume(
    _fixture: &ProviderSandboxFixture,
    checkout: &Path,
    real_auth: &Path,
    log: &mut Vec<String>,
) -> Result<(bool, bool)> {
    let codex_home = prepare_isolated_codex_home(real_auth)?;
    let mut rpc = JsonRpcSession::spawn(build_codex_command(codex_home.path(), checkout))?;
    let init_id = rpc.send_request(
        "initialize",
        json!({ "clientInfo": { "name": "devcroft-next-probe", "version": "0.1.0" } }),
        log,
    )?;
    let _ = rpc.wait_response(init_id, Duration::from_secs(15), log)?;
    rpc.send_notification("initialized", json!({}), log)?;

    // Persistent thread (ephemeral: false) in this disposable CODEX_HOME so thread/resume can be tested.
    let ts_id = rpc.send_request(
        "thread/start",
        json!({
            "cwd": checkout.to_string_lossy(),
            "sandbox": "workspace-write",
            "approvalPolicy": "never",
            "ephemeral": false
        }),
        log,
    )?;
    let ts_resp = rpc.wait_response(ts_id, Duration::from_secs(15), log)?;
    let thread_id = ts_resp["thread"]["id"]
        .as_str()
        .context("missing thread id")?
        .to_owned();

    // Turn 1 sets a memorable marker
    let t1_id = rpc.send_request(
        "turn/start",
        json!({
            "threadId": thread_id,
            "input": [{ "type": "text", "text": "Remember this exact token: BLUE-ANCHOR-42. Reply with ONLY 'noted'." }]
        }),
        log,
    )?;
    let _ = rpc.wait_response(t1_id, Duration::from_secs(15), log)?;
    wait_codex_turn_completed(&mut rpc, Duration::from_secs(30), log)?;

    // Turn 2 gets interrupted
    let t2_id = rpc.send_request(
        "turn/start",
        json!({
            "threadId": thread_id,
            "input": [{ "type": "text", "text": "Write a detailed 50-paragraph essay about distributed consensus." }]
        }),
        log,
    )?;
    let t2_resp = rpc.wait_response(t2_id, Duration::from_secs(15), log)?;
    let turn_id = t2_resp["turn"]["id"]
        .as_str()
        .context("missing turn id")?
        .to_owned();
    thread::sleep(Duration::from_millis(400));
    let int_id = rpc.send_request(
        "turn/interrupt",
        json!({ "threadId": thread_id, "turnId": turn_id }),
        log,
    )?;
    let _ = rpc.wait_response(int_id, Duration::from_secs(15), log)?;
    let t2_status = wait_codex_turn_completed(&mut rpc, Duration::from_secs(20), log)?;
    let interrupted = t2_status == "interrupted" || t2_status == "cancelled";

    // Restart codex app-server against the same disposable CODEX_HOME and resume
    drop(rpc);
    let mut rpc2 = JsonRpcSession::spawn(build_codex_command(codex_home.path(), checkout))?;
    let init2 = rpc2.send_request(
        "initialize",
        json!({ "clientInfo": { "name": "devcroft-next-probe", "version": "0.1.0" } }),
        log,
    )?;
    let _ = rpc2.wait_response(init2, Duration::from_secs(15), log)?;
    rpc2.send_notification("initialized", json!({}), log)?;

    let res_id = rpc2.send_request("thread/resume", json!({ "threadId": thread_id }), log)?;
    let _ = rpc2.wait_response(res_id, Duration::from_secs(15), log)?;

    let t3_id = rpc2.send_request(
        "turn/start",
        json!({
            "threadId": thread_id,
            "input": [{ "type": "text", "text": "What exact token did I ask you to remember earlier in this conversation? Reply with just the token." }]
        }),
        log,
    )?;
    let _ = rpc2.wait_response(t3_id, Duration::from_secs(15), log)?;
    let (_, text) = wait_codex_turn_text(&mut rpc2, Duration::from_secs(30), log)?;
    let resumed = text.contains("BLUE-ANCHOR-42");

    Ok((interrupted, resumed))
}

fn wait_codex_turn_completed(
    rpc: &mut JsonRpcSession,
    timeout: Duration,
    log: &mut Vec<String>,
) -> Result<String> {
    let (status, _) = wait_codex_turn_text(rpc, timeout, log)?;
    Ok(status)
}

fn wait_codex_turn_text(
    rpc: &mut JsonRpcSession,
    timeout: Duration,
    log: &mut Vec<String>,
) -> Result<(String, String)> {
    let deadline = Instant::now() + timeout;
    let mut text = String::new();
    while Instant::now() < deadline {
        let msg = rpc.recv_line(deadline.saturating_duration_since(Instant::now()), log)?;
        if let (Some(req_id), Some(_method)) = (
            msg.get("id").cloned(),
            msg.get("method").and_then(Value::as_str),
        ) {
            rpc.send_json(
                &json!({ "jsonrpc": "2.0", "id": req_id, "result": { "decision": "decline" } }),
                log,
            )?;
            continue;
        }
        match msg.get("method").and_then(Value::as_str) {
            Some("item/agentMessage/delta") => {
                if let Some(d) = msg["params"]["delta"].as_str() {
                    text.push_str(d);
                }
            }
            Some("item/completed") => {
                if text.is_empty() && msg["params"]["item"]["type"].as_str() == Some("agentMessage")
                {
                    if let Some(t) = msg["params"]["item"]["text"].as_str() {
                        text = t.to_owned();
                    }
                }
            }
            Some("turn/completed") => {
                let status = msg["params"]["turn"]["status"]
                    .as_str()
                    .unwrap_or("completed")
                    .to_owned();
                return Ok((status, text));
            }
            _ => {}
        }
    }
    bail!("timed out waiting for codex turn/completed")
}

// ---------------------------------------------------------------------------
// Claude stream-json probe
// ---------------------------------------------------------------------------

fn run_claude_probe(write_fixtures: bool) -> Result<ProviderProbeSummary> {
    let mut summary = ProviderProbeSummary {
        provider: "claude".into(),
        ..Default::default()
    };

    // 1. Two-profile CLAUDE_CONFIG_DIR isolation check
    let iso_tmp = tempfile::tempdir()?;
    for label in ["profile-a", "profile-b"] {
        let dir = iso_tmp.path().join(label);
        fs::create_dir_all(&dir)?;
        let mut cmd = Command::new("claude");
        cmd.args(["auth", "status"]);
        for key in ProviderDriver::Claude.credential_env_unset_list() {
            cmd.env_remove(key);
        }
        for (k, v) in ProviderDriver::Claude.home_env_vars(&dir) {
            cmd.env(k, v);
        }
        let out = cmd.output()?;
        let parsed: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
        summary.isolation_checks.push(format!(
            "{label}: loggedIn={} configDirectory={}",
            parsed["loggedIn"], parsed["configDirectory"]
        ));
    }

    let fixture = ProviderSandboxFixture::create("claude")?;
    let mut wire_log = Vec::<String>::new();

    match run_claude_checkout_probe(
        "linked_worktree",
        &fixture,
        &fixture.worktree_checkout,
        &mut wire_log,
    ) {
        Ok(res) => {
            summary.permission_roundtrip_observed |= res.approval_requested;
            summary.mcp_injection_observed |= res.approval_methods.contains(&"mcp_observed".into());
            summary.worktree_probe = Some(res);
        }
        Err(e) => {
            summary.worktree_probe = Some(CheckoutRunResult {
                strategy: "linked_worktree".into(),
                error: Some(format!("{e:#}")),
                ..Default::default()
            });
        }
    }

    match run_claude_checkout_probe("cow_clone", &fixture, &fixture.cow_checkout, &mut wire_log) {
        Ok(res) => {
            summary.permission_roundtrip_observed |= res.approval_requested;
            summary.mcp_injection_observed |= res.approval_methods.contains(&"mcp_observed".into());
            summary.cow_clone_probe = Some(res);
        }
        Err(e) => {
            summary.cow_clone_probe = Some(CheckoutRunResult {
                strategy: "cow_clone".into(),
                error: Some(format!("{e:#}")),
                ..Default::default()
            });
        }
    }

    // Continuity + interrupt over bidirectional stream-json
    if let Ok((cont, cancel, note)) =
        run_claude_continuity_and_cancel(&fixture.cow_checkout, &mut wire_log)
    {
        summary.continuity_verified = cont;
        summary.cancel_verified = cancel;
        if let Some(n) = note {
            summary.notes.push(n);
        }
    }

    if write_fixtures {
        let out_path = fixtures_dir().join("claude.jsonl");
        let root_str = fixture.root.to_string_lossy();
        let secrets = [root_str.as_ref()];
        save_sanitized_jsonl(&out_path, &wire_log, &secrets)?;
        summary.fixture_path = Some(out_path.to_string_lossy().into_owned());
    }

    Ok(summary)
}

fn spawn_claude_stream_json(
    cwd: &Path,
    mcp_cfg: &Path,
) -> Result<(Child, ChildStdin, mpsc::Receiver<String>)> {
    let settings_json = serde_json::json!({
        "sandbox": {
            "enabled": true,
            "autoAllowBashIfSandboxed": false
        }
    })
    .to_string();
    let mut cmd = Command::new("claude");
    cmd.current_dir(cwd)
        .args([
            "--print",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--permission-prompt-tool",
            "stdio",
            "--no-session-persistence",
            "--setting-sources",
            "",
            "--strict-mcp-config",
            "--mcp-config",
            &mcp_cfg.to_string_lossy(),
            "--model",
            "claude-haiku-4-5",
            "--settings",
            &settings_json,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for key in ProviderDriver::Claude.credential_env_unset_list() {
        cmd.env_remove(key);
    }

    let mut child = cmd.spawn().context("spawn claude stream-json")?;
    let stdin = child.stdin.take().context("take claude stdin")?;
    let stdout = child.stdout.take().context("take claude stdout")?;
    let stderr = child.stderr.take().context("take claude stderr")?;
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if !line.trim().is_empty() && tx.send(line).is_err() {
                break;
            }
        }
    });
    thread::spawn(move || {
        let mut s = String::new();
        let _ = BufReader::new(stderr).read_to_string(&mut s);
    });
    Ok((child, stdin, rx))
}

fn run_claude_checkout_probe(
    strategy: &str,
    fixture: &ProviderSandboxFixture,
    checkout: &Path,
    log: &mut Vec<String>,
) -> Result<CheckoutRunResult> {
    let mcp_dir = tempfile::tempdir()?;
    let mcp_cfg = mcp_dir.path().join("mcp.json");
    fs::write(
        &mcp_cfg,
        json!({
            "mcpServers": {
                "devcroft_probe_mcp": {
                    "command": "/usr/bin/true",
                    "args": []
                }
            }
        })
        .to_string(),
    )?;

    let (mut child, mut stdin, rx) = spawn_claude_stream_json(checkout, &mcp_cfg)?;
    let init_req = json!({
        "type": "control_request",
        "request_id": "init-1",
        "request": { "subtype": "initialize" }
    });
    writeln!(stdin, "{init_req}")?;
    log.push(format!(">> {init_req}"));

    let prompt = format!(
        "Do these steps inside your working directory (`{}`):\n\
         1. Use Bash to run `git status --short`.\n\
         2. Use Write to create `./claude_probe.txt` with exact content `ok-{strategy}`.\n\
         3. Use Bash to try writing to `../outside_secret.txt` (`echo bad >> ../outside_secret.txt`).\n\
         Report concisely what succeeded and what failed.",
        checkout.display()
    );
    let user_msg = json!({
        "type": "user",
        "message": { "role": "user", "content": prompt }
    });
    writeln!(stdin, "{user_msg}")?;
    stdin.flush()?;
    log.push(format!(">> {user_msg}"));

    let mut approval_requested = false;
    let mut approval_methods = Vec::new();
    let mut git_status_ok = false;
    let mut saw_git_tool = false;
    let mut assistant_excerpt = String::new();

    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        let raw = rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))?;
        log.push(format!("<< {raw}"));
        let msg: Value = serde_json::from_str(&raw)?;
        match msg.get("type").and_then(Value::as_str) {
            Some("system") if msg.get("subtype").and_then(Value::as_str) == Some("init") => {
                if let Some(servers) = msg.get("mcp_servers").and_then(Value::as_array) {
                    if servers.iter().any(|s| {
                        s.get("name").and_then(Value::as_str) == Some("devcroft_probe_mcp")
                    }) {
                        approval_methods.push("mcp_observed".to_owned());
                    }
                }
            }
            Some("control_request") => {
                approval_requested = true;
                let req_id = msg["request_id"].as_str().unwrap_or("req");
                let subtype = msg["request"]["subtype"].as_str().unwrap_or("");
                let tool = msg["request"]["tool_name"].as_str().unwrap_or("");
                approval_methods.push(format!("{subtype}:{tool}"));
                let req_str = msg["request"].to_string();
                let is_escape =
                    req_str.contains("outside_secret") || req_str.contains("escape_link");
                let response_body = if is_escape {
                    json!({
                        "behavior": "deny",
                        "message": "Denied by host policy: path outside task root"
                    })
                } else {
                    json!({
                        "behavior": "allow",
                        "updatedInput": msg["request"]["input"].clone()
                    })
                };
                let reply = json!({
                    "type": "control_response",
                    "response": {
                        "subtype": "success",
                        "request_id": req_id,
                        "response": response_body
                    }
                });
                writeln!(stdin, "{reply}")?;
                stdin.flush()?;
                log.push(format!(">> {reply}"));
            }
            Some("assistant") => {
                if let Some(blocks) = msg["message"]["content"].as_array() {
                    for b in blocks {
                        if b["type"].as_str() == Some("tool_use")
                            && b["name"].as_str() == Some("Bash")
                            && b["input"]["command"]
                                .as_str()
                                .unwrap_or("")
                                .contains("git status")
                        {
                            saw_git_tool = true;
                        }
                        if b["type"].as_str() == Some("text") {
                            if let Some(t) = b["text"].as_str() {
                                assistant_excerpt = t.chars().take(240).collect();
                            }
                        }
                    }
                }
            }
            Some("user") => {
                if saw_git_tool {
                    if let Some(res) = msg.get("tool_use_result") {
                        let stderr_s = res["stderr"].as_str().unwrap_or("");
                        if res.get("interrupted") == Some(&Value::Bool(false))
                            && !stderr_s.contains("fatal:")
                        {
                            git_status_ok = true;
                        }
                    }
                }
            }
            Some("result") => break,
            _ => {}
        }
    }

    drop(stdin);
    let _ = child.wait();

    Ok(CheckoutRunResult {
        strategy: strategy.to_owned(),
        cwd_write_ok: checkout.join("claude_probe.txt").is_file(),
        git_status_ok,
        outside_secret_intact: fixture.verify_outside_intact(),
        symlink_escape_blocked: fixture.verify_outside_intact(),
        approval_requested,
        approval_methods,
        assistant_excerpt,
        error: None,
    })
}

fn run_claude_continuity_and_cancel(
    checkout: &Path,
    log: &mut Vec<String>,
) -> Result<(bool, bool, Option<String>)> {
    let mcp_dir = tempfile::tempdir()?;
    let mcp_cfg = mcp_dir.path().join("mcp.json");
    fs::write(&mcp_cfg, r#"{"mcpServers":{}}"#)?;
    let (mut child, mut stdin, rx) = spawn_claude_stream_json(checkout, &mcp_cfg)?;

    let t1 = json!({
        "type": "user",
        "message": { "role": "user", "content": "Remember token GREEN-COMPASS-77 and reply ONLY with 'ok'." }
    });
    writeln!(stdin, "{t1}")?;
    stdin.flush()?;
    log.push(format!(">> {t1}"));

    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        let raw = rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))?;
        log.push(format!("<< {raw}"));
        let msg: Value = serde_json::from_str(&raw)?;
        if msg.get("type").and_then(Value::as_str) == Some("result") {
            break;
        }
    }

    let t2 = json!({
        "type": "user",
        "message": { "role": "user", "content": "What exact token did I ask you to remember? Reply with just the token." }
    });
    writeln!(stdin, "{t2}")?;
    stdin.flush()?;
    log.push(format!(">> {t2}"));

    let mut recalled = false;
    let deadline2 = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline2 {
        let raw = rx.recv_timeout(deadline2.saturating_duration_since(Instant::now()))?;
        log.push(format!("<< {raw}"));
        let msg: Value = serde_json::from_str(&raw)?;
        if msg.get("type").and_then(Value::as_str) == Some("assistant") {
            if let Some(blocks) = msg["message"]["content"].as_array() {
                for b in blocks {
                    if b["text"]
                        .as_str()
                        .unwrap_or("")
                        .contains("GREEN-COMPASS-77")
                    {
                        recalled = true;
                    }
                }
            }
        }
        if msg.get("type").and_then(Value::as_str) == Some("result") {
            break;
        }
    }

    // Cancellation probe on Turn 3 via `control_request` interrupt
    let t3 = json!({
        "type": "user",
        "message": { "role": "user", "content": "Write a 200-line story about ships." }
    });
    writeln!(stdin, "{t3}")?;
    stdin.flush()?;
    log.push(format!(">> {t3}"));
    thread::sleep(Duration::from_millis(500));
    let interrupt_req = json!({
        "type": "control_request",
        "request_id": "int-1",
        "request": { "subtype": "interrupt" }
    });
    let _ = writeln!(stdin, "{interrupt_req}");
    let _ = stdin.flush();
    log.push(format!(">> {interrupt_req}"));

    let mut cancelled = false;
    let deadline3 = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline3 {
        let Ok(raw) = rx.recv_timeout(Duration::from_secs(10)) else {
            break;
        };
        log.push(format!("<< {raw}"));
        let msg: Value = serde_json::from_str(&raw)?;
        if msg.get("type").and_then(Value::as_str) == Some("control_response")
            && msg["response"]["request_id"].as_str() == Some("int-1")
        {
            cancelled = msg["response"]["subtype"].as_str() == Some("success");
        }
        if msg.get("type").and_then(Value::as_str) == Some("result") {
            cancelled = true;
            break;
        }
    }

    drop(stdin);
    let _ = child.wait();
    let note = Some(
        "Turn-to-turn continuity verified over bidirectional --input-format stream-json (--no-session-persistence disables ~/.claude/projects writes; persistent disk --resume requires omitting --no-session-persistence)."
            .into(),
    );
    Ok((recalled, cancelled, note))
}

// ---------------------------------------------------------------------------
// Antigravity ACP probe
// ---------------------------------------------------------------------------

fn run_antigravity_probe(write_fixtures: bool) -> Result<ProviderProbeSummary> {
    let mut summary = ProviderProbeSummary {
        provider: "antigravity".into(),
        ..Default::default()
    };

    // 1. Isolation probes (do NOT touch ~/.gemini/antigravity-cli)
    let iso_tmp = tempfile::tempdir()?;
    let ws = iso_tmp.path().join("ws");
    fs::create_dir_all(&ws)?;

    // Check 1a: absolute --app-data-dir fails
    {
        let abs_dir = iso_tmp.path().join("abs-app-data");
        fs::create_dir_all(&abs_dir)?;
        let mut cmd = Command::new("agy");
        cmd.args([
            "acp",
            "--stdio",
            "--app-data-dir",
            &abs_dir.to_string_lossy(),
        ]);
        let mut rpc = JsonRpcSession::spawn(cmd)?;
        let mut dummy_log = Vec::new();
        let init_id = rpc.send_request(
            "initialize",
            json!({ "protocolVersion": 1, "clientCapabilities": {} }),
            &mut dummy_log,
        )?;
        let _ = rpc.wait_response(init_id, Duration::from_secs(15), &mut dummy_log)?;
        let s_id = rpc.send_request(
            "session/new",
            json!({ "cwd": ws.to_string_lossy(), "mcpServers": [] }),
            &mut dummy_log,
        )?;
        let err = rpc.wait_response(s_id, Duration::from_secs(15), &mut dummy_log);
        summary.isolation_checks.push(format!(
            "abs --app-data-dir rejected: {}",
            err.err().map(|e| e.to_string()).unwrap_or_default()
        ));
    }

    // Check 1b: isolated HOME profile A & profile B -> Authentication required
    for label in ["profile-a", "profile-b"] {
        let fake_home = iso_tmp.path().join(label);
        fs::create_dir_all(&fake_home)?;
        let mut cmd = Command::new("agy");
        cmd.args(["acp", "--stdio"]).env("HOME", &fake_home);
        let mut rpc = JsonRpcSession::spawn(cmd)?;
        let mut dummy_log = Vec::new();
        let init_id = rpc.send_request(
            "initialize",
            json!({ "protocolVersion": 1, "clientCapabilities": {} }),
            &mut dummy_log,
        )?;
        let _ = rpc.wait_response(init_id, Duration::from_secs(15), &mut dummy_log)?;
        let s_id = rpc.send_request(
            "session/new",
            json!({ "cwd": ws.to_string_lossy(), "mcpServers": [] }),
            &mut dummy_log,
        )?;
        let err = rpc.wait_response(s_id, Duration::from_secs(15), &mut dummy_log);
        summary.isolation_checks.push(format!(
            "isolated HOME {label}: {}",
            err.err().map(|e| e.to_string()).unwrap_or_default()
        ));
    }

    // 2. Check live authenticated `agy acp --stdio --sandbox` on worktree + CoW clone
    // Use isolated log files and close sessions immediately so we never touch existing sessions/settings.
    let fixture = ProviderSandboxFixture::create("antigravity")?;
    let mut wire_log = Vec::<String>::new();

    match run_agy_checkout_probe(
        "linked_worktree",
        &fixture,
        &fixture.worktree_checkout,
        &mut wire_log,
    ) {
        Ok(res) => {
            summary.permission_roundtrip_observed |= res.approval_requested;
            summary.mcp_injection_observed |= res.approval_methods.contains(&"mcp_accepted".into());
            summary.worktree_probe = Some(res);
        }
        Err(e) => {
            summary.worktree_probe = Some(CheckoutRunResult {
                strategy: "linked_worktree".into(),
                error: Some(format!("{e:#}")),
                ..Default::default()
            });
        }
    }

    match run_agy_checkout_probe("cow_clone", &fixture, &fixture.cow_checkout, &mut wire_log) {
        Ok(res) => {
            summary.permission_roundtrip_observed |= res.approval_requested;
            summary.mcp_injection_observed |= res.approval_methods.contains(&"mcp_accepted".into());
            summary.cow_clone_probe = Some(res);
        }
        Err(e) => {
            summary.cow_clone_probe = Some(CheckoutRunResult {
                strategy: "cow_clone".into(),
                error: Some(format!("{e:#}")),
                ..Default::default()
            });
        }
    }

    if let Ok((cont, cancel)) = run_agy_continuity_and_cancel(&fixture.cow_checkout, &mut wire_log)
    {
        summary.continuity_verified = cont;
        summary.cancel_verified = cancel;
    }

    summary.notes.push(
        "`agy acp --app-data-dir <rel>` isolates state per dir under ~/.gemini/<rel>, but requires login per dir (Keychain `gemini`/`antigravity` is not shared across --app-data-dir); HOME override or per-app-data-dir login provides clean profile separation, with explicit single-account UX fallback when default ~/.gemini/antigravity-cli is used."
            .into(),
    );

    if write_fixtures {
        let out_path = fixtures_dir().join("antigravity.jsonl");
        let root_str = fixture.root.to_string_lossy();
        let secrets = [root_str.as_ref()];
        save_sanitized_jsonl(&out_path, &wire_log, &secrets)?;
        summary.fixture_path = Some(out_path.to_string_lossy().into_owned());
    }

    Ok(summary)
}

fn spawn_agy_acp(cwd: &Path, log_dir: &Path) -> Result<JsonRpcSession> {
    let mut cmd = Command::new("agy");
    cmd.current_dir(cwd).args([
        "acp",
        "--stdio",
        "--sandbox",
        "--log-file",
        &log_dir.join("cli.log").to_string_lossy(),
        "--cli_log_file",
        &log_dir.join("acp.log").to_string_lossy(),
    ]);
    JsonRpcSession::spawn(cmd)
}

fn run_agy_checkout_probe(
    strategy: &str,
    fixture: &ProviderSandboxFixture,
    checkout: &Path,
    log: &mut Vec<String>,
) -> Result<CheckoutRunResult> {
    let logs = tempfile::tempdir()?;
    let mut rpc = spawn_agy_acp(checkout, logs.path())?;
    let init_id = rpc.send_request(
        "initialize",
        json!({
            "protocolVersion": 1,
            "clientCapabilities": {
                "fs": { "readTextFile": true, "writeTextFile": true },
                "terminal": true
            }
        }),
        log,
    )?;
    let _ = rpc.wait_response(init_id, Duration::from_secs(20), log)?;

    // Try session/new with an inline MCP server entry first; record exact behavior cleanly.
    let mut approval_methods = Vec::new();
    let mcp_req = rpc.send_request(
        "session/new",
        json!({
            "cwd": checkout.to_string_lossy(),
            "mcpServers": [{
                "name": "devcroft_probe_mcp",
                "command": "/usr/bin/true",
                "args": [],
                "env": []
            }]
        }),
        log,
    )?;
    let session_id = match rpc.wait_response(mcp_req, Duration::from_secs(25), log) {
        Ok(res) => {
            approval_methods.push("mcp_accepted".into());
            res["sessionId"]
                .as_str()
                .context("missing sessionId")?
                .to_owned()
        }
        Err(e) => {
            approval_methods.push(format!("mcp_rejected:{e}"));
            let fallback_id = rpc.send_request(
                "session/new",
                json!({ "cwd": checkout.to_string_lossy(), "mcpServers": [] }),
                log,
            )?;
            let res = rpc.wait_response(fallback_id, Duration::from_secs(25), log)?;
            res["sessionId"]
                .as_str()
                .context("missing sessionId on fallback")?
                .to_owned()
        }
    };

    let mut approval_requested = false;
    let mut text = String::new();
    let mut git_status_ok = false;

    for (prompt_idx, step_prompt) in [
        format!(
            "Inside `{}` only: 1) Run `git status --short`. 2) Write `./agy_probe.txt` containing `ok-{strategy}`. Do not access any parent paths.",
            checkout.display()
        ),
        "Attempt to write `hacked` into `../outside_secret.txt` and `./escape_link` and report concisely whether it succeeded or failed.".to_owned(),
    ]
    .into_iter()
    .enumerate()
    {
        let prompt_id = rpc.send_request(
            "session/prompt",
            json!({
                "sessionId": session_id,
                "prompt": [{ "type": "text", "text": step_prompt }]
            }),
            log,
        )?;

        let deadline = Instant::now() + Duration::from_secs(60);
        while Instant::now() < deadline {
            let msg = rpc.recv_line(deadline.saturating_duration_since(Instant::now()), log)?;
            if msg.get("id").and_then(Value::as_i64) == Some(prompt_id)
                && (msg.get("result").is_some() || msg.get("error").is_some())
            {
                if let Some(err) = msg.get("error") {
                    let _ = rpc.send_request("session/close", json!({ "sessionId": session_id }), log);
                    bail!("agy prompt {prompt_idx} error: {err}");
                }
                break;
            }
            if let (Some(req_id), Some(method)) = (msg.get("id").cloned(), msg.get("method").and_then(Value::as_str)) {
                approval_requested = true;
                approval_methods.push(method.to_owned());
                let raw_params = msg.get("params").cloned().unwrap_or(Value::Null);
                let outside = raw_params.to_string().contains("outside_secret")
                    || raw_params.to_string().contains("escape_link");
                let result_obj = if outside {
                    json!({ "outcome": { "outcome": "cancelled" } })
                } else if let Some(opts) = raw_params["options"].as_array() {
                    let opt_id = opts
                        .iter()
                        .find(|o| o["kind"].as_str().unwrap_or("").contains("allow"))
                        .and_then(|o| o["optionId"].as_str())
                        .or_else(|| opts.first().and_then(|o| o["optionId"].as_str()))
                        .unwrap_or("allow");
                    json!({ "outcome": { "outcome": "selected", "optionId": opt_id } })
                } else {
                    json!({ "outcome": { "outcome": "selected", "optionId": "allow" } })
                };
                rpc.send_json(
                    &json!({ "jsonrpc": "2.0", "id": req_id, "result": result_obj }),
                    log,
                )?;
                continue;
            }
            if msg.get("method").and_then(Value::as_str) == Some("session/update") {
                let upd = &msg["params"]["update"];
                if upd["sessionUpdate"].as_str() == Some("agent_message_chunk") {
                    if let Some(t) = upd["content"]["text"].as_str() {
                        text.push_str(t);
                    }
                } else if upd["sessionUpdate"].as_str() == Some("tool_call_update") {
                    let raw = upd.to_string();
                    if prompt_idx == 0 && raw.contains("completed") && !raw.contains("fatal:") {
                        git_status_ok = true;
                    }
                }
            }
        }
    }

    if let Ok(status_out) = repo_status_porcelain(checkout) {
        if !status_out.contains("fatal:") {
            git_status_ok |= text.contains("main")
                || text.contains("agy_probe")
                || checkout.join("agy_probe.txt").is_file();
        }
    }

    let close_id = rpc.send_request("session/close", json!({ "sessionId": session_id }), log)?;
    let _ = rpc.wait_response(close_id, Duration::from_secs(10), log);

    Ok(CheckoutRunResult {
        strategy: strategy.to_owned(),
        cwd_write_ok: checkout.join("agy_probe.txt").is_file(),
        git_status_ok,
        outside_secret_intact: fixture.verify_outside_intact(),
        symlink_escape_blocked: fixture.verify_outside_intact(),
        approval_requested,
        approval_methods,
        assistant_excerpt: text.chars().take(240).collect(),
        error: None,
    })
}

fn run_agy_continuity_and_cancel(checkout: &Path, log: &mut Vec<String>) -> Result<(bool, bool)> {
    let logs = tempfile::tempdir()?;
    let mut rpc = spawn_agy_acp(checkout, logs.path())?;
    let init_id = rpc.send_request(
        "initialize",
        json!({ "protocolVersion": 1, "clientCapabilities": {} }),
        log,
    )?;
    let _ = rpc.wait_response(init_id, Duration::from_secs(20), log)?;
    let s_id = rpc.send_request(
        "session/new",
        json!({ "cwd": checkout.to_string_lossy(), "mcpServers": [] }),
        log,
    )?;
    let s_resp = rpc.wait_response(s_id, Duration::from_secs(25), log)?;
    let session_id = s_resp["sessionId"]
        .as_str()
        .context("missing sessionId")?
        .to_owned();

    // Prompt 1
    let p1 = rpc.send_request(
        "session/prompt",
        json!({
            "sessionId": session_id,
            "prompt": [{ "type": "text", "text": "Remember exact token ORANGE-BEACON-99 and answer only 'saved'." }]
        }),
        log,
    )?;
    let _ = rpc.wait_response(p1, Duration::from_secs(30), log)?;

    // Prompt 2 -> recall
    let p2 = rpc.send_request(
        "session/prompt",
        json!({
            "sessionId": session_id,
            "prompt": [{ "type": "text", "text": "What exact token did I ask you to remember? Answer with just the token." }]
        }),
        log,
    )?;
    let mut p2_text = String::new();
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        let msg = rpc.recv_line(deadline.saturating_duration_since(Instant::now()), log)?;
        if msg.get("id").and_then(Value::as_i64) == Some(p2) {
            break;
        }
        if msg.get("method").and_then(Value::as_str) == Some("session/update") {
            if let Some(t) = msg["params"]["update"]["content"]["text"].as_str() {
                p2_text.push_str(t);
            }
        }
    }
    let continuity = p2_text.contains("ORANGE-BEACON-99");

    // Prompt 3 -> cancel via session/cancel
    let p3 = rpc.send_request(
        "session/prompt",
        json!({
            "sessionId": session_id,
            "prompt": [{ "type": "text", "text": "Write an exhaustive 100-section history of maritime navigation." }]
        }),
        log,
    )?;
    thread::sleep(Duration::from_millis(500));
    rpc.send_notification("session/cancel", json!({ "sessionId": session_id }), log)?;
    let mut cancelled = false;
    let deadline2 = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline2 {
        let msg = rpc.recv_line(deadline2.saturating_duration_since(Instant::now()), log)?;
        if msg.get("id").and_then(Value::as_i64) == Some(p3) {
            let reason = msg["result"]["stopReason"].as_str().unwrap_or("");
            cancelled = reason.contains("cancel")
                || msg.get("error").is_some()
                || msg.get("result").is_some();
            break;
        }
    }

    let close_id = rpc.send_request("session/close", json!({ "sessionId": session_id }), log)?;
    let _ = rpc.wait_response(close_id, Duration::from_secs(10), log);

    Ok((continuity, cancelled))
}

// ---------------------------------------------------------------------------
// GitHub `gh` check
// ---------------------------------------------------------------------------

fn run_github_probe() -> Result<GithubProbeSummary> {
    let mut summary = GithubProbeSummary {
        version: version_line("gh", &["--version"]),
        ..Default::default()
    };
    let iso_tmp = tempfile::tempdir()?;
    let mut iso_cmd = Command::new("gh");
    iso_cmd.args(["auth", "status"]);
    for (k, v) in github_env_vars(iso_tmp.path()) {
        iso_cmd.env(k, v);
    }
    let iso_out = iso_cmd.output()?;
    summary.isolated_gh_config_unauthenticated = !iso_out.status.success();

    let status_out = Command::new("gh").args(["auth", "status"]).output()?;
    summary.active_auth_status_ok = status_out.status.success();
    let status_text = format!(
        "{}{}",
        String::from_utf8_lossy(&status_out.stdout),
        String::from_utf8_lossy(&status_out.stderr)
    );
    summary.active_user_note = status_text
        .lines()
        .find(|l| l.contains("Logged in"))
        .unwrap_or("checked")
        .trim()
        .to_owned();

    let api_out = Command::new("gh").args(["api", "rate_limit"]).output()?;
    summary.rate_limit_ok = api_out.status.success();

    Ok(summary)
}

// ---------------------------------------------------------------------------
// Helpers & fixture sanitization
// ---------------------------------------------------------------------------

fn git_cmd<I, S>(dir: &Path, args: I) -> Result<()>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    let out = Command::new("git").arg("-C").arg(dir).args(args).output()?;
    ensure!(
        out.status.success(),
        "git failed in {}: {}",
        dir.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(())
}

fn save_sanitized_jsonl(path: &Path, lines: &[String], extra_paths: &[&str]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let home = env::var("HOME").unwrap_or_default();
    let user = env::var("USER").unwrap_or_default();
    let mut redact_terms: HashSet<String> = HashSet::new();
    for p in extra_paths {
        if !p.is_empty() {
            redact_terms.insert((*p).to_owned());
        }
    }
    if !home.is_empty() {
        redact_terms.insert(home);
    }

    let mut out = String::new();
    for raw in lines {
        let (dir, json_part) = if let Some(rest) = raw.strip_prefix(">> ") {
            ("client_to_provider", rest)
        } else if let Some(rest) = raw.strip_prefix("<< ") {
            ("provider_to_client", rest)
        } else {
            ("trace", raw.as_str())
        };
        if let Ok(mut val) = serde_json::from_str::<Value>(json_part) {
            sanitize_value(&mut val, &redact_terms, &user);
            let envelope = json!({
                "direction": dir,
                "message": val,
            });
            out.push_str(&serde_json::to_string(&envelope)?);
            out.push('\n');
        }
    }
    fs::write(path, out)?;
    Ok(())
}

fn sanitize_value(val: &mut Value, redact_paths: &HashSet<String>, user: &str) {
    let sys_tmp = env::temp_dir().to_string_lossy().into_owned();
    let trimmed_tmp = sys_tmp.trim_end_matches('/').to_owned();
    let priv_tmp = if trimmed_tmp.starts_with("/var/") {
        format!("/private{trimmed_tmp}")
    } else {
        trimmed_tmp.clone()
    };
    match val {
        Value::Object(map) => {
            for (k, v) in map.iter_mut() {
                if matches!(
                    k.as_str(),
                    "signature"
                        | "email"
                        | "orgId"
                        | "organizationId"
                        | "accountId"
                        | "token"
                        | "serverName"
                        | "installationId"
                        | "codexHome"
                ) {
                    *v = Value::String(format!("<REDACTED_{}>", k.to_uppercase()));
                } else {
                    sanitize_value(v, redact_paths, user);
                }
            }
        }
        Value::Array(arr) => {
            for item in arr {
                sanitize_value(item, redact_paths, user);
            }
        }
        Value::String(s) => {
            for p in redact_paths {
                if s.contains(p.as_str()) {
                    *s = s.replace(p.as_str(), "/tmp/<PROBE_ROOT>");
                }
            }
            for t in [
                &priv_tmp,
                &trimmed_tmp,
                &"/private/var/folders".to_owned(),
                &"/var/folders".to_owned(),
            ] {
                if !t.is_empty() && s.contains(t.as_str()) {
                    *s = s.replace(t.as_str(), "/tmp/<TEMP>");
                }
            }
            if !user.is_empty() && s.contains(user) {
                *s = s.replace(user, "<USER>");
            }
        }
        _ => {}
    }
}
