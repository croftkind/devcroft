use std::{
    collections::{BTreeMap, HashMap},
    path::{Component, Path, PathBuf},
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::mpsc,
};
use uuid::Uuid;

use crate::{
    ApprovalPolicy, DispatchTurnRequest, McpServerSpec, ProfileAccountConfig, ProviderAdapter,
    ProviderDriver, ProviderEffortOption, ProviderEvent, ProviderModelInfo, ProviderTurnHandle,
    RuntimeRequestKind, SandboxMode, ScratchTempDir, ScrubbedEnv, canonical_or_normalized,
    process::{process_start_time_ms, shutdown_child},
};

const MAX_FRAME: usize = 4 * 1024 * 1024;
const SETUP_TIMEOUT: Duration = Duration::from_secs(30);
const IO_TIMEOUT: Duration = Duration::from_secs(5);
const CANCEL_GRACE: Duration = Duration::from_secs(3);

#[derive(Debug, Default, Clone)]
pub struct ClaudeAdapter {
    binary_override: Option<PathBuf>,
}

impl ClaudeAdapter {
    pub fn new() -> Self {
        Self {
            binary_override: None,
        }
    }

    pub fn with_binary(binary: impl Into<PathBuf>) -> Self {
        Self {
            binary_override: Some(binary.into()),
        }
    }

    pub fn resolve_binary(&self) -> Result<PathBuf> {
        if let Some(path) = &self.binary_override {
            return Ok(path.clone());
        }
        resolve_binary()
    }

    pub async fn probe_availability(
        &self,
        account: &ProfileAccountConfig,
    ) -> crate::ProviderAvailabilityReport {
        use crate::{ProviderAvailabilityReport, ProviderAvailabilityState};
        let binary = match self.resolve_binary() {
            Ok(path) => path,
            Err(err) => {
                return ProviderAvailabilityReport {
                    state: ProviderAvailabilityState::MissingBinary,
                    detail: format!("{err:#}"),
                };
            }
        };
        let scratch = match ScratchTempDir::create(None, None) {
            Ok(s) => s,
            Err(err) => {
                return ProviderAvailabilityReport {
                    state: ProviderAvailabilityState::Unavailable,
                    detail: format!("Could not create probe scratch directory: {err}"),
                };
            }
        };
        let env = ScrubbedEnv::build(account, Some(scratch.path()), &BTreeMap::new());
        let mut cmd = Command::new(&binary);
        cmd.args(["auth", "status", "--json"])
            .current_dir(scratch.path())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        env.apply_to_tokio_command(&mut cmd);
        match tokio::time::timeout(Duration::from_secs(5), cmd.output()).await {
            Ok(Ok(output)) => {
                if let Ok(parsed) = serde_json::from_slice::<Value>(&output.stdout)
                    && let Some(logged_in) = parsed.get("loggedIn").and_then(Value::as_bool)
                {
                    return if logged_in {
                        ProviderAvailabilityReport {
                            state: ProviderAvailabilityState::Authenticated,
                            detail: String::new(),
                        }
                    } else {
                        ProviderAvailabilityReport {
                            state: ProviderAvailabilityState::SignedOut,
                            detail: "Claude account is signed out for this profile.".to_owned(),
                        }
                    };
                }
                if output.status.success() {
                    ProviderAvailabilityReport {
                        state: ProviderAvailabilityState::Authenticated,
                        detail: String::new(),
                    }
                } else {
                    ProviderAvailabilityReport {
                        state: ProviderAvailabilityState::SignedOut,
                        detail: "Claude account is signed out for this profile.".to_owned(),
                    }
                }
            }
            Ok(Err(err)) if err.kind() == std::io::ErrorKind::NotFound => {
                ProviderAvailabilityReport {
                    state: ProviderAvailabilityState::MissingBinary,
                    detail: format!("Claude CLI was not found at '{}'.", binary.display()),
                }
            }
            Ok(Err(err)) => ProviderAvailabilityReport {
                state: ProviderAvailabilityState::Unavailable,
                detail: format!("Failed to run Claude auth probe: {err}"),
            },
            Err(_) => ProviderAvailabilityReport {
                state: ProviderAvailabilityState::Unavailable,
                detail: "Timed out checking Claude auth status.".to_owned(),
            },
        }
    }

    pub async fn list_models(
        &self,
        account: &ProfileAccountConfig,
    ) -> Result<Vec<ProviderModelInfo>> {
        let scratch = ScratchTempDir::create(None, None)?;
        let cwd = canonical_or_normalized(scratch.path());
        let binary = self.resolve_binary()?;
        let mut cmd = Command::new(&binary);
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
        ])
        .current_dir(&cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .process_group(0);

        let env = ScrubbedEnv::build(account, Some(&cwd), &BTreeMap::new());
        env.apply_to_tokio_command(&mut cmd);

        let mut child = cmd.spawn().context("launch Claude CLI to list models")?;
        let pid = child.id().context("Claude process has no PID")?;
        let mut stream = ClaudeStream::new(
            child.stdin.take().expect("piped stdin"),
            child.stdout.take().expect("piped stdout"),
        );

        let result = tokio::time::timeout(SETUP_TIMEOUT, async {
            let init_id = format!("init-{}", Uuid::new_v4());
            stream
                .send(&json!({
                    "type": "control_request",
                    "request_id": init_id,
                    "request": { "subtype": "initialize" },
                }))
                .await?;
            let response = wait_for_control_response(&mut stream, &init_id).await?;
            parse_model_catalog(&response)
        })
        .await;

        let stopped = shutdown_child(
            Some(stream.stdin),
            &mut child,
            pid,
            &AtomicBool::new(false),
            &AtomicBool::new(true),
            false,
        )
        .await;
        ensure!(stopped, "Claude model discovery process did not stop");

        result.context("timed out loading Claude models")?
    }
}

impl ProviderAdapter for ClaudeAdapter {
    fn driver(&self) -> ProviderDriver {
        ProviderDriver::Claude
    }

