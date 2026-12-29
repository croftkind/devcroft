use crate::{
    ProviderSession, ProviderSessionHandle, SessionCommand as Control, StartSessionRequest,
    rpc_session::{self, Jobs},
};
use crate::{
    encode_native_ref, parse_resumable_session_id, transport::*, turn_handle::ProcessHandle,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, atomic::AtomicBool},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::{
    io::BufReader,
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::mpsc,
};
use uuid::Uuid;

use crate::{
    ApprovalPolicy, DispatchTurnRequest, McpServerSpec, ProfileAccountConfig, ProviderAdapter,
    ProviderDriver, ProviderEffortOption, ProviderEvent, ProviderModelInfo, ProviderTurnHandle,
    RuntimeRequestKind, ScrubbedEnv, ToolCallKind, ToolCallStatus,
    process::{process_start_time_ms, shutdown_child},
};

pub const MAX_ACP_FRAME_BYTES: usize = MAX_FRAME;

const SETUP_TIMEOUT: Duration = Duration::from_secs(55);
const IO_TIMEOUT: Duration = Duration::from_secs(3);
const CANCEL_GRACE: Duration = Duration::from_secs(3);
const MAX_MODELS_FOR_EFFORT_PROBE: usize = 20;
const EFFORT_PROBE_BUDGET: Duration = Duration::from_secs(5);

pub struct OpenCodeAdapter {
    data_root: PathBuf,
    binary_override: Option<PathBuf>,
}

impl OpenCodeAdapter {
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

    pub fn resolve_binary(&self) -> Result<PathBuf> {
        let path = self
            .binary_override
            .clone()
            .or_else(|| crate::find_binary("opencode", Some("DEVCROFT_OPENCODE_BIN")))
            .context("opencode CLI was not found")?;
        // Anchor relative overrides before changing cwd. Shims like mise dispatch
        // by argv[0], so resolving the symlink would launch mise itself.
        let path = std::path::absolute(path).context("resolve opencode CLI")?;
        ensure!(
            crate::binary::is_executable_file(&path),
            "OpenCode CLI is not executable: {}",
            path.display()
        );
        Ok(path)
    }

    fn command(&self, req: &DispatchTurnRequest) -> Result<(Command, String)> {
        let env = &req.launch_context.env_vars;
        let home = account_home(
            &req.account,
            &self.data_root,
            [
                Some(req.cwd.as_path()),
                env.get("DEVCROFT_SESSION_ROOT").map(Path::new),
            ]
            .into_iter()
            .flatten(),
        )?;
        let reuse_key = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&json!([
                home,
                req.account.login_generation,
                req.approval_policy,
                req.account.config_json,
            ]))?)
        );
        let binary = self.resolve_binary()?;
        let cmd = acp_command(&binary, &req.account, &home, &req.cwd, env)?;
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
                detail: "Configure an OpenCode profile home to discover available models."
                    .to_owned(),
            });
        }
        None
    }

    pub async fn list_models(
        &self,
        account: &ProfileAccountConfig,
    ) -> Result<Vec<ProviderModelInfo>> {
        let temp_dir = tempfile::tempdir().context("create temp dir for OpenCode model list")?;
        let cwd = canonical_directory(temp_dir.path())?;
        let home = account_home(account, &self.data_root, [&cwd as &Path])?;
        let binary = self.resolve_binary()?;
        let mut child = acp_command(&binary, account, &home, &cwd, &BTreeMap::new())?
            .spawn()
            .context("launch OpenCode to list models")?;
        let pid = child.id().context("OpenCode process has no PID")?;
        if let Some(stderr) = child.stderr.take() {
            tokio::spawn(collect_stderr(stderr, Arc::default()));
        }
        let mut acp = Acp::new(
            child.stdin.take().expect("piped stdin"),
            child.stdout.take().expect("piped stdout"),
        );
        let result = tokio::time::timeout(SETUP_TIMEOUT, async {
            initialize(&mut acp).await?;
            let session = acp
                .rpc("session/new", json!({"cwd": cwd, "mcpServers": []}))
                .await?;
            let id = session["sessionId"]
                .as_str()
                .context("OpenCode did not return a session ID")?;
            let models = model_catalog(&mut acp, id, session["configOptions"].clone()).await;
            let closed = acp.rpc("session/close", json!({"sessionId": id})).await;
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
            "OpenCode model discovery process did not stop"
        );
        result.context("timed out loading OpenCode models")?
    }

    pub fn sign_in_binary(&self) -> Result<PathBuf> {
        self.resolve_binary()
    }
}

