use anyhow::{Context, Result, ensure};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Stdio,
};
use tokio::{process::Command, sync::mpsc};

use crate::{
    DispatchTurnRequest, ProfileAccountConfig, ProviderAdapter, ProviderDriver, ProviderEvent,
    ProviderModelInfo, ProviderSession, ProviderSessionHandle, ProviderTurnHandle, ScrubbedEnv,
    StartSessionRequest,
    acp::{self, Provider, canonical_directory},
};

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
        let cmd = acp_command(&binary, account, &home, &cwd, &BTreeMap::new())?;
        acp::list_models(Provider::OpenCode, cmd, &cwd).await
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
        Ok(Box::new(acp::spawn(
            Provider::OpenCode,
            req,
            events,
            false,
            |req| self.command(req),
        )?))
    }
}

impl ProviderSession for OpenCodeAdapter {
    fn start_session(
        &self,
        start: StartSessionRequest,
        events: mpsc::UnboundedSender<ProviderEvent>,
    ) -> Result<ProviderSessionHandle> {
        let handle = acp::spawn(
            Provider::OpenCode,
            start.dispatch(Default::default()),
            events,
            true,
            |req| self.command(req),
        )?;
        Ok(ProviderSessionHandle {
            pid: handle.process_pid(),
            tx: handle.control_tx,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ApprovalPolicy;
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
