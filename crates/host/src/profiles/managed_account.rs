#[cfg(test)]
use std::process::Command;
use std::{
    fs::{self, DirBuilder, File, OpenOptions, TryLockError},
    io::{ErrorKind, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

use devcroft_agent_runtime::{
    ProfileAccountConfig, ProviderDriver, ScrubbedEnv, expand_ssh_command_for_current_home,
    expand_tilde_path_for_current_home,
};
use devcroft_protocol::v1::{Profile, ProviderInstance};
use rusqlite::{Connection, params};
use uuid::Uuid;

use crate::{
    error::{HostError, hash_payload},
    git::GitCmd,
};

// Keep the login marker outside the provider's managed home.
fn open_login_marker(home: &Path) -> Result<File, HostError> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(home.with_extension("login-generation"))?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.nlink() != 1 {
        return Err(HostError::FailedPrecondition(
            "The managed provider login marker must be a regular file.".into(),
        ));
    }
    Ok(file)
}

pub(super) fn begin_login(
    home: &Path,
    check_attempts: impl FnOnce() -> Result<(), HostError>,
) -> Result<File, HostError> {
    let mut file = open_login_marker(home)?;
    file.try_lock().map_err(|error| match error {
        TryLockError::WouldBlock => HostError::FailedPrecondition(
            "Wait for this provider's active turns or sign-in to finish.".into(),
        ),
        TryLockError::Error(error) => error.into(),
    })?;
    check_attempts()?;
    file.set_len(0)?;
    write!(file, "{}", Uuid::new_v4())?;
    Ok(file)
}

pub(crate) fn lock_account_for_turn(
    account: &mut ProfileAccountConfig,
) -> Result<Option<File>, HostError> {
    let Some(home) = &account.managed_home else {
        return Ok(None);
    };
    let file = open_login_marker(home)?;
    file.try_lock_shared().map_err(|error| match error {
        TryLockError::WouldBlock => {
            HostError::FailedPrecondition("Finish signing in to this provider first.".into())
        }
        TryLockError::Error(error) => error.into(),
    })?;
    let mut generation = String::new();
    (&file).take(64).read_to_string(&mut generation)?;
    account.login_generation = (!generation.is_empty()).then_some(generation);
    Ok(Some(file))
}

pub(super) fn provider_home(
    data_root: &Path,
    profile_directory: &str,
    instance_id: &str,
    provider: &str,
) -> Result<Option<PathBuf>, HostError> {
    let config_components: &[&str] = match provider {
        "codex" => &[".codex"],
        "claude" => &[".claude"],
        "antigravity" => &[".gemini", "antigravity-cli"],
        "opencode" => &[".config", "opencode"],
        _ => return Ok(None),
    };
    let mut root = managed_profile_dir(data_root, profile_directory)?;
    for name in [&directory_key(instance_id), provider] {
        root.push(name);
        ensure_private_directory(&root)?;
    }
    let mut config = root.clone();
    for name in config_components {
        config.push(name);
        ensure_private_directory(&config)?;
    }
    if let Some(shared) = devcroft_agent_runtime::accounts::mbx_config_dir()
        && let Err(error) = link_mbx_config(&root, &shared)
    {
        // An unavailable build cache must not prevent provider sign-in.
        eprintln!(
            "Could not share mbx configuration in {}: {error}",
            root.display()
        );
    }
    Ok(Some(root))
}

fn link_mbx_config(home: &Path, shared: &Path) -> std::io::Result<()> {
    let config = home.join(".config");
    let link = config.join("mbx");
    if link == shared {
        return Ok(());
    }
    // Existing providers may have created .config with their own umask.
    // Never follow a replacement symlink or overwrite a profile's own settings.
    match DirBuilder::new().mode(0o700).create(&config) {
        Ok(()) => {}
        Err(err)
            if err.kind() == ErrorKind::AlreadyExists
                && fs::symlink_metadata(&config)?.is_dir() => {}
        Err(err) => return Err(err),
    }
    fs::create_dir_all(shared)?;
    match std::os::unix::fs::symlink(shared, &link) {
        Err(err) if err.kind() == ErrorKind::AlreadyExists => Ok(()),
        result => result,
    }
}

fn managed_profile_dir(data_root: &Path, profile_directory: &str) -> Result<PathBuf, HostError> {
    if profile_directory.is_empty()
        || !profile_directory
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    {
        return Err(HostError::FailedPrecondition(
            "Invalid managed profile directory name.".into(),
        ));
    }
    let mut root = data_root.canonicalize()?;
    for name in ["profiles", profile_directory] {
        root.push(name);
        ensure_private_directory(&root)?;
    }
    Ok(root)
}

pub(crate) fn managed_github_dir(
    data_root: &Path,
    profile: &Profile,
) -> Result<PathBuf, HostError> {
    let path = managed_profile_dir(data_root, &profile.directory_name)?.join("gh");
    ensure_private_directory(&path)?;
    Ok(path)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ProfileGitIdentity {
    pub author_name: Option<String>,
    pub author_email: Option<String>,
    pub ssh_command: Option<String>,
    pub signing_format: Option<String>,
    pub signing_key: Option<String>,
}

impl ProfileGitIdentity {
    pub fn from_profile(profile: &Profile) -> Self {
        Self {
            author_name: optional(&profile.git_author_name).map(str::to_owned),
            author_email: optional(&profile.git_author_email).map(str::to_owned),
            ssh_command: optional(&profile.ssh_command).map(expand_ssh_command_for_current_home),
            signing_format: optional(&profile.git_signing_format).map(str::to_owned),
            signing_key: optional(&profile.git_signing_key).map(expand_tilde_path_for_current_home),
        }
    }

    pub fn ssh_command(&self) -> Option<&str> {
        self.ssh_command.as_deref()
    }

    pub fn apply_to_repo(&self, repo_dir: &Path) -> Result<(), HostError> {
        self.apply_to_git_config(&repo_dir.join(".git/config"))
    }

    pub fn apply_to_git_config(&self, config_path: &Path) -> Result<(), HostError> {
        if !config_path.is_file() {
            return Ok(());
        }
        // Startup reconciles every checkout. Let Git parse the file once and avoid
        // launching a writer (and taking config.lock) for each unchanged setting.
        let config = GitCmd::default()
            .command()
            .args(["config", "--null", "--list", "--file"])
            .arg(config_path)
            .output()?;
        if !config.status.success() {
            return Err(HostError::Internal(anyhow::anyhow!(
                "read Git config {}: {}",
                config_path.display(),
                String::from_utf8_lossy(&config.stderr).trim()
            )));
        }
        for (key, desired) in [
            ("user.name", self.author_name.as_deref()),
            ("user.email", self.author_email.as_deref()),
            ("core.sshcommand", self.ssh_command.as_deref()),
            ("user.signingkey", self.signing_key.as_deref()),
            ("commit.gpgsign", self.signing_key.as_ref().map(|_| "true")),
            ("gpg.format", self.signing_format.as_deref()),
        ] {
            // --null emits key LF value NUL, or just key NUL for a bare flag.
            let mut entries = config.stdout.split(|b| *b == 0).filter_map(|entry| {
                let mut parts = entry.splitn(2, |b| *b == b'\n');
                (parts.next()? == key.as_bytes()).then(|| parts.next())
            });
            let matches = match (entries.next(), desired) {
                (None, None) => true,
                (Some(Some(value)), Some(expected)) => {
                    value == expected.as_bytes() && entries.next().is_none()
                }
                _ => false,
            };
            if !matches {
                set_or_unset_git_config(config_path, key, desired)?;
            }
        }
        Ok(())
    }
}

fn set_or_unset_git_config(
    config_path: &Path,
    key: &str,
    value: Option<&str>,
) -> Result<(), HostError> {
    let mut cmd = GitCmd::default().command();
    cmd.arg("config").arg("--file").arg(config_path);
    match value {
        Some(v) => {
            let output = cmd.args([key, v]).output().map_err(|err| {
                HostError::Internal(anyhow::anyhow!("run git config {key}: {err}"))
            })?;
            if !output.status.success() {
                return Err(HostError::Internal(anyhow::anyhow!(
                    "git config --file {} {key} failed: {}",
                    config_path.display(),
                    String::from_utf8_lossy(&output.stderr).trim()
                )));
            }
        }
        None => {
            let output = cmd.args(["--unset-all", key]).output().map_err(|err| {
                HostError::Internal(anyhow::anyhow!("run git config --unset-all {key}: {err}"))
            })?;
            // Exit code 5 means key was not present, which is fine.
            if !output.status.success() && output.status.code() != Some(5) {
                return Err(HostError::Internal(anyhow::anyhow!(
                    "git config --file {} --unset-all {key} failed: {}",
                    config_path.display(),
                    String::from_utf8_lossy(&output.stderr).trim()
                )));
            }
        }
    }
    Ok(())
}

pub(crate) fn profile_terminal_env(
    data_root: &Path,
    profile: &Profile,
) -> Result<ScrubbedEnv, HostError> {
    let mut env = ScrubbedEnv::default();
    let identity = ProfileGitIdentity::from_profile(profile);

    if let Some(name) = identity.author_name {
        env.set.insert("GIT_AUTHOR_NAME".to_owned(), name.clone());
        env.set.insert("GIT_COMMITTER_NAME".to_owned(), name);
    }
    if let Some(email) = identity.author_email {
        env.set.insert("GIT_AUTHOR_EMAIL".to_owned(), email.clone());
        env.set.insert("GIT_COMMITTER_EMAIL".to_owned(), email);
    }
    if let Some(ssh) = identity.ssh_command {
        env.set.insert("GIT_SSH_COMMAND".to_owned(), ssh);
    }

    let gh_dir = if profile.use_managed_github_config {
        Some(managed_github_dir(data_root, profile)?)
    } else {
        optional(&profile.gh_config_dir).map(PathBuf::from)
    };
    if let Some(gh_dir) = gh_dir {
        for key in [
            "GH_TOKEN",
            "GITHUB_TOKEN",
            "GH_ENTERPRISE_TOKEN",
            "GITHUB_ENTERPRISE_TOKEN",
        ] {
            env.unset.insert(key.to_owned());
        }
        env.set.insert(
            "GH_CONFIG_DIR".to_owned(),
            gh_dir.to_string_lossy().into_owned(),
        );
    }
    env.set.insert(
        "GH_HOST".to_owned(),
        crate::github::profile_github_host(profile).to_owned(),
    );

    Ok(env)
}

pub(crate) fn inherit_git_defaults(home: &Path, cwd: &Path) -> anyhow::Result<PathBuf> {
    let output = GitCmd::default().command()
        .args([
            "config",
            "--global",
            "--includes",
            "--null",
            "--get-regexp",
            r"^(user\.(name|email|signingkey)|core\.sshcommand|gpg\.format|commit\.gpgsign|tag\.gpgsign|push\.autosetupremote|url\..*\.(push)?insteadof)$",
        ])
        .current_dir(cwd)
        .output()?;
    let mut config = tempfile::NamedTempFile::new_in(home)?;
    if output.status.success() {
        write_git_defaults(&mut config, &String::from_utf8_lossy(&output.stdout))?;
    }
    // Preserve Git's own managed-home and repository overrides over the inherited values.
    writeln!(
        config,
        "[include]\n\tpath = ~/.config/git/config\n\tpath = ~/.gitconfig"
    )?;
    let path = home.join("devcroft-git-defaults.config");
    config.persist(&path)?;
    Ok(path)
}

fn escape_git_config_value(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\t', "\\t")
        .replace('\x08', "\\b")
}

fn write_git_defaults(config: &mut impl Write, entries: &str) -> std::io::Result<()> {
    for (raw_key, raw_value) in entries
        .split('\0')
        .filter_map(|entry| entry.split_once('\n'))
    {
        if let Some(rest) = raw_key.strip_prefix("url.") {
            if let Some((subsection, var)) = rest.rsplit_once('.') {
                let canonical_var = match var {
                    "insteadof" => "insteadOf",
                    "pushinsteadof" => "pushInsteadOf",
                    _ => continue,
                };
                if subsection.is_empty() {
                    continue;
                }
                let sub = escape_git_config_value(subsection);
                let val = escape_git_config_value(raw_value);
                writeln!(config, "[url \"{sub}\"]\n\t{canonical_var} = \"{val}\"")?;
            }
            continue;
        }
        let (section, key, expanded_value) = match raw_key {
            "user.name" => ("user", "name", raw_value.to_owned()),
            "user.email" => ("user", "email", raw_value.to_owned()),
            "core.sshcommand" => (
                "core",
                "sshCommand",
                expand_ssh_command_for_current_home(raw_value),
            ),
            "gpg.format" => ("gpg", "format", raw_value.to_owned()),
            "user.signingkey" => (
                "user",
                "signingKey",
                expand_tilde_path_for_current_home(raw_value),
            ),
            "commit.gpgsign" => ("commit", "gpgSign", raw_value.to_owned()),
            "tag.gpgsign" => ("tag", "gpgSign", raw_value.to_owned()),
            "push.autosetupremote" => ("push", "autoSetupRemote", raw_value.to_owned()),
            _ => continue,
        };
        let value = escape_git_config_value(&expanded_value);
        writeln!(config, "[{section}]\n\t{key} = \"{value}\"")?;
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn inherited_git_defaults_are_scoped_and_repository_settings_take_precedence() {
    let repo = tempfile::tempdir().unwrap();
    let defaults = repo.path().join("defaults.config");
    let mut file = fs::File::create(&defaults).unwrap();
    write_git_defaults(
        &mut file,
        "user.name\nAda \"Dev\"\0user.email\nada@example.com\0core.sshcommand\nssh -i '/keys/work key'\0gpg.format\nssh\0user.signingkey\n/keys/id_work.pub\0commit.gpgsign\ntrue\0push.autosetupremote\ntrue\0url.ssh://git@github.com/.insteadof\nhttps://github.com/\0credential.helper\nignored\0",
    )
    .unwrap();
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(repo.path())
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", repo.path())
            .env("GIT_CONFIG_GLOBAL", &defaults)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap()
    };
    assert!(git(&["init", "-q"]).status.success());
    let get = |key: &str| git(&["config", "--get", key]);
    assert_eq!(get("user.name").stdout, b"Ada \"Dev\"\n");
    assert_eq!(get("user.email").stdout, b"ada@example.com\n");
    assert_eq!(get("core.sshCommand").stdout, b"ssh -i '/keys/work key'\n");
    assert_eq!(get("gpg.format").stdout, b"ssh\n");
    assert_eq!(get("user.signingKey").stdout, b"/keys/id_work.pub\n");
    assert_eq!(get("commit.gpgSign").stdout, b"true\n");
    assert_eq!(get("push.autoSetupRemote").stdout, b"true\n");
    assert_eq!(
        get("url.ssh://git@github.com/.insteadOf").stdout,
        b"https://github.com/\n"
    );
    assert!(!get("credential.helper").status.success());
    assert!(
        git(&["config", "--local", "user.email", "repo@example.com"])
            .status
            .success()
    );
    assert_eq!(get("user.email").stdout, b"repo@example.com\n");
}

fn directory_key(id: &str) -> String {
    if id.len() <= 100
        && !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
    {
        id.to_owned()
    } else {
        format!("~{}", hash_payload(&serde_json::json!(id)))
    }
}

fn ensure_private_directory(path: &Path) -> Result<(), HostError> {
    match DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => {}
        Err(err) if err.kind() == ErrorKind::AlreadyExists => {}
        Err(err) => return Err(err.into()),
    }
    check_private_directory(path)
}

fn check_private_directory(path: &Path) -> Result<(), HostError> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.permissions().mode() & 0o077 != 0
    {
        return Err(HostError::FailedPrecondition(format!(
            "Managed provider directory must be private and owned by the current user: {}",
            path.display()
        )));
    }
    Ok(())
}

fn entry_exists(path: &Path) -> Result<bool, HostError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err.into()),
    }
}