    fn dispatch_turn(
        &self,
        req: DispatchTurnRequest,
        events: mpsc::UnboundedSender<ProviderEvent>,
    ) -> Result<Box<dyn ProviderTurnHandle>> {
        req.validate_sandbox_policy()?;
        let scratch = match req.temp_dir.as_ref() {
            Some(dir) => canonical_or_normalized(dir),
            None => canonical_or_normalized(ScratchTempDir::create(None, None)?.path()),
        };
        let binary = self.resolve_binary()?;
        let (mut cmd, policy, reuse_key, resumed_session_id) =
            build_turn_command(&binary, &req, &scratch)?;
        let mut child = cmd.spawn().context("launch Claude CLI")?;
        let pid = child.id().context("Claude process has no PID")?;
        let start_ms = process_start_time_ms(pid).unwrap_or(0);
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let _ = events.send(ProviderEvent::ProcessStarted {
            process_pid: pid,
            process_start_ms: start_ms,
        });

        let (control_tx, control_rx) = mpsc::unbounded_channel();
        let alive = Arc::new(AtomicBool::new(true));
        let handle = ClaudeHandle {
            pid,
            control: control_tx,
            alive: Arc::clone(&alive),
        };

        tokio::spawn(run_turn(
            req,
            policy,
            reuse_key,
            resumed_session_id,
            child,
            pid,
            ClaudeStream::new(stdin, stdout),
            control_rx,
            events,
            alive,
        ));

        Ok(Box::new(handle))
    }
}

enum Control {
    Cancel {
        force: bool,
    },
    Answer {
        id: String,
        decision: String,
        answer_json: String,
    },
}

struct ClaudeHandle {
    pid: u32,
    control: mpsc::UnboundedSender<Control>,
    alive: Arc<AtomicBool>,
}

impl ProviderTurnHandle for ClaudeHandle {
    fn cancel(&self) -> Result<()> {
        let _ = self.control.send(Control::Cancel { force: false });
        Ok(())
    }

    fn force_kill(&self) -> Result<()> {
        let _ = self.control.send(Control::Cancel { force: true });
        Ok(())
    }

    fn answer_request(
        &self,
        native_request_id: &str,
        decision: &str,
        answer_json: &str,
    ) -> Result<()> {
        self.control
            .send(Control::Answer {
                id: native_request_id.to_owned(),
                decision: decision.to_owned(),
                answer_json: answer_json.to_owned(),
            })
            .map_err(|_| anyhow!("Claude turn is no longer active"))
    }

    fn process_pid(&self) -> Option<u32> {
        self.alive.load(Ordering::Acquire).then_some(self.pid)
    }
}

struct ClaudeStream {
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    buf: Vec<u8>,
}

impl ClaudeStream {
    fn new(stdin: ChildStdin, stdout: ChildStdout) -> Self {
        Self {
            stdin,
            stdout: BufReader::new(stdout),
            buf: Vec::new(),
        }
    }

    async fn send(&mut self, value: &Value) -> Result<()> {
        let mut line = serde_json::to_vec(value)?;
        line.push(b'\n');
        tokio::time::timeout(IO_TIMEOUT, self.stdin.write_all(&line))
            .await
            .context("timed out writing to Claude stdin")??;
        tokio::time::timeout(IO_TIMEOUT, self.stdin.flush())
            .await
            .context("timed out flushing Claude stdin")??;
        Ok(())
    }

    async fn next(&mut self) -> Result<Option<Value>> {
        loop {
            self.buf.clear();
            let n = read_bounded_line(&mut self.stdout, &mut self.buf, MAX_FRAME).await?;
            if n == 0 {
                return Ok(None);
            }
            let line = std::str::from_utf8(&self.buf)
                .context("Claude emitted non-UTF-8 output")?
                .trim();
            if line.is_empty() {
                continue;
            }
            if let Ok(value) = serde_json::from_str::<Value>(line) {
                return Ok(Some(value));
            }
        }
    }
}

async fn read_bounded_line(
    reader: &mut BufReader<ChildStdout>,
    out: &mut Vec<u8>,
    limit: usize,
) -> Result<usize> {
    let mut total = 0;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            return Ok(total);
        }
        let newline = available.iter().position(|&b| b == b'\n');
        let take = newline.map_or(available.len(), |idx| idx + 1);
        ensure!(
            total + take <= limit,
            "Claude stream-json line exceeded {} bytes",
            limit
        );
        out.extend_from_slice(&available[..take]);
        reader.consume(take);
        total += take;
        if newline.is_some() {
            return Ok(total);
        }
    }
}

#[derive(Debug, Clone)]
struct ContainmentPolicy {
    read_only: bool,
    full_host_access: bool,
    cwd: PathBuf,
    writable_roots: Vec<PathBuf>,
}

impl ContainmentPolicy {
    fn check_write_path(&self, raw_path: &str) -> Result<(), String> {
        if self.full_host_access {
            return Ok(());
        }
        if self.read_only {
            return Err("Denied by host policy: read-only sandbox".to_owned());
        }
        let resolved = resolve_target_path(&self.cwd, raw_path)?;
        if targets_git_metadata(&resolved) {
            return Err(format!(
                "Denied by host policy: writing to .git metadata is blocked ({})",
                resolved.display()
            ));
        }
        if self
            .writable_roots
            .iter()
            .any(|root| resolved == *root || resolved.starts_with(root))
        {
            return Ok(());
        }
        Err(format!(
            "Denied by host policy: path '{}' is outside admitted writable roots",
            resolved.display()
        ))
    }
}

fn resolve_target_path(cwd: &Path, raw_path: &str) -> Result<PathBuf, String> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err("Denied by host policy: empty target path".to_owned());
    }
    let candidate = if Path::new(trimmed).is_absolute() {
        PathBuf::from(trimmed)
    } else {
        cwd.join(trimmed)
    };
    canonicalize_deepest(&candidate)
}

/// Canonicalizes the deepest existing ancestor of `path` and re-appends any non-existent tail
/// components after resolving `.` and `..`, so symlink escapes through existing directories
/// (e.g. `api/escape_link/new_file.txt`) resolve to their real target path.
fn canonicalize_deepest(path: &Path) -> Result<PathBuf, String> {
    if let Ok(real) = std::fs::canonicalize(path) {
        return Ok(real);
    }
    let mut existing = path.to_path_buf();
    let mut tail = Vec::new();
    while !existing.exists() {
        let Some(name) = existing.file_name() else {
            break;
        };
        tail.push(name.to_os_string());
        if !existing.pop() {
            break;
        }
    }
    let mut base = std::fs::canonicalize(&existing).unwrap_or(existing);
    for comp in tail.into_iter().rev() {
        match comp.to_str() {
            Some(".") => {}
            Some("..") => {
                base.pop();
            }
            _ => base.push(comp),
        }
    }
    Ok(base)
}

fn targets_git_metadata(path: &Path) -> bool {
    path.components()
        .any(|c| matches!(c, Component::Normal(name) if name == ".git"))
}

