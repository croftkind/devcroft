use std::{
    env, fs,
    io::{self, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const SETTINGS_FILE_NAME: &str = "settings.json";

#[derive(Debug, Clone)]
pub struct Paths {
    pub root: PathBuf,
    pub socket: PathBuf,
}

#[derive(Debug, Clone)]
pub struct DataDirResolution {
    pub paths: Paths,
    pub saved_dir: Option<PathBuf>,
    pub default_dir: PathBuf,
    pub overridden_by_env: bool,
    pub config_file: PathBuf,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct SavedSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    data_dir: Option<String>,
}

impl Paths {
    pub fn from_environment() -> Result<Self> {
        Ok(Self::resolve_from_environment()?.paths)
    }

    pub fn resolve_explicit_root(root: &Path) -> Result<Self> {
        let env_roots = EnvRoots::from_environment()?;
        Self::resolve(
            root,
            &env_roots.stable_default,
            env_roots.stable_override.as_deref(),
        )
    }

    pub fn resolve_from_environment() -> Result<DataDirResolution> {
        let env_roots = EnvRoots::from_environment()?;
        let env_override = env::var_os("DEVCROFT_NEXT_DATA_DIR")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        Self::resolve_with_config(
            &env_roots.config_file,
            env_override.as_deref(),
            &env_roots.default_preview,
            &env_roots.stable_default,
            env_roots.stable_override.as_deref(),
        )
    }

    pub fn resolve_with_config(
        config_file: &Path,
        env_override: Option<&Path>,
        default_preview: &Path,
        stable_default: &Path,
        stable_override: Option<&Path>,
    ) -> Result<DataDirResolution> {
        let saved_dir = load_saved_data_dir(config_file)?;
        let (effective, overridden_by_env) = if let Some(override_path) = env_override {
            (override_path.to_path_buf(), true)
        } else if let Some(saved) = &saved_dir {
            (saved.clone(), false)
        } else {
            (default_preview.to_path_buf(), false)
        };

        let paths = Self::resolve(&effective, stable_default, stable_override)?;
        let default_dir = canonical_destination(default_preview)?;
        Ok(DataDirResolution {
            paths,
            saved_dir,
            default_dir,
            overridden_by_env,
            config_file: config_file.to_path_buf(),
        })
    }

    pub fn resolve(
        preview: &Path,
        stable_default: &Path,
        stable_override: Option<&Path>,
    ) -> Result<Self> {
        ensure!(
            preview.is_absolute(),
            "DEVCROFT_NEXT_DATA_DIR must be an absolute path"
        );
        let root = canonical_destination(preview)?;
        for stable in [Some(stable_default), stable_override]
            .into_iter()
            .flatten()
        {
            let stable = canonical_destination(stable)?;
            ensure!(
                !path_prefix(&root, &stable) && !path_prefix(&stable, &root),
                "preview data directory overlaps the stable Devcroft data directory: {}",
                stable.display()
            );
        }

        // The effective UID is the owner of both the host and its local client.
        let uid = unsafe { libc::geteuid() };
        let digest = Sha256::digest(root.as_os_str().as_bytes());
        let key = format!("{digest:x}");
        let runtime = PathBuf::from(format!("/tmp/devcroft-next-{uid}"));
        let paths = Self {
            root,
            socket: runtime.join(format!("{}.sock", &key[..32])),
        };
        paths.validate_runtime(false)?;
        Ok(paths)
    }

    pub fn wiki_dir(&self) -> PathBuf {
        self.root.join("wiki")
    }

    pub fn log_file(&self) -> PathBuf {
        self.root.join("logs").join("host.log")
    }

    pub fn general_scratch_dir(&self, profile_id: &str) -> PathBuf {
        self.root.join("general-scratch").join(profile_id)
    }

    pub fn create_runtime(&self) -> Result<()> {
        self.validate_runtime(true)
    }

    fn validate_runtime(&self, create: bool) -> Result<()> {
        let runtime = self.socket.parent().context("socket has no parent")?;
        if create {
            match fs::DirBuilder::new().mode(0o700).create(runtime) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => {
                    return Err(error).with_context(|| format!("create {}", runtime.display()));
                }
            }
        }
        let metadata = match fs::symlink_metadata(runtime) {
            Ok(metadata) => metadata,
            Err(error) if !create && error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        // symlink_metadata also rules out a runtime directory symlink.
        ensure!(
            metadata.is_dir()
                && metadata.uid() == unsafe { libc::geteuid() }
                && metadata.permissions().mode() & 0o777 == 0o700,
            "preview socket directory must be private and owned by the current user: {}",
            runtime.display()
        );
        Ok(())
    }
}

pub fn save_data_dir_selection(selected: Option<&Path>) -> Result<DataDirResolution> {
    let env_roots = EnvRoots::from_environment()?;
    save_data_dir_selection_at(
        &env_roots.config_file,
        selected,
        &env_roots.stable_default,
        env_roots.stable_override.as_deref(),
    )?;
    Paths::resolve_from_environment()
}

pub fn save_data_dir_selection_at(
    config_file: &Path,
    selected: Option<&Path>,
    stable_default: &Path,
    stable_override: Option<&Path>,
) -> Result<Option<PathBuf>> {
    let canonical_selected = match selected {
        Some(path) => {
            let resolved = Paths::resolve(path, stable_default, stable_override)?;
            Some(resolved.root)
        }
        None => None,
    };

    let parent = config_file
        .parent()
        .context("settings file has no parent directory")?;
    ensure!(
        parent.is_absolute(),
        "settings directory must be an absolute path"
    );
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)
        .with_context(|| format!("create settings directory {}", parent.display()))?;

    if let Ok(meta) = fs::symlink_metadata(config_file) {
        ensure!(
            meta.is_file(),
            "settings file must be a regular file: {}",
            config_file.display()
        );
    }

    let settings = SavedSettings {
        data_dir: canonical_selected
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned()),
    };
    let encoded = serde_json::to_vec_pretty(&settings).context("serialize settings")?;

    let tmp_path = parent.join(format!(".{SETTINGS_FILE_NAME}.tmp.{}", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&tmp_path)
        .with_context(|| format!("write temporary settings file {}", tmp_path.display()))?;
    file.write_all(&encoded)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&tmp_path, config_file)
        .with_context(|| format!("persist settings file {}", config_file.display()))?;
    Ok(canonical_selected)
}

