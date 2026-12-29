use anyhow::{Context, Result, ensure};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{process::Command, sync::mpsc};

use crate::{
    DispatchTurnRequest, ProfileAccountConfig, ProviderAdapter, ProviderDriver, ProviderEvent,
    ProviderModelInfo, ProviderSession, ProviderSessionHandle, ProviderTurnHandle, ScrubbedEnv,
    StartSessionRequest,
    acp::{self, Provider, canonical_directory},
};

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
        let path = self
            .binary_override
            .clone()
            .or_else(|| crate::find_binary("agy", Some("DEVCROFT_AGY_BIN")))
            .context("agy CLI was not found")?;
        // Anchor relative overrides before changing cwd. Shims like mise dispatch
        // by argv[0], so resolving the symlink would launch mise itself.
        let path = std::path::absolute(path).context("resolve agy CLI")?;
        ensure!(
            crate::binary::is_executable_file(&path),
            "Antigravity CLI is not executable: {}",
            path.display()
        );
        Ok(path)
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
        let cmd = acp_command(&binary, account, &paths, &cwd, &BTreeMap::new())?;
        acp::list_models(Provider::Antigravity, cmd, &cwd).await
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
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .process_group(0);
    Ok(cmd)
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
        managed.canonicalize().is_ok_and(|path| path == home)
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

impl ProviderAdapter for AntigravityAdapter {
    fn driver(&self) -> ProviderDriver {
        ProviderDriver::Antigravity
    }

    fn dispatch_turn(
        &self,
        req: DispatchTurnRequest,
        events: mpsc::UnboundedSender<ProviderEvent>,
    ) -> Result<Box<dyn ProviderTurnHandle>> {
        Ok(Box::new(acp::spawn(
            Provider::Antigravity,
            req,
            events,
            false,
            |req| self.command(req),
        )?))
    }
}

impl ProviderSession for AntigravityAdapter {
    fn start_session(
        &self,
        start: StartSessionRequest,
        events: mpsc::UnboundedSender<ProviderEvent>,
    ) -> Result<ProviderSessionHandle> {
        let handle = acp::spawn(
            Provider::Antigravity,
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

    #[test]
    fn antigravity_preserves_shim_name_for_login_and_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let shim = dir.path().join("agy");
        std::os::unix::fs::symlink("/bin/sh", &shim).unwrap();
        let adapter = AntigravityAdapter::with_binary(dir.path().into(), &shim);
        assert_eq!(adapter.sign_in_binary().unwrap(), shim);
        let output = std::process::Command::new(adapter.resolve_binary().unwrap())
            .args(["-c", r#"printf %s "${0##*/}""#])
            .output()
            .unwrap();
        assert_eq!(output.stdout, b"agy");
    }
}