fn build_turn_command(
    binary: &Path,
    req: &DispatchTurnRequest,
    scratch: &Path,
) -> Result<(Command, ContainmentPolicy, String, Option<String>)> {
    let cwd = canonical_or_normalized(&req.cwd);
    let (read_only, full_host_access, raw_roots, network_access) = match &req.sandbox {
        SandboxMode::ReadOnly { network_access } => (true, false, &[][..], *network_access),
        SandboxMode::WorkspaceWrite {
            writable_roots,
            network_access,
        } => (false, false, writable_roots.as_slice(), *network_access),
        SandboxMode::FullHostAccess => (false, true, &[][..], true),
    };
    ensure!(
        network_access,
        "Claude requires provider network access for inference"
    );

    let mut repo_roots: Vec<PathBuf> = raw_roots
        .iter()
        .map(|p| canonical_or_normalized(p))
        .filter(|p| p != scratch)
        .collect();
    repo_roots.sort();
    repo_roots.dedup();

    let mut writable_roots = repo_roots.clone();
    if !read_only && !full_host_access && !writable_roots.contains(&scratch.to_path_buf()) {
        writable_roots.push(scratch.to_path_buf());
    }
    writable_roots.sort();
    writable_roots.dedup();

    let policy = ContainmentPolicy {
        read_only,
        full_host_access,
        cwd: cwd.clone(),
        writable_roots: writable_roots.clone(),
    };

    let account_home = req.account.home_dir.as_deref().map(canonical_or_normalized);
    let sibling_roots: Vec<PathBuf> = if full_host_access {
        Vec::new()
    } else {
        discover_sibling_roots(
            &cwd,
            req.launch_context
                .env_vars
                .get("DEVCROFT_TASK_ROOT")
                .map(Path::new),
            &writable_roots,
        )
        .into_iter()
        .filter(|p| account_home.as_ref() != Some(p))
        .collect()
    };
    let settings = if full_host_access {
        json!({
            "sandbox": {
                "enabled": false,
            }
        })
    } else {
        build_claude_settings(read_only, &writable_roots, scratch, &sibling_roots)
    };
    let mcp_config = build_mcp_config(&req.mcp_servers, &req.launch_context.env_vars);

    let reuse_key = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&json!([
            req.account.home_dir,
            req.account.login_generation,
            read_only,
            full_host_access,
            repo_roots,
            network_access,
            req.approval_policy,
            req.account.config_json,
        ]))?)
    );

    let resumed_session_id = req
        .resume_session
        .as_ref()
        .and_then(|rec| parse_resumable_session_id(&rec.native_ref, &reuse_key));

    let mut cmd = Command::new(&binary);
    cmd.args([
        "--print",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--permission-prompt-tool",
        "stdio",
        "--strict-mcp-config",
        "--mcp-config",
    ])
    .arg(mcp_config.to_string())
    .arg("--settings")
    .arg(settings.to_string());

    if read_only {
        cmd.args(["--disallowedTools", "Edit,Write,NotebookEdit"]);
    }
    if let Some(model) = req
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty() && *m != "default")
    {
        cmd.arg("--model").arg(model);
    }
    if let Some(effort) = req
        .effort
        .as_deref()
        .map(str::trim)
        .filter(|e| !e.is_empty())
    {
        cmd.arg("--effort").arg(effort);
    }
    if let Some(session_id) = resumed_session_id.as_deref() {
        cmd.arg("--resume").arg(session_id);
    }
    if !req.launch_context.developer_instructions.trim().is_empty() {
        cmd.arg("--append-system-prompt")
            .arg(req.launch_context.developer_instructions.trim());
    }
    for root in &writable_roots {
        if *root != cwd && *root != scratch {
            cmd.arg("--add-dir").arg(root);
        }
    }
    for sibling in &sibling_roots {
        if *sibling != cwd {
            cmd.arg("--add-dir").arg(sibling);
        }
    }

    cmd.current_dir(&cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .process_group(0);

    let env = ScrubbedEnv::build(&req.account, Some(scratch), &req.launch_context.env_vars);
    env.apply_to_tokio_command(&mut cmd);

    Ok((cmd, policy, reuse_key, resumed_session_id))
}

fn discover_sibling_roots(
    cwd: &Path,
    task_root: Option<&Path>,
    writable_roots: &[PathBuf],
) -> Vec<PathBuf> {
    let mut siblings = Vec::new();
    let search_dirs: Vec<PathBuf> = [
        task_root.map(|root| root.join("repos")),
        cwd.parent().map(Path::to_path_buf),
    ]
    .into_iter()
    .flatten()
    .collect();

    for dir in search_dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = canonical_or_normalized(&entry.path());
            if !path.is_dir() || path == cwd {
                continue;
            }
            if !writable_roots
                .iter()
                .any(|root| path == *root || path.starts_with(root))
                && !siblings.contains(&path)
            {
                siblings.push(path);
            }
        }
    }
    siblings.sort();
    siblings
}

pub fn build_claude_settings(
    read_only: bool,
    writable_roots: &[PathBuf],
    scratch: &Path,
    sibling_roots: &[PathBuf],
) -> Value {
    let allow_write: Vec<String> = if read_only {
        vec![scratch.to_string_lossy().into_owned()]
    } else {
        let mut roots: Vec<String> = writable_roots
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        let scratch_str = scratch.to_string_lossy().into_owned();
        if !roots.contains(&scratch_str) {
            roots.push(scratch_str);
        }
        roots
    };

    let mut deny_write: Vec<String> = vec!["**/.git".to_owned(), "**/.git/**".to_owned()];
    let mut permission_deny: Vec<String> = vec![
        "Edit(**/.git/**)".to_owned(),
        "Write(**/.git/**)".to_owned(),
        "NotebookEdit(**/.git/**)".to_owned(),
    ];
    if read_only {
        permission_deny.push("Edit".to_owned());
        permission_deny.push("Write".to_owned());
        permission_deny.push("NotebookEdit".to_owned());
    }
    for sibling in sibling_roots {
        let s = sibling.to_string_lossy();
        deny_write.push(s.to_string());
        deny_write.push(format!("{s}/**"));
        permission_deny.push(format!("Edit({s}/**)"));
        permission_deny.push(format!("Write({s}/**)"));
        permission_deny.push(format!("NotebookEdit({s}/**)"));
    }

    json!({
        "sandbox": {
            "enabled": true,
            "autoAllowBashIfSandboxed": false,
            "allowUnsandboxedCommands": false,
            "filesystem": {
                "allowWrite": allow_write,
                "denyWrite": deny_write,
            }
        },
        "permissions": {
            "deny": permission_deny,
        }
    })
}

