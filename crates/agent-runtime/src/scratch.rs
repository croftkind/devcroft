use std::collections::HashSet;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::process::process_start_time_ms;

const OWNER_PREFIX: &str = ".owner-";
const OWNER_SUFFIX: &str = ".json";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ScratchOwnerMetadata {
    host_id: Option<String>,
    host_pid: u32,
    host_start_ms: Option<i64>,
    attempt_id: Option<String>,
    created_at_ms: i64,
}

/// Returns the canonical platform-appropriate short external scratch root directory:
/// - macOS: `/private/tmp/devcroft-next-tmp-<uid>`
/// - Linux/Unix: `/tmp/devcroft-next-tmp-<uid>`
pub fn default_scratch_root() -> PathBuf {
    let uid = unsafe { libc::geteuid() };
    #[cfg(target_os = "macos")]
    {
        PathBuf::from(format!("/private/tmp/devcroft-next-tmp-{uid}"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        PathBuf::from(format!("/tmp/devcroft-next-tmp-{uid}"))
    }
}

/// Short private external scratch directory (`/private/tmp/devcroft-next-tmp-<uid>/<8-hex-id>` on
/// macOS, `/tmp/devcroft-next-tmp-<uid>/<8-hex-id>` on Linux; mode `0o700`) exported via
/// `TMPDIR`/`TMP`/`TEMP` and whitelisted in provider sandbox writable roots.
#[derive(Debug)]
pub struct ScratchTempDir {
    root: PathBuf,
    id: String,
    path: PathBuf,
    cleanup_on_drop: bool,
}

impl ScratchTempDir {
    pub fn create(host_id: Option<&str>, attempt_id: Option<&str>) -> Result<Self> {
        Self::create_in_root(&default_scratch_root(), host_id, attempt_id)
    }

    pub fn create_in_root(
        root: &Path,
        host_id: Option<&str>,
        attempt_id: Option<&str>,
    ) -> Result<Self> {
        let canonical_root = ensure_private_scratch_root(root)?;

        for _ in 0..32 {
            let id = short_hex_id();
            let candidate = canonical_root.join(&id);
            match DirBuilder::new().mode(0o700).create(&candidate) {
                Ok(()) => {
                    let canonical = candidate
                        .canonicalize()
                        .with_context(|| format!("canonicalize {}", candidate.display()))?;
                    ensure!(
                        canonical == candidate,
                        "scratch dir resolved through unexpected symlink: {} != {}",
                        canonical.display(),
                        candidate.display()
                    );
                    let meta = fs::symlink_metadata(&canonical)?;
                    ensure!(
                        meta.is_dir()
                            && meta.uid() == unsafe { libc::geteuid() }
                            && meta.permissions().mode() & 0o077 == 0,
                        "scratch dir {} must be owner-only mode 0o700",
                        canonical.display()
                    );

                    write_owner_metadata(&canonical_root, &id, host_id, attempt_id)?;

                    return Ok(Self {
                        root: canonical_root,
                        id,
                        path: canonical,
                        cleanup_on_drop: true,
                    });
                }
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => {
                    return Err(err).with_context(|| {
                        format!("create scratch temp dir {}", candidate.display())
                    });
                }
            }
        }
        bail!(
            "failed to allocate unique 8-hex scratch temp directory in {}",
            canonical_root.display()
        )
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    /// Disarms RAII cleanup and returns the path when the caller (e.g., orchestrator) manages
    /// deletion explicitly after confirmed attempt stop.
    pub fn keep(mut self) -> PathBuf {
        self.cleanup_on_drop = false;
        self.path.clone()
    }

    /// Removes the scratch directory and its sibling owner metadata file immediately.
    pub fn cleanup(mut self) -> Result<()> {
        self.cleanup_on_drop = false;
        remove_scratch_dir_and_owner(&self.root, &self.id, &self.path)
    }
}

impl Drop for ScratchTempDir {
    fn drop(&mut self) {
        if self.cleanup_on_drop {
            let _ = remove_scratch_dir_and_owner(&self.root, &self.id, &self.path);
        }
    }
}

/// Removes a specific scratch directory previously kept by `ScratchTempDir::keep()`.
pub fn remove_scratch_dir(path: &Path) -> Result<()> {
    let Some(root) = path.parent() else {
        return Ok(());
    };
    let Some(id) = path.file_name().and_then(|n| n.to_str()) else {
        return Ok(());
    };
    if !is_valid_short_hex_id(id) {
        bail!(
            "refusing to delete non-scratch directory path {}",
            path.display()
        );
    }
    remove_scratch_dir_and_owner(root, id, path)
}

/// Reconciles orphaned scratch directories owned by `host_id` in the default platform scratch root.
///
/// Safety rules:
/// - Only call after active-attempt discovery across `host.db` and every workspace DB succeeded
///   completely (never sweep with a partial `active_paths` set).
/// - Directories present in `active_paths` are never removed.
/// - Only directories whose sibling `.owner-<id>.json` explicitly names `host_id` are eligible for
///   removal. Directories belonging to another `host_id` (even if that host's daemon PID died,
///   because a provider subprocess may still be running) and unmarked directories are preserved.
pub fn cleanup_orphaned_scratch_dirs(
    host_id: &str,
    active_paths: &HashSet<PathBuf>,
) -> Result<usize> {
    cleanup_orphaned_scratch_dirs_in_root(&default_scratch_root(), host_id, active_paths)
}

pub fn cleanup_orphaned_scratch_dirs_in_root(
    root: &Path,
    host_id: &str,
    active_paths: &HashSet<PathBuf>,
) -> Result<usize> {
    let host_id = host_id.trim();
    ensure!(
        !host_id.is_empty(),
        "host_id is required for scoped scratch reconciliation"
    );

    let meta = match fs::symlink_metadata(root) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(err) => return Err(err).with_context(|| format!("stat {}", root.display())),
    };
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } {
        return Ok(0);
    }
    let canonical_root = root
        .canonicalize()
        .with_context(|| format!("canonicalize {}", root.display()))?;
    let active_canonical: HashSet<PathBuf> = active_paths
        .iter()
        .map(|p| p.canonicalize().unwrap_or_else(|_| p.clone()))
        .collect();

    let mut removed = 0usize;

    for entry in fs::read_dir(&canonical_root)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };

        // Clean stray owner metadata files belonging strictly to this host whose dir is gone.
        if let Some(id) = name_str
            .strip_prefix(OWNER_PREFIX)
            .and_then(|s| s.strip_suffix(OWNER_SUFFIX))
            && is_valid_short_hex_id(id)
        {
            if !canonical_root.join(id).exists()
                && read_owner_metadata(&canonical_root, id)
                    .is_some_and(|owner| owner.host_id.as_deref() == Some(host_id))
            {
                let _ = fs::remove_file(entry.path());
            }
            continue;
        }

        if !is_valid_short_hex_id(name_str) {
            continue;
        }

        let dir_path = canonical_root.join(name_str);
        if active_canonical.contains(&dir_path) {
            continue;
        }

        let owned_by_this_host = read_owner_metadata(&canonical_root, name_str)
            .is_some_and(|owner| owner.host_id.as_deref() == Some(host_id));

        if owned_by_this_host {
            remove_scratch_dir_and_owner(&canonical_root, name_str, &dir_path)?;
            removed += 1;
        }
    }

    Ok(removed)
}

