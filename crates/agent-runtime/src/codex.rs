use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::mpsc;

#[cfg(test)]
use crate::process::is_reap_confirmed;
use crate::process::{
    is_process_alive, is_process_group_alive, process_start_time_ms, shutdown_child,
    terminate_process_group, terminate_remaining_process_group,
};
use crate::{
    ApprovalPolicy, DispatchTurnRequest, McpServerSpec, ProfileAccountConfig, ProviderAdapter,
    ProviderDriver, ProviderEffortOption, ProviderEvent, ProviderModelInfo, ProviderTurnHandle,
    RuntimeRequestKind, SandboxMode, ScrubbedEnv, canonical_or_normalized,
};

const DEFAULT_STARTUP_TIMEOUT: Duration = Duration::from_secs(25);
const DEFAULT_CANCEL_GRACE: Duration = Duration::from_secs(5);
const STDERR_DRAIN_TIMEOUT: Duration = Duration::from_millis(250);
const MAX_STDERR_BYTES: usize = 8 * 1024;
const MAX_MODEL_LIST_PAGES: usize = 10;

#[derive(Debug, Clone)]
pub struct CodexAdapter {
    codex_bin: PathBuf,
    startup_timeout: Duration,
    cancel_grace: Duration,
}

impl Default for CodexAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl CodexAdapter {
    pub fn new() -> Self {
        let bin = resolve_codex_binary();
        Self {
            codex_bin: bin,
            startup_timeout: DEFAULT_STARTUP_TIMEOUT,
            cancel_grace: DEFAULT_CANCEL_GRACE,
        }
    }

    pub fn with_binary(codex_bin: impl Into<PathBuf>) -> Self {
        Self {
            codex_bin: codex_bin.into(),
            startup_timeout: DEFAULT_STARTUP_TIMEOUT,
            cancel_grace: DEFAULT_CANCEL_GRACE,
        }
    }

    pub fn with_timeouts(mut self, startup_timeout: Duration, cancel_grace: Duration) -> Self {
        self.startup_timeout = startup_timeout;
        self.cancel_grace = cancel_grace;
        self
    }

    pub fn binary(&self) -> &Path {
        &self.codex_bin
    }

    /// Queries `codex app-server --stdio` via `model/list` using the profile's scrubbed account
    /// environment so each profile discovers the exact live models and reasoning efforts served
    /// for its Codex account.
    pub async fn list_models(
        &self,
        account: &ProfileAccountConfig,
    ) -> Result<Vec<ProviderModelInfo>> {
        let extra_env = BTreeMap::new();
        let scrubbed_env = ScrubbedEnv::build(account, None, &extra_env);

        let mut cmd = Command::new(&self.codex_bin);
        cmd.arg("app-server").arg("--stdio");
        if account.uses_isolated_codex_home() {
            cmd.arg("-c").arg("cli_auth_credentials_store=\"file\"");
        }
        scrubbed_env.apply_to_tokio_command(&mut cmd);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    let _ = libc::setpgid(0, 0);
                }
                Ok(())
            });
        }

        let mut child = cmd.spawn().with_context(|| {
            format!(
                "spawn Codex app-server '{}' for model/list",
                self.codex_bin.display()
            )
        })?;
        let pid = child.id().unwrap_or(0);
        let stdin = child.stdin.take().context("take codex stdin")?;
        let stdout = child.stdout.take().context("take codex stdout")?;
        let stderr = child.stderr.take().context("take codex stderr")?;

        let stderr_buf = Arc::new(Mutex::new(Vec::<u8>::new()));
        let stderr_handle = tokio::spawn(collect_stderr(stderr, Arc::clone(&stderr_buf)));
        let leader_reaped = AtomicBool::new(pid == 0);
        let group_alive = AtomicBool::new(pid != 0);
        let force_killed = AtomicBool::new(false);
        let mut cancel_requested = false;
        let (_control_tx, mut control_rx) = mpsc::unbounded_channel();
        let mut rpc = CodexRpcIo::new(stdin, stdout);

        let query_res = query_codex_models(
            &mut rpc,
            &mut control_rx,
            &mut cancel_requested,
            &force_killed,
            self.startup_timeout,
        )
        .await;

        let _ = shutdown_child(
            rpc.take_stdin(),
            &mut child,
            pid,
            &leader_reaped,
            &group_alive,
            false,
        )
        .await;
        let stderr_tail = drain_stderr_bounded(stderr_handle, &stderr_buf).await;

        query_res.map_err(|err| anyhow!(append_stderr_context(format!("{err:#}"), &stderr_tail)))
    }

    pub async fn probe_availability(
        &self,
        account: &ProfileAccountConfig,
    ) -> crate::ProviderAvailabilityReport {
        use crate::{ProviderAvailabilityReport, ProviderAvailabilityState};
        let binary = self.binary();
        if !is_executable_file(&binary) {
            return ProviderAvailabilityReport {
                state: ProviderAvailabilityState::MissingBinary,
                detail: format!("Codex CLI was not found at '{}'.", binary.display()),
            };
        }
        let codex_home = account
            .home_dir
            .clone()
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".codex")));
        let auth_path = codex_home.map(|dir| dir.join("auth.json"));
        let authenticated = auth_path
            .as_deref()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .is_some_and(|json| {
                let has_key = json
                    .get("OPENAI_API_KEY")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty());
                let has_tokens = json
                    .get("tokens")
                    .and_then(Value::as_object)
                    .is_some_and(|obj| !obj.is_empty());
                has_key || has_tokens
            });
        if authenticated {
            ProviderAvailabilityReport {
                state: ProviderAvailabilityState::Authenticated,
                detail: String::new(),
            }
        } else {
            ProviderAvailabilityReport {
                state: ProviderAvailabilityState::SignedOut,
                detail: "Codex account is signed out for this profile.".to_owned(),
            }
        }
    }
}

fn resolve_codex_binary() -> PathBuf {
    resolve_codex_binary_in(
        std::env::var_os("DEVCROFT_NEXT_CODEX_BIN"),
        std::env::var_os("PATH"),
        std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from),
    )
}

fn resolve_codex_binary_in(
    explicit: Option<std::ffi::OsString>,
    path_env: Option<std::ffi::OsString>,
    home: Option<PathBuf>,
) -> PathBuf {
    if let Some(explicit) = explicit.filter(|v| !v.is_empty()) {
        return PathBuf::from(explicit);
    }
    let mut dirs: Vec<PathBuf> = path_env
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    if let Some(home) = home {
        dirs.push(home.join(".local/share/mise/shims"));
        dirs.push(home.join(".local/bin"));
        dirs.push(home.join(".cargo/bin"));
        dirs.push(home.join(".bun/bin"));
        dirs.push(home.join(".npm-global/bin"));
    }
    dirs.push(PathBuf::from("/opt/homebrew/bin"));
    dirs.push(PathBuf::from("/usr/local/bin"));
    for dir in dirs {
        let candidate = dir.join("codex");
        if is_executable_file(&candidate) {
            return candidate;
        }
    }
    PathBuf::from("codex")
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            return false;
        }
        match CString::new(path.as_os_str().as_bytes()) {
            Ok(cpath) => unsafe { libc::access(cpath.as_ptr(), libc::X_OK) == 0 },
            Err(_) => false,
        }
    }
    #[cfg(not(unix))]
    {
        true
    }
}

async fn query_codex_models(
    rpc: &mut CodexRpcIo,
    control_rx: &mut mpsc::UnboundedReceiver<CodexControl>,
    cancel_requested: &mut bool,
    force_killed: &AtomicBool,
    timeout: Duration,
) -> Result<Vec<ProviderModelInfo>> {
    let init_id = rpc
        .send_request(
            "initialize",
            json!({
                "clientInfo": {
                    "name": "devcroft-next-host",
                    "version": env!("CARGO_PKG_VERSION"),
                },
                "capabilities": {
                    "experimentalApi": true,
                }
            }),
        )
        .await?;
    match rpc
        .wait_response(init_id, timeout, control_rx, cancel_requested, force_killed)
        .await?
    {
        Ok(_) => {}
        Err(err) => bail!("Codex initialize failed: {err}"),
    }
    rpc.send_notification("initialized", json!({})).await?;

    let mut models = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..MAX_MODEL_LIST_PAGES {
        let params = match &cursor {
            Some(c) => json!({ "cursor": c }),
            None => json!({}),
        };
        let req_id = rpc.send_request("model/list", params).await?;
        let result = match rpc
            .wait_response(req_id, timeout, control_rx, cancel_requested, force_killed)
            .await?
        {
            Ok(v) => v,
            Err(err) => bail!("Codex model/list failed: {err}"),
        };
        let (page_models, next_cursor) = parse_codex_model_list_page(&result);
        for model in page_models {
            if !models
                .iter()
                .any(|existing: &ProviderModelInfo| existing.slug == model.slug)
            {
                models.push(model);
            }
        }
        match next_cursor {
            Some(next) if !next.is_empty() && cursor.as_deref() != Some(next.as_str()) => {
                cursor = Some(next);
            }
            _ => break,
        }
    }
    Ok(models)
}

