use std::{
    env,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Output, Stdio},
    time::Duration,
};

use devcroft_next_agent_runtime::ScrubbedEnv;
use devcroft_next_protocol::v1::Profile;
use tokio::{process::Command, time::timeout};

use crate::{error::HostError, profiles::managed_github_dir};

pub(crate) struct GitHubCli {
    pub config_dir: PathBuf,
    managed: bool,
    custom: bool,
}

impl GitHubCli {
    pub fn for_profile(data_root: &Path, profile: &Profile) -> Result<Self, HostError> {
        let custom = !profile.gh_config_dir.is_empty();
        let config_dir = if profile.use_managed_github_config {
            managed_github_dir(data_root, profile)?
        } else if custom {
            PathBuf::from(&profile.gh_config_dir)
        } else if let Some(path) = env::var_os("GH_CONFIG_DIR").filter(|path| !path.is_empty()) {
            PathBuf::from(path)
        } else if let Some(path) = env::var_os("XDG_CONFIG_HOME").filter(|path| !path.is_empty()) {
            PathBuf::from(path).join("gh")
        } else {
            env::home_dir()
                .ok_or_else(|| {
                    HostError::FailedPrecondition(
                        "Could not find the GitHub CLI config directory.".into(),
                    )
                })?
                .join(".config/gh")
        };
        if !config_dir.is_absolute() {
            return Err(HostError::FailedPrecondition(
                "The GitHub CLI config directory must be an absolute path.".into(),
            ));
        }
        Ok(Self {
            config_dir,
            managed: profile.use_managed_github_config,
            custom,
        })
    }

    pub async fn read_command(&self, cwd: &Path, args: &[&str]) -> Result<Command, HostError> {
        let mut cmd = self.command(cwd, args)?;
        if self.custom {
            let sign_in = || {
                HostError::FailedPrecondition(
                    "Sign in to GitHub CLI using the custom config directory for this profile."
                        .into(),
                )
            };
            let configured = self
                .capture(self.command(cwd, &["config", "get", "user", "--host", "github.com"])?)
                .await?;
            let login = github_login_name(&configured.stdout)
                .filter(|_| configured.status.success())
                .ok_or_else(sign_in)?;
            // A custom config can share the system keyring, but gh must resolve this specific
            // user. Its normal lookups may fall back to a hostname-wide Keychain entry.
            let output = self
                .capture(self.command(
                    cwd,
                    &["auth", "token", "--hostname", "github.com", "--user", login],
                )?)
                .await?;
            let token = std::str::from_utf8(&output.stdout)
                .unwrap_or_default()
                .trim();
            if !output.status.success()
                || token.is_empty()
                || token.len() > 4096
                || !token.bytes().all(|b| b.is_ascii_graphic())
            {
                return Err(sign_in());
            }
            cmd.env("GH_TOKEN", token);
        }
        Ok(cmd)
    }

    pub async fn write_command(&self, cwd: &Path, args: &[&str]) -> Result<Command, HostError> {
        let mut cmd = self.read_command(cwd, args).await?;
        cmd.stdin(Stdio::piped());
        Ok(cmd)
    }

    fn command(&self, cwd: &Path, args: &[&str]) -> Result<Command, HostError> {
        let argv = self.argv(args)?;
        let mut cmd = Command::new(&argv[0]);
        cmd.args(&argv[1..])
            .current_dir(cwd)
            .env_clear()
            .envs(self.environment().set)
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for name in ["HOME", "PATH"] {
            if let Some(value) = env::var_os(name) {
                cmd.env(name, value);
            }
        }
        Ok(cmd)
    }

    pub async fn account(&self, cwd: &Path) -> Result<String, HostError> {
        let cmd = self
            .read_command(
                cwd,
                &["api", "user", "--hostname", "github.com", "--jq", ".login"],
            )
            .await?;
        let output = self.capture(cmd).await?;
        if !output.status.success() {
            let message = String::from_utf8_lossy(&output.stderr).to_ascii_lowercase();
            if output.status.code() == Some(4)
                || message.contains("gh auth login")
                || message.contains("http 401")
            {
                return Ok(String::new());
            }
            return Err(HostError::FailedPrecondition(
                "Could not verify the GitHub CLI account.".into(),
            ));
        }
        github_login_name(&output.stdout)
            .map(str::to_owned)
            .ok_or_else(|| {
                HostError::FailedPrecondition(
                    "GitHub CLI returned an unexpected account name.".into(),
                )
            })
    }

