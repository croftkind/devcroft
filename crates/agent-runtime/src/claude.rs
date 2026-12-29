use crate::{
    encode_native_ref, parse_resumable_session_id, transport::*, turn_handle::ProcessHandle,
};
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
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
    RuntimeRequestKind, ScrubbedEnv, ToolCallKind, ToolCallStatus, canonical_or_normalized,
    process::{process_start_time_ms, shutdown_child},
};

const SETUP_TIMEOUT: Duration = Duration::from_secs(30);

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

    pub async fn discover_models(
        &self,
        account: &ProfileAccountConfig,
    ) -> Result<(crate::ProviderAvailabilityState, Vec<ProviderModelInfo>)> {
        let scratch = tempfile::tempdir().context("create Claude model probe directory")?;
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
        ])
        .current_dir(&cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .process_group(0);

        let _config = add_mcp_config(&mut cmd, &[], &BTreeMap::new())?;
        let env = ScrubbedEnv::build(account, &BTreeMap::new());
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
            // The initialize response includes account information and the catalog.
            if response["account"].is_null() {
                return Ok((crate::ProviderAvailabilityState::SignedOut, Vec::new()));
            }
            parse_model_catalog(&response)
                .map(|models| (crate::ProviderAvailabilityState::Authenticated, models))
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
        let binary = self.resolve_binary()?;
        let (mut cmd, reuse_key, resumed_session_id, launch_files) =
            build_turn_command(&binary, &req)?;
        let mut child = cmd.spawn().context("launch Claude CLI")?;
        let pid = child.id().context("Claude process has no PID")?;
        let os_start_ms = process_start_time_ms(pid);
        let start_ms = os_start_ms.unwrap_or(0);
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let _ = events.send(ProviderEvent::ProcessStarted {
            process_pid: pid,
            process_start_ms: start_ms,
        });

        let (control_tx, control_rx) = mpsc::unbounded_channel();
        let leader_reaped = Arc::new(AtomicBool::new(pid == 0));
        let group_alive = Arc::new(AtomicBool::new(pid != 0));
        let handle = ProcessHandle {
            pid,
            process_start_ms: os_start_ms,
            leader_reaped: Arc::clone(&leader_reaped),
            group_alive: Arc::clone(&group_alive),
            control_tx,
            force_killed: Arc::new(AtomicBool::new(false)),
        };

        tokio::spawn(run_turn(
            req,
            reuse_key,
            resumed_session_id,
            launch_files,
            child,
            pid,
            ClaudeStream::new(stdin, stdout),
            control_rx,
            events,
            leader_reaped,
            group_alive,
        ));

        Ok(Box::new(handle))
    }
}

use crate::SessionCommand as Control;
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
        write_frame(&mut self.stdin, value).await
    }
    async fn next(&mut self) -> Result<Option<Value>> {
        loop {
            let n = read_bounded_line(&mut self.stdout, &mut self.buf, MAX_FRAME).await?;
            if n == 0 {
                return Ok(None);
            }
            let line = std::str::from_utf8(&self.buf)
                .context("Claude emitted non-UTF-8 output")?
                .trim();
            let parsed = serde_json::from_str::<Value>(line);
            self.buf.clear();
            if let Ok(value) = parsed {
                return Ok(Some(value));
            }
        }
    }
}

fn build_turn_command(
    binary: &Path,
    req: &DispatchTurnRequest,
) -> Result<(
    Command,
    String,
    Option<String>,
    Vec<tempfile::NamedTempFile>,
)> {
    let cwd = canonical_or_normalized(&req.cwd);
    let settings = json!({
        "sandbox": {
            "enabled": false,
        }
    });

    let reuse_key = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&json!([
            req.account.home_dir,
            req.account.login_generation,
            req.approval_policy,
            req.account.config_json,
        ]))?)
    );

    let resumed_session_id = req
        .resume_session
        .as_ref()
        .and_then(|rec| parse_resumable_session_id(&rec.native_ref, &reuse_key));

    let mut cmd = Command::new(binary);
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
    ]);
    let mut launch_files = vec![add_mcp_config(
        &mut cmd,
        &req.mcp_servers,
        &req.launch_context.env_vars,
    )?];
    cmd.arg("--settings").arg(settings.to_string());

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
    let dev_instructions = req.launch_context.developer_instructions.trim();
    if !dev_instructions.is_empty() {
        use std::io::Write as _;
        let mut tmp = tempfile::Builder::new()
            .prefix("devcroft-claude-prompt-")
            .suffix(".md")
            .tempfile()
            .context("create Claude system prompt file")?;
        tmp.write_all(dev_instructions.as_bytes())
            .context("write Claude system prompt file")?;
        tmp.flush().context("flush Claude system prompt file")?;
        cmd.arg("--append-system-prompt-file").arg(tmp.path());
        launch_files.push(tmp);
    }
    if let Some(ws_repos) = req.launch_context.env_vars.get("DEVCROFT_WORKSPACE_REPOS") {
        let ws_repos_path = canonical_or_normalized(Path::new(ws_repos));
        if ws_repos_path != cwd && ws_repos_path.is_dir() {
            cmd.arg("--add-dir").arg(ws_repos_path);
        }
    }

    cmd.current_dir(&cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .process_group(0);

    let env = ScrubbedEnv::build(&req.account, &req.launch_context.env_vars);
    env.apply_to_tokio_command(&mut cmd);

    Ok((cmd, reuse_key, resumed_session_id, launch_files))
}

