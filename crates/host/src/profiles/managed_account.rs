use std::{
    fs::{self, DirBuilder, File, OpenOptions, TryLockError},
    io::{ErrorKind, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
};

use devcroft_next_agent_runtime::{ProfileAccountConfig, ProviderDriver};
use devcroft_next_protocol::v1::{Profile, ProviderInstance};
use rusqlite::{Connection, params};
use uuid::Uuid;

use crate::error::{HostError, hash_payload};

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
    Ok(Some(root))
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

pub(crate) fn inherit_git_defaults(home: &Path, cwd: &Path) -> anyhow::Result<PathBuf> {
    let output = Command::new("git")
        .args([
            "config",
            "--global",
            "--includes",
            "--null",
            "--get-regexp",
            r"^(user\.(name|email)|core\.sshcommand)$",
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

fn write_git_defaults(config: &mut impl Write, entries: &str) -> std::io::Result<()> {
    for (key, value) in entries
        .split('\0')
        .filter_map(|entry| entry.split_once('\n'))
    {
        let (section, key) = match key {
            "user.name" => ("user", "name"),
            "user.email" => ("user", "email"),
            "core.sshcommand" => ("core", "sshCommand"),
            _ => continue,
        };
        let value = value
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
            .replace('\t', "\\t")
            .replace('\x08', "\\b");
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
        "user.name\nAda \"Dev\"\0user.email\nada@example.com\0core.sshcommand\nssh -i '/keys/work key'\0credential.helper\nignored\0",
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

pub(crate) fn migrate_profile_directories(
    conn: &mut Connection,
    data_root: &Path,
) -> Result<(), HostError> {
    let tx = conn.transaction()?;
    let mut profiles = {
        let mut stmt = tx.prepare(
            "SELECT p.profile_id, p.name, d.directory_name
             FROM profiles p LEFT JOIN profile_directories d USING (profile_id)
             ORDER BY p.created_at_ms, p.profile_id",
        )?;
        stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?
    };
    for (id, name, directory) in &mut profiles {
        if directory.is_none() {
            *directory = Some(reserve_profile_directory(&tx, data_root, id, name)?);
        }
    }
    // Commit the destination names first so an interrupted move can resume.
    tx.commit()?;

    let root = data_root.join("profiles");
    if entry_exists(&root)? {
        check_private_directory(&root)?;
    }
    for (id, _, directory) in profiles {
        let previous = root.join(directory_key(&id));
        let destination = root.join(directory.expect("directory name was reserved"));
        if entry_exists(&previous)? {
            check_private_directory(&previous)?;
            if entry_exists(&destination)? {
                return Err(HostError::FailedPrecondition(format!(
                    "Cannot move managed profile directory to '{}': destination already exists",
                    destination.display(),
                )));
            }
            fs::rename(previous, destination)?;
        }
    }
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
    account.gh_config_dir = optional(&profile.gh_config_dir).map(PathBuf::from);
    account.git_author_name = optional(&profile.git_author_name).map(str::to_owned);
    account.git_author_email = optional(&profile.git_author_email).map(str::to_owned);
    account.ssh_command = optional(&profile.ssh_command).map(str::to_owned);
    account.config_json = optional(&instance.config_json).map(str::to_owned);
    Ok(account)
}

fn optional(s: &str) -> Option<&str> {
    (!s.is_empty()).then_some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_sign_in_changes_native_resume_scope() {
        let instance = tempfile::tempdir().unwrap();
        let home = instance.path().join("codex");
        fs::create_dir(&home).unwrap();
        let mut account = ProfileAccountConfig::for_driver(ProviderDriver::Codex);
        account.managed_home = Some(home.clone());
        drop(lock_account_for_turn(&mut account).unwrap());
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
        drop(login);

        let active_turn = lock_account_for_turn(&mut account).unwrap();
        let signed_in = account.login_generation.clone();
        assert!(signed_in.is_some());
        assert!(matches!(
            begin_login(&home, || Ok(())),
            Err(HostError::FailedPrecondition(_))
        ));
        drop(lock_account_for_turn(&mut account).unwrap());
        assert_eq!(signed_in, account.login_generation);
        drop(active_turn);
        drop(begin_login(&home, || Ok(())).unwrap());
        drop(lock_account_for_turn(&mut account).unwrap());
        assert_ne!(signed_in, account.login_generation);
    }
}