    async fn capture(&self, mut cmd: Command) -> Result<Output, HostError> {
        timeout(Duration::from_secs(8), cmd.output())
            .await
            .map_err(|_| HostError::FailedPrecondition("GitHub did not respond in time.".into()))?
            .map_err(|_| HostError::FailedPrecondition("Could not start GitHub CLI.".into()))
    }

    pub fn login_command(&self) -> Result<(Vec<String>, ScrubbedEnv), HostError> {
        if !self.managed {
            return Err(HostError::FailedPrecondition(
                "Save the profile with a managed GitHub sign-in first.".into(),
            ));
        }
        let argv = self.argv(&[
            "auth",
            "login",
            "--hostname",
            "github.com",
            "--web",
            "--insecure-storage",
        ])?;
        let mut env = self.environment();
        // Even if a future gh prompts to configure a Git helper, direct it to the private folder.
        env.set.insert(
            "GIT_CONFIG_GLOBAL".into(),
            self.config_dir
                .join("gitconfig")
                .to_string_lossy()
                .into_owned(),
        );
        Ok((argv, env))
    }

    fn argv(&self, args: &[&str]) -> Result<Vec<String>, HostError> {
        let gh = find_gh().ok_or_else(|| {
            HostError::FailedPrecondition(
                "GitHub CLI (gh) was not found. Install it and try again.".into(),
            )
        })?;
        let mut argv = Vec::new();
        #[cfg(target_os = "macos")]
        if self.managed {
            // gh uses a hostname-wide Keychain item, including during file-backed login.
            // Restrict its Keychain helper for managed configurations only.
            argv.extend(["/usr/bin/sandbox-exec", "-p", r#"(version 1)(allow default)(deny process-exec (literal "/usr/bin/security"))"#].map(str::to_owned));
        }
        argv.push(gh.to_string_lossy().into_owned());
        argv.extend(args.iter().map(|arg| (*arg).to_owned()));
        Ok(argv)
    }

    fn environment(&self) -> ScrubbedEnv {
        let mut env = ScrubbedEnv::default();
        env.unset.extend(
            [
                "GH_TOKEN",
                "GITHUB_TOKEN",
                "GH_ENTERPRISE_TOKEN",
                "GITHUB_ENTERPRISE_TOKEN",
                "GH_HOST",
                "GH_REPO",
                "GH_DEBUG",
                "DEBUG",
                "GH_FORCE_TTY",
                "GIT_CONFIG",
                "GIT_CONFIG_COUNT",
                "GIT_CONFIG_PARAMETERS",
            ]
            .map(str::to_owned),
        );
        env.set.extend(
            [
                (
                    "GH_CONFIG_DIR",
                    self.config_dir.to_string_lossy().into_owned(),
                ),
                ("GH_PROMPT_DISABLED", "1".into()),
                ("GH_NO_UPDATE_NOTIFIER", "1".into()),
                ("GH_NO_EXTENSION_UPDATE_NOTIFIER", "1".into()),
                ("GH_TELEMETRY", "0".into()),
            ]
            .map(|(name, value)| (name.to_owned(), value)),
        );
        #[cfg(target_os = "linux")]
        if self.managed {
            // gh's Linux keyring uses the session D-Bus Secret Service.
            env.set.insert(
                "DBUS_SESSION_BUS_ADDRESS".into(),
                "unix:path=/dev/null".into(),
            );
        }
        env
    }
}

fn github_login_name(output: &[u8]) -> Option<&str> {
    let login = std::str::from_utf8(output).ok()?.trim();
    (!login.is_empty()
        && login.len() <= 100
        && login
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
    .then_some(login)
}

fn find_gh() -> Option<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    let home = env::var_os("HOME").map(PathBuf::from);
    env::split_paths(&path)
        .chain(home.into_iter().flat_map(|home| {
            [
                home.join(".local/bin"),
                home.join(".local/share/mise/shims"),
            ]
        }))
        .chain([
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
        ])
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("gh"))
        .find(|path| {
            path.metadata()
                .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        })
}