pub(super) fn profile_slug(name: &str) -> String {
    crate::workspaces::directory_slug(name, "profile")
}

pub(super) fn reserve_profile_directory(
    conn: &Connection,
    data_root: &Path,
    profile_id: &str,
    profile_name: &str,
) -> Result<String, HostError> {
    let profiles = data_root.join("profiles");
    ensure_private_directory(&profiles)?;
    let base = profile_slug(profile_name);
    let mut name = base.clone();
    let mut suffix = 2;
    loop {
        let reserved: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM profile_directories WHERE directory_name = ?1)
                 OR EXISTS (SELECT 1 FROM profiles WHERE profile_id = ?1)",
            [&name],
            |row| row.get(0),
        )?;
        if !reserved && !entry_exists(&profiles.join(&name))? {
            conn.execute(
                "INSERT INTO profile_directories (profile_id, directory_name) VALUES (?1, ?2)",
                params![profile_id, name],
            )?;
            return Ok(name);
        }
        name = format!("{base}-{suffix}");
        suffix += 1;
    }
}

/// Only default GitHub accounts may use the login user's hostname-wide Keychain entry.
/// Keep HOME managed for the provider and every command except gh.
#[cfg(target_os = "macos")]
pub(crate) fn configure_agent_gh(
    account: &ProfileAccountConfig,
    env: &mut std::collections::BTreeMap<String, String>,
) -> anyhow::Result<()> {
    if account.gh_config_dir.is_none()
        && account.github_host.as_deref() == Some(crate::github::DEFAULT_GITHUB_HOST)
        && let Some(home) = &account.managed_home
        && let Some(login) = devcroft_agent_runtime::accounts::macos_login_home()
        && let Some(gh) = crate::github::find_gh()
    {
        install_gh_launcher(home, &login, &gh, env)?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn install_gh_launcher(
    home: &Path,
    login: &Path,
    gh: &Path,
    env: &mut std::collections::BTreeMap<String, String>,
) -> anyhow::Result<()> {
    let dir = home.join(".devcroft-gh");
    ensure_private_directory(&dir)?;
    let quote = |path: &Path| format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"));
    let script = format!(
        r#"#!/bin/sh
unset CFFIXED_USER_HOME
export HOME={}
export GH_CONFIG_DIR="${{GH_CONFIG_DIR:-$HOME/.config/gh}}"
exec {} "$@"
"#,
        quote(login),
        quote(gh)
    );
    let path = env
        .get("PATH")
        .map(std::ffi::OsString::from)
        .or_else(|| std::env::var_os("PATH"))
        .unwrap_or_default();
    let path =
        std::env::join_paths(std::iter::once(dir.clone()).chain(std::env::split_paths(&path)))?;
    env.insert("PATH".into(), path.to_string_lossy().into_owned());
    let target = dir.join("gh");
    if fs::symlink_metadata(&target)
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o777 == 0o700)
        && fs::read_to_string(&target).is_ok_and(|existing| existing == script)
    {
        return Ok(());
    }
    let mut file = tempfile::NamedTempFile::new_in(&dir)?;
    file.write_all(script.as_bytes())?;
    file.as_file()
        .set_permissions(fs::Permissions::from_mode(0o700))?;
    file.persist(target).map_err(|e| e.error)?;
    Ok(())
}

pub(crate) fn managed_account(
    data_root: &Path,
    profile: &Profile,
    instance: &ProviderInstance,
    driver: ProviderDriver,
) -> Result<ProfileAccountConfig, HostError> {
    let provider = match driver {
        ProviderDriver::Codex => "codex",
        ProviderDriver::Claude => "claude",
        ProviderDriver::Antigravity => "antigravity",
        ProviderDriver::OpenCode => "opencode",
        ProviderDriver::Scripted => "scripted",
    };
    let mut account = ProfileAccountConfig::for_driver(driver);
    account.managed_home = provider_home(
        data_root,
        &profile.directory_name,
        &instance.provider_instance_id,
        provider,
    )?;
    account.home_dir = account.managed_home.as_ref().map(|root| match driver {
        ProviderDriver::Codex => root.join(".codex"),
        ProviderDriver::Claude => root.join(".claude"),
        _ => root.clone(),
    });
    account.gh_config_dir = if profile.use_managed_github_config {
        Some(managed_github_dir(data_root, profile)?)
    } else {
        optional(&profile.gh_config_dir).map(PathBuf::from)
    };
    account.github_host = Some(crate::github::profile_github_host(profile).to_owned());
    account.git_author_name = optional(&profile.git_author_name).map(str::to_owned);
    account.git_author_email = optional(&profile.git_author_email).map(str::to_owned);
    account.ssh_command = optional(&profile.ssh_command).map(str::to_owned);
    // Host-only estimates must not change provider session reuse keys.
    if let Some(config) = optional(&instance.config_json) {
        let mut config: serde_json::Map<String, serde_json::Value> = serde_json::from_str(config)?;
        config.remove("cache_ttl_minutes");
        account.config_json = Some(serde_json::to_string(&config)?);
    }
    Ok(account)
}

fn optional(s: &str) -> Option<&str> {
    (!s.is_empty()).then_some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_estimation_does_not_change_provider_session_config() {
        let root = tempfile::tempdir().unwrap();
        let profile = Profile {
            directory_name: "work".into(),
            ..Default::default()
        };
        let instance = ProviderInstance {
            provider_instance_id: "pi-1".into(),
            config_json: r#"{"cache_ttl_minutes":60,"network_access":true}"#.into(),
            ..Default::default()
        };
        let account =
            managed_account(root.path(), &profile, &instance, ProviderDriver::Claude).unwrap();
        assert_eq!(
            account.config_json.as_deref(),
            Some(r#"{"network_access":true}"#)
        );
    }

    #[test]
    fn matching_git_identity_needs_no_write_lock() {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("config");
        let identity = ProfileGitIdentity {
            author_name: Some("A Developer".into()),
            ssh_command: Some("ssh -i /example".into()),
            ..Default::default()
        };
        fs::write(
            &config,
            "[user]\n name = A Developer\n[core]\n sshCommand = ssh -i /example\n",
        )
        .unwrap();
        fs::write(root.path().join("config.lock"), "").unwrap();
        identity.apply_to_git_config(&config).unwrap();
        fs::write(&config, "[commit]\n gpgsign\n").unwrap();
        assert!(
            ProfileGitIdentity::default()
                .apply_to_git_config(&config)
                .is_err()
        );
    }

    #[test]
    fn only_mbx_config_is_shared_between_managed_homes() {
        let root = tempfile::tempdir().unwrap();
        let shared = root.path().join("config/mbx");
        for provider in ["codex", "claude", "antigravity", "opencode"] {
            let home = root.path().join(provider);
            fs::create_dir(&home).unwrap();
            link_mbx_config(&home, &shared).unwrap();
            link_mbx_config(&home, &shared).unwrap();
            assert!(!home.join(".config").is_symlink());
            assert_eq!(fs::read_link(home.join(".config/mbx")).unwrap(), shared);
        }
        fs::write(shared.join("config.toml"), "cache_dir = '/shared'").unwrap();
        assert_eq!(
            fs::read_to_string(root.path().join("opencode/.config/mbx/config.toml")).unwrap(),
            "cache_dir = '/shared'"
        );
    }

    #[test]
    fn sharing_mbx_preserves_existing_config_and_rejects_redirected_parent() {
        let home = tempfile::tempdir().unwrap();
        let shared = home.path().join("shared");
        let local = home.path().join(".config/mbx");
        fs::create_dir_all(&local).unwrap();
        link_mbx_config(home.path(), &shared).unwrap();
        assert!(!local.is_symlink());

        let other = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(&shared, other.path().join(".config")).unwrap();
        assert!(link_mbx_config(other.path(), &shared).is_err());
        assert!(!shared.join("mbx").exists());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn explicit_github_settings_skip_login_keychain_launcher() {
        let root = tempfile::tempdir().unwrap();
        let instance = ProviderInstance {
            provider_instance_id: "pi-1".into(),
            ..Default::default()
        };
        for (managed, config, host) in [
            (true, "", ""),
            (false, "/custom/gh", ""),
            (false, "", "github.corp.example"),
        ] {
            let profile = Profile {
                directory_name: "work".into(),
                use_managed_github_config: managed,
                gh_config_dir: config.into(),
                github_host: host.into(),
                ..Default::default()
            };
            let account =
                managed_account(root.path(), &profile, &instance, ProviderDriver::Codex).unwrap();
            let mut extra = Default::default();
            configure_agent_gh(&account, &mut extra).unwrap();
            let env = ScrubbedEnv::build(&account, &extra);
            assert!(!env.set.contains_key("PATH"));
            if managed || !config.is_empty() {
                assert!(env.unset.contains("GH_TOKEN"));
                assert_eq!(
                    env.set["GH_CONFIG_DIR"],
                    account.gh_config_dir.unwrap().to_str().unwrap()
                );
            } else {
                assert_eq!(env.set["GH_HOST"], host);
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn gh_launcher_changes_only_gh_home() {
        let root = tempfile::tempdir().unwrap();
        let login = root.path().join("Ada's home");
        let fake = root.path().join("fake gh");
        fs::write(
            &fake,
            r#"#!/bin/sh
echo "$HOME|$GH_CONFIG_DIR|$GH_HOST|$CODEX_HOME|$CFFIXED_USER_HOME|$1"
"#,
        )
        .unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o700)).unwrap();
        let mut account = ProfileAccountConfig::for_driver(ProviderDriver::Codex);
        account.managed_home = Some(root.path().into());
        account.home_dir = Some(root.path().join(".codex"));
        account.github_host = Some("github.com".into());
        let mut extra = Default::default();
        install_gh_launcher(root.path(), &login, &fake, &mut extra).unwrap();
        let env = ScrubbedEnv::build(&account, &extra);
        assert_eq!(env.set["HOME"], root.path().to_str().unwrap());
        let mut cmd = Command::new("gh");
        env.apply_to_std_command(&mut cmd);
        let output = cmd
            .env_remove("GH_CONFIG_DIR")
            .env("CFFIXED_USER_HOME", "managed")
            .arg("two words")
            .output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            format!(
                "{0}|{0}/.config/gh|github.com|{1}/.codex||two words\n",
                login.display(),
                root.path().display()
            )
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires a signed-in macOS GitHub CLI and network access"]
    fn gh_keychain_in_fresh_managed_shells() {
        let mut previous = None;
        for _ in 0..2 {
            let root = tempfile::tempdir().unwrap();
            let profile = Profile {
                directory_name: "personal".into(),
                ..Default::default()
            };
            let instance = ProviderInstance {
                provider_instance_id: "pi-1".into(),
                ..Default::default()
            };
            let account =
                managed_account(root.path(), &profile, &instance, ProviderDriver::Codex).unwrap();
            let mut extra = Default::default();
            configure_agent_gh(&account, &mut extra).unwrap();
            let env = ScrubbedEnv::build(&account, &extra);
            let mut cmd = Command::new("/bin/zsh");
            env.apply_to_std_command(&mut cmd);
            let output = cmd
                .args([
                    "-lc",
                    "which gh >&2 && gh auth status && gh api user --jq .login",
                ])
                .output()
                .unwrap();
            assert!(String::from_utf8_lossy(&output.stderr).contains(".devcroft-gh/gh"));
            assert!(output.status.success());
            let login = String::from_utf8(output.stdout).unwrap();
            let login = login.lines().last().unwrap().to_owned();
            eprintln!("Authenticated as {login}");
            if let Some(first) = previous {
                assert_eq!(first, login);
            }
            previous = Some(login);
        }
    }

    #[test]
    fn managed_sign_in_changes_native_resume_scope() {
        let instance = tempfile::tempdir().unwrap();
        let home = instance.path().join("codex");
        fs::create_dir(&home).unwrap();
        let mut account = ProfileAccountConfig::for_driver(ProviderDriver::Codex);
        account.managed_home = Some(home.clone());
        let unlock = |file: Option<File>| {
            if let Some(file) = file {
                file.unlock().unwrap();
            }
        };
        unlock(lock_account_for_turn(&mut account).unwrap());
        assert_eq!(account.login_generation, None);
        let login = begin_login(&home, || Ok(())).unwrap();
        assert!(matches!(
            begin_login(&home, || Ok(())),
            Err(HostError::FailedPrecondition(_))
        ));
        assert!(matches!(
            lock_account_for_turn(&mut account),
            Err(HostError::FailedPrecondition(_))
        ));
        login.unlock().unwrap();
        drop(login);

        let active_turn = lock_account_for_turn(&mut account).unwrap();
        let signed_in = account.login_generation.clone();
        assert!(signed_in.is_some());
        assert!(matches!(
            begin_login(&home, || Ok(())),
            Err(HostError::FailedPrecondition(_))
        ));
        unlock(lock_account_for_turn(&mut account).unwrap());
        assert_eq!(signed_in, account.login_generation);
        unlock(active_turn);
        let next_login = begin_login(&home, || Ok(())).unwrap();
        next_login.unlock().unwrap();
        drop(next_login);
        unlock(lock_account_for_turn(&mut account).unwrap());
        assert_ne!(signed_in, account.login_generation);
    }

    #[test]
    fn managed_account_resolves_managed_github_dir_and_host() {
        let data_root = tempfile::tempdir().unwrap();
        let profile = Profile {
            profile_id: "prof-work".into(),
            name: "Work".into(),
            directory_name: "work".into(),
            use_managed_github_config: true,
            gh_config_dir: String::new(),
            github_host: "github.corp.example".into(),
            git_author_name: "Work Dev".into(),
            git_author_email: "work@corp.example".into(),
            ssh_command: "ssh -i ~/.ssh/id_work".into(),
            ..Default::default()
        };
        let instance = ProviderInstance {
            provider_instance_id: "pi-1".into(),
            profile_id: "prof-work".into(),
            ..Default::default()
        };
        let account =
            managed_account(data_root.path(), &profile, &instance, ProviderDriver::Codex).unwrap();
        assert_eq!(
            account.gh_config_dir,
            Some(
                data_root
                    .path()
                    .canonicalize()
                    .unwrap()
                    .join("profiles/work/gh")
            )
        );
        assert_eq!(account.github_host.as_deref(), Some("github.corp.example"));

        // Empty profile.github_host must default explicitly to github.com so ambient GH_HOST
        // cannot bleed into Personal agent turns.
        let personal = Profile {
            profile_id: "prof-personal".into(),
            name: "Personal".into(),
            directory_name: "personal".into(),
            use_managed_github_config: true,
            gh_config_dir: String::new(),
            github_host: String::new(),
            ..Default::default()
        };
        let personal_instance = ProviderInstance {
            provider_instance_id: "pi-2".into(),
            profile_id: "prof-personal".into(),
            ..Default::default()
        };
        let personal_account = managed_account(
            data_root.path(),
            &personal,
            &personal_instance,
            ProviderDriver::Codex,
        )
        .unwrap();
        assert_eq!(personal_account.github_host.as_deref(), Some("github.com"));
        let personal_env =
            ScrubbedEnv::build(&personal_account, &std::collections::BTreeMap::new());
        assert_eq!(
            personal_env.set.get("GH_HOST").map(String::as_str),
            Some("github.com")
        );
    }

    #[test]
    fn openpgp_agent_commit_succeeds_under_managed_home() {
        let gpg_available = Command::new("gpg")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success());
        if !gpg_available {
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let gnupg_home = temp.path().join("gnupg");
        fs::create_dir(&gnupg_home).unwrap();
        fs::set_permissions(&gnupg_home, fs::Permissions::from_mode(0o700)).unwrap();

        let batch = temp.path().join("gpg-batch");
        fs::write(
            &batch,
            "%no-protection\nKey-Type: eddsa\nKey-Curve: ed25519\nName-Real: Agent Signer\nName-Email: signer@example.com\nExpire-Date: 0\n%commit\n",
        )
        .unwrap();
        let keygen = Command::new("gpg")
            .env("GNUPGHOME", &gnupg_home)
            .args(["--batch", "--gen-key", batch.to_str().unwrap()])
            .output()
            .unwrap();
        if !keygen.status.success() {
            return;
        }
        let list = Command::new("gpg")
            .env("GNUPGHOME", &gnupg_home)
            .args(["--list-secret-keys", "--with-colons"])
            .output()
            .unwrap();
        assert!(list.status.success());
        let key_id = String::from_utf8_lossy(&list.stdout)
            .lines()
            .find_map(|line| {
                let parts: Vec<&str> = line.split(':').collect();
                (parts.first() == Some(&"sec") && parts.len() > 4).then(|| parts[4].to_owned())
            })
            .expect("generated OpenPGP secret key ID");

        let repo = temp.path().join("repo");
        fs::create_dir(&repo).unwrap();
        let git_init = Command::new("git")
            .current_dir(&repo)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(["init", "-q"])
            .output()
            .unwrap();
        assert!(git_init.status.success());
        fs::write(repo.join("hello.txt"), "signed\n").unwrap();
        let git_add = Command::new("git")
            .current_dir(&repo)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(["add", "hello.txt"])
            .output()
            .unwrap();
        assert!(git_add.status.success());

        // Simulate global git defaults inherited into managed_home + ScrubbedEnv overriding HOME
        // while preserving GNUPGHOME.
        let managed_home = temp.path().join("managed-home");
        fs::create_dir(&managed_home).unwrap();
        let defaults_path = managed_home.join("devcroft-git-defaults.config");
        let mut defaults_file = fs::File::create(&defaults_path).unwrap();
        write_git_defaults(
            &mut defaults_file,
            &format!(
                "user.name\nAgent Signer\0user.email\nsigner@example.com\0user.signingkey\n{key_id}\0commit.gpgsign\ntrue\0"
            ),
        )
        .unwrap();

        let mut account = ProfileAccountConfig::for_driver(ProviderDriver::Codex);
        account.managed_home = Some(managed_home.clone());
        let mut extra_env = std::collections::BTreeMap::new();
        extra_env.insert(
            "GNUPGHOME".to_owned(),
            gnupg_home.to_string_lossy().into_owned(),
        );
        extra_env.insert(
            "GIT_CONFIG_GLOBAL".to_owned(),
            defaults_path.to_string_lossy().into_owned(),
        );
        extra_env.insert("GIT_CONFIG_NOSYSTEM".to_owned(), "1".to_owned());
        let env = ScrubbedEnv::build(&account, &extra_env);
        assert_eq!(
            env.set.get("HOME").map(String::as_str),
            Some(managed_home.to_str().unwrap())
        );
        assert_eq!(
            env.set.get("GNUPGHOME").map(String::as_str),
            Some(gnupg_home.to_str().unwrap())
        );

        let mut commit_cmd = Command::new("git");
        commit_cmd
            .current_dir(&repo)
            .args(["commit", "-m", "signed agent commit"]);
        env.apply_to_std_command(&mut commit_cmd);
        let commit_out = commit_cmd.output().unwrap();
        assert!(
            commit_out.status.success(),
            "signed commit under managed_home failed: {}",
            String::from_utf8_lossy(&commit_out.stderr)
        );

        let verify_out = Command::new("git")
            .current_dir(&repo)
            .env("GNUPGHOME", &gnupg_home)
            .args(["verify-commit", "HEAD"])
            .output()
            .unwrap();
        assert!(
            verify_out.status.success(),
            "git verify-commit failed: {}",
            String::from_utf8_lossy(&verify_out.stderr)
        );
    }
}