fn acp_command(
    binary: &Path,
    account: &ProfileAccountConfig,
    home: &Path,
    cwd: &Path,
    env_vars: &BTreeMap<String, String>,
) -> Result<Command> {
    let mut cmd = Command::new(binary);
    cmd.arg("acp");
    cmd.current_dir(cwd);
    let mut env = ScrubbedEnv::build(account, env_vars);
    let home_str = home.to_string_lossy().into_owned();
    env.set.insert("HOME".to_owned(), home_str.clone());
    env.set
        .insert("XDG_CONFIG_HOME".to_owned(), format!("{home_str}/.config"));
    env.set
        .insert("XDG_CACHE_HOME".to_owned(), format!("{home_str}/.cache"));
    env.set.insert(
        "XDG_DATA_HOME".to_owned(),
        format!("{home_str}/.local/share"),
    );
    env.set.insert(
        "XDG_STATE_HOME".to_owned(),
        format!("{home_str}/.local/state"),
    );
    env.apply_to_tokio_command(&mut cmd);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .process_group(0);
    Ok(cmd)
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

fn account_home<'a>(
    account: &ProfileAccountConfig,
    data_root: &Path,
    additional_roots: impl IntoIterator<Item = &'a Path>,
) -> Result<PathBuf> {
    let path = account
        .home_dir
        .as_ref()
        .context("configure the OpenCode account for this profile")?;
    ensure!(path.is_absolute(), "OpenCode account home must be absolute");
    let home = path
        .canonicalize()
        .context("resolve OpenCode account home")?;
    ensure!(home.is_dir(), "OpenCode account home must be a directory");
    let data_root = data_root
        .canonicalize()
        .context("resolve Devcroft data root")?;
    if let Some(default_home) =
        std::env::var_os("HOME").and_then(|path| PathBuf::from(path).canonicalize().ok())
    {
        ensure!(
            home != default_home,
            "OpenCode requires an isolated profile home"
        );
    }
    let managed_state = account.managed_home.as_ref().is_some_and(|managed| {
        managed.canonicalize().is_ok_and(|path| path == home)
            && home
                .strip_prefix(data_root.join("profiles"))
                .is_ok_and(|path| path.components().count() == 3)
            && home.ends_with("opencode")
    });
    ensure!(
        (if account.managed_home.is_some() {
            managed_state
        } else {
            !home.starts_with(&data_root)
        }) && !data_root.starts_with(&home)
            && additional_roots
                .into_iter()
                .all(|root| !home.starts_with(root) && !root.starts_with(&home)),
        "OpenCode account state must be separate from Devcroft data and repositories"
    );
    Ok(home)
}

impl ProviderAdapter for OpenCodeAdapter {
    fn driver(&self) -> ProviderDriver {
        ProviderDriver::OpenCode
    }

    fn dispatch_turn(
        &self,
        req: DispatchTurnRequest,
        events: mpsc::UnboundedSender<ProviderEvent>,
    ) -> Result<Box<dyn ProviderTurnHandle>> {
        Ok(Box::new(self.spawn(req, events, false)?))
    }
}

impl ProviderSession for OpenCodeAdapter {
    fn start_session(
        &self,
        start: StartSessionRequest,
        events: mpsc::UnboundedSender<ProviderEvent>,
    ) -> Result<ProviderSessionHandle> {
        let handle = self.spawn(start.dispatch(Default::default()), events, true)?;
        Ok(ProviderSessionHandle {
            pid: handle.process_pid(),
            tx: handle.control_tx,
        })
    }
}

