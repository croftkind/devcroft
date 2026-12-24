use crate::{
    ProviderSession, ProviderSessionHandle, SessionCommand as Control, StartSessionRequest,
    rpc_session::{self, Jobs},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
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
    RuntimeRequestKind, ScrubbedEnv, ToolCallKind, ToolCallStatus,
    process::{
        is_process_alive, is_process_group_alive, process_start_time_ms, shutdown_child,
        terminate_process_group, terminate_remaining_process_group,
    },
};

pub const MAX_ACP_FRAME_BYTES: usize = 4 * 1024 * 1024;
const MAX_FRAME: usize = MAX_ACP_FRAME_BYTES;
const SETUP_TIMEOUT: Duration = Duration::from_secs(55);
const IO_TIMEOUT: Duration = Duration::from_secs(3);
const CANCEL_GRACE: Duration = Duration::from_secs(3);

pub struct AntigravityAdapter {
    data_root: PathBuf,
    binary_override: Option<PathBuf>,
}

impl AntigravityAdapter {
    pub fn new(data_root: PathBuf) -> Self {
        Self {
            data_root,
            binary_override: None,
        }
    }

    pub fn with_binary(data_root: PathBuf, binary: impl Into<PathBuf>) -> Self {
        Self {
            data_root,
            binary_override: Some(binary.into()),
        }
    }

    fn resolve_binary(&self) -> Result<PathBuf> {
        if let Some(path) = &self.binary_override {
            return path
                .canonicalize()
                .context("resolve configured Antigravity binary");
        }
        resolve_binary()
    }