fn load_saved_data_dir(config_file: &Path) -> Result<Option<PathBuf>> {
    let metadata = match fs::symlink_metadata(config_file) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(error)
                .with_context(|| format!("inspect settings file {}", config_file.display()));
        }
    };
    ensure!(
        metadata.is_file(),
        "settings file must be a regular file: {}",
        config_file.display()
    );
    let bytes = fs::read(config_file)
        .with_context(|| format!("read settings file {}", config_file.display()))?;
    let settings: SavedSettings = serde_json::from_slice(&bytes)
        .with_context(|| format!("parse settings file {}", config_file.display()))?;
    Ok(settings
        .data_dir
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from))
}

struct EnvRoots {
    default_preview: PathBuf,
    stable_default: PathBuf,
    stable_override: Option<PathBuf>,
    config_file: PathBuf,
}

impl EnvRoots {
    fn from_environment() -> Result<Self> {
        let home = env::home_dir().context("cannot determine the user home directory")?;
        #[cfg(target_os = "macos")]
        let data_home = home.join("Library/Application Support");
        #[cfg(not(target_os = "macos"))]
        let data_home = env::var_os("XDG_DATA_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"));

        let config_dir = if let Some(explicit) =
            env::var_os("DEVCROFT_NEXT_CONFIG_DIR").filter(|value| !value.is_empty())
        {
            PathBuf::from(explicit)
        } else {
            #[cfg(target_os = "macos")]
            {
                home.join("Library/Application Support/devcroft-next-config")
            }
            #[cfg(not(target_os = "macos"))]
            {
                env::var_os("XDG_CONFIG_HOME")
                    .filter(|value| !value.is_empty())
                    .map(PathBuf::from)
                    .unwrap_or_else(|| home.join(".config"))
                    .join("devcroft-next")
            }
        };

        let stable_override = env::var_os("DEVCROFT_DATA_DIR")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);

        Ok(Self {
            default_preview: home.join("devcroft-next"),
            stable_default: data_home.join("devcroft"),
            stable_override,
            config_file: config_dir.join(SETTINGS_FILE_NAME),
        })
    }
}

fn path_prefix(path: &Path, prefix: &Path) -> bool {
    let mut path = path.components();
    prefix.components().all(|component| {
        path.next().is_some_and(|part| {
            #[cfg(target_os = "macos")]
            return part
                .as_os_str()
                .as_bytes()
                .eq_ignore_ascii_case(component.as_os_str().as_bytes());
            #[cfg(not(target_os = "macos"))]
            return part == component;
        })
    })
}

fn canonical_destination(path: &Path) -> Result<PathBuf> {
    let path = std::path::absolute(path)?;
    resolve_existing_ancestor(&path)
        .with_context(|| format!("resolve data path {}", path.display()))
}