pub(crate) fn parse_codex_model_list_page(
    result: &Value,
) -> (Vec<ProviderModelInfo>, Option<String>) {
    let mut out = Vec::new();
    if let Some(items) = result.get("data").and_then(Value::as_array) {
        for item in items {
            if item.get("hidden").and_then(Value::as_bool).unwrap_or(false) {
                continue;
            }
            let slug = item
                .get("model")
                .and_then(Value::as_str)
                .or_else(|| item.get("id").and_then(Value::as_str))
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let Some(slug) = slug else {
                continue;
            };
            let display_name = item
                .get("displayName")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(slug)
                .to_owned();
            let description = item
                .get("description")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("")
                .to_owned();
            let is_default = item
                .get("isDefault")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let default_effort = item
                .get("defaultReasoningEffort")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("")
                .to_owned();
            let supported_efforts = item
                .get("supportedReasoningEfforts")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|entry| {
                            let val = entry
                                .get("reasoningEffort")
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())?;
                            let desc = entry
                                .get("description")
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .unwrap_or("");
                            Some(ProviderEffortOption {
                                value: val.to_owned(),
                                description: desc.to_owned(),
                            })
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            out.push(ProviderModelInfo {
                slug: slug.to_owned(),
                display_name,
                description,
                is_default,
                default_effort,
                supported_efforts,
            });
        }
    }
    let next_cursor = result
        .get("nextCursor")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    (out, next_cursor)
}

enum CodexControl {
    Cancel,
    ForceKill,
    AnswerRequest {
        native_request_id: String,
        decision: String,
        answer_json: String,
    },
}

struct CodexTurnHandle {
    pid: u32,
    process_start_ms: Option<i64>,
    leader_reaped: Arc<AtomicBool>,
    group_alive: Arc<AtomicBool>,
    control_tx: mpsc::UnboundedSender<CodexControl>,
    force_killed: Arc<AtomicBool>,
}

impl ProviderTurnHandle for CodexTurnHandle {
    fn cancel(&self) -> Result<()> {
        let _ = self.control_tx.send(CodexControl::Cancel);
        Ok(())
    }

    fn force_kill(&self) -> Result<()> {
        self.force_killed.store(true, Ordering::Release);
        let _ = self.control_tx.send(CodexControl::ForceKill);
        if self.pid != 0 && self.group_alive.load(Ordering::Acquire) {
            if !self.leader_reaped.load(Ordering::Acquire) {
                if is_process_alive(self.pid, self.process_start_ms)
                    || is_process_group_alive(self.pid)
                {
                    let _ = terminate_process_group(self.pid, Duration::from_millis(500));
                }
            } else if is_process_group_alive(self.pid) {
                let _ = terminate_remaining_process_group(self.pid, Duration::from_millis(500));
            }
        }
        Ok(())
    }

    fn answer_request(
        &self,
        native_request_id: &str,
        decision: &str,
        answer_json: &str,
    ) -> Result<()> {
        self.control_tx
            .send(CodexControl::AnswerRequest {
                native_request_id: native_request_id.to_owned(),
                decision: decision.to_owned(),
                answer_json: answer_json.to_owned(),
            })
            .map_err(|_| anyhow!("codex turn loop is no longer running"))?;
        Ok(())
    }

    fn process_pid(&self) -> Option<u32> {
        (self.pid != 0 && self.group_alive.load(Ordering::Acquire)).then_some(self.pid)
    }
}

impl ProviderAdapter for CodexAdapter {
    fn driver(&self) -> ProviderDriver {
        ProviderDriver::Codex
    }

    fn dispatch_turn(
        &self,
        req: DispatchTurnRequest,
        events: mpsc::UnboundedSender<ProviderEvent>,
    ) -> Result<Box<dyn ProviderTurnHandle>> {
        req.validate_sandbox_policy()?;
        let effective_cwd = canonical_or_normalized(&req.cwd);
        let effective_temp_dir = req.temp_dir.as_deref().map(canonical_or_normalized);
        let scrubbed_env = ScrubbedEnv::build(
            &req.account,
            effective_temp_dir.as_deref(),
            &req.launch_context.env_vars,
        );

        let mut cmd = Command::new(&self.codex_bin);
        cmd.arg("app-server").arg("--stdio");
        if req.account.uses_isolated_codex_home() {
            cmd.arg("-c").arg("cli_auth_credentials_store=\"file\"");
        }
        cmd.current_dir(&effective_cwd);
        scrubbed_env.apply_to_tokio_command(&mut cmd);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        // Place `codex app-server` in its own process group/session so force-kill reaps both
        // Codex and any child shell commands it spawned without affecting the host daemon.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    let _ = libc::setpgid(0, 0);
                }
                Ok(())
            });
        }

        let mut child = cmd.spawn().with_context(|| {
            format!(
                "spawn Codex app-server '{}' in {}",
                self.codex_bin.display(),
                effective_cwd.display()
            )
        })?;
        let pid = child.id().unwrap_or(0);
        let os_start_ms = if pid != 0 {
            process_start_time_ms(pid)
        } else {
            None
        };
        let start_ms = os_start_ms.unwrap_or_else(now_ms);
        let _ = events.send(ProviderEvent::ProcessStarted {
            process_pid: pid,
            process_start_ms: start_ms,
        });

        let stdin = child.stdin.take().context("take codex stdin")?;
        let stdout = child.stdout.take().context("take codex stdout")?;
        let stderr = child.stderr.take().context("take codex stderr")?;

        let stderr_buf = Arc::new(Mutex::new(Vec::<u8>::new()));
        let stderr_handle = tokio::spawn(collect_stderr(stderr, Arc::clone(&stderr_buf)));
        let (control_tx, control_rx) = mpsc::unbounded_channel();
        let force_killed = Arc::new(AtomicBool::new(false));
        let task_force_killed = Arc::clone(&force_killed);
        let leader_reaped = Arc::new(AtomicBool::new(pid == 0));
        let task_leader_reaped = Arc::clone(&leader_reaped);
        let group_alive = Arc::new(AtomicBool::new(pid != 0));
        let task_group_alive = Arc::clone(&group_alive);
        let startup_timeout = self.startup_timeout;
        let cancel_grace = self.cancel_grace;

        tokio::spawn(async move {
            run_codex_turn(
                req,
                effective_cwd,
                effective_temp_dir,
                child,
                pid,
                task_leader_reaped,
                task_group_alive,
                stdin,
                stdout,
                stderr_handle,
                stderr_buf,
                control_rx,
                task_force_killed,
                events,
                startup_timeout,
                cancel_grace,
            )
            .await;
        });

        Ok(Box::new(CodexTurnHandle {
            pid,
            process_start_ms: os_start_ms,
            leader_reaped,
            group_alive,
            control_tx,
            force_killed,
        }))
    }
}

struct PendingCodexRequest {
    raw_id: Value,
    method: String,
    params: Value,
}

struct CodexRpcIo {
    stdin: Option<ChildStdin>,
    lines: tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    next_id: i64,
    buffered_messages: VecDeque<Value>,
}

impl CodexRpcIo {
    fn new(stdin: ChildStdin, stdout: tokio::process::ChildStdout) -> Self {
        Self {
            stdin: Some(stdin),
            lines: BufReader::new(stdout).lines(),
            next_id: 1,
            buffered_messages: VecDeque::new(),
        }
    }

    async fn send_value(&mut self, value: &Value) -> Result<()> {
        let Some(stdin) = self.stdin.as_mut() else {
            bail!("codex stdin is already closed");
        };
        let mut line = serde_json::to_string(value)?;
        line.push('\n');
        stdin.write_all(line.as_bytes()).await?;
        stdin.flush().await?;
        Ok(())
    }