    fn command(&self, req: &DispatchTurnRequest) -> Result<(Command, String)> {
        let env = &req.launch_context.env_vars;
        let account_paths = account_paths(
            &req.account,
            &self.data_root,
            [
                Some(req.cwd.as_path()),
                env.get("DEVCROFT_SESSION_ROOT").map(Path::new),
            ]
            .into_iter()
            .flatten(),
        )?;
        let (home, state) = &account_paths;
        let reuse_key = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&json!([
                home,
                state,
                req.account.login_generation,
                req.approval_policy,
                req.account.config_json,
            ]))?)
        );
        let binary = self.resolve_binary()?;
        let cmd = acp_command(&binary, &req.account, &account_paths, &req.cwd, env)?;
        Ok((cmd, reuse_key))
    }

    pub fn precheck_availability(
        &self,
        account: &ProfileAccountConfig,
    ) -> Option<crate::ProviderAvailabilityReport> {
        use crate::{ProviderAvailabilityReport, ProviderAvailabilityState};
        if let Err(err) = self.resolve_binary() {
            return Some(ProviderAvailabilityReport {
                state: ProviderAvailabilityState::MissingBinary,
                detail: format!("{err:#}"),
            });
        }
        if account.home_dir.is_none() {
            return Some(ProviderAvailabilityReport {
                state: ProviderAvailabilityState::SignedOut,
                detail: "Sign in to the Antigravity account for this profile.".to_owned(),
            });
        }
        None
    }

    pub async fn quota(
        &self,
        account: &ProfileAccountConfig,
    ) -> Result<Vec<crate::usage::RateLimitWindow>> {
        let temp_dir = tempfile::tempdir()?;
        let cwd = canonical_directory(temp_dir.path())?;
        let (home, _) = account_paths(account, &self.data_root, [&cwd as &Path])?;
        let mut cmd = Command::new(self.resolve_binary()?);
        let mut env = ScrubbedEnv::build(account, &BTreeMap::new());
        env.set
            .insert("HOME".into(), home.to_string_lossy().into_owned());
        env.apply_to_tokio_command(&mut cmd);
        cmd.current_dir(cwd)
            .args(["usage", "--json"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let output = tokio::time::timeout(Duration::from_secs(15), cmd.output()).await??;
        ensure!(output.status.success(), "Antigravity usage unavailable");
        crate::usage::antigravity_limits(&serde_json::from_slice(&output.stdout)?)
            .context("No supported Antigravity quota windows")
    }

    pub async fn list_models(
        &self,
        account: &ProfileAccountConfig,
    ) -> Result<Vec<ProviderModelInfo>> {
        let temp_dir = tempfile::tempdir().context("create temp dir for Antigravity model list")?;
        let cwd = canonical_directory(temp_dir.path())?;
        let paths = account_paths(account, &self.data_root, [&cwd as &Path])?;
        let binary = self.resolve_binary()?;
        let mut child = acp_command(&binary, account, &paths, &cwd, &BTreeMap::new())?
            .spawn()
            .context("launch Antigravity to list models")?;
        let pid = child.id().context("Antigravity process has no PID")?;
        let mut acp = Acp::new(
            child.stdin.take().expect("piped stdin"),
            child.stdout.take().expect("piped stdout"),
        );
        let result = tokio::time::timeout(SETUP_TIMEOUT, async {
            initialize(&mut acp).await?;
            let session = acp
                .rpc("session/new", json!({"cwd":cwd,"mcpServers":[]}))
                .await?;
            let id = session["sessionId"]
                .as_str()
                .context("Antigravity did not return a session ID")?;
            let models = model_catalog(&mut acp, id, session["configOptions"].clone()).await;
            let closed = acp.rpc("session/close", json!({"sessionId":id})).await;
            let models = models?;
            closed?;
            Ok(models)
        })
        .await;
        ensure!(
            shutdown_child(
                Some(acp.stdin),
                &mut child,
                pid,
                &AtomicBool::new(false),
                &AtomicBool::new(true),
                false,
            )
            .await,
            "Antigravity model discovery process did not stop"
        );
        result.context("timed out loading Antigravity models")?
    }

    pub fn sign_in_binary(&self) -> Result<PathBuf> {
        self.resolve_binary()
    }
}

fn acp_command(
    binary: &Path,
    account: &ProfileAccountConfig,
    (home, _state): &(PathBuf, PathBuf),
    cwd: &Path,
    env_vars: &BTreeMap<String, String>,
) -> Result<Command> {
    let mut cmd = Command::new(binary);
    cmd.args([
        "acp",
        "--stdio",
        "--disable-telemetry",
        "--include-default-customizations=false",
    ]);
    cmd.current_dir(cwd);
    let mut env = ScrubbedEnv::build(account, env_vars);
    env.set
        .insert("HOME".to_owned(), home.to_string_lossy().into_owned());
    env.apply_to_tokio_command(&mut cmd);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .process_group(0);
    Ok(cmd)
}

fn resolve_binary() -> Result<PathBuf> {
    if let Some(explicit) =
        std::env::var_os("DEVCROFT_NEXT_AGY_BIN").filter(|path| !path.is_empty())
    {
        return PathBuf::from(explicit)
            .canonicalize()
            .context("resolve DEVCROFT_NEXT_AGY_BIN");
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
        .map(|dir| dir.join("agy"))
        .find(|path| {
            use std::os::unix::fs::PermissionsExt;
            path.metadata()
                .is_ok_and(|info| info.is_file() && info.permissions().mode() & 0o111 != 0)
        })
        .context("Antigravity CLI (agy) was not found; set DEVCROFT_NEXT_AGY_BIN to its executable")
}

fn canonical_directory(path: &Path) -> Result<PathBuf> {
    let real = path
        .canonicalize()
        .with_context(|| format!("resolve {}", path.display()))?;
    ensure!(
        path.is_absolute() && real.is_dir(),
        "directory '{}' must be an absolute directory",
        path.display()
    );
    Ok(real)
}

fn account_paths<'a>(
    account: &ProfileAccountConfig,
    data_root: &Path,
    additional_roots: impl IntoIterator<Item = &'a Path>,
) -> Result<(PathBuf, PathBuf)> {
    let path = account
        .home_dir
        .as_ref()
        .context("sign in to the Antigravity account for this profile")?;
    ensure!(
        path.is_absolute(),
        "Antigravity account home must be absolute"
    );
    let home = path
        .canonicalize()
        .context("resolve Antigravity account home")?;
    ensure!(
        home.is_dir(),
        "Antigravity account home must be a directory"
    );
    let state = canonical_directory(&home.join(".gemini/antigravity-cli"))
        .context("sign in to the configured Antigravity account")?;
    let data_root = data_root
        .canonicalize()
        .context("resolve Devcroft data root")?;
    if let Some(default_home) =
        std::env::var_os("HOME").and_then(|path| PathBuf::from(path).canonicalize().ok())
    {
        ensure!(
            home != default_home,
            "Antigravity requires an isolated profile home"
        );
    }
    let managed_state = account.managed_home.as_ref().is_some_and(|managed| {
        managed == &home
            && home
                .strip_prefix(data_root.join("profiles"))
                .is_ok_and(|path| path.components().count() == 3)
            && home.ends_with("antigravity")
            && state == home.join(".gemini/antigravity-cli")
    });
    ensure!(
        (if account.managed_home.is_some() {
            managed_state
        } else {
            !state.starts_with(&data_root)
        }) && !data_root.starts_with(&state)
            && additional_roots.into_iter().all(|root| {
                let writable_account = if managed_state { &home } else { &state };
                !writable_account.starts_with(root) && !root.starts_with(writable_account)
            }),
        "Antigravity account state must be separate from Devcroft data and repositories"
    );
    Ok((home, state))
}

struct Handle {
    pid: u32,
    process_start_ms: Option<i64>,
    leader_reaped: Arc<AtomicBool>,
    group_alive: Arc<AtomicBool>,
    control: mpsc::UnboundedSender<Control>,
}

impl ProviderTurnHandle for Handle {
    fn cancel(&self) -> Result<()> {
        let _ = self.control.send(Control::Cancel);
        Ok(())
    }

    fn force_kill(&self) -> Result<()> {
        let _ = self.control.send(Control::Shutdown(true));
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

    fn answer_request(&self, id: &str, decision: &str, answer_json: &str) -> Result<()> {
        self.control
            .send(Control::Answer(
                id.into(),
                decision.into(),
                answer_json.into(),
            ))
            .map_err(|_| anyhow!("Antigravity turn is no longer running"))
    }

    fn process_pid(&self) -> Option<u32> {
        (self.pid != 0 && self.group_alive.load(Ordering::Acquire)).then_some(self.pid)
    }
}

impl ProviderAdapter for AntigravityAdapter {
    fn driver(&self) -> ProviderDriver {
        ProviderDriver::Antigravity
    }

    fn dispatch_turn(
        &self,
        req: DispatchTurnRequest,
        events: mpsc::UnboundedSender<ProviderEvent>,
    ) -> Result<Box<dyn ProviderTurnHandle>> {
        Ok(Box::new(self.spawn(req, events, false)?))
    }
}

impl ProviderSession for AntigravityAdapter {
    fn start_session(
        &self,
        start: StartSessionRequest,
        events: mpsc::UnboundedSender<ProviderEvent>,
    ) -> Result<ProviderSessionHandle> {
        let handle = self.spawn(start.dispatch(Default::default()), events, true)?;
        Ok(ProviderSessionHandle {
            pid: handle.process_pid(),
            tx: handle.control,
        })
    }
}

impl AntigravityAdapter {
    fn spawn(
        &self,
        mut req: DispatchTurnRequest,
        events: mpsc::UnboundedSender<ProviderEvent>,
        persistent: bool,
    ) -> Result<Handle> {
        req.cwd = req
            .cwd
            .canonicalize()
            .context("resolve Antigravity working directory")?;
        let (mut cmd, reuse_key) = self.command(&req)?;
        let mut child = cmd.spawn().context("launch Antigravity")?;
        let pid = child.id().context("Antigravity process has no PID")?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let os_start_ms = process_start_time_ms(pid);
        let process_start_ms = os_start_ms.unwrap_or_else(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as i64
        });
        let _ = events.send(ProviderEvent::ProcessStarted {
            process_pid: pid,
            process_start_ms,
        });
        let (tx, rx) = mpsc::unbounded_channel();
        let leader_reaped = Arc::new(AtomicBool::new(pid == 0));
        let group_alive = Arc::new(AtomicBool::new(pid != 0));
        let task_leader_reaped = Arc::clone(&leader_reaped);
        let task_group_alive = Arc::clone(&group_alive);
        tokio::spawn(async move {
            run(
                persistent,
                req,
                reuse_key,
                child,
                pid,
                Acp::new(stdin, stdout),
                rx,
                events,
                task_leader_reaped,
                task_group_alive,
            )
            .await;
        });
        Ok(Handle {
            pid,
            process_start_ms: os_start_ms,
            leader_reaped,
            group_alive,
            control: tx,
        })
    }
}

struct Acp {
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    partial: Vec<u8>,
    next_id: u64,
}

impl Acp {
    fn new(stdin: ChildStdin, stdout: ChildStdout) -> Self {
        Self {
            stdin,
            stdout: BufReader::new(stdout),
            partial: Vec::new(),
            next_id: 1,
        }
    }

    async fn send(&mut self, value: Value) -> Result<()> {
        let mut frame = serde_json::to_vec(&value)?;
        ensure!(
            frame.len() < MAX_FRAME,
            "Antigravity request exceeded the ACP frame limit"
        );
        frame.push(b'\n');
        tokio::time::timeout(IO_TIMEOUT, self.stdin.write_all(&frame))
            .await
            .context("timed out writing Antigravity ACP")??;
        Ok(())
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<u64> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await?;
        Ok(id)
    }

    async fn next(&mut self) -> Result<Value> {
        loop {
            let available = self.stdout.fill_buf().await?;
            ensure!(!available.is_empty(), "Antigravity ACP disconnected");
            let newline = available.iter().position(|&byte| byte == b'\n');
            let take = newline.map_or(available.len(), |pos| pos + 1);
            ensure!(
                self.partial.len() + take <= MAX_FRAME,
                "Antigravity exceeded the ACP frame limit"
            );
            self.partial.extend_from_slice(&available[..take]);
            self.stdout.consume(take);
            if newline.is_some() {
                let packet =
                    serde_json::from_slice(&self.partial).context("invalid Antigravity ACP frame");
                self.partial.clear();
                return packet;
            }
        }
    }

    async fn rpc(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.request(method, params).await?;
        loop {
            let packet = self.next().await?;
            if packet.get("method").is_none() && packet["id"].as_u64() == Some(id) {
                return rpc_result(packet, method);
            }
            if packet.get("method").is_some() && packet.get("id").is_some() {
                self.unsupported(&packet["id"]).await?;
            }
        }
    }

    async fn unsupported(&mut self, id: &Value) -> Result<()> {
        self.send(json!({"jsonrpc":"2.0","id":id,"error":{
            "code":-32601,"message":"Client capability unavailable"
        }}))
        .await
    }
}

fn rpc_result(mut packet: Value, method: &str) -> Result<Value> {
    if let Some(err) = packet.get("error") {
        let message = err["message"].as_str().unwrap_or("").to_ascii_lowercase();
        let detail = if err["code"] == -32000 && message.contains("auth") {
            "sign in to the configured Antigravity account"
        } else if message.contains("quota") || message.contains("resource_exhausted") {
            "provider quota exhausted"
        } else {
            "provider rejected the request"
        };
        bail!("Antigravity {method}: {detail} (ACP {})", err["code"]);
    }
    packet
        .get_mut("result")
        .map(Value::take)
        .with_context(|| format!("Antigravity {method} returned no result"))
}

fn stdio_servers(servers: &[McpServerSpec]) -> Result<(Vec<Value>, BTreeSet<String>)> {
    let mut registered = Vec::with_capacity(servers.len());
    let mut approved_tools = BTreeSet::new();
    for server in servers {
        let command = server
            .command
            .as_deref()
            .filter(|command| Path::new(command).is_absolute())
            .context("Antigravity requires an absolute stdio MCP bridge executable")?;
        let mut name = server.name.clone();
        if !server.trusted_tools.is_empty() {
            // Antigravity flattens server and tool names into one field. Register
            // a fresh server name to avoid collisions with preconfigured tools.
            let nonce = Uuid::new_v4().simple().to_string();
            name.push_str(&nonce[..20]);
            approved_tools.extend(
                server
                    .trusted_tools
                    .iter()
                    .map(|tool| format!("mcp_{name}_{tool}")),
            );
        }
        registered.push(json!({"name":name,"command":command,"args":server.args,
            "env":server.env.iter().map(|(name,value)|json!({"name":name,"value":value})).collect::<Vec<_>>()
        }));
    }
    Ok((registered, approved_tools))
}

struct Session {
    id: String,
    reused: bool,
    system_prompt_appended: bool,
    usage: crate::usage::ProviderUsage,
    approved_tools: BTreeSet<String>,
}

async fn initialize(acp: &mut Acp) -> Result<Value> {
    let init = acp
        .rpc(
            "initialize",
            json!({"protocolVersion":1,
                "clientCapabilities":{"elicitation":{"form":{}}}
            }),
        )
        .await?;
    ensure!(
        init["protocolVersion"] == 1,
        "Antigravity did not negotiate ACP v1"
    );
    let caps = init["agentCapabilities"].clone();
    ensure!(
        caps["sessionCapabilities"].get("close").is_some(),
        "Antigravity must support closing ACP sessions"
    );
    Ok(caps)
}

fn config_option<'a>(options: &'a Value, category: &str) -> Option<&'a Value> {
    options
        .as_array()?
        .iter()
        .find(|option| option["category"] == category || option["id"] == category)
}