fn resolve_existing_ancestor(path: &Path) -> io::Result<PathBuf> {
    match fs::canonicalize(path) {
        Ok(resolved) => Ok(resolved),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            // A dangling symlink is ambiguous and must not be treated as a new directory.
            match fs::symlink_metadata(path) {
                Err(missing) if missing.kind() == io::ErrorKind::NotFound => {}
                _ => return Err(error),
            }
            let mut components = path.components();
            let tail = components.next_back().ok_or(error)?;
            let parent = resolve_existing_ancestor(components.as_path())?;
            if tail == std::path::Component::ParentDir {
                Ok(parent.parent().unwrap_or(&parent).to_path_buf())
            } else {
                Ok(parent.join(tail))
            }
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn refuses_both_stable_roots_and_their_aliases() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let stable = dir.path().join("stable");
        let override_root = dir.path().join("work-store");
        let alias = dir.path().join("alias");
        fs::create_dir(&stable)?;
        fs::create_dir(&override_root)?;
        symlink(&override_root, &alias)?;
        for candidate in [
            &stable,
            &stable.join("nested"),
            &alias.join("nested"),
            &dir.path().into(),
        ] {
            assert!(Paths::resolve(candidate, &stable, Some(&override_root)).is_err());
        }
        assert!(!stable.join("nested").exists());
        assert!(!override_root.join("nested").exists());
        Ok(())
    }

    #[test]
    fn paths_are_canonical_and_socket_length_is_bounded() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let stable = dir.path().join("stable");
        let deep = dir.path().join("long".repeat(45));
        let paths = Paths::resolve(&deep, &stable, None)?;
        let alternate = Paths::resolve(&deep.join("../other"), &stable, None)?;
        assert!(paths.socket.as_os_str().as_bytes().len() < 100);
        assert_ne!(paths.socket, alternate.socket);
        assert_eq!(
            paths.root.parent(),
            Some(dir.path().canonicalize()?.as_path())
        );
        assert!(!deep.exists());
        Ok(())
    }

    #[test]
    fn saved_data_dir_precedence_and_overlap_guards() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let stable = dir.path().join("stable");
        let default_preview = dir.path().join("default-next");
        let custom = dir.path().join("Documents/Devcroft");
        let env_root = dir.path().join("env-next");
        let config_file = dir.path().join("config/settings.json");
        fs::create_dir(&stable)?;

        // Default when neither env nor saved config exists.
        let initial =
            Paths::resolve_with_config(&config_file, None, &default_preview, &stable, None)?;
        assert_eq!(initial.paths.root, canonical_destination(&default_preview)?);
        assert!(initial.saved_dir.is_none());
        assert!(!initial.overridden_by_env);
        assert!(!config_file.exists());

        // Reject saving a stable-overlapping or relative path.
        assert!(
            save_data_dir_selection_at(&config_file, Some(&stable.join("child")), &stable, None)
                .is_err()
        );
        assert!(
            save_data_dir_selection_at(&config_file, Some(Path::new("relative")), &stable, None)
                .is_err()
        );
        assert!(!config_file.exists());

        // Save custom selection outside the data directory.
        let saved = save_data_dir_selection_at(&config_file, Some(&custom), &stable, None)?;
        assert_eq!(
            saved.as_deref(),
            Some(canonical_destination(&custom)?.as_path())
        );

        let from_saved =
            Paths::resolve_with_config(&config_file, None, &default_preview, &stable, None)?;
        assert_eq!(from_saved.paths.root, canonical_destination(&custom)?);
        assert_eq!(from_saved.saved_dir, Some(canonical_destination(&custom)?));
        assert!(!from_saved.overridden_by_env);

        // Env override takes precedence over saved selection.
        let from_env = Paths::resolve_with_config(
            &config_file,
            Some(&env_root),
            &default_preview,
            &stable,
            None,
        )?;
        assert_eq!(from_env.paths.root, canonical_destination(&env_root)?);
        assert_eq!(from_env.saved_dir, Some(canonical_destination(&custom)?));
        assert!(from_env.overridden_by_env);

        // Resetting saved selection falls back to platform default.
        let cleared = save_data_dir_selection_at(&config_file, None, &stable, None)?;
        assert!(cleared.is_none());
        let reset =
            Paths::resolve_with_config(&config_file, None, &default_preview, &stable, None)?;
        assert_eq!(reset.paths.root, canonical_destination(&default_preview)?);
        assert!(reset.saved_dir.is_none());
        Ok(())
    }

    #[test]
    fn default_preview_dir_is_home_devcroft_next_and_distinct_from_stable() -> Result<()> {
        let roots = EnvRoots::from_environment()?;
        let home = env::home_dir().context("home dir")?;
        assert_eq!(roots.default_preview, home.join("devcroft-next"));
        assert_ne!(roots.default_preview, roots.stable_default);
        Ok(())
    }
}
