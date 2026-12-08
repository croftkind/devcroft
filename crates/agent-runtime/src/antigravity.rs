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
    RuntimeRequestKind, SandboxMode, ScratchTempDir, ScrubbedEnv,
    process::{process_start_time_ms, shutdown_child},
};

const SEATBELT: &str = "/usr/bin/sandbox-exec";
pub const MAX_ACP_FRAME_BYTES: usize = 4 * 1024 * 1024;
const MAX_FRAME: usize = MAX_ACP_FRAME_BYTES;
const SETUP_TIMEOUT: Duration = Duration::from_secs(55);
const IO_TIMEOUT: Duration = Duration::from_secs(3);
const CANCEL_GRACE: Duration = Duration::from_secs(3);

pub struct AntigravityAdapter {
    data_root: PathBuf,
}

impl AntigravityAdapter {
    pub fn new(data_root: PathBuf) -> Self {
        Self { data_root }
    }

    fn command(&self, req: &DispatchTurnRequest, scratch: &Path) -> Result<(Command, String)> {
        let (roots, network_access, full_host_access) = match &req.sandbox {
            SandboxMode::ReadOnly { network_access } => (&[][..], *network_access, false),
            SandboxMode::WorkspaceWrite {
                writable_roots,
                network_access,
            } => (writable_roots.as_slice(), *network_access, false),
            SandboxMode::FullHostAccess => (&[][..], true, true),
        };
        ensure!(
            network_access,
            "Antigravity requires provider network access for inference"
        );
        let env = &req.launch_context.env_vars;
        let account_paths = account_paths(
            &req.account,
            &self.data_root,
            [
                Some(req.cwd.as_path()),
                env.get("DEVCROFT_TASK_ROOT").map(Path::new),
            ]
            .into_iter()
            .flatten(),
        )?;
        let (home, state) = &account_paths;
        let mut repo_roots = Vec::new();
        for root in roots {
            if root != scratch {
                repo_roots.push(canonical_directory(root)?);
            }
        }
        let reuse_key = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&json!([
                home,
                state,
                req.account.login_generation,
                full_host_access,
                repo_roots,
                network_access,
                req.approval_policy,
                req.account.config_json,
            ]))?)
        );
        let cmd = acp_command(
            &req.account,
            &account_paths,
            &req.cwd,
            scratch,
            &repo_roots,
            full_host_access,
            env,
        )?;
        Ok((cmd, reuse_key))
    }

    pub fn precheck_availability(
        &self,
        account: &ProfileAccountConfig,
    ) -> Option<crate::ProviderAvailabilityReport> {
        use crate::{ProviderAvailabilityReport, ProviderAvailabilityState};
        if !cfg!(target_os = "macos") {
            return Some(ProviderAvailabilityReport {
                state: ProviderAvailabilityState::UnsupportedMode,
                detail: "Antigravity host Seatbelt containment is only supported on macOS."
                    .to_owned(),
            });
        }
        if let Err(err) = resolve_binary() {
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

    pub async fn list_models(
        &self,
        account: &ProfileAccountConfig,
    ) -> Result<Vec<ProviderModelInfo>> {
        let scratch = ScratchTempDir::create(None, None)?;
        let cwd = canonical_directory(scratch.path())?;
        let paths = account_paths(account, &self.data_root, [&cwd as &Path])?;
        let mut child = acp_command(account, &paths, &cwd, &cwd, &[], false, &BTreeMap::new())?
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
        resolve_binary()
    }
}

fn acp_command(
    account: &ProfileAccountConfig,
    (home, state): &(PathBuf, PathBuf),
    cwd: &Path,
    scratch: &Path,
    repo_roots: &[PathBuf],
    full_host_access: bool,
    env_vars: &BTreeMap<String, String>,
) -> Result<Command> {
    let mut cmd = if full_host_access {
        Command::new(resolve_binary()?)
    } else {
        ensure!(
            cfg!(target_os = "macos") && Path::new(SEATBELT).is_file(),
            "Antigravity requires macOS Seatbelt"
        );
        let writable_account = account.managed_home.as_deref().unwrap_or(state);
        let mut wrapped = seatbelt_command(repo_roots, scratch, writable_account);
        wrapped.arg(resolve_binary()?);
        wrapped
    };
    cmd.args([
        "acp",
        "--stdio",
        "--disable-telemetry",
        "--include-default-customizations=false",
    ])
    .arg("--log-file")
    .arg(scratch.join("agy.log"));
    cmd.current_dir(cwd);
    let mut env = ScrubbedEnv::build(account, Some(scratch), env_vars);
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
        path.is_absolute() && real.is_dir() && real == path,
        "sandbox write root '{}' must be a canonical directory",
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

fn seatbelt_command(roots: &[PathBuf], scratch: &Path, state: &Path) -> Command {
    let mut policy = String::from(
        r#"(version 1)
(allow default)
(deny file-write*)
(allow file-write-data (literal "/dev/null"))
(allow pseudo-tty)
(allow file-read* file-write* file-ioctl
    (require-all (literal "/dev/ptmx") (vnode-type CHARACTER-DEVICE)))
(allow file-read* file-write* file-ioctl
    (require-all (regex #"^/dev/ttys[0-9]+$") (vnode-type CHARACTER-DEVICE)
                 (extension "com.apple.sandbox.pty")))
(allow file-write* (subpath (param "SCRATCH")) (subpath (param "ACCOUNT")))
"#,
    );
    let mut parameters = vec![
        ("SCRATCH".into(), scratch.to_path_buf()),
        ("ACCOUNT".into(), state.to_path_buf()),
    ];
    for (index, root) in roots.iter().enumerate() {
        let key = format!("REPO_{index}");
        policy.push_str(&format!(
            "(allow file-write* (subpath (param \"{key}\")))\n"
        ));
        parameters.push((key, root.clone()));
    }
    for (index, root) in roots.iter().enumerate() {
        let key = format!("GIT_{index}");
        policy.push_str(&format!("(deny file-write* (subpath (param \"{key}\")))\n"));
        parameters.push((key, root.join(".git")));
    }
    let mut cmd = Command::new(SEATBELT);
    cmd.arg("-p").arg(policy);
    for (name, path) in parameters {
        let mut parameter = std::ffi::OsString::from(name);
        parameter.push("=");
        parameter.push(path);
        cmd.arg("-D").arg(parameter);
    }
    cmd
}

enum Control {
    Cancel,
    Kill,
    Answer {
        id: String,
        decision: String,
        answer_json: String,
    },
}

struct Handle {
    pid: u32,
    alive: Arc<AtomicBool>,
    control: mpsc::UnboundedSender<Control>,
}

impl ProviderTurnHandle for Handle {
    fn cancel(&self) -> Result<()> {
        let _ = self.control.send(Control::Cancel);
        Ok(())
    }

    fn force_kill(&self) -> Result<()> {
        let _ = self.control.send(Control::Kill);
        Ok(())
    }

    fn answer_request(&self, id: &str, decision: &str, answer_json: &str) -> Result<()> {
        self.control
            .send(Control::Answer {
                id: id.to_string(),
                decision: decision.to_string(),
                answer_json: answer_json.to_string(),
            })
            .map_err(|_| anyhow!("Antigravity turn is no longer running"))
    }

    fn process_pid(&self) -> Option<u32> {
        self.alive.load(Ordering::Acquire).then_some(self.pid)
    }
}

impl ProviderAdapter for AntigravityAdapter {
    fn driver(&self) -> ProviderDriver {
        ProviderDriver::Antigravity
    }

    fn dispatch_turn(
        &self,
        mut req: DispatchTurnRequest,
        events: mpsc::UnboundedSender<ProviderEvent>,
    ) -> Result<Box<dyn ProviderTurnHandle>> {
        req.validate_sandbox_policy()?;
        req.cwd = req
            .cwd
            .canonicalize()
            .context("resolve Antigravity working directory")?;
        let owned_scratch = req
            .temp_dir
            .is_none()
            .then(|| ScratchTempDir::create(None, Some(&req.attempt_id)))
            .transpose()?;
        let scratch = req
            .temp_dir
            .as_deref()
            .or_else(|| owned_scratch.as_ref().map(ScratchTempDir::path))
            .context("Antigravity scratch is unavailable")?;
        let scratch = canonical_directory(scratch)?;
        let (mut cmd, reuse_key) = self.command(&req, &scratch)?;
        let mut child = cmd
            .spawn()
            .context("launch Antigravity inside macOS Seatbelt")?;
        let pid = child.id().context("Antigravity process has no PID")?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let process_start_ms = process_start_time_ms(pid).unwrap_or_else(|| {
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
        let alive = Arc::new(AtomicBool::new(true));
        let state = Arc::clone(&alive);
        tokio::spawn(async move {
            let _scratch = owned_scratch;
            run(
                req,
                reuse_key,
                child,
                pid,
                Acp::new(stdin, stdout),
                rx,
                events,
                state,
            )
            .await;
        });
        Ok(Box::new(Handle {
            pid,
            alive,
            control: tx,
        }))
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
    let preferred = match policy {
        ApprovalPolicy::OnRequest => "default",
        ApprovalPolicy::Untrusted => "accept-edits",
        ApprovalPolicy::Never => "auto",
    };
    if preferred != "default"
        && config_option(options, "mode")
            .is_some_and(|option| config_choices(option).any(|choice| choice["value"] == preferred))
    {
        preferred
    } else {
        "default"
    }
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
    let (id, reused, usage) = if let (Some(id), Some(result)) = (session_id, loaded) {
        options = result["configOptions"].clone();
        (id.to_owned(), true, crate::usage::antigravity_plan(&result))
    } else {
        let result = acp
            .rpc("session/new", json!({"cwd":req.cwd,"mcpServers":servers}))
            .await?;
        options = result["configOptions"].clone();
        (
            result["sessionId"]
                .as_str()
                .context("Antigravity did not return a session ID")?
                .to_owned(),
            false,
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

#[allow(clippy::too_many_arguments)]
async fn run(
    req: DispatchTurnRequest,
    key: String,
    mut child: Child,
    pid: u32,
    mut acp: Acp,
    mut control: mpsc::UnboundedReceiver<Control>,
    events: mpsc::UnboundedSender<ProviderEvent>,
    alive: Arc<AtomicBool>,
) {
    let mut prompt_started = false;
    let mut session_closed = false;
    let mut force = false;
    let outcome = async {
        let result = tokio::select! {
            command = control.recv() => {
                force = matches!(command, Some(Control::Kill));
                return Ok(ProviderEvent::Cancelled);
            }
            result = tokio::time::timeout(SETUP_TIMEOUT, setup(&mut acp, &req, &key)) => result,
        };
        let session = result.context("Antigravity ACP setup timed out")??;
        crate::usage::report(&events, session.usage);
        let turn_id = Uuid::new_v4().to_string();
        let prompt = req.launch_context.instructions_for_session(!session.reused)
            .map_or_else(|| req.prompt.clone(), |context| format!("{context}\n\n## User request\n\n{}", req.prompt));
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
        prompt_started = true;
        let id = acp.request("session/prompt", json!({
            "sessionId": session.id, "prompt": prompt_blocks
        })).await?;
        let _ = events.send(ProviderEvent::Acknowledged {
            native_conversation_id: format!("{key}:{}",session.id),
            native_turn_id: turn_id,
            cwd: req.cwd.clone(),
        });
        let mut pending = std::collections::HashMap::<String, Pending>::new();
        let mut text = String::new();
        let mut cancel_deadline = None;
        let turn = loop {
            tokio::select! {
                biased;
                command = control.recv() => match command {
                    Some(Control::Cancel) if cancel_deadline.is_some() => {},
                    Some(Control::Cancel) => {
                        cancel_deadline = Some(tokio::time::Instant::now() + CANCEL_GRACE);
                        acp.send(json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":session.id}})).await?;
                    }
                    Some(Control::Kill) | None => {
                        force = true;
                        break ProviderEvent::Cancelled;
                    }
                    Some(Control::Answer { id, decision, answer_json }) => {
                        if let Some(pending) = pending.remove(&id) {
                            acp.send(json!({"jsonrpc":"2.0","id":pending.id,
                                "result":pending.request.response(&decision, &answer_json)
                            })).await?;
                        }
                    }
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
                    if method.is_none() && packet["id"].as_u64() == Some(id) {
                        let response = rpc_result(packet, "session/prompt");
                        if let Ok(result) = &response {
                            crate::usage::report(&events, crate::usage::antigravity_turn(&result["usage"]));
                        }
                        break match response {
                            Ok(result) if cancel_deadline.is_some() || result["stopReason"] == "cancelled" => ProviderEvent::Cancelled,
                            Ok(result) if result["stopReason"] == "end_turn" => ProviderEvent::Completed { final_text: text },
                            Ok(_) => ProviderEvent::Failed { message: "Antigravity stopped before completing the turn".into() },
                            Err(err) => ProviderEvent::Failed { message: err.to_string() },
                        };
                    }
                    if method == Some("session/update") && packet["params"]["sessionId"] == session.id {
                        let update = &packet["params"]["update"];
                        match update["sessionUpdate"].as_str() {
                            Some("usage_update") => {
                                crate::usage::report(&events, crate::usage::antigravity_context(update));
                            }
                            Some("agent_message_chunk") => {
                                if let Some(chunk) = update["content"]["text"].as_str() {
                                    ensure!(text.len() + chunk.len() <= MAX_FRAME, "Antigravity exceeded the turn text limit");
                                    text.push_str(chunk);
                                    let _ = events.send(ProviderEvent::TextDelta { text: chunk.into() });
                                }
                            }
                            Some("tool_call") => {
                                let _ = events.send(ProviderEvent::ToolActivity {
                                    summary: summarize(&update["title"], "Antigravity tool call"),
                                });
                            }
                            _ => {}
                        }
                    } else if method.is_some() && let Some(id) = packet.get("id") {
                        if packet["params"]["sessionId"] == session.id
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
        &AtomicBool::new(false),
        &alive,
        force,
    )
    .await;
    let event = if !stopped || prompt_started && !session_closed {
        ProviderEvent::StopUnconfirmed {
            process_pid: pid,
            message: "Antigravity could not confirm session shutdown. Verify that Antigravity and its shell tools have stopped before resolving the attempt.".into(),
        }
    } else {
        outcome.unwrap_or_else(|err| ProviderEvent::Failed {
            message: format!("{err:#}"),
        })
    };
    let _ = events.send(event);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[tokio::test]
    #[ignore = "requires a host allowed to apply a Seatbelt profile"]
    async fn seatbelt_confines_repository_writes() {
        use std::{fs, os::unix::fs::symlink};

        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let api = root.join("api");
        let web = root.join("web");
        let scratch = root.join("scratch");
        let state = root.join("account");
        for dir in [&api, &web, &scratch, &state] {
            fs::create_dir(dir).unwrap();
        }
        fs::create_dir(api.join(".git")).unwrap();
        fs::write(web.join("readme"), "sibling readable").unwrap();
        symlink(&web, api.join("sibling")).unwrap();

        let output = seatbelt_command(std::slice::from_ref(&api), &scratch, &state)
            .current_dir(&api)
            .args([
                "/bin/sh",
                "-ec",
                r#"
test "$(/bin/cat ../web/readme)" = 'sibling readable'
printf allowed > permitted
printf allowed > "$1/permitted"
printf allowed > "$2/permitted"
if (printf denied > ../web/direct); then exit 10; fi
if (printf denied > sibling/linked); then exit 11; fi
if (printf denied > .git/protected); then exit 12; fi
"#,
                "fixture",
            ])
            .arg(&scratch)
            .arg(&state)
            .output()
            .await
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        for dir in [&api, &scratch, &state] {
            assert_eq!(
                fs::read_to_string(dir.join("permitted")).unwrap(),
                "allowed"
            );
        }
        for path in [
            web.join("direct"),
            web.join("linked"),
            api.join(".git/protected"),
        ] {
            assert!(!path.exists());
        }
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    #[ignore = "requires a host allowed to apply a Seatbelt profile"]
    async fn seatbelt_confines_discovery_and_review_snapshots() {
        use std::{fs, os::unix::fs::symlink};

        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let canonical_api = root.join("repos/api");
        let canonical_web = root.join("repos/web");
        let snapshot_api = root.join("reviews/rev-1/api");
        let scratch = root.join("scratch");
        let state = root.join("account");
        for dir in [
            &canonical_api,
            &canonical_web,
            &snapshot_api,
            &scratch,
            &state,
        ] {
            fs::create_dir_all(dir).unwrap();
        }
        fs::create_dir_all(canonical_api.join(".git")).unwrap();
        fs::create_dir_all(snapshot_api.join(".git")).unwrap();
        fs::write(canonical_api.join("readme"), "canonical api").unwrap();
        fs::write(canonical_web.join("readme"), "canonical web").unwrap();
        symlink(&canonical_api, snapshot_api.join("canonical_link")).unwrap();

        // 1. Discovery (read-only): zero writable repo roots; only scratch + state are writable.
        let ro_output = seatbelt_command(&[], &scratch, &state)
            .current_dir(root.join("repos"))
            .args([
                "/bin/sh",
                "-ec",
                r#"
test "$(/bin/cat api/readme)" = 'canonical api'
test "$(/bin/cat web/readme)" = 'canonical web'
printf allowed > "$1/ro_scratch"
if (printf denied > api/blocked); then exit 20; fi
if (printf denied > web/blocked); then exit 21; fi
if (printf denied > api/.git/blocked); then exit 22; fi
"#,
                "fixture-ro",
            ])
            .arg(&scratch)
            .output()
            .await
            .unwrap();
        assert!(
            ro_output.status.success(),
            "{}",
            String::from_utf8_lossy(&ro_output.stderr)
        );
        assert_eq!(
            fs::read_to_string(scratch.join("ro_scratch")).unwrap(),
            "allowed"
        );
        assert!(!canonical_api.join("blocked").exists());
        assert!(!canonical_web.join("blocked").exists());
        assert!(!canonical_api.join(".git/blocked").exists());

        // 2. Review snapshot: writable only inside snapshot_api + scratch; canonical repos protected
        // against both direct and symlink writes, and snapshot .git protected.
        let rev_output = seatbelt_command(std::slice::from_ref(&snapshot_api), &scratch, &state)
            .current_dir(&snapshot_api)
            .args([
                "/bin/sh",
                "-ec",
                r#"
printf allowed > review_note.txt
printf allowed > "$1/rev_scratch"
if (printf denied > "$2/direct_escape"); then exit 30; fi
if (printf denied > canonical_link/symlink_escape); then exit 31; fi
if (printf denied > .git/blocked); then exit 32; fi
"#,
                "fixture-review",
            ])
            .arg(&scratch)
            .arg(&canonical_api)
            .output()
            .await
            .unwrap();
        assert!(
            rev_output.status.success(),
            "{}",
            String::from_utf8_lossy(&rev_output.stderr)
        );
        assert_eq!(
            fs::read_to_string(snapshot_api.join("review_note.txt")).unwrap(),
            "allowed"
        );
        assert!(!canonical_api.join("direct_escape").exists());
        assert!(!canonical_api.join("symlink_escape").exists());
        assert!(!snapshot_api.join(".git/blocked").exists());
    }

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
            "default"
        );
        assert_eq!(
            acp_mode_for_approval_policy(&options, ApprovalPolicy::Untrusted),
            "accept-edits"
        );
        assert_eq!(
            acp_mode_for_approval_policy(&options, ApprovalPolicy::Never),
            "auto"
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