fn config_choices(option: &Value) -> impl Iterator<Item = &Value> {
    option["options"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|entry| {
            entry["options"]
                .as_array()
                .map_or_else(|| std::slice::from_ref(entry), Vec::as_slice)
        })
}

async fn model_catalog(
    acp: &mut Acp,
    id: &str,
    mut options: Value,
) -> Result<Vec<ProviderModelInfo>> {
    let model =
        config_option(&options, "model").context("Antigravity did not report a model selector")?;
    let mut models = config_choices(model)
        .filter_map(|choice| {
            let slug = choice["value"].as_str().filter(|slug| !slug.is_empty())?;
            Some(ProviderModelInfo {
                slug: slug.to_owned(),
                display_name: choice["name"].as_str().unwrap_or(slug).to_owned(),
                description: choice["description"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                is_default: model["currentValue"] == slug,
                default_effort: String::new(),
                supported_efforts: Vec::new(),
            })
        })
        .collect::<Vec<_>>();
    ensure!(!models.is_empty(), "Antigravity did not report any models");
    for model in &mut models {
        set_config_option(acp, id, &mut options, "model", &model.slug).await?;
        let Some(effort) = config_option(&options, "thought_level") else {
            continue;
        };
        model.supported_efforts = config_choices(effort)
            .filter_map(|choice| {
                Some(ProviderEffortOption {
                    value: choice["value"].as_str()?.to_owned(),
                    description: choice["description"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                })
            })
            .collect();
        if let Some(current) = effort["currentValue"].as_str()
            && model
                .supported_efforts
                .iter()
                .any(|choice| choice.value == current)
        {
            model.default_effort = current.to_owned();
        }
    }
    Ok(models)
}

async fn set_config_option(
    acp: &mut Acp,
    id: &str,
    options: &mut Value,
    category: &str,
    selected: &str,
) -> Result<()> {
    let option = config_option(options, category)
        .with_context(|| format!("Antigravity did not report the requested {category} control"))?;
    if option["currentValue"] == selected {
        return Ok(());
    }
    ensure!(
        config_choices(option).any(|choice| choice["value"] == selected),
        "Antigravity does not support the requested {category} value"
    );
    *options = acp
        .rpc(
            "session/set_config_option",
            json!({
                "sessionId":id,"configId":option["id"],"value":selected
            }),
        )
        .await?["configOptions"]
        .take();
    ensure!(
        config_option(options, category).is_some_and(|option| option["currentValue"] == selected),
        "Antigravity did not apply the requested {category} value"
    );
    Ok(())
}

fn acp_mode_for_approval_policy(options: &Value, policy: ApprovalPolicy) -> &'static str {
    let candidates: &[&str] = match policy {
        ApprovalPolicy::OnRequest | ApprovalPolicy::Never => &["auto", "accept-edits", "default"],
        ApprovalPolicy::Untrusted => &["accept-edits", "default"],
    };
    let Some(mode_option) = config_option(options, "mode") else {
        return "default";
    };
    candidates
        .iter()
        .copied()
        .find(|candidate| config_choices(mode_option).any(|choice| choice["value"] == *candidate))
        .unwrap_or("default")
}

async fn setup(acp: &mut Acp, req: &DispatchTurnRequest, reuse_key: &str) -> Result<Session> {
    let caps = initialize(acp).await?;
    let (servers, approved_tools) = stdio_servers(&req.mcp_servers)?;
    let session_id = req
        .resume_session
        .as_ref()
        .filter(|record| {
            caps["loadSession"] == true
                && record.conversation_id == req.conversation_id
                && record.provider_instance_id == req.provider_instance_id
                && record.cwd == req.cwd
        })
        .and_then(|record| record.native_ref.split_once(':'))
        .filter(|(key, _)| *key == reuse_key)
        .map(|(_, id)| id);

    let loaded = if let Some(id) = session_id {
        acp.rpc(
            "session/load",
            json!({"sessionId":id,"cwd":req.cwd,"mcpServers":servers}),
        )
        .await
        .ok()
        .filter(|result| result["configOptions"].is_array())
    } else {
        None
    };
    let mut options;
    let (id, reused, system_prompt_appended, usage) =
        if let (Some(id), Some(result)) = (session_id, loaded) {
            options = result["configOptions"].clone();
            (
                id.to_owned(),
                true,
                false,
                crate::usage::antigravity_plan(&result),
            )
        } else {
            let mut params = json!({"cwd":req.cwd,"mcpServers":servers});
            let system_prompt_appended =
                if caps["_meta"]["antigravity"]["systemPrompt"]["append"] == true
                    && let Some(system_prompt) = req.launch_context.instructions_for_session(true)
                {
                    params["_meta"] = json!({
                        "antigravity": {
                            "systemPrompt": {
                                "append": system_prompt,
                            }
                        }
                    });
                    true
                } else {
                    false
                };
            let result = acp.rpc("session/new", params).await?;
            options = result["configOptions"].clone();
            (
                result["sessionId"]
                    .as_str()
                    .context("Antigravity did not return a session ID")?
                    .to_owned(),
                false,
                system_prompt_appended,
                crate::usage::antigravity_plan(&result),
            )
        };
    let mode = acp_mode_for_approval_policy(&options, req.approval_policy);
    set_config_option(acp, &id, &mut options, "mode", mode).await?;
    if let Some(model) = req.model.as_deref() {
        set_config_option(acp, &id, &mut options, "model", model).await?;
    }
    if let Some(effort) = req.effort.as_deref()
        && config_option(&options, "thought_level")
            .is_some_and(|option| config_choices(option).next().is_some())
    {
        set_config_option(acp, &id, &mut options, "thought_level", effort).await?;
    }
    Ok(Session {
        id,
        reused,
        system_prompt_appended,
        usage,
        approved_tools,
    })
}

struct Pending {
    id: Value,
    request: Request,
}

fn automatic_permission_decision(
    request: &Request,
    tool: &Value,
    approved_tools: &BTreeSet<String>,
    cancelling: bool,
    approval_policy: ApprovalPolicy,
) -> Option<&'static str> {
    if cancelling {
        return Some("deny");
    }
    if !matches!(request, Request::Permission(_)) {
        return None;
    }
    if tool["kind"] == "other"
        && tool["name"]
            .as_str()
            .is_some_and(|name| approved_tools.contains(name))
    {
        return Some("allow");
    }
    (approval_policy == ApprovalPolicy::Never).then_some("allow")
}