// The caller keeps the private file alive until the CLI has exited.
fn add_mcp_config(
    cmd: &mut Command,
    servers: &[McpServerSpec],
    launch_env: &BTreeMap<String, String>,
) -> Result<tempfile::NamedTempFile> {
    // NamedTempFile creates the file atomically with mode 0600 on Unix.
    let mut file = tempfile::Builder::new()
        .prefix("devcroft-claude-mcp-")
        .suffix(".json")
        .tempfile()
        .context("create Claude MCP config")?;
    serde_json::to_writer(&mut file, &build_mcp_config(servers, launch_env))
        .context("write Claude MCP config")?;
    cmd.arg("--mcp-config").arg(file.path());
    Ok(file)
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

fn resolve_binary() -> Result<PathBuf> {
    crate::find_binary("claude", Some("DEVCROFT_CLAUDE_BIN"))
        .context("claude CLI was not found")?
        .canonicalize()
        .context("resolve claude CLI")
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
    AutoAllow,
    AskUser(PendingRequest, ProviderEvent),
}

fn evaluate_can_use_tool(
    request_id: &str,
    req_body: &Value,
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

fn user_content(req: &DispatchTurnRequest, prompt_text: &str) -> Value {
    let enriched_text =
        crate::format_non_image_attachments_for_prompt(prompt_text, &req.attachments);
    if req.attachments.iter().any(|a| a.is_image()) {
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
    }
}

#[derive(Default)]
struct ClaudeOutput {
    accumulated_text: String,
    streamed_partial_for_msg: bool,
    tracked_tools: HashMap<String, ToolCallKind>,
    last_context_input: Option<(String, u64)>,
}
impl ClaudeOutput {
    fn observe(&mut self, msg: &Value, events: &mpsc::UnboundedSender<ProviderEvent>) {
        match msg["type"].as_str().unwrap_or_default() {
            "stream_event" => {
                let ev = &msg["event"];
                match ev["type"].as_str().unwrap_or_default() {
                    "message_start" => {
                        self.streamed_partial_for_msg = false;
                    }
                    "content_block_delta" => {
                        if ev["delta"]["type"] == "thinking_delta"
                            && let Some(thinking) = ev["delta"]["thinking"].as_str()
                            && !thinking.is_empty()
                        {
                            let _ = events.send(ProviderEvent::ThoughtDelta {
                                text: thinking.to_owned(),
                            });
                        } else if ev["delta"]["type"] == "text_delta"
                            && let Some(text) = ev["delta"]["text"].as_str()
                            && !text.is_empty()
                        {
                            let text = if !self.streamed_partial_for_msg
                                && !self.accumulated_text.is_empty()
                            {
                                format!("\n\n{text}")
                            } else {
                                text.to_owned()
                            };
                            self.streamed_partial_for_msg = true;
                            self.accumulated_text.push_str(&text);
                            let _ = events.send(ProviderEvent::TextDelta { text });
                        }
                    }
                    _ => {}
                }
            }
            "assistant" => {
                if msg["parent_tool_use_id"].is_null()
                    && let Some(model) = msg["message"]["model"].as_str()
                    && let Some(tokens) =
                        crate::usage::claude_input_tokens(&msg["message"]["usage"])
                {
                    self.last_context_input = Some((model.to_owned(), tokens));
                }
                if let Some(blocks) = msg["message"]["content"].as_array() {
                    for block in blocks {
                        match block["type"].as_str().unwrap_or_default() {
                            "text" => {
                                if !self.streamed_partial_for_msg
                                    && let Some(text) = block["text"].as_str()
                                    && !text.is_empty()
                                {
                                    let text = if !self.accumulated_text.is_empty() {
                                        format!("\n\n{text}")
                                    } else {
                                        text.to_owned()
                                    };
                                    self.accumulated_text.push_str(&text);
                                    let _ = events.send(ProviderEvent::TextDelta { text });
                                }
                            }
                            "tool_use" => {
                                let name = block["name"].as_str().unwrap_or("tool");
                                let id = block["id"]
                                    .as_str()
                                    .filter(|s| !s.is_empty())
                                    .map(str::to_owned)
                                    .unwrap_or_else(|| Uuid::new_v4().to_string());
                                let input = &block["input"];
                                let kind = classify_claude_tool_kind(name);
                                let (title, target) = describe_claude_tool_use(name, input);
                                self.tracked_tools.insert(id.clone(), kind);
                                let _ = events.send(ProviderEvent::ToolCallStarted {
                                    tool_call_id: id,
                                    kind,
                                    title,
                                    target,
                                });
                            }
                            _ => {}
                        }
                    }
                }
                self.streamed_partial_for_msg = false;
            }
            "user" => {
                if let Some(blocks) = msg["message"]["content"].as_array() {
                    for block in blocks {
                        if block["type"] == "tool_result"
                            && let Some(tool_id) = block["tool_use_id"].as_str()
                            && let Some(kind) = self.tracked_tools.remove(tool_id)
                        {
                            let output = extract_tool_result_text(&block["content"]);
                            let is_error = block["is_error"].as_bool() == Some(true);
                            let exit_code = if kind == ToolCallKind::Shell {
                                Some(if is_error { 1 } else { 0 })
                            } else {
                                None
                            };
                            let _ = events.send(ProviderEvent::ToolCallFinished {
                                tool_call_id: tool_id.to_owned(),
                                status: if is_error {
                                    ToolCallStatus::Failed
                                } else {
                                    ToolCallStatus::Completed
                                },
                                exit_code,
                                output,
                            });
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

mod session;

#[allow(clippy::too_many_arguments)]
async fn run_turn(
    req: DispatchTurnRequest,
    reuse_key: String,
    resumed_session_id: Option<String>,
    _launch_files: Vec<tempfile::NamedTempFile>,
    mut child: Child,
    pid: u32,
    mut stream: ClaudeStream,
    mut control: mpsc::UnboundedReceiver<Control>,
    events: mpsc::UnboundedSender<ProviderEvent>,
    leader_reaped: Arc<AtomicBool>,
    group_alive: Arc<AtomicBool>,
) {
    let mut force = false;
    let mut cancel_requested = false;
    let mut cancel_deadline: Option<tokio::time::Instant> = None;
    let mut pending_requests: HashMap<String, PendingRequest> = HashMap::new();
    let mut output = ClaudeOutput::default();
    let mut acknowledged = false;

    let stderr = Arc::default();
    let reader = tokio::spawn(collect_stderr(
        child.stderr.take().expect("piped stderr"),
        Arc::clone(&stderr),
    ));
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
            biased;
            ctrl = control.recv() => {
                if let Some(Control::Shutdown(f)) = ctrl {
                    force = f;
                    return Ok(ProviderEvent::Cancelled);
                }
                return Ok(ProviderEvent::Cancelled);
            }
            res = tokio::time::timeout(SETUP_TIMEOUT, wait_for_control_response(&mut stream, &init_id)) => {
                res.context("timed out initializing Claude CLI")??
            }
        };
        crate::usage::report(&events, crate::usage::claude_plan(&init_res));

        ensure!(req.prompt.trim() != "/compact" || resumed_session_id.is_some(), "No resumable Claude session to compact");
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
        let content_value = user_content(&req,&prompt_text);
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
                            Some(Control::Cancel) => continue,
                            None | Some(Control::Shutdown(_) | Control::Send(_) | Control::Stop(_) | Control::AdmitProactiveTurn | Control::DenyProactiveTurn) => {
                                force = true;
                                return Ok(ProviderEvent::Cancelled);
                            }
                            Some(Control::Answer(id, ..)) => {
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
                            Some(Control::Cancel) => {
                                cancel_requested = true;

                                // Deny any pending requests so Claude can unwind immediately.
                                for (_, pending) in pending_requests.drain() {
                                    let _ = stream
                                        .send(&build_deny_response(&pending.request_id, "Turn cancelled"))
                                        .await;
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
                            Some(Control::Answer(id,decision,answer_json)) => {
                                // Ignore duplicate or late answers safely.
                                if let Some(pending) = pending_requests.remove(&id) {
                                    let resp = pending.build_response(&decision, &answer_json);
                                    stream.send(&resp).await?;
                                }
                                continue;
                            }
                            None | Some(Control::Shutdown(_) | Control::Send(_) | Control::Stop(_) | Control::AdmitProactiveTurn | Control::DenyProactiveTurn) => {
                                force = true;
                                return Ok(ProviderEvent::Cancelled);
                            }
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
                            cwd: canonical_or_normalized(&req.cwd),
                        });
                    }
                }
                "stream_event" | "assistant" | "user" => output.observe(&msg, &events),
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
                        match evaluate_can_use_tool(request_id, req_body, req.approval_policy) {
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
                    let last_input = output.last_context_input.as_ref().map(|(model, tokens)| (model.as_str(), *tokens));
                    crate::usage::report(&events, crate::usage::claude_turn(&msg, last_input));
                    if !acknowledged
                        && let Some(sid) = msg["session_id"].as_str().filter(|s| !s.is_empty())
                    {
                        acknowledged = true;
                        let _ = events.send(ProviderEvent::Acknowledged {
                            native_conversation_id: encode_native_ref(sid, &reuse_key),
                            native_turn_id: req.attempt_id.clone(),
                            cwd: canonical_or_normalized(&req.cwd),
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
                        .unwrap_or(output.accumulated_text);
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
        &leader_reaped,
        &group_alive,
        force,
    )
    .await;
    let stderr = drain_stderr_bounded(reader, &stderr).await;

    let final_event = if !stopped {
        ProviderEvent::StopUnconfirmed {
            process_pid: pid,
            message: "Claude process group did not stop cleanly".to_owned(),
        }
    } else {
        match outcome {
            Ok(ev) => ev,
            Err(err) => ProviderEvent::Failed {
                message: append_stderr_context(format!("{err:#}"), &stderr),
            },
        }
    };
    let _ = events.send(final_event);
}

fn classify_claude_tool_kind(name: &str) -> ToolCallKind {
    if name.starts_with("mcp__") {
        return ToolCallKind::Mcp;
    }
    match name {
        "Bash" => ToolCallKind::Shell,
        "Read" => ToolCallKind::Read,
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => ToolCallKind::Edit,
        "Grep" | "Glob" | "LS" => ToolCallKind::Search,
        "WebFetch" | "WebSearch" => ToolCallKind::Web,
        "Task" | "Agent" => ToolCallKind::Subagent,
        _ => ToolCallKind::Other,
    }
}

fn describe_claude_tool_use(name: &str, input: &Value) -> (String, String) {
    let target = input["command"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| {
            input["file_path"]
                .as_str()
                .or_else(|| input["pattern"].as_str())
                .or_else(|| input["query"].as_str())
                .or_else(|| input["url"].as_str())
                .or_else(|| input["path"].as_str())
                .unwrap_or_default()
                .chars()
                .take(240)
                .collect::<String>()
        });
    let title = input["description"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.chars().take(160).collect::<String>())
        .unwrap_or_else(|| name.to_owned());
    (title, target)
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
    fn mcp_credentials_stay_in_private_file_until_cli_cleanup() {
        use std::os::unix::fs::PermissionsExt;

        let mut cmd = Command::new("claude");
        let mut server = McpServerSpec::http("test", "http://localhost/mcp");
        server.bearer_token_env_var = Some("TEST_TOKEN".into());
        let env = BTreeMap::from([("TEST_TOKEN".into(), "private-token".into())]);
        let file = add_mcp_config(&mut cmd, &[server], &env).unwrap();
        let path = file.path().to_owned();
        assert_eq!(
            cmd.as_std().get_args().collect::<Vec<_>>(),
            [std::ffi::OsStr::new("--mcp-config"), path.as_os_str()]
        );
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        let config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            config["mcpServers"]["test"]["headers"]["Authorization"],
            "Bearer private-token"
        );
        drop(file);
        assert!(!path.exists());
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
        let ToolPermissionAction::AskUser(pending, event) =
            evaluate_can_use_tool("req-q1", &req_body, ApprovalPolicy::OnRequest)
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
}