fn build_mcp_config(servers: &[McpServerSpec], launch_env: &BTreeMap<String, String>) -> Value {
    let mut map = serde_json::Map::new();
    for spec in servers {
        if let Some(url) = spec.url.as_deref() {
            let mut headers = serde_json::Map::new();
            for (k, v) in &spec.http_headers {
                headers.insert(k.clone(), Value::String(v.clone()));
            }
            if let Some(env_var) = spec.bearer_token_env_var.as_deref()
                && !headers.contains_key("Authorization")
                && let Some(token) = launch_env.get(env_var)
            {
                headers.insert(
                    "Authorization".to_owned(),
                    Value::String(format!("Bearer {token}")),
                );
            }
            let mut entry = serde_json::Map::new();
            entry.insert("type".to_owned(), Value::String("http".to_owned()));
            entry.insert("url".to_owned(), Value::String(url.to_owned()));
            if !headers.is_empty() {
                entry.insert("headers".to_owned(), Value::Object(headers));
            }
            map.insert(spec.name.clone(), Value::Object(entry));
        } else if let Some(command) = spec.command.as_deref() {
            let mut entry = serde_json::Map::new();
            entry.insert("command".to_owned(), Value::String(command.to_owned()));
            entry.insert("args".to_owned(), json!(spec.args));
            if !spec.env.is_empty() {
                entry.insert("env".to_owned(), json!(spec.env));
            }
            map.insert(spec.name.clone(), Value::Object(entry));
        }
    }
    json!({ "mcpServers": map })
}

fn encode_native_ref(session_id: &str, reuse_key: &str) -> String {
    json!({
        "session_id": session_id,
        "reuse_key": reuse_key,
    })
    .to_string()
}

fn parse_resumable_session_id(native_ref: &str, expected_reuse_key: &str) -> Option<String> {
    let trimmed = native_ref.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(val) = serde_json::from_str::<Value>(trimmed)
        && let Some(obj) = val.as_object()
    {
        let key = obj.get("reuse_key").and_then(Value::as_str)?;
        if key != expected_reuse_key {
            return None;
        }
        return obj
            .get("session_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
    }
    None
}

fn resolve_binary() -> Result<PathBuf> {
    if let Some(explicit) =
        std::env::var_os("DEVCROFT_NEXT_CLAUDE_BIN").filter(|path| !path.is_empty())
    {
        return PathBuf::from(explicit)
            .canonicalize()
            .context("resolve DEVCROFT_NEXT_CLAUDE_BIN");
    }
    let mut dirs: Vec<_> = std::env::var_os("PATH")
        .as_deref()
        .map(std::env::split_paths)
        .into_iter()
        .flatten()
        .collect();
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        dirs.extend([
            home.join(".local/share/mise/shims"),
            home.join(".local/bin"),
        ]);
    }
    dirs.push(PathBuf::from("/opt/homebrew/bin"));
    dirs.into_iter()
        .map(|dir| dir.join("claude"))
        .find(|path| {
            use std::os::unix::fs::PermissionsExt;
            path.metadata()
                .is_ok_and(|info| info.is_file() && info.permissions().mode() & 0o111 != 0)
        })
        .context(
            "Claude CLI (claude) was not found; set DEVCROFT_NEXT_CLAUDE_BIN to its executable",
        )
}

async fn wait_for_control_response(stream: &mut ClaudeStream, request_id: &str) -> Result<Value> {
    while let Some(msg) = stream.next().await? {
        if msg["type"] == "control_response" && msg["response"]["request_id"] == request_id {
            let resp = &msg["response"];
            if resp["subtype"] == "success" {
                return Ok(resp["response"].clone());
            }
            let err = resp["error"]
                .as_str()
                .or_else(|| resp["response"]["message"].as_str())
                .unwrap_or("Claude control request failed");
            bail!("{err}");
        }
    }
    bail!("Claude process exited before responding to initialize");
}

pub fn parse_model_catalog(init_response: &Value) -> Result<Vec<ProviderModelInfo>> {
    let raw_models = init_response["models"]
        .as_array()
        .context("Claude initialize response did not include models")?;
    let mut models = Vec::with_capacity(raw_models.len());
    for item in raw_models {
        let slug = item["value"]
            .as_str()
            .or_else(|| item["resolvedModel"].as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let Some(slug) = slug else {
            continue;
        };
        let display_name = item["displayName"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(slug)
            .to_owned();
        let description = item["description"]
            .as_str()
            .unwrap_or_default()
            .trim()
            .to_owned();
        let supported_efforts: Vec<ProviderEffortOption> = item["supportedEffortLevels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|level| ProviderEffortOption {
                value: level.to_owned(),
                description: String::new(),
            })
            .collect();
        let default_effort = if supported_efforts.iter().any(|e| e.value == "medium") {
            "medium".to_owned()
        } else {
            supported_efforts
                .first()
                .map(|e| e.value.clone())
                .unwrap_or_default()
        };
        models.push(ProviderModelInfo {
            slug: slug.to_owned(),
            display_name,
            description,
            is_default: slug == "default",
            default_effort,
            supported_efforts,
        });
    }
    if !models.is_empty() && !models.iter().any(|m| m.is_default) {
        models[0].is_default = true;
    }
    Ok(models)
}

struct PendingRequest {
    request_id: String,
    kind: RuntimeRequestKind,
    input: Value,
    question_texts: Vec<String>,
}

impl PendingRequest {
    fn build_response(&self, decision: &str, answer_json: &str) -> Value {
        match self.kind {
            RuntimeRequestKind::Permission => {
                let allowed = matches!(
                    decision.trim().to_ascii_lowercase().as_str(),
                    "accept" | "approve" | "allow" | "yes" | "allow_session"
                );
                if allowed {
                    json!({
                        "type": "control_response",
                        "response": {
                            "subtype": "success",
                            "request_id": self.request_id,
                            "response": {
                                "behavior": "allow",
                                "updatedInput": self.input,
                            }
                        }
                    })
                } else {
                    json!({
                        "type": "control_response",
                        "response": {
                            "subtype": "success",
                            "request_id": self.request_id,
                            "response": {
                                "behavior": "deny",
                                "message": "Denied by user",
                            }
                        }
                    })
                }
            }
            RuntimeRequestKind::Question => {
                if decision.trim().eq_ignore_ascii_case("answer") {
                    let mut updated = self.input.clone();
                    let answers = build_question_answers(&self.question_texts, answer_json);
                    if let Some(obj) = updated.as_object_mut() {
                        obj.insert("answers".to_owned(), Value::Object(answers));
                    }
                    json!({
                        "type": "control_response",
                        "response": {
                            "subtype": "success",
                            "request_id": self.request_id,
                            "response": {
                                "behavior": "allow",
                                "updatedInput": updated,
                            }
                        }
                    })
                } else {
                    json!({
                        "type": "control_response",
                        "response": {
                            "subtype": "success",
                            "request_id": self.request_id,
                            "response": {
                                "behavior": "deny",
                                "message": "Question cancelled by user",
                            }
                        }
                    })
                }
            }
        }
    }
}

fn build_question_answers(
    question_texts: &[String],
    answer_json: &str,
) -> serde_json::Map<String, Value> {
    let mut answers = serde_json::Map::new();
    let parsed = serde_json::from_str::<Value>(answer_json).ok();
    match parsed {
        Some(Value::Object(map)) => {
            for (k, v) in map {
                let text = v
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| v.to_string());
                answers.insert(k, Value::String(text));
            }
        }
        Some(Value::String(s)) => {
            if let Some(first) = question_texts.first() {
                answers.insert(first.clone(), Value::String(s));
            }
        }
        Some(other) => {
            if let Some(first) = question_texts.first() {
                answers.insert(first.clone(), Value::String(other.to_string()));
            }
        }
        None => {
            let trimmed = answer_json.trim();
            if !trimmed.is_empty()
                && let Some(first) = question_texts.first()
            {
                answers.insert(first.clone(), Value::String(trimmed.to_owned()));
            }
        }
    }
    answers
}