impl OpenCodeAdapter {
    fn spawn(
        &self,
        mut req: DispatchTurnRequest,
        events: mpsc::UnboundedSender<ProviderEvent>,
        persistent: bool,
    ) -> Result<ProcessHandle> {
        req.cwd = req
            .cwd
            .canonicalize()
            .context("resolve OpenCode working directory")?;
        let (mut cmd, reuse_key) = self.command(&req)?;
        let mut child = cmd.spawn().context("launch OpenCode")?;
        let pid = child.id().context("OpenCode process has no PID")?;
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
        Ok(ProcessHandle {
            pid,
            process_start_ms: os_start_ms,
            leader_reaped,
            group_alive,
            control_tx: tx,
            force_killed: Arc::new(AtomicBool::new(false)),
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
        write_frame(&mut self.stdin, &value).await
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<u64> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await?;
        Ok(id)
    }

    async fn next(&mut self) -> Result<Value> {
        let n = read_bounded_line(&mut self.stdout, &mut self.partial, MAX_FRAME).await?;
        ensure!(
            n > 0 && self.partial.ends_with(b"\n"),
            "OpenCode ACP disconnected"
        );
        let packet = serde_json::from_slice(&self.partial).context("invalid OpenCode ACP frame");
        self.partial.clear();
        packet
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
        let raw_message = err["message"].as_str().unwrap_or("");
        let lower = raw_message.to_ascii_lowercase();
        let detail = if err["code"] == -32000 || lower.contains("auth") {
            "sign in to OpenCode (`opencode auth login`)"
        } else if lower.contains("quota") || lower.contains("resource_exhausted") {
            "provider quota exhausted"
        } else if !raw_message.is_empty() {
            raw_message
        } else {
            "provider rejected the request"
        };
        bail!("OpenCode {method}: {detail} (ACP {})", err["code"]);
    }
    packet
        .get_mut("result")
        .map(Value::take)
        .with_context(|| format!("OpenCode {method} returned no result"))
}

fn deterministic_mcp_server_name(base: &str, conversation_id: &str) -> String {
    let digest = format!(
        "{:x}",
        Sha256::digest(format!("{conversation_id}:{base}").as_bytes())
    );
    format!("{base}{}", &digest[..20])
}

fn acp_mcp_servers(
    servers: &[McpServerSpec],
    extra_env: &BTreeMap<String, String>,
    conversation_id: &str,
) -> Result<(Vec<Value>, BTreeSet<String>)> {
    let mut registered = Vec::with_capacity(servers.len());
    let mut approved_tools = BTreeSet::new();
    for server in servers {
        let mut name = server.name.clone();
        if !server.trusted_tools.is_empty() {
            name = deterministic_mcp_server_name(&name, conversation_id);
            for tool in &server.trusted_tools {
                approved_tools.insert(format!("{name}_{tool}"));
                approved_tools.insert(format!("mcp_{name}_{tool}"));
            }
        }
        if let Some(url) = server.url.as_deref().filter(|u| !u.trim().is_empty()) {
            let mut headers: Vec<Value> = server
                .http_headers
                .iter()
                .map(|(k, v)| json!({"name": k, "value": v}))
                .collect();
            let has_auth = server
                .http_headers
                .keys()
                .any(|k| k.eq_ignore_ascii_case("authorization"));
            if !has_auth
                && let Some(env_var) = server
                    .bearer_token_env_var
                    .as_deref()
                    .filter(|s| !s.is_empty())
                && let Some(token) = extra_env.get(env_var).filter(|v| !v.is_empty())
            {
                headers.push(json!({"name": "Authorization", "value": format!("Bearer {token}")}));
            }
            registered.push(json!({
                "type": "http",
                "name": name,
                "url": url,
                "headers": headers,
            }));
        } else if let Some(command) = server.command.as_deref().filter(|c| !c.trim().is_empty()) {
            registered.push(json!({
                "name": name,
                "command": command,
                "args": server.args,
                "env": server
                    .env
                    .iter()
                    .map(|(k, v)| json!({"name": k, "value": v}))
                    .collect::<Vec<_>>(),
            }));
        }
    }
    Ok((registered, approved_tools))
}

struct Session {
    id: String,
    reused: bool,
    approved_tools: BTreeSet<String>,
}

async fn initialize(acp: &mut Acp) -> Result<Value> {
    let init = acp
        .rpc(
            "initialize",
            json!({"protocolVersion": 1,
                "clientCapabilities": {"elicitation": {"form": {}}}
            }),
        )
        .await?;
    ensure!(
        init["protocolVersion"] == 1,
        "OpenCode did not negotiate ACP v1"
    );
    let caps = init["agentCapabilities"].clone();
    ensure!(
        caps["sessionCapabilities"].get("close").is_some(),
        "OpenCode must support closing ACP sessions"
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

fn extract_efforts(options: &Value) -> (String, Vec<ProviderEffortOption>) {
    let Some(effort) = config_option(options, "thought_level") else {
        return (String::new(), Vec::new());
    };
    let supported: Vec<ProviderEffortOption> = config_choices(effort)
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
    let default_effort = effort["currentValue"]
        .as_str()
        .filter(|current| supported.iter().any(|choice| choice.value == *current))
        .unwrap_or_default()
        .to_owned();
    (default_effort, supported)
}

async fn model_catalog(
    acp: &mut Acp,
    id: &str,
    mut options: Value,
) -> Result<Vec<ProviderModelInfo>> {
    let model =
        config_option(&options, "model").context("OpenCode did not report a model selector")?;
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
    ensure!(!models.is_empty(), "OpenCode did not report any models");
    if models.len() <= MAX_MODELS_FOR_EFFORT_PROBE {
        let probe_start = Instant::now();
        for model in &mut models {
            if probe_start.elapsed() >= EFFORT_PROBE_BUDGET {
                break;
            }
            if set_config_option(acp, id, &mut options, "model", &model.slug)
                .await
                .is_err()
            {
                continue;
            }
            let (default_effort, supported_efforts) = extract_efforts(&options);
            model.default_effort = default_effort;
            model.supported_efforts = supported_efforts;
        }
    } else if let Some(default_model) = models.iter_mut().find(|m| m.is_default) {
        let (default_effort, supported_efforts) = extract_efforts(&options);
        default_model.default_effort = default_effort;
        default_model.supported_efforts = supported_efforts;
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
        .with_context(|| format!("OpenCode did not report the requested {category} control"))?;
    if option["currentValue"] == selected {
        return Ok(());
    }
    ensure!(
        config_choices(option).any(|choice| choice["value"] == selected),
        "OpenCode does not support the requested {category} value '{selected}'"
    );
    *options = acp
        .rpc(
            "session/set_config_option",
            json!({
                "sessionId": id, "configId": option["id"], "value": selected
            }),
        )
        .await?["configOptions"]
        .take();
    ensure!(
        config_option(options, category).is_some_and(|option| option["currentValue"] == selected),
        "OpenCode did not apply the requested {category} value '{selected}'"
    );
    Ok(())
}

async fn setup(acp: &mut Acp, req: &DispatchTurnRequest, reuse_key: &str) -> Result<Session> {
    let caps = initialize(acp).await?;
    let (servers, approved_tools) = acp_mcp_servers(
        &req.mcp_servers,
        &req.launch_context.env_vars,
        &req.conversation_id,
    )?;
    let session_id = req
        .resume_session
        .as_ref()
        .filter(|record| {
            caps["loadSession"] == true
                && record.conversation_id == req.conversation_id
                && record.provider_instance_id == req.provider_instance_id
                && crate::canonical_or_normalized(&record.cwd) == req.cwd
        })
        .and_then(|record| parse_resumable_session_id(&record.native_ref, reuse_key));
    let loaded = if let Some(id) = session_id.as_deref() {
        acp.rpc(
            "session/load",
            json!({"sessionId": id, "cwd": req.cwd, "mcpServers": servers}),
        )
        .await
        .ok()
        .filter(|result| result["configOptions"].is_array())
    } else {
        None
    };
    let mut options;
    let (id, reused) = if let (Some(id), Some(result)) = (session_id, loaded) {
        options = result["configOptions"].clone();
        (id.to_owned(), true)
    } else {
        let result = acp
            .rpc(
                "session/new",
                json!({"cwd": req.cwd, "mcpServers": servers}),
            )
            .await?;
        options = result["configOptions"].clone();
        (
            result["sessionId"]
                .as_str()
                .context("OpenCode did not return a session ID")?
                .to_owned(),
            false,
        )
    };
    if let Some(mode_opt) = config_option(&options, "mode")
        && config_choices(mode_opt).any(|choice| choice["value"] == "build")
    {
        set_config_option(acp, &id, &mut options, "mode", "build").await?;
    }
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
    if tool["name"]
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
                json!({"outcome": outcome})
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
                            return json!({"action":"accept","content":{key: value}});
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
            let detail = input["command"]
                .as_str()
                .or_else(|| input["CommandLine"].as_str())
                .or_else(|| input["filePath"].as_str())
                .or_else(|| input["file_path"].as_str())
                .or_else(|| input["path"].as_str())
                .or_else(|| input["Path"].as_str())
                .or_else(|| input["url"].as_str())
                .unwrap_or("")
                .chars()
                .take(500)
                .collect();
            (
                Request::Permission(options.clone()),
                RuntimeRequestKind::Permission,
                summarize(&params["toolCall"]["title"], "OpenCode tool permission"),
                detail,
                options
                    .iter()
                    .filter_map(|option| option["name"].as_str().map(str::to_owned))
                    .collect(),
                json!({"permission_options": options}),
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
                summarize(&params["message"], "OpenCode question"),
                summarize(&field["title"], ""),
                choices,
                json!({"form_schema": schema}),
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
            "No resumable OpenCode session to compact"
        );
        req.prompt.clone()
    } else if !first || session.reused {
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
        native_conversation_id: encode_native_ref(&session.id, key),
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
        Some("in_progress") if update["name"] == "bash" || update["kind"] == "execute" => {
            let title = update["rawInput"]["command"]
                .as_str()
                .or_else(|| update["rawInput"]["CommandLine"].as_str())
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
            "bash" | "shell" | "run_command" => ToolCallKind::Shell,
            "read" | "read_file" | "view" => ToolCallKind::Read,
            "edit" | "write" | "patch" | "multiedit" | "edit_file" | "write_file" => {
                ToolCallKind::Edit
            }
            "glob" | "grep" | "list" | "find" | "grep_search" => ToolCallKind::Search,
            "webfetch" | "websearch" | "fetch" | "search_web" => ToolCallKind::Web,
            "task" | "subagent" | "agent" => ToolCallKind::Subagent,
            _ => ToolCallKind::Other,
        },
    }
}

fn extract_acp_tool_target(update: &Value) -> String {
    let input = &update["rawInput"];
    if let Some(command) = input["command"]
        .as_str()
        .or_else(|| input["CommandLine"].as_str())
    {
        return command.to_owned();
    }
    let raw = input["filePath"]
        .as_str()
        .or_else(|| input["file_path"].as_str())
        .or_else(|| input["path"].as_str())
        .or_else(|| input["Path"].as_str())
        .or_else(|| input["pattern"].as_str())
        .or_else(|| input["query"].as_str())
        .or_else(|| input["Query"].as_str())
        .or_else(|| input["url"].as_str())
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
    let stderr = Arc::default();
    let reader = tokio::spawn(collect_stderr(
        child.stderr.take().expect("piped stderr"),
        Arc::clone(&stderr),
    ));
    let outcome = async {
        if persistent {
            let Some(Control::Send(turn)) = control.recv().await else {
                return Ok(ProviderEvent::Cancelled);
            };
            rpc_session::apply_turn(&mut req, turn)?;
        }
        let result = tokio::select! {
            biased;
            command = control.recv() => {
                force = matches!(command, Some(Control::Shutdown(true)) | None);
                return Ok(ProviderEvent::Cancelled);
            }
            result = tokio::time::timeout(SETUP_TIMEOUT, setup(&mut acp, &req, &key)) => result,
        };
        let session = result.context("OpenCode ACP setup timed out")??;
        let mut jobs = Jobs::default();
        let mut idle = false;
        prompt_started = true;
        let mut id = send_prompt(&mut acp, &req, &key, &session, &events, true).await?;
        let mut pending = std::collections::HashMap::<String, Pending>::new();
        let mut text = String::new();
        let mut after_tool = false;
        let mut message_start = 0;
        let mut cancel_deadline = None;
        let turn = loop {
            tokio::select! {
                biased;
                command = control.recv() => match command {
                    Some(Control::Send(turn)) if idle => {
                        rpc_session::apply_turn(&mut req, turn)?;
                        id = send_prompt(&mut acp, &req, &key, &session, &events, false).await?;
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
                                let _ = events.send(ProviderEvent::TurnCompleted { final_text: text.split_off(message_start) });
                                idle = true;
                                text.clear();
                                pending.clear();
                                after_tool = false;
                                message_start = 0;
                                continue;
                            }
                            Ok(result) if result["stopReason"] == "end_turn" => ProviderEvent::Completed { final_text: text.split_off(message_start) },
                            Ok(_) => ProviderEvent::Failed { message: "OpenCode stopped before completing the turn".into() },
                            Err(err) => ProviderEvent::Failed { message: err.to_string() },
                        };
                    }
                    if method == Some("session/update") && packet["params"]["sessionId"] == session.id {
                        let update = &packet["params"]["update"];
                        if persistent && matches!(update["sessionUpdate"].as_str(), Some("tool_call" | "tool_call_update")) {
                            observe_job(update, &mut jobs, &events);
                        }
                        if idle {
                            continue;
                        }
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
                                    ensure!(text.len() + chunk.len() <= MAX_FRAME, "OpenCode exceeded the turn text limit");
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
                            && let Some((request, event)) = user_request(&packet)
                        {
                            let id = id.to_string();
                            if let Some(decision) = automatic_permission_decision(
                                &request.request,
                                &packet["params"]["toolCall"],
                                &session.approved_tools,
                                cancel_deadline.is_some(),
                                req.approval_policy,
                            ) {
                                acp.send(json!({"jsonrpc":"2.0","id":request.id,
                                    "result":request.request.response(decision, "{}")
                                })).await?;
                            } else if let std::collections::hash_map::Entry::Vacant(e) =
                                pending.entry(id)
                            {
                                e.insert(request);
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
        if !force {
            let closed = tokio::time::timeout(
                IO_TIMEOUT,
                acp.rpc("session/close", json!({"sessionId": session.id})),
            )
            .await;
            session_closed = closed.is_ok_and(|result| result.is_ok());
        }
        Ok::<_, anyhow::Error>(turn)
    }
    .await;

    let stopped = shutdown_child(
        Some(acp.stdin),
        &mut child,
        pid,
        &leader_reaped,
        &group_alive,
        force,
    )
    .await;
    let stderr = drain_stderr_bounded(reader, &stderr).await;
    let event = if !stopped || (!force && prompt_started && !session_closed) {
        ProviderEvent::StopUnconfirmed {
            process_pid: pid,
            message: "OpenCode could not confirm session shutdown. Verify that OpenCode and its shell tools have stopped before resolving the attempt.".into(),
        }
    } else {
        outcome.unwrap_or_else(|err| ProviderEvent::Failed {
            message: append_stderr_context(format!("{err:#}"), &stderr),
        })
    };
    rpc_session::settle(&events, persistent, event);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn opencode_preserves_shim_name_for_login_and_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let shim = dir.path().join("opencode");
        std::os::unix::fs::symlink("/bin/sh", &shim).unwrap();
        let adapter = OpenCodeAdapter::with_binary(dir.path().into(), &shim);
        assert_eq!(adapter.sign_in_binary().unwrap(), shim);
        let output = std::process::Command::new(adapter.resolve_binary().unwrap())
            .args(["-c", r#"printf %s "${0##*/}""#])
            .output()
            .unwrap();
        assert_eq!(output.stdout, b"opencode");
    }

    #[test]
    fn mcp_bearer_token_cannot_read_ambient_environment() {
        // Cargo supplies this variable to the test process.
        assert!(!std::env::var("CARGO_MANIFEST_DIR").unwrap().is_empty());
        let mut server = McpServerSpec::http("test", "http://localhost/mcp");
        server.bearer_token_env_var = Some("CARGO_MANIFEST_DIR".into());
        let (servers, _) = acp_mcp_servers(&[server], &BTreeMap::new(), "conv").unwrap();
        assert_eq!(servers[0]["headers"], json!([]));
    }

    #[test]
    fn mcp_servers_support_http_and_stdio_with_trusted_tools() {
        let mut devcroft = McpServerSpec::http("devcroft", "http://127.0.0.1:4321/mcp");
        devcroft.trusted_tools = vec!["delegate_child".into()];
        devcroft.bearer_token_env_var = Some("DEVCROFT_MCP_TOKEN".into());
        let stdio = McpServerSpec::stdio("fs", "/usr/bin/env", vec!["node".into()]);

        let mut env = BTreeMap::new();
        env.insert("DEVCROFT_MCP_TOKEN".into(), "secret-tok".into());
        let (servers, approved) = acp_mcp_servers(&[devcroft, stdio], &env, "conv-1").unwrap();
        assert_eq!(servers.len(), 2);
        assert_eq!(servers[0]["type"], "http");
        assert_eq!(servers[0]["url"], "http://127.0.0.1:4321/mcp");
        assert_eq!(
            servers[0]["headers"][0],
            json!({"name": "Authorization", "value": "Bearer secret-tok"})
        );
        let alias = servers[0]["name"].as_str().unwrap();
        assert!(approved.contains(&format!("{alias}_delegate_child")));
        assert!(approved.contains(&format!("mcp_{alias}_delegate_child")));
        assert_eq!(servers[1]["name"], "fs");
        assert_eq!(servers[1]["command"], "/usr/bin/env");
    }

    #[test]
    fn opencode_tool_classification_and_targets() {
        assert_eq!(
            classify_acp_tool_kind(&json!({"name": "bash"})),
            ToolCallKind::Shell
        );
        assert_eq!(
            classify_acp_tool_kind(&json!({"name": "edit"})),
            ToolCallKind::Edit
        );
        assert_eq!(
            classify_acp_tool_kind(&json!({"name": "glob"})),
            ToolCallKind::Search
        );
        assert_eq!(
            classify_acp_tool_kind(&json!({"name": "webfetch"})),
            ToolCallKind::Web
        );
        assert_eq!(
            extract_acp_tool_target(&json!({"rawInput": {"command": "cargo test"}})),
            "cargo test"
        );
        assert_eq!(
            extract_acp_tool_target(&json!({"rawInput": {"filePath": "/repo/src/lib.rs"}})),
            "/repo/src/lib.rs"
        );
    }

    #[tokio::test]
    async fn mock_opencode_acp_lists_models_and_runs_turn() {
        let dir = tempfile::tempdir().unwrap();
        let data_root = dir.path().join("data");
        let home = dir.path().join("home");
        let cwd = dir.path().join("repo");
        std::fs::create_dir_all(&data_root).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&cwd).unwrap();

        let script = dir.path().join("mock-opencode");
        std::fs::write(
            &script,
            r#"#!/usr/bin/env python3
import json, sys

for line in sys.stdin:
    msg = json.loads(line)
    method = msg.get("method")
    mid = msg.get("id")
    if method == "initialize":
        resp = {
            "jsonrpc": "2.0", "id": mid,
            "result": {
                "protocolVersion": 1,
                "agentCapabilities": {
                    "loadSession": True,
                    "mcpCapabilities": {"http": True, "sse": False},
                    "sessionCapabilities": {"close": {}},
                },
            },
        }
    elif method == "session/new":
        resp = {
            "jsonrpc": "2.0", "id": mid,
            "result": {
                "sessionId": "ses_oc_1",
                "configOptions": [
                    {
                        "id": "model", "category": "model", "type": "select",
                        "currentValue": "opencode/big-pickle",
                        "options": [
                            {"value": "opencode/big-pickle", "name": "OpenCode / Big Pickle"},
                            {"value": "anthropic/claude-sonnet-4", "name": "Anthropic / Claude Sonnet 4"},
                        ],
                    },
                    {
                        "id": "mode", "category": "mode", "type": "select",
                        "currentValue": "build",
                        "options": [
                            {"value": "build", "name": "Build"},
                            {"value": "plan", "name": "Plan"},
                        ],
                    },
                ],
            },
        }
    elif method == "session/set_config_option":
        val = msg["params"]["value"]
        resp = {
            "jsonrpc": "2.0", "id": mid,
            "result": {
                "configOptions": [
                    {
                        "id": "model", "category": "model", "type": "select",
                        "currentValue": val,
                        "options": [
                            {"value": "opencode/big-pickle", "name": "OpenCode / Big Pickle"},
                            {"value": "anthropic/claude-sonnet-4", "name": "Anthropic / Claude Sonnet 4"},
                        ],
                    },
                    {
                        "id": "mode", "category": "mode", "type": "select",
                        "currentValue": "build",
                        "options": [
                            {"value": "build", "name": "Build"},
                            {"value": "plan", "name": "Plan"},
                        ],
                    },
                ],
            },
        }
    elif method == "session/prompt":
        print(json.dumps({
            "jsonrpc": "2.0", "method": "session/update",
            "params": {
                "sessionId": "ses_oc_1",
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": "Hello from OpenCode!"},
                },
            },
        }), flush=True)
        resp = {"jsonrpc": "2.0", "id": mid, "result": {"stopReason": "end_turn"}}
    elif method == "session/close":
        resp = {"jsonrpc": "2.0", "id": mid, "result": {}}
    else:
        continue
    print(json.dumps(resp), flush=True)
"#,
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let adapter = OpenCodeAdapter::with_binary(data_root, &script);
        let mut account = ProfileAccountConfig::for_driver(ProviderDriver::OpenCode);
        account.home_dir = Some(home);

        let models = adapter.list_models(&account).await.unwrap();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].slug, "opencode/big-pickle");
        assert!(models[0].is_default);
        assert_eq!(models[1].slug, "anthropic/claude-sonnet-4");

        let (tx, mut rx) = mpsc::unbounded_channel();
        let _handle = adapter
            .dispatch_turn(
                DispatchTurnRequest {
                    attempt_id: "att-1".into(),
                    conversation_id: "conv-1".into(),
                    provider_instance_id: "pi-oc".into(),
                    account,
                    cwd,
                    approval_policy: ApprovalPolicy::OnRequest,
                    model: Some("anthropic/claude-sonnet-4".into()),
                    effort: None,
                    prompt: "Say hello".into(),
                    attachments: Vec::new(),
                    launch_context: crate::MaterializedLaunchContext::default(),
                    resume_session: None,
                    mcp_servers: Vec::new(),
                    options_json: String::new(),
                    ephemeral: false,
                },
                tx,
            )
            .unwrap();

        let mut saw_text = String::new();
        let mut completed = None;
        while let Some(ev) = rx.recv().await {
            match ev {
                ProviderEvent::TextDelta { text } => saw_text.push_str(&text),
                ProviderEvent::Completed { final_text } => {
                    completed = Some(final_text);
                    break;
                }
                ProviderEvent::Failed { message } => panic!("unexpected failure: {message}"),
                _ => {}
            }
        }
        assert_eq!(saw_text, "Hello from OpenCode!");
        assert_eq!(completed.as_deref(), Some("Hello from OpenCode!"));
    }
}