fn ensure_private_scratch_root(root: &Path) -> Result<PathBuf> {
    let uid = unsafe { libc::geteuid() };
    match fs::symlink_metadata(root) {
        Ok(meta) => {
            ensure!(
                !meta.file_type().is_symlink() && meta.is_dir(),
                "scratch root {} must be a real directory, not a symlink",
                root.display()
            );
            ensure!(
                meta.uid() == uid,
                "scratch root {} is not owned by uid {uid}",
                root.display()
            );
            if meta.permissions().mode() & 0o077 != 0 {
                fs::set_permissions(root, fs::Permissions::from_mode(0o700))?;
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            if let Some(parent) = root.parent() {
                fs::create_dir_all(parent)?;
            }
            match DirBuilder::new().mode(0o700).create(root) {
                Ok(()) => {}
                Err(create_err) if create_err.kind() == io::ErrorKind::AlreadyExists => {
                    // Concurrent creation; re-validate below.
                }
                Err(create_err) => {
                    return Err(create_err)
                        .with_context(|| format!("create scratch root {}", root.display()));
                }
            }
        }
        Err(err) => return Err(err).with_context(|| format!("inspect {}", root.display())),
    }

    let canonical = root
        .canonicalize()
        .with_context(|| format!("canonicalize scratch root {}", root.display()))?;
    let meta = fs::symlink_metadata(&canonical)?;
    ensure!(
        meta.is_dir() && meta.uid() == uid && meta.permissions().mode() & 0o077 == 0,
        "scratch root {} failed private ownership/permission check",
        canonical.display()
    );
    Ok(canonical)
}

fn owner_metadata_path(root: &Path, id: &str) -> PathBuf {
    root.join(format!("{OWNER_PREFIX}{id}{OWNER_SUFFIX}"))
}

fn write_owner_metadata(
    root: &Path,
    id: &str,
    host_id: Option<&str>,
    attempt_id: Option<&str>,
) -> Result<()> {
    let host_pid = std::process::id();
    let meta = ScratchOwnerMetadata {
        host_id: host_id.map(str::to_owned),
        host_pid,
        host_start_ms: process_start_time_ms(host_pid),
        attempt_id: attempt_id.map(str::to_owned),
        created_at_ms: now_ms(),
    };
    let path = owner_metadata_path(root, id);
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)
        .with_context(|| format!("write scratch owner file {}", path.display()))?;
    file.write_all(&serde_json::to_vec(&meta)?)?;
    Ok(())
}

fn read_owner_metadata(root: &Path, id: &str) -> Option<ScratchOwnerMetadata> {
    let path = owner_metadata_path(root, id);
    let raw = fs::read(path).ok()?;
    serde_json::from_slice(&raw).ok()
}

fn remove_scratch_dir_and_owner(root: &Path, id: &str, dir_path: &Path) -> Result<()> {
    if let Err(err) = fs::remove_dir_all(dir_path)
        && err.kind() != io::ErrorKind::NotFound
    {
        return Err(err).with_context(|| format!("remove scratch temp dir {}", dir_path.display()));
    }
    let owner_path = owner_metadata_path(root, id);
    if let Err(err) = fs::remove_file(&owner_path)
        && err.kind() != io::ErrorKind::NotFound
    {
        return Err(err)
            .with_context(|| format!("remove scratch owner file {}", owner_path.display()));
    }
    Ok(())
}

fn short_hex_id() -> String {
    let uuid = Uuid::new_v4();
    let bytes = uuid.as_bytes();
    format!(
        "{:02x}{:02x}{:02x}{:02x}",
        bytes[0], bytes[1], bytes[2], bytes[3]
    )
}

fn is_valid_short_hex_id(value: &str) -> bool {
    value.len() == 8
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