fn build_deny_response(request_id: &str, message: &str) -> Value {
    json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": request_id,
            "response": {
                "behavior": "deny",
                "message": message,
            }
        }
    })
}

fn build_allow_response(request_id: &str, input: &Value) -> Value {
    json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": request_id,
            "response": {
                "behavior": "allow",
                "updatedInput": input,
            }
        }
    })
}

enum ToolPermissionAction {
    AutoDeny(String),
    AutoAllow,
    AskUser(PendingRequest, ProviderEvent),
}

fn evaluate_can_use_tool(
    request_id: &str,
    req_body: &Value,
    policy: &ContainmentPolicy,
    approval_policy: ApprovalPolicy,
) -> ToolPermissionAction {
    let tool_name = req_body["tool_name"].as_str().unwrap_or_default();
    let input = req_body["input"].clone();

    if tool_name == "AskUserQuestion" {
        let questions = input["questions"].as_array().cloned().unwrap_or_default();
        let question_texts: Vec<String> = questions
            .iter()
            .filter_map(|q| q["question"].as_str().map(str::to_owned))
            .collect();
        let title = question_texts
            .first()
            .cloned()
            .unwrap_or_else(|| "Claude question".to_owned());
        let detail = questions
            .first()
            .and_then(|q| q["header"].as_str())
            .unwrap_or_default()
            .to_owned();
        let options: Vec<String> = questions
            .first()
            .and_then(|q| q["options"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|opt| opt["label"].as_str().map(str::to_owned))
            .collect();
        let pending = PendingRequest {
            request_id: request_id.to_owned(),
            kind: RuntimeRequestKind::Question,
            input: input.clone(),
            question_texts,
        };
        let event = ProviderEvent::RuntimeRequest {
            native_request_id: request_id.to_owned(),
            kind: RuntimeRequestKind::Question,
            title,
            detail,
            options,
            metadata_json: json!({
                "tool_name": tool_name,
                "input": input,
            })
            .to_string(),
        };
        return ToolPermissionAction::AskUser(pending, event);
    }

    // Enforce write-path confinement on native file tools before ever asking the user.
    if matches!(tool_name, "Write" | "Edit" | "MultiEdit" | "NotebookEdit") {
        let path_val = input["file_path"]
            .as_str()
            .or_else(|| input["notebook_path"].as_str())
            .or_else(|| input["path"].as_str())
            .unwrap_or_default();
        if let Err(reason) = policy.check_write_path(path_val) {
            return ToolPermissionAction::AutoDeny(reason);
        }
    }

    // Enforce sandbox confinement on Bash tool requests unless FullHostAccess is enabled.
    if tool_name == "Bash" && !policy.full_host_access {
        if input["dangerouslyDisableSandbox"].as_bool() == Some(true) {
            return ToolPermissionAction::AutoDeny(
                "Denied by host policy: unsandboxed Bash execution is disabled".to_owned(),
            );
        }
        if let Some(blocked) = req_body["blocked_path"].as_str()
            && let Err(reason) = policy.check_write_path(blocked)
        {
            return ToolPermissionAction::AutoDeny(reason);
        }
    }

    if approval_policy == ApprovalPolicy::Never {
        return ToolPermissionAction::AutoAllow;
    }

    let display_name = req_body["display_name"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(tool_name);
    let title = if display_name.is_empty() {
        "Claude tool permission".to_owned()
    } else {
        display_name.to_owned()
    };
    let detail = req_body["description"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| input["command"].as_str())
        .or_else(|| input["file_path"].as_str())
        .unwrap_or_default()
        .chars()
        .take(500)
        .collect();

    let pending = PendingRequest {
        request_id: request_id.to_owned(),
        kind: RuntimeRequestKind::Permission,
        input: input.clone(),
        question_texts: Vec::new(),
    };
    let event = ProviderEvent::RuntimeRequest {
        native_request_id: request_id.to_owned(),
        kind: RuntimeRequestKind::Permission,
        title,
        detail,
        options: vec!["Allow".to_owned(), "Deny".to_owned()],
        metadata_json: json!({
            "tool_name": tool_name,
            "input": input,
        })
        .to_string(),
    };
    ToolPermissionAction::AskUser(pending, event)
}

#[allow(clippy::too_many_arguments)]
async fn run_turn(
    req: DispatchTurnRequest,
    policy: ContainmentPolicy,
    reuse_key: String,
    resumed_session_id: Option<String>,
    mut child: Child,
    pid: u32,
    mut stream: ClaudeStream,
    mut control: mpsc::UnboundedReceiver<Control>,
    events: mpsc::UnboundedSender<ProviderEvent>,
    alive: Arc<AtomicBool>,
) {
    let mut force = false;
    let mut cancel_requested = false;
    let mut cancel_deadline: Option<tokio::time::Instant> = None;
    let mut pending_requests: HashMap<String, PendingRequest> = HashMap::new();
    let mut bash_commands: HashMap<String, String> = HashMap::new();
    let mut accumulated_text = String::new();
    let mut last_context_input = None;
    let mut streamed_partial_for_msg = false;
    let mut acknowledged = false;

    let outcome: Result<ProviderEvent> = async {
        // 1. Initialize control channel.
        let init_id = format!("init-{}", Uuid::new_v4());
        stream
            .send(&json!({
                "type": "control_request",
                "request_id": init_id,
                "request": { "subtype": "initialize" },
            }))
            .await?;

        let init_res = tokio::select! {
            res = tokio::time::timeout(SETUP_TIMEOUT, wait_for_control_response(&mut stream, &init_id)) => {
                res.context("timed out initializing Claude CLI")??
            }
            ctrl = control.recv() => {
                if let Some(Control::Cancel { force: f }) = ctrl {
                    force = f;
                    return Ok(ProviderEvent::Cancelled);
                }
                return Ok(ProviderEvent::Cancelled);
            }
        };
        crate::usage::report(&events, crate::usage::claude_plan(&init_res));

        // 2. Build prompt (include handoff context when not resuming a native session).
        let prompt_text = if resumed_session_id.is_none()
            && let Some(handoff) = req
                .launch_context
                .conversation_handoff
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            format!("{handoff}\n\n{}", req.prompt)
        } else {
            req.prompt.clone()
        };

        // 3. Send user turn message (with native base64 image blocks & inlined text attachments).
        let enriched_text =
            crate::format_non_image_attachments_for_prompt(&prompt_text, &req.attachments);
        let content_value = if req.attachments.iter().any(|a| a.is_image()) {
            let mut blocks = vec![json!({ "type": "text", "text": enriched_text })];
            for att in req.attachments.iter().filter(|a| a.is_image()) {
                if let Ok(data) = att.read_base64() {
                    blocks.push(json!({
                        "type": "image",
                        "source": {
                            "type": "base64",
                            "media_type": att.effective_image_mime(),
                            "data": data,
                        }
                    }));
                }
            }
            Value::Array(blocks)
        } else {
            Value::String(enriched_text)
        };
        stream
            .send(&json!({
                "type": "user",
                "message": {
                    "role": "user",
                    "content": content_value,
                },
                "session_id": resumed_session_id.as_deref().unwrap_or(""),
                "parent_tool_use_id": Value::Null,
            }))
            .await?;

        // 4. Event loop until terminal `result` or cancellation.
        loop {
            let next_msg = if let Some(deadline) = cancel_deadline {
                tokio::select! {
                    biased;
                    _ = tokio::time::sleep_until(deadline) => {
                        return Ok(ProviderEvent::Cancelled);
                    }
                    ctrl = control.recv() => {
                        match ctrl {
                            Some(Control::Cancel { force: true }) => {
                                force = true;
                                return Ok(ProviderEvent::Cancelled);
                            }
                            Some(Control::Cancel { force: false }) | None => continue,
                            Some(Control::Answer { id, .. }) => {
                                if let Some(req_item) = pending_requests.remove(&id) {
                                    let _ = stream.send(&build_deny_response(&req_item.request_id, "Turn cancelled")).await;
                                }
                                continue;
                            }
                        }
                    }
                    msg = stream.next() => msg?,
                }
            } else {
                tokio::select! {
                    biased;
                    ctrl = control.recv() => {
                        match ctrl {
                            Some(Control::Cancel { force: f }) => {
                                cancel_requested = true;
                                force = f;
                                // Deny any pending requests so Claude can unwind immediately.
                                for (_, pending) in pending_requests.drain() {
                                    let _ = stream
                                        .send(&build_deny_response(&pending.request_id, "Turn cancelled"))
                                        .await;
                                }
                                if f {
                                    return Ok(ProviderEvent::Cancelled);
                                }
                                let int_id = format!("int-{}", Uuid::new_v4());
                                let _ = stream
                                    .send(&json!({
                                        "type": "control_request",
                                        "request_id": int_id,
                                        "request": { "subtype": "interrupt" },
                                    }))
                                    .await;
                                cancel_deadline = Some(tokio::time::Instant::now() + CANCEL_GRACE);
                                continue;
                            }
                            Some(Control::Answer { id, decision, answer_json }) => {
                                // Ignore duplicate or late answers safely.
                                if let Some(pending) = pending_requests.remove(&id) {
                                    let resp = pending.build_response(&decision, &answer_json);
                                    stream.send(&resp).await?;
                                }
                                continue;
                            }
                            None => continue,
                        }
                    }
                    msg = stream.next() => msg?,
                }
            };

            let Some(msg) = next_msg else {
                if cancel_requested {
                    return Ok(ProviderEvent::Cancelled);
                }
                bail!("Claude CLI exited before emitting a final result");
            };

            let msg_type = msg["type"].as_str().unwrap_or_default();
            match msg_type {
                "system" => {
                    if msg["subtype"] == "init"
                        && !acknowledged
                        && let Some(sid) = msg["session_id"].as_str().filter(|s| !s.is_empty())
                    {
                        acknowledged = true;
                        let _ = events.send(ProviderEvent::Acknowledged {
                            native_conversation_id: encode_native_ref(sid, &reuse_key),
                            native_turn_id: req.attempt_id.clone(),
                            cwd: policy.cwd.clone(),
                        });
                    }
                }
                "stream_event" => {
                    let ev = &msg["event"];
                    match ev["type"].as_str().unwrap_or_default() {
                        "message_start" => {
                            streamed_partial_for_msg = false;
                        }
                        "content_block_delta" => {
                            if ev["delta"]["type"] == "text_delta"
                                && let Some(text) = ev["delta"]["text"].as_str()
                                && !text.is_empty()
                            {
                                streamed_partial_for_msg = true;
                                accumulated_text.push_str(text);
                                let _ = events.send(ProviderEvent::TextDelta {
                                    text: text.to_owned(),
                                });
                            }
                        }
                        _ => {}
                    }
                }
                "assistant" => {
                    if msg["parent_tool_use_id"].is_null()
                        && let Some(model) = msg["message"]["model"].as_str()
                        && let Some(tokens) = crate::usage::claude_input_tokens(&msg["message"]["usage"])
                    {
                        last_context_input = Some((model.to_owned(), tokens));
                    }
                    if let Some(blocks) = msg["message"]["content"].as_array() {
                        for block in blocks {
                            match block["type"].as_str().unwrap_or_default() {
                                "text" => {
                                    if !streamed_partial_for_msg
                                        && let Some(text) = block["text"].as_str()
                                        && !text.is_empty()
                                    {
                                        if !accumulated_text.is_empty() {
                                            accumulated_text.push('\n');
                                        }
                                        accumulated_text.push_str(text);
                                        let _ = events.send(ProviderEvent::TextDelta {
                                            text: text.to_owned(),
                                        });
                                    }
                                }
                                "tool_use" => {
                                    let name = block["name"].as_str().unwrap_or("tool");
                                    let id = block["id"].as_str().unwrap_or_default();
                                    let input = &block["input"];
                                    if name == "Bash"
                                        && let Some(command) = input["command"].as_str()
                                        && !id.is_empty()
                                    {
                                        bash_commands.insert(id.to_owned(), command.to_owned());
                                    }
                                    let summary = summarize_tool_use(name, input);
                                    let _ = events.send(ProviderEvent::ToolActivity { summary });
                                }
                                _ => {}
                            }
                        }
                    }
                    streamed_partial_for_msg = false;
                }
                "user" => {
                    if let Some(blocks) = msg["message"]["content"].as_array() {
                        for block in blocks {
                            if block["type"] == "tool_result"
                                && let Some(tool_id) = block["tool_use_id"].as_str()
                                && let Some(command) = bash_commands.remove(tool_id)
                            {
                                let output = extract_tool_result_text(&block["content"]);
                                let exit_code = if block["is_error"].as_bool() == Some(true) {
                                    Some(1)
                                } else {
                                    Some(0)
                                };
                                let _ = events.send(ProviderEvent::CommandCompleted {
                                    command,
                                    exit_code,
                                    output,
                                });
                            }
                        }
                    }
                }
                "control_request" => {
                    let request_id = msg["request_id"].as_str().unwrap_or_default();
                    let req_body = &msg["request"];
                    if !request_id.is_empty() && req_body["subtype"] == "can_use_tool" {
                        if cancel_requested {
                            stream
                                .send(&build_deny_response(request_id, "Turn cancelled"))
                                .await?;
                            continue;
                        }
                        match evaluate_can_use_tool(
                            request_id,
                            req_body,
                            &policy,
                            req.approval_policy,
                        ) {
                            ToolPermissionAction::AutoDeny(reason) => {
                                stream
                                    .send(&build_deny_response(request_id, &reason))
                                    .await?;
                            }
                            ToolPermissionAction::AutoAllow => {
                                stream
                                    .send(&build_allow_response(request_id, &req_body["input"]))
                                    .await?;
                            }
                            ToolPermissionAction::AskUser(pending, event) => {
                                pending_requests.insert(request_id.to_owned(), pending);
                                let _ = events.send(event);
                            }
                        }
                    }
                }
                "rate_limit_event" => {
                    crate::usage::report(&events, crate::usage::claude_limits(&msg["rate_limit_info"]));
                }
                "result" => {
                    let last_input = last_context_input.as_ref().map(|(model, tokens)| (model.as_str(), *tokens));
                    crate::usage::report(&events, crate::usage::claude_turn(&msg, last_input));
                    if !acknowledged
                        && let Some(sid) = msg["session_id"].as_str().filter(|s| !s.is_empty())
                    {
                        acknowledged = true;
                        let _ = events.send(ProviderEvent::Acknowledged {
                            native_conversation_id: encode_native_ref(sid, &reuse_key),
                            native_turn_id: req.attempt_id.clone(),
                            cwd: policy.cwd.clone(),
                        });
                    }
                    if cancel_requested {
                        return Ok(ProviderEvent::Cancelled);
                    }
                    let is_error = msg["is_error"].as_bool().unwrap_or(false)
                        || msg["subtype"].as_str() != Some("success");
                    if is_error {
                        let err_msg = msg["errors"]
                            .as_array()
                            .and_then(|arr| arr.first())
                            .and_then(Value::as_str)
                            .or_else(|| msg["result"].as_str())
                            .unwrap_or("Claude turn failed")
                            .to_owned();
                        return Ok(ProviderEvent::Failed { message: err_msg });
                    }
                    let final_text = msg["result"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .unwrap_or(accumulated_text);
                    return Ok(ProviderEvent::Completed { final_text });
                }
                _ => {}
            }
        }
    }
    .await;

    let stopped = shutdown_child(
        Some(stream.stdin),
        &mut child,
        pid,
        &AtomicBool::new(false),
        &alive,
        force,
    )
    .await;

    let final_event = if !stopped {
        ProviderEvent::StopUnconfirmed {
            process_pid: pid,
            message: "Claude process group did not stop cleanly".to_owned(),
        }
    } else {
        match outcome {
            Ok(ev) => ev,
            Err(err) => ProviderEvent::Failed {
                message: format!("{err:#}"),
            },
        }
    };
    let _ = events.send(final_event);
}

fn summarize_tool_use(name: &str, input: &Value) -> String {
    let detail = input["description"]
        .as_str()
        .or_else(|| input["command"].as_str())
        .or_else(|| input["file_path"].as_str())
        .or_else(|| input["pattern"].as_str())
        .unwrap_or_default();
    if detail.is_empty() {
        name.to_owned()
    } else {
        let short: String = detail.chars().take(120).collect();
        format!("{name}: {short}")
    }
}

fn extract_tool_result_text(content: &Value) -> String {
    if let Some(s) = content.as_str() {
        return s.chars().take(4000).collect();
    }
    if let Some(arr) = content.as_array() {
        let joined: String = arr
            .iter()
            .filter_map(|item| item["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        return joined.chars().take(4000).collect();
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn containment_blocks_direct_and_symlink_sibling_and_git_writes() {
        let root = ScratchTempDir::create(None, None).expect("scratch");
        let api = root.path().join("api");
        let web = root.path().join("web");
        std::fs::create_dir_all(api.join(".git")).unwrap();
        std::fs::create_dir_all(&web).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&web, api.join("escape_link")).unwrap();

        let canonical_api = canonical_or_normalized(&api);
        let policy = ContainmentPolicy {
            read_only: false,
            full_host_access: false,
            cwd: canonical_api.clone(),
            writable_roots: vec![canonical_api.clone()],
        };

        // Allowed write inside api
        assert!(policy.check_write_path("hello.txt").is_ok());
        assert!(
            policy
                .check_write_path(&api.join("nested/file.rs").to_string_lossy())
                .is_ok()
        );

        // Direct sibling write blocked
        assert!(policy.check_write_path("../web/sentinel.txt").is_err());
        assert!(
            policy
                .check_write_path(&web.join("sentinel.txt").to_string_lossy())
                .is_err()
        );

        // Symlink sibling write blocked
        #[cfg(unix)]
        assert!(policy.check_write_path("escape_link/sentinel.txt").is_err());

        // .git metadata write blocked
        assert!(policy.check_write_path(".git/config").is_err());

        // Read-only mode blocks even local writes
        let ro_policy = ContainmentPolicy {
            read_only: true,
            full_host_access: false,
            cwd: canonical_api,
            writable_roots: Vec::new(),
        };
        assert!(ro_policy.check_write_path("hello.txt").is_err());
    }

    #[test]
    fn parse_model_catalog_reads_wire_fixture_models() {
        let fixture_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../host/tests/fixtures/providers/claude.jsonl");
        let raw = std::fs::read_to_string(&fixture_path).expect("read claude.jsonl");
        let init_line = raw
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .find(|entry| entry["message"]["type"] == "control_response")
            .expect("control_response in fixture");
        let models = parse_model_catalog(&init_line["message"]["response"]["response"])
            .expect("parse models");
        assert!(models.len() >= 5);
        assert!(models.iter().any(|m| m.slug == "default" && m.is_default));
        assert!(
            models
                .iter()
                .any(|m| !m.supported_efforts.is_empty() && m.default_effort == "medium")
        );
    }

    #[test]
    fn build_claude_settings_denies_siblings_and_disables_unsandboxed_retry() {
        let settings = build_claude_settings(
            false,
            &[PathBuf::from("/tmp/ws/api")],
            Path::new("/tmp/scratch"),
            &[PathBuf::from("/tmp/ws/web")],
        );
        assert_eq!(settings["sandbox"]["enabled"], true);
        assert_eq!(settings["sandbox"]["allowUnsandboxedCommands"], false);
        let deny_write = settings["sandbox"]["filesystem"]["denyWrite"]
            .as_array()
            .unwrap();
        assert!(deny_write.iter().any(|v| v == "/tmp/ws/web/**"));
        assert!(deny_write.iter().any(|v| v == "**/.git/**"));
    }

    #[test]
    fn ask_user_question_builds_updated_input_with_answers() {
        let req_body = json!({
            "subtype": "can_use_tool",
            "tool_name": "AskUserQuestion",
            "input": {
                "questions": [{
                    "question": "Pick a color",
                    "header": "Color",
                    "options": [
                        {"label": "Indigo", "description": "Deep blue"},
                        {"label": "Amber", "description": "Warm gold"}
                    ]
                }]
            }
        });
        let policy = ContainmentPolicy {
            read_only: true,
            full_host_access: false,
            cwd: PathBuf::from("/tmp"),
            writable_roots: Vec::new(),
        };
        let ToolPermissionAction::AskUser(pending, event) =
            evaluate_can_use_tool("req-q1", &req_body, &policy, ApprovalPolicy::OnRequest)
        else {
            panic!("expected AskUser");
        };
        match event {
            ProviderEvent::RuntimeRequest {
                native_request_id,
                kind,
                title,
                options,
                ..
            } => {
                assert_eq!(native_request_id, "req-q1");
                assert_eq!(kind, RuntimeRequestKind::Question);
                assert_eq!(title, "Pick a color");
                assert_eq!(options, vec!["Indigo", "Amber"]);
            }
            other => panic!("unexpected event: {other:?}"),
        }
        let resp = pending.build_response("answer", r#""Indigo""#);
        assert_eq!(resp["response"]["response"]["behavior"], "allow");
        assert_eq!(
            resp["response"]["response"]["updatedInput"]["answers"]["Pick a color"],
            "Indigo"
        );
    }

    #[test]
    fn native_ref_resume_requires_matching_reuse_key() {
        let encoded = encode_native_ref("sess-123", "key-a");
        assert_eq!(
            parse_resumable_session_id(&encoded, "key-a").as_deref(),
            Some("sess-123")
        );
        assert_eq!(parse_resumable_session_id(&encoded, "key-b"), None);
    }

    #[test]
    fn claude_discovery_review_and_bash_escalation_containment() {
        let root = ScratchTempDir::create(None, None).expect("scratch");
        let canonical_api = root.path().join("repos/api");
        let snapshot_api = root.path().join("reviews/rev-1/api");
        let scratch = root.path().join("scratch");
        std::fs::create_dir_all(canonical_api.join(".git")).unwrap();
        std::fs::create_dir_all(snapshot_api.join(".git")).unwrap();
        std::fs::create_dir_all(&scratch).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&canonical_api, snapshot_api.join("canonical_link")).unwrap();

        let canon_snap = canonical_or_normalized(&snapshot_api);
        let canon_scratch = canonical_or_normalized(&scratch);
        let canon_api = canonical_or_normalized(&canonical_api);

        // 1. Discovery (read-only) settings only allow scratch write and deny edit tools.
        let ro_settings = build_claude_settings(true, &[], &canon_scratch, &[canon_api.clone()]);
        assert_eq!(
            ro_settings["sandbox"]["filesystem"]["allowWrite"],
            json!([canon_scratch.to_string_lossy()])
        );
        let ro_deny = ro_settings["permissions"]["deny"].as_array().unwrap();
        assert!(ro_deny.iter().any(|v| v == "Edit"));
        assert!(ro_deny.iter().any(|v| v == "Write"));
        assert!(ro_deny.iter().any(|v| v == "NotebookEdit"));

        // 2. Review snapshot policy allows snapshot + scratch, blocks canonical direct/symlink + .git.
        let rev_policy = ContainmentPolicy {
            read_only: false,
            full_host_access: false,
            cwd: canon_snap.clone(),
            writable_roots: vec![canon_snap.clone(), canon_scratch.clone()],
        };
        assert!(rev_policy.check_write_path("review_note.md").is_ok());
        assert!(
            rev_policy
                .check_write_path(&canon_scratch.join("tmp.txt").to_string_lossy())
                .is_ok()
        );
        assert!(
            rev_policy
                .check_write_path(&canon_api.join("direct.txt").to_string_lossy())
                .is_err()
        );
        #[cfg(unix)]
        assert!(
            rev_policy
                .check_write_path("canonical_link/symlink.txt")
                .is_err()
        );
        assert!(rev_policy.check_write_path(".git/HEAD").is_err());

        // 3. Bash requesting dangerouslyDisableSandbox or out-of-scope blocked_path is auto-denied.
        let unsandboxed = evaluate_can_use_tool(
            "req-bash-1",
            &json!({
                "subtype": "can_use_tool",
                "tool_name": "Bash",
                "input": {"command": "echo hi", "dangerouslyDisableSandbox": true}
            }),
            &rev_policy,
            ApprovalPolicy::OnRequest,
        );
        assert!(matches!(unsandboxed, ToolPermissionAction::AutoDeny(_)));

        let blocked_sibling = evaluate_can_use_tool(
            "req-bash-2",
            &json!({
                "subtype": "can_use_tool",
                "tool_name": "Bash",
                "blocked_path": canon_api.join("escape.txt").to_string_lossy(),
                "input": {"command": "echo bad > escape.txt"}
            }),
            &rev_policy,
            ApprovalPolicy::OnRequest,
        );
        assert!(matches!(blocked_sibling, ToolPermissionAction::AutoDeny(_)));
    }
}