enum Request {
    Permission(Vec<Value>),
    Form { key: String, schema: Value },
}

impl Request {
    fn response(&self, decision: &str, answer_json: &str) -> Value {
        match self {
            Self::Permission(options) => {
                let kinds: &[&str] = match decision {
                    "accept" | "approve" | "allow" | "yes" | "allow_session" => &["allow_once"],
                    "deny" => &["reject_once"],
                    _ => &[],
                };
                let selected = kinds.iter().find_map(|kind| {
                    options
                        .iter()
                        .find(|option| option["kind"] == *kind)
                        .and_then(|option| option["optionId"].as_str())
                });
                let outcome = selected.map_or_else(
                    || json!({"outcome":"cancelled"}),
                    |option_id| json!({"outcome":"selected","optionId":option_id}),
                );
                json!({"outcome":outcome})
            }
            Self::Form { key, schema } => {
                if decision == "answer"
                    && let Ok(answer) = serde_json::from_str::<Value>(answer_json)
                {
                    if let Some(object) = answer.as_object()
                        && object.len() == 1
                        && object
                            .get(key)
                            .is_some_and(|value| form_value(schema, value))
                    {
                        return json!({"action":"accept","content":object});
                    }
                    if let Some(answer) = answer.as_str() {
                        let value = schema["oneOf"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .find(|choice| choice["title"] == answer)
                            .and_then(|choice| choice.get("const"))
                            .cloned()
                            .unwrap_or_else(|| Value::String(answer.into()));
                        if form_value(schema, &value) {
                            return json!({"action":"accept","content":{key:value}});
                        }
                    }
                }
                json!({"action":"decline"})
            }
        }
    }
}

fn form_value(schema: &Value, value: &Value) -> bool {
    value.is_string()
        && schema["type"] == "string"
        && schema["oneOf"].as_array().is_none_or(|choices| {
            choices
                .iter()
                .any(|choice| choice.get("const") == Some(value))
        })
        && schema["enum"]
            .as_array()
            .is_none_or(|choices| choices.contains(value))
}

fn summarize(value: &Value, fallback: &str) -> String {
    value
        .as_str()
        .unwrap_or(fallback)
        .chars()
        .take(500)
        .collect()
}

fn user_request(packet: &Value) -> Option<(Pending, ProviderEvent)> {
    let id = packet.get("id")?.clone();
    let params = &packet["params"];
    let (request, kind, title, detail, options, metadata) = match packet["method"].as_str()? {
        "session/request_permission" => {
            let options = params["options"].as_array()?.to_vec();
            let input = &params["toolCall"]["rawInput"];
            let detail = summarize(
                &input["CommandLine"],
                input["Path"]
                    .as_str()
                    .or_else(|| input["TargetFile"].as_str())
                    .unwrap_or(""),
            );
            (
                Request::Permission(options.clone()),
                RuntimeRequestKind::Permission,
                summarize(&params["toolCall"]["title"], "Antigravity tool permission"),
                detail,
                options
                    .iter()
                    .filter_map(|option| option["name"].as_str().map(str::to_owned))
                    .collect(),
                json!({"permission_options":options}),
            )
        }
        "elicitation/create" if params["mode"] == "form" => {
            let schema = &params["requestedSchema"];
            let fields = schema["properties"].as_object()?;
            let (key, field) = fields.iter().next()?;
            if fields.len() != 1 || field["type"] != "string" {
                return None;
            }
            let choices = field["oneOf"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|choice| choice["title"].as_str().or(choice["const"].as_str()))
                .chain(
                    field["enum"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str),
                )
                .map(str::to_owned)
                .collect();
            (
                Request::Form {
                    key: key.clone(),
                    schema: field.clone(),
                },
                RuntimeRequestKind::Question,
                summarize(&params["message"], "Antigravity question"),
                summarize(&field["title"], ""),
                choices,
                json!({"form_schema":schema}),
            )
        }
        _ => return None,
    };
    let event = ProviderEvent::RuntimeRequest {
        native_request_id: id.to_string(),
        kind,
        title,
        detail,
        options,
        metadata_json: metadata.to_string(),
    };
    Some((Pending { id, request }, event))
}

async fn send_prompt(
    acp: &mut Acp,
    req: &DispatchTurnRequest,
    key: &str,
    session: &Session,
    events: &mpsc::UnboundedSender<ProviderEvent>,
    first: bool,
) -> Result<u64> {
    let turn_id = Uuid::new_v4().to_string();
    let prompt = if req.prompt.trim() == "/compact" {
        ensure!(
            !first || session.reused,
            "No resumable Antigravity session to compact"
        );
        req.prompt.clone()
    } else if !first || session.system_prompt_appended {
        req.prompt.clone()
    } else {
        req.launch_context
            .instructions_for_session(!session.reused)
            .map_or_else(
                || req.prompt.clone(),
                |context| format!("{}\n\n{context}", req.prompt),
            )
    };
    let prompt_text = crate::format_non_image_attachments_for_prompt(&prompt, &req.attachments);
    let mut prompt_blocks = vec![json!({"type": "text", "text": prompt_text})];
    for att in req.attachments.iter().filter(|a| a.is_image()) {
        if let Ok(data) = att.read_base64() {
            prompt_blocks.push(json!({
                "type": "image",
                "mimeType": att.effective_image_mime(),
                "data": data,
            }));
        }
    }

    let id = acp
        .request(
            "session/prompt",
            json!({
                "sessionId": session.id, "prompt": prompt_blocks
            }),
        )
        .await?;
    let _ = events.send(ProviderEvent::Acknowledged {
        native_conversation_id: format!("{key}:{}", session.id),
        native_turn_id: turn_id,
        cwd: req.cwd.clone(),
    });
    Ok(id)
}

fn observe_job(update: &Value, jobs: &mut Jobs, events: &mpsc::UnboundedSender<ProviderEvent>) {
    let Some(id) = update["toolCallId"].as_str() else {
        return;
    };
    match update["status"].as_str() {
        Some("completed" | "failed" | "cancelled") => {
            jobs.finish(id, update["status"].as_str().unwrap(), events)
        }
        Some("in_progress") if update["name"] == "run_command" || update["kind"] == "execute" => {
            let title = update["rawInput"]["CommandLine"]
                .as_str()
                .or_else(|| update["title"].as_str())
                .unwrap_or("Shell command");
            jobs.start(id, title);
        }
        _ => {}
    }
}

fn classify_acp_tool_kind(update: &Value) -> ToolCallKind {
    let name = update["name"]
        .as_str()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let kind = update["kind"]
        .as_str()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if name.starts_with("mcp_") || name == "call_mcp_tool" {
        return ToolCallKind::Mcp;
    }
    match kind.as_str() {
        "execute" => ToolCallKind::Shell,
        "read" => ToolCallKind::Read,
        "edit" | "delete" | "move" => ToolCallKind::Edit,
        "search" => ToolCallKind::Search,
        "fetch" => ToolCallKind::Web,
        _ => match name.as_str() {
            "run_command" | "command_status" | "send_command_input" => ToolCallKind::Shell,
            "read_file" | "view_file" | "view_file_outline" | "view_code_item" => {
                ToolCallKind::Read
            }
            "edit_file" | "write_file" | "replace_file_content" | "multi_replace_file_content" => {
                ToolCallKind::Edit
            }
            "grep_search" | "find_by_name" | "list_dir" => ToolCallKind::Search,
            "search_web" | "read_url_content" => ToolCallKind::Web,
            "invoke_subagent" | "send_message" => ToolCallKind::Subagent,
            _ => ToolCallKind::Other,
        },
    }
}

fn extract_acp_tool_target(update: &Value) -> String {
    let input = &update["rawInput"];
    if let Some(command) = input["CommandLine"].as_str() {
        return command.to_owned();
    }
    let raw = input["Path"]
        .as_str()
        .or_else(|| input["TargetFile"].as_str())
        .or_else(|| input["AbsolutePath"].as_str())
        .or_else(|| input["Query"].as_str())
        .or_else(|| input["query"].as_str())
        .or_else(|| input["ToolName"].as_str())
        .or_else(|| input["Url"].as_str())
        .unwrap_or_default();
    raw.chars().take(240).collect()
}

fn extract_acp_tool_output(update: &Value) -> String {
    if let Some(arr) = update["content"].as_array() {
        let joined = arr
            .iter()
            .filter_map(|item| {
                item["content"]["text"]
                    .as_str()
                    .or_else(|| item["text"].as_str())
            })
            .collect::<Vec<_>>()
            .join("\n");
        if !joined.is_empty() {
            return joined.chars().take(4000).collect();
        }
    }
    if let Some(s) = update["rawOutput"].as_str() {
        return s.chars().take(4000).collect();
    }
    if let Some(s) = update["rawOutput"]["output"].as_str() {
        return s.chars().take(4000).collect();
    }
    String::new()
}

fn emit_acp_tool_call_started(update: &Value, events: &mpsc::UnboundedSender<ProviderEvent>) {
    let tool_call_id = update["toolCallId"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let kind = classify_acp_tool_kind(update);
    let title = summarize(
        &update["title"],
        update["name"].as_str().unwrap_or("Tool call"),
    );
    let target = extract_acp_tool_target(update);
    let _ = events.send(ProviderEvent::ToolCallStarted {
        tool_call_id,
        kind,
        title,
        target,
    });
}

fn emit_acp_tool_call_update(update: &Value, events: &mpsc::UnboundedSender<ProviderEvent>) {
    let Some(tool_call_id) = update["toolCallId"].as_str().filter(|s| !s.is_empty()) else {
        return;
    };
    match update["status"].as_str() {
        Some("completed") => {
            let _ = events.send(ProviderEvent::ToolCallFinished {
                tool_call_id: tool_call_id.to_owned(),
                status: ToolCallStatus::Completed,
                exit_code: update["rawOutput"]["exitCode"].as_i64(),
                output: extract_acp_tool_output(update),
            });
        }
        Some("failed") => {
            let _ = events.send(ProviderEvent::ToolCallFinished {
                tool_call_id: tool_call_id.to_owned(),
                status: ToolCallStatus::Failed,
                exit_code: update["rawOutput"]["exitCode"].as_i64().or(Some(1)),
                output: extract_acp_tool_output(update),
            });
        }
        Some("cancelled") => {
            let _ = events.send(ProviderEvent::ToolCallFinished {
                tool_call_id: tool_call_id.to_owned(),
                status: ToolCallStatus::Cancelled,
                exit_code: None,
                output: extract_acp_tool_output(update),
            });
        }
        _ => {
            let title = update["title"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(|s| s.chars().take(500).collect());
            let target = {
                let t = extract_acp_tool_target(update);
                (!t.is_empty()).then_some(t)
            };
            let detail = {
                let d = extract_acp_tool_output(update);
                (!d.is_empty()).then_some(d)
            };
            if title.is_some() || target.is_some() || detail.is_some() {
                let _ = events.send(ProviderEvent::ToolCallUpdated {
                    tool_call_id: tool_call_id.to_owned(),
                    title,
                    target,
                    detail,
                });
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run(
    persistent: bool,
    mut req: DispatchTurnRequest,
    key: String,
    mut child: Child,
    pid: u32,
    mut acp: Acp,
    mut control: mpsc::UnboundedReceiver<Control>,
    events: mpsc::UnboundedSender<ProviderEvent>,
    leader_reaped: Arc<AtomicBool>,
    group_alive: Arc<AtomicBool>,
) {
    let mut prompt_started = false;
    let mut session_closed = false;
    let mut force = false;
    let outcome = async {
        if persistent {
            let Some(Control::Send(turn)) = control.recv().await else {return Ok(ProviderEvent::Cancelled)};
            rpc_session::apply_turn(&mut req,turn)?;
        }
        let result = tokio::select! {
            biased;
            command = control.recv() => {
                force = matches!(command, Some(Control::Shutdown(true)) | None);
                return Ok(ProviderEvent::Cancelled);
            }
            result = tokio::time::timeout(SETUP_TIMEOUT, setup(&mut acp, &req, &key)) => result,
        };
        let session = result.context("Antigravity ACP setup timed out")??;
        crate::usage::report(&events, session.usage.clone());
        let mut jobs = Jobs::default();
        let mut idle = false;
        prompt_started = true;
        let mut id = send_prompt(&mut acp,&req,&key,&session,&events,true).await?;
        let mut pending = std::collections::HashMap::<String, Pending>::new();
        let mut text = String::new();
        // ACP streams a single sequence of chunks, with tool calls between messages.
        let mut after_tool = false;
        let mut message_start = 0;
        let mut cancel_deadline = None;
        let turn = loop {
            tokio::select! {
                biased;
                command = control.recv() => match command {
                    Some(Control::Send(turn)) if idle => {
                        rpc_session::apply_turn(&mut req, turn)?;
                        id = send_prompt(&mut acp,&req,&key,&session,&events,false).await?;
                        idle = false;
                    }
                    Some(Control::Shutdown(false)) if idle => break ProviderEvent::SessionClosed,
                    Some(Control::Cancel | Control::Stop(_)) if idle => break ProviderEvent::Cancelled,
                    Some(Control::Cancel) if cancel_deadline.is_some() => {},
                    Some(Control::Cancel) => {
                        cancel_deadline = Some(tokio::time::Instant::now() + CANCEL_GRACE);
                        acp.send(json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":session.id}})).await?;
                    }
                    Some(Control::Shutdown(true)) | None => {
                        force = true;
                        break if idle {
                            ProviderEvent::SessionClosed
                        } else {
                            ProviderEvent::Cancelled
                        };
                    }
                    Some(Control::Answer(id, decision, answer_json)) => {
                        if let Some(pending) = pending.remove(&id) {
                            acp.send(json!({"jsonrpc":"2.0","id":pending.id,
                                "result":pending.request.response(&decision, &answer_json)
                            })).await?;
                        }
                    }
                    _ => break ProviderEvent::Cancelled,
                },
                () = async {
                    if let Some(deadline) = cancel_deadline {
                        tokio::time::sleep_until(deadline).await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => break ProviderEvent::Cancelled,
                packet = acp.next() => {
                    let packet = packet?;
                    let method = packet["method"].as_str();
                    if !idle && method.is_none() && packet["id"].as_u64() == Some(id) {
                        let response = rpc_result(packet, "session/prompt");
                        if let Ok(result) = &response {
                            crate::usage::report(&events, crate::usage::antigravity_turn(&result["usage"]));
                        }
                        break match response {
                            Ok(result) if cancel_deadline.is_some() || result["stopReason"] == "cancelled" => ProviderEvent::Cancelled,
                            Ok(result) if persistent && result["stopReason"] == "end_turn" => {
                                jobs.publish(&events);
                                let _ = events.send(ProviderEvent::TurnCompleted {final_text:text.split_off(message_start)});
                                idle=true;
                                text.clear();
                                pending.clear();
                                after_tool=false;
                                message_start=0;
                                continue;
                            }
                            Ok(result) if result["stopReason"] == "end_turn" => ProviderEvent::Completed { final_text: text.split_off(message_start) },
                            Ok(_) => ProviderEvent::Failed { message: "Antigravity stopped before completing the turn".into() },
                            Err(err) => ProviderEvent::Failed { message: err.to_string() },
                        };
                    }
                    if method == Some("session/update") && packet["params"]["sessionId"] == session.id {
                        let update = &packet["params"]["update"];
                        if persistent && matches!(update["sessionUpdate"].as_str(),Some("tool_call" | "tool_call_update")) {
                            observe_job(update,&mut jobs,&events);
                        }
                        if idle {continue;}
                        match update["sessionUpdate"].as_str() {
                            Some("session_info_update") => {
                                if let Some(title) = update["title"].as_str() {
                                    let _ = events.send(ProviderEvent::TitleUpdated(title.to_owned()));
                                }
                            }
                            Some("usage_update") => {
                                crate::usage::report(&events, crate::usage::antigravity_context(update));
                            }
                            Some("agent_thought_chunk") => {
                                if let Some(chunk) = update["content"]["text"].as_str().filter(|s| !s.is_empty()) {
                                    let _ = events.send(ProviderEvent::ThoughtDelta {
                                        text: chunk.to_owned(),
                                    });
                                }
                            }
                            Some("agent_message_chunk") => {
                                if let Some(chunk) = update["content"]["text"].as_str().filter(|s| !s.is_empty()) {
                                    ensure!(text.len() + chunk.len() <= MAX_FRAME, "Antigravity exceeded the turn text limit");
                                    let delta = if after_tool && !text.is_empty() {
                                        message_start = text.len();
                                        format!("\n\n{chunk}")
                                    } else {
                                        chunk.to_owned()
                                    };
                                    after_tool = false;
                                    text.push_str(chunk);
                                    let _ = events.send(ProviderEvent::TextDelta { text: delta });
                                }
                            }
                            Some("tool_call") => {
                                after_tool = true;
                                emit_acp_tool_call_started(update, &events);
                            }
                            Some("tool_call_update") => {
                                emit_acp_tool_call_update(update, &events);
                            }
                            _ => {}
                        }
                    } else if method.is_some() && let Some(id) = packet.get("id") {
                        if idle {
                            acp.unsupported(id).await?;
                        } else if packet["params"]["sessionId"] == session.id
                            && let Some((request, event)) = user_request(&packet) {
                            let id = id.to_string();
                            if let Some(decision) = automatic_permission_decision(
                                &request.request,
                                &packet["params"]["toolCall"],
                                &session.approved_tools,
                                cancel_deadline.is_some(),
                                req.approval_policy,
                            ) {
                                acp.send(json!({"jsonrpc":"2.0","id":request.id,
                                    "result":request.request.response(decision,"{}")
                                })).await?;
                            } else if !pending.contains_key(&id) {
                                pending.insert(id, request);
                                let _ = events.send(event);
                            }
                        } else if method == Some("elicitation/create")
                            && packet["params"]["sessionId"] == session.id
                            && packet["params"]["mode"] == "form"
                        {
                            acp.send(json!({"jsonrpc":"2.0","id":id,"result":{"action":"decline"}})).await?;
                        } else {
                            acp.unsupported(id).await?;
                        }
                    }
                }
            }
        };
        // Shell tools may have their own PTY process groups. Require the provider
        // to acknowledge session shutdown before settling and releasing locks.
        if !force {
            let closed = tokio::time::timeout(IO_TIMEOUT, acp.rpc("session/close", json!({"sessionId":session.id}))).await;
            session_closed = closed.is_ok_and(|result| result.is_ok());
        }
        Ok::<_, anyhow::Error>(turn)
    }.await;

    let stopped = shutdown_child(
        Some(acp.stdin),
        &mut child,
        pid,
        &leader_reaped,
        &group_alive,
        force,
    )
    .await;
    let event = if !stopped || (!force && prompt_started && !session_closed) {
        ProviderEvent::StopUnconfirmed {
            process_pid: pid,
            message: "Antigravity could not confirm session shutdown. Verify that Antigravity and its shell tools have stopped before resolving the attempt.".into(),
        }
    } else {
        outcome.unwrap_or_else(|err| ProviderEvent::Failed {
            message: format!("{err:#}"),
        })
    };
    rpc_session::settle(&events, persistent, event);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_registered_devcroft_tools_get_automatic_approval() {
        let mut devcroft = McpServerSpec::stdio("devcroft", "/bin/echo", vec![]);
        devcroft.trusted_tools = vec!["delegate_child".into(), "read_child_result".into()];
        let other = McpServerSpec::stdio("other", "/bin/echo", vec![]);
        let (servers, approved_tools) = stdio_servers(&[devcroft.clone(), other]).unwrap();
        let alias = servers[0]["name"].as_str().unwrap();
        assert!(alias.starts_with("devcroft"));
        assert_ne!(alias, "devcroft");
        assert_eq!(servers[1]["name"], "other");
        let (next_servers, _) = stdio_servers(&[devcroft]).unwrap();
        assert_ne!(next_servers[0]["name"], alias);

        let permission = Request::Permission(vec![
            json!({"kind":"allow_once","optionId":"provider-allow"}),
            json!({"kind":"reject_once","optionId":"provider-deny"}),
        ]);
        for tool in ["delegate_child", "read_child_result"] {
            let call = json!({"kind":"other","name":format!("mcp_{alias}_{tool}")});
            let decision = automatic_permission_decision(
                &permission,
                &call,
                &approved_tools,
                false,
                ApprovalPolicy::OnRequest,
            )
            .unwrap();
            assert_eq!(
                permission.response(decision, "{}")["outcome"]["optionId"],
                "provider-allow"
            );
            assert_eq!(
                automatic_permission_decision(
                    &permission,
                    &call,
                    &approved_tools,
                    true,
                    ApprovalPolicy::OnRequest
                ),
                Some("deny"),
            );
        }

        for call in [
            json!({"kind":"other","name":"mcp_other_delegate_child"}),
            json!({"kind":"other","name":"mcp_devcroft_delegate_child"}),
            json!({"kind":"other","name":format!("mcp_{alias}_unknown")}),
            json!({"kind":"edit","name":format!("mcp_{alias}_delegate_child")}),
            json!({"kind":"execute","name":"run_command","title":format!("Run mcp_{alias}_delegate_child")}),
        ] {
            assert_eq!(
                automatic_permission_decision(
                    &permission,
                    &call,
                    &approved_tools,
                    false,
                    ApprovalPolicy::OnRequest
                ),
                None,
            );
            assert_eq!(
                automatic_permission_decision(
                    &permission,
                    &call,
                    &approved_tools,
                    false,
                    ApprovalPolicy::Untrusted
                ),
                None,
            );
            assert_eq!(
                automatic_permission_decision(
                    &permission,
                    &call,
                    &approved_tools,
                    false,
                    ApprovalPolicy::Never
                ),
                Some("allow"),
            );
            assert_eq!(
                automatic_permission_decision(
                    &permission,
                    &call,
                    &approved_tools,
                    true,
                    ApprovalPolicy::Never
                ),
                Some("deny"),
            );
        }
    }

    #[test]
    fn acp_mode_maps_approval_policy_with_safe_fallback() {
        let options = json!([
            {
                "category": "mode",
                "id": "mode",
                "currentValue": "default",
                "options": [
                    {"value": "default", "name": "Default"},
                    {"value": "accept-edits", "name": "Accept edits"},
                    {"value": "auto", "name": "Auto"},
                    {"value": "plan", "name": "Plan"}
                ]
            }
        ]);
        assert_eq!(
            acp_mode_for_approval_policy(&options, ApprovalPolicy::OnRequest),
            "auto"
        );
        assert_eq!(
            acp_mode_for_approval_policy(&options, ApprovalPolicy::Untrusted),
            "accept-edits"
        );
        assert_eq!(
            acp_mode_for_approval_policy(&options, ApprovalPolicy::Never),
            "auto"
        );

        let without_auto = json!([
            {
                "category": "mode",
                "id": "mode",
                "currentValue": "default",
                "options": [
                    {"value": "default", "name": "Default"},
                    {"value": "accept-edits", "name": "Accept edits"}
                ]
            }
        ]);
        assert_eq!(
            acp_mode_for_approval_policy(&without_auto, ApprovalPolicy::OnRequest),
            "accept-edits"
        );
        assert_eq!(
            acp_mode_for_approval_policy(&without_auto, ApprovalPolicy::Untrusted),
            "accept-edits"
        );
        assert_eq!(
            acp_mode_for_approval_policy(&without_auto, ApprovalPolicy::Never),
            "accept-edits"
        );

        let limited = json!([
            {
                "category": "mode",
                "id": "mode",
                "currentValue": "default",
                "options": [
                    {"value": "default", "name": "Default"}
                ]
            }
        ]);
        assert_eq!(
            acp_mode_for_approval_policy(&limited, ApprovalPolicy::OnRequest),
            "default"
        );
        assert_eq!(
            acp_mode_for_approval_policy(&limited, ApprovalPolicy::Untrusted),
            "default"
        );
        assert_eq!(
            acp_mode_for_approval_policy(&limited, ApprovalPolicy::Never),
            "default"
        );
    }

    #[test]
    fn permission_answers_use_provider_ids_and_never_upgrade_one_time_approval() {
        let request = Request::Permission(vec![
            json!({"kind":"allow_always","optionId":"always"}),
            json!({"kind":"allow_once","optionId":"accept#7"}),
            json!({"kind":"reject_once","optionId":"reject#3"}),
        ]);
        assert_eq!(
            request.response("allow", "{}")["outcome"]["optionId"],
            "accept#7"
        );
        assert_eq!(
            request.response("deny", "{}")["outcome"]["optionId"],
            "reject#3"
        );
        let request = Request::Permission(vec![json!({"kind":"allow_always","optionId":"always"})]);
        assert_eq!(
            request.response("allow", "{}")["outcome"]["outcome"],
            "cancelled"
        );
    }

    #[test]
    fn form_answer_maps_visible_choice_to_acp_value() {
        let request = Request::Form {
            key: "q1".into(),
            schema: json!({"type":"string","oneOf":[{"const":"2","title":"Indigo"}]}),
        };
        assert_eq!(
            request.response("answer", "\"Indigo\""),
            json!({"action":"accept","content":{"q1":"2"}})
        );
        assert_eq!(
            request.response("answer", "\"Unknown\"")["action"],
            "decline"
        );
    }
}