    async fn send_request(&mut self, method: &str, params: Value) -> Result<i64> {
        let id = self.next_id;
        self.next_id += 1;
        self.send_value(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }))
        .await?;
        Ok(id)
    }

    async fn send_notification(&mut self, method: &str, params: Value) -> Result<()> {
        self.send_value(&json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        }))
        .await
    }

    async fn next_raw_message(&mut self) -> Result<Option<Value>> {
        loop {
            match self.lines.next_line().await? {
                Some(line) => {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let parsed: Value = serde_json::from_str(trimmed)
                        .with_context(|| format!("parse Codex JSON-RPC line: {trimmed}"))?;
                    return Ok(Some(parsed));
                }
                None => return Ok(None),
            }
        }
    }

    /// Reads until the JSON-RPC response matching `target_id` arrives, buffering any unrelated
    /// notifications/requests so the main turn loop processes them in order.
    async fn wait_response(
        &mut self,
        target_id: i64,
        timeout: Duration,
        control_rx: &mut mpsc::UnboundedReceiver<CodexControl>,
        cancel_requested: &mut bool,
        force_killed: &AtomicBool,
    ) -> Result<std::result::Result<Value, Value>> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if *cancel_requested || force_killed.load(Ordering::Acquire) {
                bail!("cancelled while awaiting Codex response id {target_id}");
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                bail!("timed out waiting for Codex response id {target_id}");
            }
            tokio::select! {
                _ = tokio::time::sleep(remaining) => {
                    bail!("timed out waiting for Codex response id {target_id}");
                }
                ctrl = control_rx.recv() => {
                    match ctrl {
                        Some(CodexControl::Cancel | CodexControl::ForceKill) => {
                            *cancel_requested = true;
                            bail!("cancelled while awaiting Codex response id {target_id}");
                        }
                        Some(CodexControl::AnswerRequest { .. }) | None => {}
                    }
                }
                msg = self.next_raw_message() => {
                    let Some(msg) = msg? else {
                        bail!("codex app-server closed stdout before responding to request id {target_id}");
                    };
                    let is_response = msg.get("id").and_then(Value::as_i64) == Some(target_id)
                        && (msg.get("result").is_some() || msg.get("error").is_some());
                    if is_response {
                        if let Some(err) = msg.get("error") {
                            return Ok(Err(err.clone()));
                        }
                        return Ok(Ok(msg.get("result").cloned().unwrap_or(Value::Null)));
                    }
                    self.buffered_messages.push_back(msg);
                }
            }
        }
    }

    async fn next_event_message(&mut self) -> Result<Option<Value>> {
        if let Some(buffered) = self.buffered_messages.pop_front() {
            return Ok(Some(buffered));
        }
        self.next_raw_message().await
    }

    fn take_stdin(&mut self) -> Option<ChildStdin> {
        self.stdin.take()
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_codex_turn(
    req: DispatchTurnRequest,
    effective_cwd: PathBuf,
    effective_temp_dir: Option<PathBuf>,
    mut child: Child,
    pid: u32,
    leader_reaped: Arc<AtomicBool>,
    group_alive: Arc<AtomicBool>,
    stdin: ChildStdin,
    stdout: tokio::process::ChildStdout,
    stderr_handle: tokio::task::JoinHandle<()>,
    stderr_buf: Arc<Mutex<Vec<u8>>>,
    mut control_rx: mpsc::UnboundedReceiver<CodexControl>,
    force_killed: Arc<AtomicBool>,
    events: mpsc::UnboundedSender<ProviderEvent>,
    startup_timeout: Duration,
    cancel_grace: Duration,
) {
    let mut rpc = CodexRpcIo::new(stdin, stdout);
    let mut cancel_requested = false;
    let reuse_key = codex_reuse_key(&req, &effective_cwd, effective_temp_dir.as_deref());

    let setup_result = setup_codex_turn(
        &req,
        &effective_cwd,
        effective_temp_dir.as_deref(),
        &reuse_key,
        &mut rpc,
        &mut control_rx,
        &mut cancel_requested,
        &force_killed,
        &events,
        startup_timeout,
    )
    .await;

    let (thread_id, turn_id, limits_request) = match setup_result {
        Ok(ids) => ids,
        Err(err) => {
            let stop_confirmed = shutdown_child(
                rpc.take_stdin(),
                &mut child,
                pid,
                &leader_reaped,
                &group_alive,
                true,
            )
            .await;
            let stderr_tail = drain_stderr_bounded(stderr_handle, &stderr_buf).await;
            if !stop_confirmed {
                let message = append_stderr_context(
                    format!(
                        "Codex setup failed ({err:#}) and process group {pid} could not be confirmed stopped"
                    ),
                    &stderr_tail,
                );
                let _ = events.send(ProviderEvent::StopUnconfirmed {
                    process_pid: pid,
                    message,
                });
            } else if cancel_requested || force_killed.load(Ordering::Acquire) {
                let _ = events.send(ProviderEvent::Cancelled);
            } else {
                let message = append_stderr_context(format!("{err:#}"), &stderr_tail);
                let _ = events.send(ProviderEvent::Failed { message });
            }
            return;
        }
    };

    let _ = events.send(ProviderEvent::Acknowledged {
        native_conversation_id: json!({ "id": thread_id, "reuse_key": reuse_key }).to_string(),
        native_turn_id: turn_id.clone(),
        cwd: effective_cwd.clone(),
    });

    let mut pending_requests: HashMap<String, PendingCodexRequest> = HashMap::new();
    let mut turn_usage = crate::usage::CodexTurnUsage::default();
    let mut streamed_text = String::new();
    let mut final_answer_text: Option<String> = None;
    let mut last_agent_text: Option<String> = None;
    let mut last_error: Option<String> = None;
    let mut cancel_deadline: Option<tokio::time::Instant> = None;

    let outcome = loop {
        if force_killed.load(Ordering::Acquire) {
            break TurnOutcome::Cancelled { force: true };
        }

        let grace_sleep = async {
            match cancel_deadline {
                Some(deadline) => tokio::time::sleep_until(deadline).await,
                None => std::future::pending::<()>().await,
            }
        };

        tokio::select! {
            _ = grace_sleep => {
                break TurnOutcome::Cancelled { force: true };
            }
            ctrl = control_rx.recv() => {
                match ctrl {
                    Some(CodexControl::Cancel) => {
                        if !cancel_requested {
                            cancel_requested = true;
                            cancel_deadline = Some(tokio::time::Instant::now() + cancel_grace);
                            let _ = rpc.send_request(
                                "turn/interrupt",
                                json!({ "threadId": thread_id, "turnId": turn_id }),
                            ).await;
                        }
                    }
                    Some(CodexControl::ForceKill) => {
                        break TurnOutcome::Cancelled { force: true };
                    }
                    Some(CodexControl::AnswerRequest { native_request_id, decision, answer_json }) => {
                        if let Some(pending) = pending_requests.remove(&native_request_id) {
                            let response = build_server_request_response(
                                &pending,
                                &decision,
                                &answer_json,
                            );
                            if let Err(err) = rpc.send_value(&response).await {
                                break TurnOutcome::Failed(format!(
                                    "failed sending Codex approval response: {err:#}"
                                ));
                            }
                        }
                    }
                    None => {
                        // Turn handle was dropped; allow running turn to complete naturally.
                    }
                }
            }
            msg = rpc.next_event_message() => {
                let msg = match msg {
                    Ok(Some(msg)) => msg,
                    Ok(None) => {
                        if cancel_requested || force_killed.load(Ordering::Acquire) {
                            break TurnOutcome::Cancelled { force: false };
                        }
                        let msg = last_error.clone().unwrap_or_else(|| {
                            "codex app-server exited before turn/completed".to_owned()
                        });
                        break TurnOutcome::Failed(msg);
                    }
                    Err(err) => {
                        break TurnOutcome::Failed(format!("{err:#}"));
                    }
                };

                // Server-initiated request (has both `id` and `method`): permission or question.
                if let (Some(raw_id), Some(method)) = (
                    msg.get("id").cloned(),
                    msg.get("method").and_then(Value::as_str),
                ) {
                    let params = msg.get("params").cloned().unwrap_or(Value::Null);
                    if codex_request_violates_boundary(
                        &req.sandbox,
                        &effective_cwd,
                        method,
                        &params,
                    ) {
                        let pending = PendingCodexRequest {
                            raw_id: raw_id.clone(),
                            method: method.to_owned(),
                            params,
                        };
                        let decline = build_server_request_response(&pending, "decline", "{}");
                        let _ = rpc
                            .send_value(&json!({
                                "jsonrpc": "2.0",
                                "id": raw_id,
                                "result": decline,
                            }))
                            .await;
                        continue;
                    }
                    if let Some(event) = translate_server_request(&raw_id, method, &params) {
                        let req_id_str = json_id_to_string(&raw_id);
                        pending_requests.insert(
                            req_id_str,
                            PendingCodexRequest {
                                raw_id,
                                method: method.to_owned(),
                                params,
                            },
                        );
                        let _ = events.send(event);
                    } else {
                        // Unsupported server request method — reply with JSON-RPC method-not-found
                        // so the Codex server never hangs waiting for an answer.
                        let _ = rpc.send_value(&json!({
                            "jsonrpc": "2.0",
                            "id": raw_id,
                            "error": {
                                "code": -32601,
                                "message": format!("unsupported client server-request method '{method}'")
                            }
                        })).await;
                    }
                    continue;
                }

                if limits_request.is_some() && msg["id"].as_i64() == limits_request {
                    let result = &msg["result"];
                    let limits = result["rateLimitsByLimitId"].get("codex")
                        .unwrap_or(&result["rateLimits"]);
                    crate::usage::report(&events, crate::usage::codex_limits(limits));
                    continue;
                }

                // Server notification (has `method`, no `id`).
                let Some(method) = msg.get("method").and_then(Value::as_str) else {
                    continue;
                };
                let params = msg.get("params").unwrap_or(&Value::Null);
                match method {
                    "account/updated" => {
                        crate::usage::report(&events, crate::usage::codex_plan(params));
                    }
                    "account/rateLimits/updated" => {
                        crate::usage::report(&events, crate::usage::codex_limits(&params["rateLimits"]));
                    }
                    "thread/tokenUsage/updated"
                        if params["threadId"].as_str() == Some(&thread_id)
                            && params["turnId"].as_str() == Some(&turn_id) =>
                    {
                        if let Some(context) = turn_usage.observe(&params["tokenUsage"]) {
                            crate::usage::report(&events, crate::usage::ProviderUsage {
                                context: Some(context),
                                ..Default::default()
                            });
                        }
                    }
                    "item/agentMessage/delta" => {
                        if let Some(delta) = params.get("delta").and_then(Value::as_str)
                            && !delta.is_empty()
                        {
                            streamed_text.push_str(delta);
                            let _ = events.send(ProviderEvent::TextDelta {
                                text: delta.to_owned(),
                            });
                        }
                    }
                    "item/started" => {
                        if let Some(summary) = summarize_item_started(params.get("item")) {
                            let _ = events.send(ProviderEvent::ToolActivity { summary });
                        }
                    }
                    "item/completed" => {
                        if let Some(item) = params.get("item") {
                            if item.get("type").and_then(Value::as_str) == Some("agentMessage")
                                && let Some(text) = item.get("text").and_then(Value::as_str)
                            {
                                let owned = text.to_owned();
                                if item.get("phase").and_then(Value::as_str) == Some("final_answer")
                                {
                                    final_answer_text = Some(owned.clone());
                                }
                                last_agent_text = Some(owned);
                            } else {
                                if item.get("type").and_then(Value::as_str)
                                    == Some("commandExecution")
                                {
                                    let command = item
                                        .get("command")
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .to_owned();
                                    let exit_code = item.get("exitCode").and_then(Value::as_i64);
                                    let output = item
                                        .get("aggregatedOutput")
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .to_owned();
                                    let _ = events.send(ProviderEvent::CommandCompleted {
                                        command,
                                        exit_code,
                                        output,
                                    });
                                }
                                if let Some(summary) = summarize_item_completed(Some(item)) {
                                    let _ = events.send(ProviderEvent::ToolActivity { summary });
                                }
                            }
                        }
                    }
                    "error" => {
                        let will_retry = params
                            .get("willRetry")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        if !will_retry {
                            let message = params
                                .get("error")
                                .and_then(|e| e.get("message"))
                                .and_then(Value::as_str)
                                .or_else(|| params.get("message").and_then(Value::as_str))
                                .unwrap_or("Codex reported an error")
                                .to_owned();
                            last_error = Some(message);
                        }
                    }
                    "turn/completed" => {
                        let turn = params.get("turn").unwrap_or(&Value::Null);
                        if turn["id"].as_str().is_some_and(|id| id != turn_id) {
                            continue;
                        }
                        let status = turn
                            .get("status")
                            .and_then(Value::as_str)
                            .unwrap_or("completed");
                        match status {
                            "completed" => {
                                let final_text = final_answer_text
                                    .clone()
                                    .or_else(|| extract_turn_final_text(turn))
                                    .or_else(|| last_agent_text.clone())
                                    .unwrap_or_else(|| streamed_text.clone());
                                break TurnOutcome::Completed(final_text);
                            }
                            "interrupted" | "cancelled" => {
                                break TurnOutcome::Cancelled { force: false };
                            }
                            "failed" => {
                                let message = turn
                                    .get("error")
                                    .and_then(|e| e.get("message"))
                                    .and_then(Value::as_str)
                                    .map(str::to_owned)
                                    .or_else(|| last_error.clone())
                                    .unwrap_or_else(|| "Codex turn failed".to_owned());
                                break TurnOutcome::Failed(message);
                            }
                            other => {
                                break TurnOutcome::Failed(format!(
                                    "unexpected Codex turn/completed status '{other}'"
                                ));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    };
    crate::usage::report(&events, turn_usage.finish());

    let force_shutdown = matches!(outcome, TurnOutcome::Cancelled { force: true });
    let stop_confirmed = shutdown_child(
        rpc.take_stdin(),
        &mut child,
        pid,
        &leader_reaped,
        &group_alive,
        force_shutdown,
    )
    .await;
    let stderr_tail = drain_stderr_bounded(stderr_handle, &stderr_buf).await;

    let _ = events.send(classify_terminal_event(
        outcome,
        stop_confirmed,
        pid,
        &stderr_tail,
    ));
}

fn classify_terminal_event(
    outcome: TurnOutcome,
    stop_confirmed: bool,
    pid: u32,
    stderr_tail: &str,
) -> ProviderEvent {
    if !stop_confirmed {
        let base_msg = match outcome {
            TurnOutcome::Completed(_) => {
                format!(
                    "Codex turn completed, but process group {pid} could not be confirmed stopped"
                )
            }
            TurnOutcome::Cancelled { .. } => {
                format!(
                    "Codex turn cancel requested, but process group {pid} could not be confirmed stopped"
                )
            }
            TurnOutcome::Failed(message) => {
                format!(
                    "Codex turn failed ({message}) and process group {pid} could not be confirmed stopped"
                )
            }
        };
        return ProviderEvent::StopUnconfirmed {
            process_pid: pid,
            message: append_stderr_context(base_msg, stderr_tail),
        };
    }

    match outcome {
        TurnOutcome::Completed(final_text) => ProviderEvent::Completed { final_text },
        TurnOutcome::Cancelled { .. } => ProviderEvent::Cancelled,
        TurnOutcome::Failed(message) => ProviderEvent::Failed {
            message: append_stderr_context(message, stderr_tail),
        },
    }
}

enum TurnOutcome {
    Completed(String),
    Cancelled { force: bool },
    Failed(String),
}

fn codex_reuse_key(req: &DispatchTurnRequest, cwd: &Path, scratch: Option<&Path>) -> String {
    let mut policy = build_codex_sandbox_policy(&req.sandbox, cwd, None);
    if let Some(roots) = policy
        .get_mut("writableRoots")
        .and_then(Value::as_array_mut)
    {
        if let Some(scratch) = scratch.map(canonical_or_normalized) {
            roots.retain(|root| root.as_str() != scratch.to_str());
        }
        roots.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
    }
    let scope = json!([
        req.account.managed_home,
        req.account.home_dir,
        req.account.login_generation,
        req.account.parsed_config_object(),
        req.approval_policy,
        policy,
    ]);
    format!("{:x}", Sha256::digest(scope.to_string().as_bytes()))
}

#[allow(clippy::too_many_arguments)]
async fn setup_codex_turn(
    req: &DispatchTurnRequest,
    effective_cwd: &Path,
    effective_temp_dir: Option<&Path>,
    reuse_key: &str,
    rpc: &mut CodexRpcIo,
    control_rx: &mut mpsc::UnboundedReceiver<CodexControl>,
    cancel_requested: &mut bool,
    force_killed: &AtomicBool,
    events: &mpsc::UnboundedSender<ProviderEvent>,
    timeout: Duration,
) -> Result<(String, String, Option<i64>)> {
    // 1. Handshake
    let init_id = rpc
        .send_request(
            "initialize",
            json!({
                "clientInfo": {
                    "name": "devcroft-next-host",
                    "version": env!("CARGO_PKG_VERSION"),
                },
                "capabilities": {
                    "experimentalApi": true,
                }
            }),
        )
        .await?;
    match rpc
        .wait_response(init_id, timeout, control_rx, cancel_requested, force_killed)
        .await?
    {
        Ok(_) => {}
        Err(err) => bail!("Codex initialize failed: {err}"),
    }
    rpc.send_notification("initialized", json!({})).await?;
    // Read account quota alongside startup. Unsupported servers do not delay the turn.
    let limits_request = rpc
        .send_request("account/rateLimits/read", Value::Null)
        .await
        .ok();

    // 2. Register external skill roots (Profile + Workspace skills) natively when present.
    if !req.launch_context.skill_roots.is_empty() {
        let roots: Vec<String> = req
            .launch_context
            .skill_roots
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        let req_id = rpc
            .send_request("skills/extraRoots/set", json!({ "extraRoots": roots }))
            .await?;
        // Best-effort: surface rejections via ToolActivity without aborting the turn because
        // skills are also cataloged in `developerInstructions`.
        if let Err(err) = rpc
            .wait_response(req_id, timeout, control_rx, cancel_requested, force_killed)
            .await?
        {
            let _ = events.send(ProviderEvent::ToolActivity {
                summary: format!("Codex skills/extraRoots/set skipped: {err}"),
            });
        }
    }

    // 3. Resume a compatible thread or start a new one.
    let sandbox_str = match req.sandbox {
        SandboxMode::ReadOnly { .. } => "read-only",
        SandboxMode::WorkspaceWrite { .. } => "workspace-write",
        SandboxMode::FullHostAccess => "danger-full-access",
    };
    let approval_policy = if matches!(req.sandbox, SandboxMode::FullHostAccess)
        && req.approval_policy == ApprovalPolicy::OnRequest
    {
        Value::String("on-request".to_owned())
    } else {
        build_codex_approval_policy(req.approval_policy)
    };
    let config_obj = build_codex_thread_config(&req.account, &req.mcp_servers);

    let resume_candidate = req
        .resume_session
        .as_ref()
        .filter(|session| {
            !req.ephemeral
                && session.conversation_id == req.conversation_id
                && session.provider_instance_id == req.provider_instance_id
                && canonical_or_normalized(&session.cwd) == effective_cwd
        })
        .and_then(|session| serde_json::from_str::<Value>(&session.native_ref).ok())
        .filter(|session| session["reuse_key"].as_str() == Some(reuse_key));

    let mut thread_id: Option<String> = None;
    if let Some(id) = resume_candidate
        .as_ref()
        .and_then(|session| non_empty(session["id"].as_str()))
    {
        let mut params = Map::new();
        params.insert("threadId".into(), Value::String(id.to_owned()));
        params.insert(
            "cwd".into(),
            Value::String(effective_cwd.to_string_lossy().into_owned()),
        );
        params.insert("sandbox".into(), Value::String(sandbox_str.to_owned()));
        params.insert("approvalPolicy".into(), approval_policy.clone());
        params.insert("excludeTurns".into(), Value::Bool(true));
        if let Some(model) = non_empty(req.model.as_deref()) {
            params.insert("model".into(), Value::String(model.to_owned()));
        }
        if let Some(dev_inst) = req.launch_context.instructions_for_session(false) {
            params.insert("developerInstructions".into(), Value::String(dev_inst));
        }
        if let Some(cfg) = config_obj.clone() {
            params.insert("config".into(), Value::Object(cfg));
        }

        let res_id = rpc
            .send_request("thread/resume", Value::Object(params))
            .await?;
        if let Ok(result) = rpc
            .wait_response(res_id, timeout, control_rx, cancel_requested, force_killed)
            .await?
        {
            let resumed_id = result
                .get("thread")
                .and_then(|t| t.get("id"))
                .and_then(Value::as_str)
                .or_else(|| result.get("threadId").and_then(Value::as_str))
                .unwrap_or(id)
                .to_owned();
            thread_id = Some(resumed_id);
        }
    }

    let thread_id = match thread_id {
        Some(id) => id,
        None => {
            let mut params = Map::new();
            params.insert(
                "cwd".into(),
                Value::String(effective_cwd.to_string_lossy().into_owned()),
            );
            params.insert("sandbox".into(), Value::String(sandbox_str.to_owned()));
            params.insert("approvalPolicy".into(), approval_policy.clone());
            params.insert("ephemeral".into(), Value::Bool(req.ephemeral));
            if let Some(model) = non_empty(req.model.as_deref()) {
                params.insert("model".into(), Value::String(model.to_owned()));
            }
            if let Some(dev_inst) = req.launch_context.instructions_for_session(true) {
                params.insert("developerInstructions".into(), Value::String(dev_inst));
            }
            if let Some(cfg) = config_obj {
                params.insert("config".into(), Value::Object(cfg));
            }
            let ts_id = rpc
                .send_request("thread/start", Value::Object(params))
                .await?;
            let result = match rpc
                .wait_response(ts_id, timeout, control_rx, cancel_requested, force_killed)
                .await?
            {
                Ok(v) => v,
                Err(err) => bail!("Codex thread/start failed: {err}"),
            };
            result
                .get("thread")
                .and_then(|t| t.get("id"))
                .and_then(Value::as_str)
                .or_else(|| result.get("threadId").and_then(Value::as_str))
                .context("missing thread.id in Codex thread/start response")?
                .to_owned()
        }
    };

    // 4. Turn start with mandatory `excludeTmpdirEnvVar: true` and `excludeSlashTmp: true`
    let sandbox_policy =
        build_codex_sandbox_policy(&req.sandbox, effective_cwd, effective_temp_dir);
    let mut turn_params = Map::new();
    turn_params.insert("threadId".into(), Value::String(thread_id.clone()));
    turn_params.insert(
        "cwd".into(),
        Value::String(effective_cwd.to_string_lossy().into_owned()),
    );
    turn_params.insert("approvalPolicy".into(), approval_policy);
    turn_params.insert("sandboxPolicy".into(), sandbox_policy);
    turn_params.insert(
        "input".into(),
        build_codex_turn_input(&req.prompt, &req.attachments),
    );
    if let Some(model) = non_empty(req.model.as_deref()) {
        turn_params.insert("model".into(), Value::String(model.to_owned()));
    }
    if let Some(effort) = non_empty(req.effort.as_deref()) {
        turn_params.insert("effort".into(), Value::String(effort.to_owned()));
    }

    let turn_req_id = rpc
        .send_request("turn/start", Value::Object(turn_params))
        .await?;
    let turn_result = match rpc
        .wait_response(
            turn_req_id,
            timeout,
            control_rx,
            cancel_requested,
            force_killed,
        )
        .await?
    {
        Ok(v) => v,
        Err(err) => bail!("Codex turn/start failed: {err}"),
    };
    let turn_id = turn_result
        .get("turn")
        .and_then(|t| t.get("id"))
        .and_then(Value::as_str)
        .or_else(|| turn_result.get("turnId").and_then(Value::as_str))
        .context("missing turn.id in Codex turn/start response")?
        .to_owned();

    Ok((thread_id, turn_id, limits_request))
}

/// Maps Devcroft's `ApprovalPolicy` to Codex v2 `AskForApproval`.
///
/// For `OnRequest`, uses Codex's `GranularAskForApproval` with `sandbox_approval: false` and
/// `request_permissions: false` so Codex never escalates outside the host-admitted Seatbelt
/// writable roots even if an interactive approval is requested, while keeping MCP elicitations
/// enabled.
pub fn build_codex_turn_input(prompt: &str, attachments: &[crate::PromptAttachment]) -> Value {
    let text = crate::format_non_image_attachments_for_prompt(prompt, attachments);
    let mut items = vec![json!({ "type": "text", "text": text })];
    for att in attachments.iter().filter(|a| a.is_image()) {
        items.push(json!({
            "type": "localImage",
            "path": att.path.to_string_lossy(),
        }));
    }
    Value::Array(items)
}

pub fn build_codex_approval_policy(policy: ApprovalPolicy) -> Value {
    match policy {
        ApprovalPolicy::OnRequest => json!({
            "granular": {
                "sandbox_approval": false,
                "rules": false,
                "mcp_elicitations": true,
                "request_permissions": false,
                "skill_approval": false,
            }
        }),
        ApprovalPolicy::Untrusted => Value::String("untrusted".to_owned()),
        ApprovalPolicy::Never => Value::String("never".to_owned()),
    }
}

fn codex_path_allowed(sandbox: &SandboxMode, cwd: &Path, raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    if matches!(sandbox, SandboxMode::FullHostAccess) {
        return true;
    }
    let SandboxMode::WorkspaceWrite { writable_roots, .. } = sandbox else {
        return false;
    };
    let candidate = if Path::new(trimmed).is_absolute() {
        PathBuf::from(trimmed)
    } else {
        cwd.join(trimmed)
    };
    let resolved = canonical_or_normalized(&candidate);
    if resolved
        .components()
        .any(|c| matches!(c, std::path::Component::Normal(name) if name == ".git"))
    {
        return false;
    }
    writable_roots.iter().any(|root| {
        let canon = canonical_or_normalized(root);
        resolved == canon || resolved.starts_with(&canon)
    })
}

fn codex_request_violates_boundary(
    sandbox: &SandboxMode,
    cwd: &Path,
    method: &str,
    params: &Value,
) -> bool {
    if matches!(sandbox, SandboxMode::FullHostAccess) {
        return false;
    }
    match method {
        "item/permissions/requestApproval" => {
            if let Some(writes) = params
                .pointer("/permissions/fileSystem/write")
                .and_then(Value::as_array)
            {
                return writes
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|path| !codex_path_allowed(sandbox, cwd, path));
            }
            false
        }
        "item/fileChange/requestApproval" => {
            if matches!(sandbox, SandboxMode::ReadOnly { .. }) {
                return true;
            }
            if let Some(grant_root) = params
                .get("grantRoot")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                && !codex_path_allowed(sandbox, cwd, grant_root)
            {
                return true;
            }
            false
        }
        "item/commandExecution/requestApproval" => {
            if let Some(writes) = params
                .pointer("/additionalPermissions/fileSystem/write")
                .and_then(Value::as_array)
                && writes
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|path| !codex_path_allowed(sandbox, cwd, path))
            {
                return true;
            }
            if matches!(sandbox, SandboxMode::WorkspaceWrite { .. })
                && let Some(req_cwd) = params
                    .get("cwd")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                && !codex_path_allowed(sandbox, cwd, req_cwd)
            {
                return true;
            }
            false
        }
        _ => false,
    }
}

/// Builds the Codex v2 `TurnStartParams.sandboxPolicy` JSON object.
///
/// For `workspaceWrite`, ALWAYS enforces `"excludeTmpdirEnvVar": true` and
/// `"excludeSlashTmp": true` so Seatbelt never opens `/tmp` or ambient `$TMPDIR` beyond the
/// explicitly whitelisted `writableRoots` (which always includes `effective_cwd` and the
/// per-attempt short scratch `temp_dir`).
pub fn build_codex_sandbox_policy(
    sandbox: &SandboxMode,
    effective_cwd: &Path,
    effective_temp_dir: Option<&Path>,
) -> Value {
    match sandbox {
        SandboxMode::ReadOnly { network_access } => json!({
            "type": "readOnly",
            "networkAccess": network_access,
        }),
        SandboxMode::WorkspaceWrite {
            writable_roots,
            network_access,
        } => {
            let mut roots: Vec<String> = Vec::new();
            let mut push_unique = |path: &Path| {
                let canonical = canonical_or_normalized(path);
                let s = canonical.to_string_lossy().into_owned();
                if !s.is_empty() && !roots.contains(&s) {
                    roots.push(s);
                }
            };
            push_unique(effective_cwd);
            for root in writable_roots {
                push_unique(root);
            }
            if let Some(temp_dir) = effective_temp_dir {
                push_unique(temp_dir);
            }
            json!({
                "type": "workspaceWrite",
                "writableRoots": roots,
                "networkAccess": network_access,
                "excludeTmpdirEnvVar": true,
                "excludeSlashTmp": true,
            })
        }
        SandboxMode::FullHostAccess => json!({
            "type": "dangerFullAccess",
        }),
    }
}

fn build_codex_thread_config(
    account: &crate::ProfileAccountConfig,
    mcp_servers: &[McpServerSpec],
) -> Option<Map<String, Value>> {
    let mut cfg = account.parsed_config_object().unwrap_or_default();
    if !mcp_servers.is_empty() {
        let mut servers_map = cfg
            .remove("mcp_servers")
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        for server in mcp_servers {
            let mut entry = Map::new();
            if let Some(url) = server
                .url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                entry.insert("url".into(), Value::String(url.to_owned()));
                if let Some(env_var) = server
                    .bearer_token_env_var
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    entry.insert(
                        "bearer_token_env_var".into(),
                        Value::String(env_var.to_owned()),
                    );
                }
                if !server.http_headers.is_empty() {
                    let headers: Map<String, Value> = server
                        .http_headers
                        .iter()
                        .map(|(k, v)| (k.clone(), Value::String(v.clone())))
                        .collect();
                    entry.insert("http_headers".into(), Value::Object(headers));
                }
            } else if let Some(command) = server
                .command
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                entry.insert("command".into(), Value::String(command.to_owned()));
                entry.insert(
                    "args".into(),
                    Value::Array(
                        server
                            .args
                            .iter()
                            .map(|a| Value::String(a.clone()))
                            .collect(),
                    ),
                );
                if !server.env.is_empty() {
                    let env_map: Map<String, Value> = server
                        .env
                        .iter()
                        .map(|(k, v)| (k.clone(), Value::String(v.clone())))
                        .collect();
                    entry.insert("env".into(), Value::Object(env_map));
                }
            }
            if !entry.is_empty() {
                servers_map.insert(server.name.clone(), Value::Object(entry));
            }
        }
        if !servers_map.is_empty() {
            cfg.insert("mcp_servers".into(), Value::Object(servers_map));
        }
    }
    if cfg.is_empty() { None } else { Some(cfg) }
}

fn translate_server_request(raw_id: &Value, method: &str, params: &Value) -> Option<ProviderEvent> {
    let native_request_id = json_id_to_string(raw_id);
    let metadata_json = serde_json::to_string(&json!({
        "method": method,
        "params": params,
    }))
    .unwrap_or_else(|_| "{}".to_owned());

    match method {
        "item/commandExecution/requestApproval" => {
            let command = params
                .get("command")
                .and_then(Value::as_str)
                .unwrap_or("<command>");
            let reason = params.get("reason").and_then(Value::as_str).unwrap_or("");
            let cwd = params.get("cwd").and_then(Value::as_str).unwrap_or("");
            let mut detail_parts = vec![format!("Command: {command}")];
            if !cwd.is_empty() {
                detail_parts.push(format!("CWD: {cwd}"));
            }
            if !reason.is_empty() {
                detail_parts.push(format!("Reason: {reason}"));
            }
            Some(ProviderEvent::RuntimeRequest {
                native_request_id,
                kind: RuntimeRequestKind::Permission,
                title: "Approve command execution".to_owned(),
                detail: detail_parts.join("\n"),
                options: vec![
                    "accept".to_owned(),
                    "acceptForSession".to_owned(),
                    "decline".to_owned(),
                    "cancel".to_owned(),
                ],
                metadata_json,
            })
        }
        "item/fileChange/requestApproval" => {
            let reason = params.get("reason").and_then(Value::as_str).unwrap_or("");
            let grant_root = params
                .get("grantRoot")
                .and_then(Value::as_str)
                .unwrap_or("");
            let mut detail_parts = Vec::new();
            if !reason.is_empty() {
                detail_parts.push(reason.to_owned());
            }
            if !grant_root.is_empty() {
                detail_parts.push(format!("Grant root: {grant_root}"));
            }
            Some(ProviderEvent::RuntimeRequest {
                native_request_id,
                kind: RuntimeRequestKind::Permission,
                title: "Approve file change".to_owned(),
                detail: detail_parts.join("\n"),
                options: vec![
                    "accept".to_owned(),
                    "acceptForSession".to_owned(),
                    "decline".to_owned(),
                    "cancel".to_owned(),
                ],
                metadata_json,
            })
        }
        "item/permissions/requestApproval" => {
            let reason = params.get("reason").and_then(Value::as_str).unwrap_or("");
            let perms = params.get("permissions").cloned().unwrap_or(Value::Null);
            let detail = if reason.is_empty() {
                format!("Requested permissions: {perms}")
            } else {
                format!("{reason}\nRequested permissions: {perms}")
            };
            Some(ProviderEvent::RuntimeRequest {
                native_request_id,
                kind: RuntimeRequestKind::Permission,
                title: "Approve additional permissions".to_owned(),
                detail,
                options: vec!["accept".to_owned(), "decline".to_owned()],
                metadata_json,
            })
        }
        "item/tool/requestUserInput" => {
            let questions = params
                .get("questions")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let title = questions
                .first()
                .and_then(|q| q.get("header"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("Input requested")
                .to_owned();
            let mut detail_lines = Vec::new();
            let mut options = Vec::new();
            for q in &questions {
                if let Some(text) = q.get("question").and_then(Value::as_str) {
                    detail_lines.push(text.to_owned());
                }
                if options.is_empty()
                    && let Some(opts) = q.get("options").and_then(Value::as_array)
                {
                    for opt in opts {
                        if let Some(label) = opt.get("label").and_then(Value::as_str) {
                            options.push(label.to_owned());
                        }
                    }
                }
            }
            Some(ProviderEvent::RuntimeRequest {
                native_request_id,
                kind: RuntimeRequestKind::Question,
                title,
                detail: detail_lines.join("\n"),
                options,
                metadata_json,
            })
        }
        "mcpServer/elicitation/request" => {
            let message = params
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("MCP server requested additional input")
                .to_owned();
            Some(ProviderEvent::RuntimeRequest {
                native_request_id,
                kind: RuntimeRequestKind::Question,
                title: "MCP input requested".to_owned(),
                detail: message,
                options: vec![
                    "accept".to_owned(),
                    "decline".to_owned(),
                    "cancel".to_owned(),
                ],
                metadata_json,
            })
        }
        _ => None,
    }
}

fn build_server_request_response(
    pending: &PendingCodexRequest,
    decision: &str,
    answer_json: &str,
) -> Value {
    let result = match pending.method.as_str() {
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
            json!({ "decision": normalize_approval_decision(decision) })
        }
        "item/permissions/requestApproval" => {
            let approved = matches!(
                normalize_approval_decision(decision),
                "accept" | "acceptForSession"
            );
            let scope = if normalize_approval_decision(decision) == "acceptForSession" {
                "session"
            } else {
                "turn"
            };
            if approved {
                let perms = pending
                    .params
                    .get("permissions")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                json!({ "permissions": perms, "scope": scope })
            } else {
                json!({ "permissions": {}, "scope": "turn" })
            }
        }
        "item/tool/requestUserInput" => {
            if let Ok(parsed) = serde_json::from_str::<Value>(answer_json)
                && parsed.get("answers").is_some()
            {
                parsed
            } else {
                let mut answers = Map::new();
                let fallback_value = serde_json::from_str::<Value>(answer_json)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_else(|| {
                        if !answer_json.trim().is_empty() && answer_json.trim() != "{}" {
                            answer_json.trim().to_owned()
                        } else {
                            decision.trim().to_owned()
                        }
                    });
                if let Some(questions) = pending.params.get("questions").and_then(Value::as_array) {
                    for q in questions {
                        if let Some(qid) = q.get("id").and_then(Value::as_str) {
                            answers.insert(
                                qid.to_owned(),
                                json!({ "answers": [fallback_value.clone()] }),
                            );
                        }
                    }
                }
                json!({ "answers": answers })
            }
        }
        "mcpServer/elicitation/request" => {
            let action = match normalize_approval_decision(decision) {
                "accept" | "acceptForSession" => "accept",
                "cancel" => "cancel",
                _ => "decline",
            };
            if action == "accept" {
                let content = serde_json::from_str::<Value>(answer_json).unwrap_or(Value::Null);
                json!({ "action": "accept", "content": content })
            } else {
                json!({ "action": action, "content": Value::Null })
            }
        }
        _ => json!({ "decision": normalize_approval_decision(decision) }),
    };

    json!({
        "jsonrpc": "2.0",
        "id": pending.raw_id,
        "result": result,
    })
}

fn normalize_approval_decision(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "accept" | "approve" | "allow" | "yes" => "accept",
        "acceptforsession" | "accept_for_session" | "allow_session" | "always" => {
            "acceptForSession"
        }
        "cancel" | "abort" => "cancel",
        _ => "decline",
    }
}

fn summarize_item_started(item: Option<&Value>) -> Option<String> {
    let item = item?;
    match item.get("type").and_then(Value::as_str)? {
        "commandExecution" => {
            let cmd = item.get("command").and_then(Value::as_str).unwrap_or("");
            Some(format!("Running command: {}", truncate_chars(cmd, 120)))
        }
        "fileChange" => Some("Applying file changes".to_owned()),
        "mcpToolCall" => {
            let tool = item.get("tool").and_then(Value::as_str).unwrap_or("tool");
            Some(format!("Calling MCP tool `{tool}`"))
        }
        _ => None,
    }
}

fn summarize_item_completed(item: Option<&Value>) -> Option<String> {
    let item = item?;
    match item.get("type").and_then(Value::as_str)? {
        "commandExecution" => {
            let cmd = item.get("command").and_then(Value::as_str).unwrap_or("");
            let code = item
                .get("exitCode")
                .and_then(Value::as_i64)
                .map(|c| format!(" (exit {c})"))
                .unwrap_or_default();
            Some(format!(
                "Command finished{code}: {}",
                truncate_chars(cmd, 120)
            ))
        }
        "fileChange" => {
            let status = item
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("completed");
            Some(format!("File change {status}"))
        }
        "mcpToolCall" => {
            let tool = item.get("tool").and_then(Value::as_str).unwrap_or("tool");
            let status = item
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("completed");
            Some(format!("MCP tool `{tool}` {status}"))
        }
        _ => None,
    }
}

fn extract_turn_final_text(turn: &Value) -> Option<String> {
    let items = turn.get("items").and_then(Value::as_array)?;
    let mut fallback = None;
    for item in items {
        if item.get("type").and_then(Value::as_str) == Some("agentMessage")
            && let Some(text) = item.get("text").and_then(Value::as_str)
        {
            if item.get("phase").and_then(Value::as_str) == Some("final_answer") {
                return Some(text.to_owned());
            }
            fallback = Some(text.to_owned());
        }
    }
    fallback
}

fn json_id_to_string(id: &Value) -> String {
    match id {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let single_line = text.replace(['\r', '\n'], " ");
    let mut out: String = single_line.chars().take(max_chars).collect();
    if single_line.chars().count() > max_chars {
        out.push('…');
    }
    out
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}

fn append_stderr_context(message: String, stderr_tail: &str) -> String {
    let trimmed = stderr_tail.trim();
    if trimmed.is_empty() {
        message
    } else {
        format!("{message} (stderr: {})", truncate_chars(trimmed, 400))
    }
}

async fn collect_stderr(mut stderr: tokio::process::ChildStderr, buf: Arc<Mutex<Vec<u8>>>) {
    let mut chunk = [0u8; 1024];
    while let Ok(n) = stderr.read(&mut chunk).await {
        if n == 0 {
            break;
        }
        let mut guard = buf.lock().expect("codex stderr buffer lock");
        guard.extend_from_slice(&chunk[..n]);
        if guard.len() > MAX_STDERR_BYTES {
            let drain = guard.len() - MAX_STDERR_BYTES;
            guard.drain(..drain);
        }
    }
}

async fn drain_stderr_bounded(
    mut handle: tokio::task::JoinHandle<()>,
    buf: &Arc<Mutex<Vec<u8>>>,
) -> String {
    if tokio::time::timeout(STDERR_DRAIN_TIMEOUT, &mut handle)
        .await
        .is_err()
    {
        handle.abort();
    }
    let guard = buf.lock().expect("codex stderr buffer lock");
    String::from_utf8_lossy(&guard).into_owned()
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unconfirmed_stop_never_settles_as_completed_or_cancelled() {
        for outcome in [
            TurnOutcome::Completed("ok".into()),
            TurnOutcome::Cancelled { force: false },
            TurnOutcome::Failed("boom".into()),
        ] {
            match classify_terminal_event(outcome, false, 4242, "still running") {
                ProviderEvent::StopUnconfirmed {
                    process_pid,
                    message,
                } => {
                    assert_eq!(process_pid, 4242);
                    assert!(message.contains("could not be confirmed stopped"));
                    assert!(message.contains("still running"));
                }
                other => panic!("expected StopUnconfirmed, got {other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn reap_confirmation_rejects_wait_errors_and_timeouts() {
        let wait_err: std::io::Result<std::process::ExitStatus> =
            Err(std::io::Error::from_raw_os_error(libc::ECHILD));
        assert!(!is_reap_confirmed(Ok(wait_err)));

        let elapsed = tokio::time::timeout(
            Duration::from_millis(1),
            std::future::pending::<std::io::Result<std::process::ExitStatus>>(),
        )
        .await;
        assert!(!is_reap_confirmed(elapsed));

        let status = Command::new("/usr/bin/true")
            .status()
            .await
            .expect("run /usr/bin/true");
        assert!(is_reap_confirmed(Ok(Ok(status))));
    }

    #[test]
    fn request_user_input_decodes_json_string_answer_without_object_wrapper() {
        let pending = PendingCodexRequest {
            raw_id: json!(1),
            method: "item/tool/requestUserInput".to_owned(),
            params: json!({
                "questions": [
                    { "id": "q-db", "question": "Which database?" }
                ]
            }),
        };
        // Exact wire shape sent by WorkspaceConversation (`JSON.stringify("Postgres")`).
        let resp = build_server_request_response(&pending, "answer", "\"Postgres\"");
        assert_eq!(
            resp,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "answers": {
                        "q-db": {
                            "answers": ["Postgres"]
                        }
                    }
                }
            })
        );
    }

    #[test]
    fn parse_codex_model_list_filters_hidden_and_parses_efforts() {
        let payload = json!({
            "data": [
                {
                    "id": "gpt-6.2-sol",
                    "model": "gpt-6.2-sol",
                    "displayName": "GPT-6.2-Sol",
                    "description": "Fast, go-to model.",
                    "hidden": false,
                    "isDefault": true,
                    "defaultReasoningEffort": "low",
                    "supportedReasoningEfforts": [
                        { "reasoningEffort": "low", "description": "Fast responses" },
                        { "reasoningEffort": "ultra", "description": "Maximum reasoning" }
                    ]
                },
                {
                    "id": "internal-hidden",
                    "model": "internal-hidden",
                    "displayName": "Hidden",
                    "hidden": true
                }
            ],
            "nextCursor": "page-2"
        });
        let (models, cursor) = parse_codex_model_list_page(&payload);
        assert_eq!(cursor.as_deref(), Some("page-2"));
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].slug, "gpt-6.2-sol");
        assert_eq!(models[0].display_name, "GPT-6.2-Sol");
        assert!(models[0].is_default);
        assert_eq!(models[0].default_effort, "low");
        assert_eq!(models[0].supported_efforts.len(), 2);
        assert_eq!(models[0].supported_efforts[1].value, "ultra");
    }

    #[tokio::test]
    async fn list_models_queries_paginated_fake_codex_server_and_isolates_home() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().expect("tempdir");
        let fake_codex = temp.path().join("fake-codex");
        let isolated_home = temp.path().join("codex-home");
        std::fs::create_dir_all(&isolated_home).expect("codex home");
        let env_dump = temp.path().join("env.json");

        let script = format!(
            r#"#!/usr/bin/env python3
import json, os, sys
with open({env_dump:?}, "w") as f:
    json.dump({{"argv": sys.argv[1:], "CODEX_HOME": os.environ.get("CODEX_HOME"), "OPENAI_API_KEY": os.environ.get("OPENAI_API_KEY")}}, f)
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    req_id = msg.get("id")
    if method == "initialize":
        print(json.dumps({{"jsonrpc":"2.0","id":req_id,"result":{{}}}}), flush=True)
    elif method == "model/list":
        cursor = (msg.get("params") or {{}}).get("cursor")
        if not cursor:
            print(json.dumps({{"jsonrpc":"2.0","id":req_id,"result":{{"data":[{{"id":"gpt-6.2-sol","model":"gpt-6.2-sol","displayName":"GPT-6.2-Sol","description":"Fast","hidden":False,"isDefault":True,"defaultReasoningEffort":"low","supportedReasoningEfforts":[{{"reasoningEffort":"low","description":"Fast"}},{{"reasoningEffort":"high","description":"Deep"}}]}},{{"id":"hidden-1","hidden":True}}],"nextCursor":"p2"}}}}), flush=True)
        else:
            print(json.dumps({{"jsonrpc":"2.0","id":req_id,"result":{{"data":[{{"id":"gpt-6.2-astra","model":"gpt-6.2-astra","displayName":"GPT-6.2-Astra","description":"Capable","hidden":False,"isDefault":False,"defaultReasoningEffort":"medium","supportedReasoningEfforts":[{{"reasoningEffort":"medium","description":"Balanced"}},{{"reasoningEffort":"ultra","description":"Max"}}]}}],"nextCursor":None}}}}), flush=True)
"#,
            env_dump = env_dump.to_string_lossy()
        );
        std::fs::write(&fake_codex, script).expect("write fake codex");
        let mut perms = std::fs::metadata(&fake_codex).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&fake_codex, perms).unwrap();

        let adapter = CodexAdapter::with_binary(&fake_codex);
        let mut account = ProfileAccountConfig::for_driver(ProviderDriver::Codex);
        account.home_dir = Some(isolated_home.clone());

        let models = adapter.list_models(&account).await.expect("list_models");
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].slug, "gpt-6.2-sol");
        assert!(models[0].is_default);
        assert_eq!(models[1].slug, "gpt-6.2-astra");
        assert_eq!(models[1].supported_efforts[1].value, "ultra");

        let dumped: Value =
            serde_json::from_str(&std::fs::read_to_string(&env_dump).expect("read env dump"))
                .expect("parse env dump");
        assert_eq!(
            dumped.get("CODEX_HOME").and_then(Value::as_str),
            Some(isolated_home.to_string_lossy().as_ref())
        );
        assert!(dumped.get("OPENAI_API_KEY").unwrap().is_null());
        let argv: Vec<&str> = dumped
            .get("argv")
            .and_then(Value::as_array)
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(argv.contains(&"app-server"));
        assert!(argv.contains(&"cli_auth_credentials_store=\"file\""));
    }

    #[test]
    fn resolve_codex_binary_skips_non_executable_files_in_path() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().expect("tempdir");
        let dir0 = temp.path().join("dir0");
        let dir1 = temp.path().join("dir1");
        let dir2 = temp.path().join("dir2");
        std::fs::create_dir_all(dir0.join("codex")).expect("dir0/codex subdir");
        std::fs::create_dir_all(&dir1).expect("dir1");
        std::fs::create_dir_all(&dir2).expect("dir2");

        let non_exec = dir1.join("codex");
        std::fs::write(&non_exec, "#!/bin/sh\n").expect("write non_exec");
        std::fs::set_permissions(&non_exec, std::fs::Permissions::from_mode(0o644)).unwrap();

        let real_exec = dir2.join("codex");
        std::fs::write(&real_exec, "#!/bin/sh\n").expect("write real_exec");
        std::fs::set_permissions(&real_exec, std::fs::Permissions::from_mode(0o755)).unwrap();

        let joined_path = std::env::join_paths([&dir0, &dir1, &dir2]).expect("join PATH");
        let resolved = resolve_codex_binary_in(None, Some(joined_path), None);
        assert_eq!(resolved, real_exec);
    }

    #[test]
    fn codex_on_request_disables_sandbox_escalation_and_declines_out_of_scope_approvals() {
        let policy = build_codex_approval_policy(ApprovalPolicy::OnRequest);
        assert_eq!(policy["granular"]["sandbox_approval"], false);
        assert_eq!(policy["granular"]["request_permissions"], false);
        assert_eq!(policy["granular"]["mcp_elicitations"], true);

        let tmp = tempfile::tempdir().unwrap();
        let api = tmp.path().join("api");
        let web = tmp.path().join("web");
        std::fs::create_dir_all(&api).unwrap();
        std::fs::create_dir_all(&web).unwrap();

        let ws_sandbox = SandboxMode::WorkspaceWrite {
            writable_roots: vec![api.clone()],
            network_access: false,
        };
        let ro_sandbox = SandboxMode::ReadOnly {
            network_access: false,
        };

        // Sibling write permission escalation is blocked.
        assert!(codex_request_violates_boundary(
            &ws_sandbox,
            &api,
            "item/permissions/requestApproval",
            &json!({"permissions": {"fileSystem": {"write": [web]}}}),
        ));
        // Out-of-scope fileChange grantRoot is blocked, and all fileChanges in ReadOnly are blocked.
        assert!(codex_request_violates_boundary(
            &ws_sandbox,
            &api,
            "item/fileChange/requestApproval",
            &json!({"grantRoot": web}),
        ));
        assert!(codex_request_violates_boundary(
            &ro_sandbox,
            &api,
            "item/fileChange/requestApproval",
            &json!({"grantRoot": api}),
        ));
        // Command execution requesting additional write permissions outside admitted roots is blocked.
        assert!(codex_request_violates_boundary(
            &ws_sandbox,
            &api,
            "item/commandExecution/requestApproval",
            &json!({"cwd": api, "additionalPermissions": {"fileSystem": {"write": [web]}}}),
        ));
        // In-scope command execution in api is permitted.
        assert!(!codex_request_violates_boundary(
            &ws_sandbox,
            &api,
            "item/commandExecution/requestApproval",
            &json!({"cwd": api, "command": "cargo test"}),
        ));
    }

    #[test]
    fn build_codex_turn_input_includes_local_images_and_text_attachments() {
        let temp = tempfile::tempdir().unwrap();
        let img = temp.path().join("shot.png");
        let txt = temp.path().join("notes.txt");
        std::fs::write(&img, b"\x89PNG\r\n\x1a\n").unwrap();
        std::fs::write(&txt, "hello from attached file").unwrap();

        let input = build_codex_turn_input(
            "Inspect these",
            &[
                crate::PromptAttachment {
                    path: img.clone(),
                    name: "shot.png".into(),
                    mime_type: "image/png".into(),
                },
                crate::PromptAttachment {
                    path: txt.clone(),
                    name: "notes.txt".into(),
                    mime_type: "text/plain".into(),
                },
            ],
        );
        let items = input.as_array().expect("input array");
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["type"], "text");
        let text = items[0]["text"].as_str().unwrap();
        assert!(text.contains("Inspect these"));
        assert!(text.contains("hello from attached file"));
        assert_eq!(items[1]["type"], "localImage");
        assert_eq!(items[1]["path"], img.to_string_lossy().as_ref());
    }
}
