//! ACP v1 transport, session lifecycle, and event translation shared by both CLI adapters.
use crate::{
    ApprovalPolicy, DispatchTurnRequest, McpServerSpec, ProviderEffortOption, ProviderEvent,
    ProviderModelInfo, RuntimeRequestKind, SessionCommand as Control, ToolCallKind, ToolCallStatus,
    encode_native_ref, parse_resumable_session_id,
    process::{process_start_time_ms, shutdown_child},
    rpc_session::{self, Jobs},
    transport::*,
    turn_handle::ProcessHandle,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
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

pub const MAX_ACP_FRAME_BYTES: usize = MAX_FRAME;

const SETUP_TIMEOUT: Duration = Duration::from_secs(55);
const IO_TIMEOUT: Duration = Duration::from_secs(3);
const CANCEL_GRACE: Duration = Duration::from_secs(3);
const MAX_MODELS_FOR_EFFORT_PROBE: usize = 20;
const EFFORT_PROBE_BUDGET: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Provider {
    Antigravity,
    OpenCode,
}

impl std::fmt::Display for Provider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Antigravity => "Antigravity",
            Self::OpenCode => "OpenCode",
        })
    }
}

pub(super) fn canonical_directory(path: &Path) -> Result<PathBuf> {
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

pub(super) async fn list_models(
    provider: Provider,
    mut cmd: Command,
    cwd: &Path,
) -> Result<Vec<ProviderModelInfo>> {
    let mut child = cmd
        .spawn()
        .with_context(|| format!("launch {provider} to list models"))?;
    let pid = child
        .id()
        .with_context(|| format!("{provider} process has no PID"))?;
    if let Some(stderr) = child.stderr.take() {
        tokio::spawn(collect_stderr(stderr, Arc::default()));
    }
    let mut acp = Acp::new(
        provider,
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
            .with_context(|| format!("{provider} did not return a session ID"))?;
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
        "{provider} model discovery process did not stop"
    );
    result.with_context(|| format!("timed out loading {provider} models"))?
}

pub(super) fn spawn(
    provider: Provider,
    mut req: DispatchTurnRequest,
    events: mpsc::UnboundedSender<ProviderEvent>,
    persistent: bool,
    command: impl FnOnce(&DispatchTurnRequest) -> Result<(Command, String)>,
) -> Result<ProcessHandle> {
    req.cwd = req
        .cwd
        .canonicalize()
        .with_context(|| format!("resolve {provider} working directory"))?;
    let (mut cmd, reuse_key) = command(&req)?;
    let mut child = cmd.spawn().with_context(|| format!("launch {provider}"))?;
    let pid = child
        .id()
        .with_context(|| format!("{provider} process has no PID"))?;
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
            Acp::new(provider, stdin, stdout),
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

struct Acp {
    provider: Provider,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    partial: Vec<u8>,
    next_id: u64,
}

impl Acp {
    fn new(provider: Provider, stdin: ChildStdin, stdout: ChildStdout) -> Self {
        Self {
            provider,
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
            "{} ACP disconnected",
            self.provider
        );
        let packet = serde_json::from_slice(&self.partial)
            .with_context(|| format!("invalid {} ACP frame", self.provider));
        self.partial.clear();
        packet
    }

    async fn rpc(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.request(method, params).await?;
        loop {
            let packet = self.next().await?;
            if packet.get("method").is_none() && packet["id"].as_u64() == Some(id) {
                return rpc_result(self.provider, packet, method);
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

fn rpc_result(provider: Provider, mut packet: Value, method: &str) -> Result<Value> {
    if let Some(err) = packet.get("error") {
        let raw_message = err["message"].as_str().unwrap_or("");
        let lower = raw_message.to_ascii_lowercase();
        let detail = match provider {
            Provider::Antigravity if err["code"] == -32000 && lower.contains("auth") => {
                "sign in to the configured Antigravity account"
            }
            Provider::OpenCode if err["code"] == -32000 || lower.contains("auth") => {
                "sign in to OpenCode (`opencode auth login`)"
            }
            _ if lower.contains("quota") || lower.contains("resource_exhausted") => {
                "provider quota exhausted"
            }
            Provider::OpenCode if !raw_message.is_empty() => raw_message,
            _ => "provider rejected the request",
        };
        bail!("{provider} {method}: {detail} (ACP {})", err["code"]);
    }
    packet
        .get_mut("result")
        .map(Value::take)
        .with_context(|| format!("{provider} {method} returned no result"))
}

fn deterministic_mcp_server_name(base: &str, conversation_id: &str) -> String {
    let digest = hex::encode(Sha256::digest(
        format!("{conversation_id}:{base}").as_bytes(),
    ));
    format!("{base}{}", &digest[..20])
}

fn acp_mcp_servers(
    provider: Provider,
    servers: &[McpServerSpec],
    extra_env: &BTreeMap<String, String>,
    conversation_id: &str,
) -> Result<(Vec<Value>, BTreeSet<String>)> {
    let mut registered = Vec::with_capacity(servers.len());
    let mut approved_tools = BTreeSet::new();
    for server in servers {
        if provider == Provider::Antigravity {
            ensure!(
                server
                    .command
                    .as_deref()
                    .is_some_and(|command| Path::new(command).is_absolute()),
                "Antigravity requires an absolute stdio MCP bridge executable"
            );
        }
        let mut name = server.name.clone();
        if !server.trusted_tools.is_empty() {
            // Keep the alias stable across restarts without trusting preconfigured tools.
            name = deterministic_mcp_server_name(&name, conversation_id);
            for tool in &server.trusted_tools {
                if provider == Provider::OpenCode {
                    approved_tools.insert(format!("{name}_{tool}"));
                }
                approved_tools.insert(format!("mcp_{name}_{tool}"));
            }
        }
        if provider == Provider::OpenCode
            && let Some(url) = server.url.as_deref().filter(|u| !u.trim().is_empty())
        {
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
    system_prompt_appended: bool,
    usage: crate::usage::ProviderUsage,
    approved_tools: BTreeSet<String>,
}

async fn initialize(acp: &mut Acp) -> Result<Value> {
    let provider = acp.provider;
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
        "{provider} did not negotiate ACP v1"
    );
    let caps = init["agentCapabilities"].clone();
    ensure!(
        caps["sessionCapabilities"].get("close").is_some(),
        "{provider} must support closing ACP sessions"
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
    let provider = acp.provider;
    let model = config_option(&options, "model")
        .with_context(|| format!("{provider} did not report a model selector"))?;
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
    ensure!(!models.is_empty(), "{provider} did not report any models");
    // OpenCode can expose hundreds of models, including ones without credentials.
    if provider == Provider::OpenCode && models.len() > MAX_MODELS_FOR_EFFORT_PROBE {
        if let Some(model) = models.iter_mut().find(|model| model.is_default) {
            (model.default_effort, model.supported_efforts) = extract_efforts(&options);
        }
        return Ok(models);
    }
    let probe_start = Instant::now();
    for model in &mut models {
        if provider == Provider::OpenCode && probe_start.elapsed() >= EFFORT_PROBE_BUDGET {
            break;
        }
        if let Err(err) = set_config_option(acp, id, &mut options, "model", &model.slug).await {
            if provider == Provider::OpenCode {
                continue;
            }
            return Err(err);
        }
        (model.default_effort, model.supported_efforts) = extract_efforts(&options);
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
    let provider = acp.provider;
    let option = config_option(options, category)
        .with_context(|| format!("{provider} did not report the requested {category} control"))?;
    if option["currentValue"] == selected {
        return Ok(());
    }
    let detail = if provider == Provider::OpenCode {
        format!(" '{selected}'")
    } else {
        String::new()
    };
    ensure!(
        config_choices(option).any(|choice| choice["value"] == selected),
        "{provider} does not support the requested {category} value{detail}"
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
        "{provider} did not apply the requested {category} value{detail}"
    );
    Ok(())
}

fn antigravity_mode_for_approval_policy(options: &Value, policy: ApprovalPolicy) -> &'static str {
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
    let provider = acp.provider;
    let caps = initialize(acp).await?;
    let (servers, approved_tools) = acp_mcp_servers(
        provider,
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
    let (id, reused, system_prompt_appended, mut result) =
        if let (Some(id), Some(result)) = (session_id, loaded) {
            (id, true, false, result)
        } else {
            let mut params = json!({"cwd":req.cwd,"mcpServers":servers});
            let mut appended = false;
            if provider == Provider::Antigravity
                && caps["_meta"]["antigravity"]["systemPrompt"]["append"] == true
                && let Some(prompt) = req.launch_context.instructions_for_session(true)
            {
                params["_meta"] = json!({"antigravity":{"systemPrompt":{"append":prompt}}});
                appended = true;
            }
            let result = acp.rpc("session/new", params).await?;
            let id = result["sessionId"]
                .as_str()
                .with_context(|| format!("{provider} did not return a session ID"))?
                .to_owned();
            (id, false, appended, result)
        };
    let usage = match provider {
        Provider::Antigravity => crate::usage::antigravity_plan(&result),
        Provider::OpenCode => Default::default(),
    };
    let mut options = result["configOptions"].take();
    let mode = match provider {
        Provider::Antigravity => Some(antigravity_mode_for_approval_policy(
            &options,
            req.approval_policy,
        )),
        Provider::OpenCode => config_option(&options, "mode")
            .filter(|option| config_choices(option).any(|choice| choice["value"] == "build"))
            .map(|_| "build"),
    };
    if let Some(mode) = mode {
        set_config_option(acp, &id, &mut options, "mode", mode).await?;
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
    provider: Provider,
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
    if (provider == Provider::OpenCode || tool["kind"] == "other")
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
    crate::redaction::bounded(value.as_str().unwrap_or(fallback), 500)
}

fn user_request(provider: Provider, packet: &Value) -> Option<(Pending, ProviderEvent)> {
    let id = packet.get("id")?.clone();
    let params = &packet["params"];
    let (request, kind, title, detail, options, metadata) = match packet["method"].as_str()? {
        "session/request_permission" => {
            let options = params["options"].as_array()?.to_vec();
            let input = &params["toolCall"]["rawInput"];
            let detail = match provider {
                Provider::Antigravity => {
                    first_string(input, &["CommandLine", "Path", "TargetFile"])
                }
                Provider::OpenCode => first_string(
                    input,
                    &[
                        "command",
                        "CommandLine",
                        "filePath",
                        "file_path",
                        "path",
                        "Path",
                        "url",
                    ],
                ),
            }
            .map(|s| crate::redaction::bounded(s, 500))
            .unwrap_or_default();
            (
                Request::Permission(options.clone()),
                RuntimeRequestKind::Permission,
                summarize(
                    &params["toolCall"]["title"],
                    &format!("{provider} tool permission"),
                ),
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
                summarize(&params["message"], &format!("{provider} question")),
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
        metadata_json: crate::redaction::metadata(metadata),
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
            "No resumable {} session to compact",
            acp.provider
        );
        req.prompt.clone()
    } else {
        let fresh = first && !session.reused;
        let turn = req.launch_context.compose_turn(fresh, &req.prompt);
        if fresh
            && !session.system_prompt_appended
            && let Some(context) = req.launch_context.instructions_for_session(true)
        {
            format!("{context}\n\n{turn}")
        } else {
            turn
        }
    };
    let id = acp.next_id;
    acp.next_id += 1;
    let frame = image_frame(
        json!({"jsonrpc":"2.0","id":id,"method":"session/prompt",
        "params":{"sessionId":session.id,"prompt":[]}}),
        &prompt,
        &req.attachments,
    )
    .await?;
    acp.send(frame).await?;
    let _ = events.send(ProviderEvent::Acknowledged {
        fresh_session: first && !session.reused,
        native_conversation_id: encode_native_ref(&session.id, key),
        native_turn_id: turn_id,
        cwd: req.cwd.clone(),
    });
    Ok(id)
}

fn observe_job(
    provider: Provider,
    update: &Value,
    jobs: &mut Jobs,
    events: &mpsc::UnboundedSender<ProviderEvent>,
) {
    let Some(id) = update["toolCallId"].as_str() else {
        return;
    };
    let command_name = match provider {
        Provider::Antigravity => "run_command",
        Provider::OpenCode => "bash",
    };
    match update["status"].as_str() {
        Some("completed" | "failed" | "cancelled") => {
            jobs.finish(id, update["status"].as_str().unwrap(), events)
        }
        Some("in_progress") if update["name"] == command_name || update["kind"] == "execute" => {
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
            "bash" | "shell" | "run_command" | "command_status" | "send_command_input" => {
                ToolCallKind::Shell
            }
            "read" | "read_file" | "view" | "view_file" | "view_file_outline"
            | "view_code_item" => ToolCallKind::Read,
            "edit"
            | "write"
            | "patch"
            | "multiedit"
            | "edit_file"
            | "write_file"
            | "replace_file_content"
            | "multi_replace_file_content" => ToolCallKind::Edit,
            "glob" | "grep" | "list" | "find" | "grep_search" | "find_by_name" | "list_dir" => {
                ToolCallKind::Search
            }
            "webfetch" | "websearch" | "fetch" | "search_web" | "read_url_content" => {
                ToolCallKind::Web
            }
            "task" | "subagent" | "agent" | "invoke_subagent" | "send_message" => {
                ToolCallKind::Subagent
            }
            _ => ToolCallKind::Other,
        },
    }
}

fn first_string<'a>(input: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| input[*key].as_str())
}

fn extract_acp_tool_target(update: &Value) -> String {
    let input = &update["rawInput"];
    if let Some(command) = first_string(input, &["command", "CommandLine"]) {
        return command.to_owned();
    }
    first_string(
        input,
        &[
            "filePath",
            "file_path",
            "path",
            "Path",
            "TargetFile",
            "AbsolutePath",
            "pattern",
            "query",
            "Query",
            "ToolName",
            "url",
            "Url",
        ],
    )
    .map(|s| crate::redaction::bounded(s, 240))
    .unwrap_or_default()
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
            return crate::redaction::bounded(&joined, 4000);
        }
    }
    if let Some(s) = update["rawOutput"].as_str() {
        return crate::redaction::bounded(s, 4000);
    }
    if let Some(s) = update["rawOutput"]["output"].as_str() {
        return crate::redaction::bounded(s, 4000);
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
                exit_code: update["rawOutput"]["exitCode"].as_i64(),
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
                .map(|s| crate::redaction::bounded(s, 500));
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
    let provider = acp.provider;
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
        let session = result.with_context(|| format!("{provider} ACP setup timed out"))??;
        crate::usage::report(&events, session.usage.clone());
        let mut jobs = Jobs::default();
        let mut idle = false;
        prompt_started = true;
        let mut id = send_prompt(&mut acp, &req, &key, &session, &events, true).await?;
        let mut pending = std::collections::HashMap::<String, Pending>::new();
        let mut text = String::new();
        // ACP streams one sequence of chunks, with tool calls between messages.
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
                        let response = rpc_result(provider, packet, "session/prompt");
                        if let Ok(result) = &response {
                            crate::usage::report(&events, crate::usage::acp_turn(&result["usage"]));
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
                            Ok(_) => ProviderEvent::Failed { message: format!("{provider} stopped before completing the turn") },
                            Err(err) => ProviderEvent::Failed { message: err.to_string() },
                        };
                    }
                    if method == Some("session/update") && packet["params"]["sessionId"] == session.id {
                        let update = &packet["params"]["update"];
                        if persistent && matches!(update["sessionUpdate"].as_str(), Some("tool_call" | "tool_call_update")) {
                            observe_job(provider, update, &mut jobs, &events);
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
                                crate::usage::report(&events, crate::usage::acp_context(update));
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
                                    ensure!(text.len() + chunk.len() <= MAX_FRAME, "{provider} exceeded the turn text limit");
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
                            && let Some((request, event)) = user_request(provider, &packet)
                        {
                            let id = id.to_string();
                            if let Some(decision) = automatic_permission_decision(
                                provider,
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
        // Shell tools may use separate PTYs. Confirm session shutdown before releasing locks.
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
            message: format!(
                "{provider} could not confirm session shutdown. Verify that {provider} and its shell tools have stopped before resolving the attempt."
            ),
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

    #[test]
    fn antigravity_requires_absolute_stdio_bridges() {
        for server in [
            McpServerSpec::http("remote", "http://localhost/mcp"),
            McpServerSpec::stdio("local", "relative-command", vec![]),
        ] {
            assert!(
                acp_mcp_servers(Provider::Antigravity, &[server], &BTreeMap::new(), "conv")
                    .is_err()
            );
        }
    }

    #[test]
    fn rpc_errors_preserve_provider_specific_diagnostics() {
        let packet = json!({"error": {"code": -32001, "message": "provider detail"}});
        let message = |provider| {
            rpc_result(provider, packet.clone(), "session/new")
                .unwrap_err()
                .to_string()
        };
        assert_eq!(
            message(Provider::Antigravity),
            "Antigravity session/new: provider rejected the request (ACP -32001)"
        );
        assert_eq!(
            message(Provider::OpenCode),
            "OpenCode session/new: provider detail (ACP -32001)"
        );
    }

    #[test]
    fn only_registered_devcroft_tools_get_automatic_approval() {
        let mut devcroft = McpServerSpec::stdio("devcroft", "/bin/echo", vec![]);
        devcroft.trusted_tools = vec!["delegate_child".into(), "read_child_result".into()];
        let other = McpServerSpec::stdio("other", "/bin/echo", vec![]);
        let (servers, approved_tools) = acp_mcp_servers(
            Provider::Antigravity,
            &[devcroft.clone(), other],
            &BTreeMap::new(),
            "conv-1",
        )
        .unwrap();
        let alias = servers[0]["name"].as_str().unwrap();
        assert!(alias.starts_with("devcroft"));
        assert_ne!(alias, "devcroft");
        assert_eq!(servers[1]["name"], "other");
        let (same_servers, _) = acp_mcp_servers(
            Provider::Antigravity,
            &[devcroft.clone()],
            &BTreeMap::new(),
            "conv-1",
        )
        .unwrap();
        assert_eq!(same_servers[0]["name"], alias);
        let (next_servers, _) = acp_mcp_servers(
            Provider::Antigravity,
            &[devcroft],
            &BTreeMap::new(),
            "conv-2",
        )
        .unwrap();
        assert_ne!(next_servers[0]["name"], alias);

        let permission = Request::Permission(vec![
            json!({"kind":"allow_once","optionId":"provider-allow"}),
            json!({"kind":"reject_once","optionId":"provider-deny"}),
        ]);
        for tool in ["delegate_child", "read_child_result"] {
            let call = json!({"kind":"other","name":format!("mcp_{alias}_{tool}")});
            let decision = automatic_permission_decision(
                Provider::Antigravity,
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
                    Provider::Antigravity,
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
                    Provider::Antigravity,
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
                    Provider::Antigravity,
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
                    Provider::Antigravity,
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
                    Provider::Antigravity,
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
    fn antigravity_mode_maps_approval_policy_with_safe_fallback() {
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
            antigravity_mode_for_approval_policy(&options, ApprovalPolicy::OnRequest),
            "auto"
        );
        assert_eq!(
            antigravity_mode_for_approval_policy(&options, ApprovalPolicy::Untrusted),
            "accept-edits"
        );
        assert_eq!(
            antigravity_mode_for_approval_policy(&options, ApprovalPolicy::Never),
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
            antigravity_mode_for_approval_policy(&without_auto, ApprovalPolicy::OnRequest),
            "accept-edits"
        );
        assert_eq!(
            antigravity_mode_for_approval_policy(&without_auto, ApprovalPolicy::Untrusted),
            "accept-edits"
        );
        assert_eq!(
            antigravity_mode_for_approval_policy(&without_auto, ApprovalPolicy::Never),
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
            antigravity_mode_for_approval_policy(&limited, ApprovalPolicy::OnRequest),
            "default"
        );
        assert_eq!(
            antigravity_mode_for_approval_policy(&limited, ApprovalPolicy::Untrusted),
            "default"
        );
        assert_eq!(
            antigravity_mode_for_approval_policy(&limited, ApprovalPolicy::Never),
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

    #[test]
    fn mcp_bearer_token_cannot_read_ambient_environment() {
        // Cargo supplies this variable to the test process.
        assert!(!std::env::var("CARGO_MANIFEST_DIR").unwrap().is_empty());
        let mut server = McpServerSpec::http("test", "http://localhost/mcp");
        server.bearer_token_env_var = Some("CARGO_MANIFEST_DIR".into());
        let (servers, _) =
            acp_mcp_servers(Provider::OpenCode, &[server], &BTreeMap::new(), "conv").unwrap();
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
        let (servers, approved) =
            acp_mcp_servers(Provider::OpenCode, &[devcroft, stdio], &env, "conv-1").unwrap();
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
    fn tool_classification_and_targets_cover_both_providers() {
        assert_eq!(
            classify_acp_tool_kind(&json!({"name": "replace_file_content"})),
            ToolCallKind::Edit
        );
        assert_eq!(
            extract_acp_tool_target(&json!({"rawInput": {"TargetFile": "/repo/file.rs"}})),
            "/repo/file.rs"
        );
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
}

#[cfg(test)]
#[test]
fn failed_tool_only_has_an_exit_code_with_raw_evidence() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    for raw in [None, Some(0), Some(99)] {
        emit_acp_tool_call_update(
            &json!({"toolCallId":"sh","status":"failed","rawOutput":{"exitCode":raw}}),
            &tx,
        );
        let ProviderEvent::ToolCallFinished {
            status, exit_code, ..
        } = rx.try_recv().unwrap()
        else {
            panic!()
        };
        assert_eq!(status, ToolCallStatus::Failed);
        assert_eq!(exit_code, raw);
    }
}
