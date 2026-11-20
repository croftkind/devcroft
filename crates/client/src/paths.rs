use std::{
    env, fs, io,
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};

pub struct Paths {
    pub root: PathBuf,
    pub socket: PathBuf,
}

impl Paths {
    pub fn from_environment() -> Result<Self> {
        let home = env::home_dir().context("cannot determine the user home directory")?;
        #[cfg(target_os = "macos")]
        let data_home = home.join("Library/Application Support");
        #[cfg(not(target_os = "macos"))]
        let data_home = env::var_os("XDG_DATA_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"));
        let preview = env::var_os("DEVCROFT_NEXT_DATA_DIR")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| data_home.join("devcroft-next"));
        let stable = env::var_os("DEVCROFT_DATA_DIR")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        Self::resolve(&preview, &data_home.join("devcroft"), stable.as_deref())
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
}
