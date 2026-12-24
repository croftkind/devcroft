use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    fs, io,
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex, MutexGuard},
};

use anyhow::{Context, Result, ensure};

use crate::{db::WorkspaceDb, error::HostError, profiles::ProfileGitIdentity};

/// Shared in-memory serialization locks protecting session checkout layout transitions
/// (`AddWorkspaceRepo` materialization vs. root-writable attempt admission) and per-repo
/// working-tree I/O (`SaveFile`, agent lock admission + baseline `before` checkpoint capture,
/// and post-stop `after` checkpoint finalization + lock release).
///
/// Lock hierarchy:
/// 1. `session_layout_lock(workspace_id, session_id)`
/// 2. `repo_io_lock(workspace_id, session_id, workspace_repo_id)` in sorted `workspace_repo_id` order
/// 3. `WorkspaceDb` SQLite transaction lock
#[derive(Default)]
pub struct CheckoutIoLocks {
    session_layout: Mutex<HashMap<(String, String), Arc<Mutex<()>>>>,
    repo_io: Mutex<HashMap<(String, String, String), Arc<Mutex<()>>>>,
}

impl CheckoutIoLocks {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn session_layout_mutex(&self, workspace_id: &str, session_id: &str) -> Arc<Mutex<()>> {
        let mut map = self
            .session_layout
            .lock()
            .expect("session_layout_locks map");
        map.entry((workspace_id.to_owned(), session_id.to_owned()))
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    pub fn repo_io_mutexes(
        &self,
        workspace_id: &str,
        session_id: &str,
        repo_ids: &[String],
    ) -> Vec<Arc<Mutex<()>>> {
        let mut unique: Vec<String> = repo_ids.to_vec();
        unique.sort();
        unique.dedup();

        let mut map = self.repo_io.lock().expect("checkout_io_locks map");
        unique
            .into_iter()
            .map(|repo_id| {
                map.entry((workspace_id.to_owned(), session_id.to_owned(), repo_id))
                    .or_insert_with(|| Arc::new(Mutex::new(())))
                    .clone()
            })
            .collect()
    }

    pub fn with_session_layout_lock<R>(
        &self,
        workspace_id: &str,
        session_id: &str,
        f: impl FnOnce() -> R,
    ) -> R {
        let mutex = self.session_layout_mutex(workspace_id, session_id);
        let _guard = mutex.lock().expect("session layout lock");
        f()
    }

    pub fn with_repo_io_locks<R>(
        &self,
        workspace_id: &str,
        session_id: &str,
        repo_ids: &[String],
        f: impl FnOnce() -> R,
    ) -> R {
        let mutexes = self.repo_io_mutexes(workspace_id, session_id, repo_ids);
        let _guards: Vec<MutexGuard<'_, ()>> = mutexes
            .iter()
            .map(|m| m.lock().expect("checkout io lock"))
            .collect();
        f()
    }

    /// Non-blocking variant of `with_repo_io_locks` for a single repository: returns `None`
    /// immediately if another operation (such as checkpoint finalization, admission, or `SaveFile`)
    /// currently holds the repository's checkout I/O mutex.
    pub fn try_with_repo_io_lock<R>(
        &self,
        workspace_id: &str,
        session_id: &str,
        repo_id: &str,
        f: impl FnOnce() -> R,
    ) -> Option<R> {
        let mutex = self
            .repo_io_mutexes(workspace_id, session_id, &[repo_id.to_owned()])
            .into_iter()
            .next()?;
        let _guard = match mutex.try_lock() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::WouldBlock) => return None,
            Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        };
        Some(f())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaselineCheckpoint {
    pub before_ref: String,
    pub before_oid: String,
    pub before_head_oid: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FinalizedCheckpoint {
    Changed {
        after_ref: String,
        after_oid: String,
        head_oid: String,
    },
    Unchanged,
}

/// Default checkout strategy locked in Milestone 1 (upgraded to clean `.git`-clone in Milestone 2).
pub const DEFAULT_CHECKOUT_STRATEGY_ID: &str = "cow_clone";
const CHECKOUT_CREATION_MARKER: &str = ".devcroft-checkout-creation";

#[derive(Debug, Clone)]
pub struct CheckoutSpec {
    pub session_id: String,
    pub workspace_repo_id: String,
    pub repo_name: String,
    pub discovery_path: PathBuf,
    pub canonical_path: PathBuf,
    pub canonical_rel_path: String,
    pub branch_name: String,
    pub base_ref: String,
    pub base_oid: String,
}

#[derive(Debug, Clone)]
pub struct RepoSelection {
    pub workspace_repo_id: String,
    pub repo_name: String,
    pub discovery_path: PathBuf,
    pub default_branch: String,
    pub requested_base_ref: Option<String>,
    pub requested_branch: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PrepareOutcome {
    pub ready: bool,
    pub reused_repos: Vec<String>,
    pub materialized_repos: Vec<String>,
    pub failed_repos: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct RepoIndexEntry {
    pub repo_name: String,
    pub branch: String,
    pub head_sha: String,
    pub heading: Option<String>,
    pub manifests: Vec<String>,
    pub top_level_entries: Vec<String>,
}

pub trait CheckoutStrategy: Send + Sync {
    fn id(&self) -> &'static str;
    fn materialize(&self, spec: &CheckoutSpec) -> Result<()>;
    fn validate(&self, spec: &CheckoutSpec) -> Result<bool>;
    fn cleanup(&self, spec: &CheckoutSpec) -> Result<()>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct LinkedWorktreeStrategy;

impl CheckoutStrategy for LinkedWorktreeStrategy {
    fn id(&self) -> &'static str {
        "linked_worktree"
    }

    fn materialize(&self, spec: &CheckoutSpec) -> Result<()> {
        ensure!(
            !checkout_path_exists(&spec.canonical_path)?,
            "An existing checkout occupies {}",
            spec.canonical_path.display()
        );
        let _ = git_output(&spec.discovery_path, ["worktree", "prune"]);
        if let Some(parent) = spec.canonical_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let no_hooks = tempfile::tempdir()?;
        let mut hooks_cfg = OsString::from("core.hooksPath=");
        hooks_cfg.push(no_hooks.path());
        git_checked(
            &spec.discovery_path,
            [
                OsStr::new("-c"),
                hooks_cfg.as_os_str(),
                OsStr::new("worktree"),
                OsStr::new("add"),
                OsStr::new("-B"),
                OsStr::new(&spec.branch_name),
                spec.canonical_path.as_os_str(),
                OsStr::new(&spec.base_oid),
            ],
        )
        .with_context(|| {
            format!(
                "materialize linked worktree for {} at {}",
                spec.repo_name,
                spec.canonical_path.display()
            )
        })?;
        Ok(())
    }

    fn validate(&self, spec: &CheckoutSpec) -> Result<bool> {
        validate_checkout_git_state(spec, false)
    }

    fn cleanup(&self, spec: &CheckoutSpec) -> Result<()> {
        let _ = git_output(
            &spec.discovery_path,
            [
                "worktree",
                "remove",
                "--force",
                &spec.canonical_path.to_string_lossy(),
            ],
        );
        if spec.canonical_path.exists() {
            fs::remove_dir_all(&spec.canonical_path)?;
        }
        let _ = git_output(&spec.discovery_path, ["worktree", "prune"]);
        Ok(())
    }
}

/// Clean `.git`-clone materializer: clones ONLY `<discovery>/.git` (via APFS `clonefile` or
/// Linux `--reflink=always`, falling back to hardlinked immutable `.git/objects` + copied refs
/// on Linux ext4 / non-reflink filesystems) and checks out `base_oid` directly into an empty
/// working tree—never walking or copying large ignored directories (`node_modules/`, `target/`).
#[derive(Debug, Default, Clone, Copy)]
pub struct CopyOnWriteCloneStrategy;

impl CheckoutStrategy for CopyOnWriteCloneStrategy {
    fn id(&self) -> &'static str {
        "cow_clone"
    }

    fn materialize(&self, spec: &CheckoutSpec) -> Result<()> {
        materialize_clean_git_clone(spec, true)
    }

    fn validate(&self, spec: &CheckoutSpec) -> Result<bool> {
        validate_checkout_git_state(spec, true)
    }

    fn cleanup(&self, spec: &CheckoutSpec) -> Result<()> {
        if spec.canonical_path.exists() {
            fs::remove_dir_all(&spec.canonical_path)?;
        }
        Ok(())
    }
}

/// Explicitly exercises the non-reflink (Linux ext4) `.git` hardlink-objects + clean checkout
/// materializer path for cross-filesystem tests and benchmarks.
#[derive(Debug, Default, Clone, Copy)]
pub struct HardlinkCloneStrategy;

impl CheckoutStrategy for HardlinkCloneStrategy {
    fn id(&self) -> &'static str {
        "hardlink_clone"
    }

    fn materialize(&self, spec: &CheckoutSpec) -> Result<()> {
        materialize_clean_git_clone(spec, false)
    }

    fn validate(&self, spec: &CheckoutSpec) -> Result<bool> {
        validate_checkout_git_state(spec, true)
    }

    fn cleanup(&self, spec: &CheckoutSpec) -> Result<()> {
        if spec.canonical_path.exists() {
            fs::remove_dir_all(&spec.canonical_path)?;
        }
        Ok(())
    }
}

fn materialize_clean_git_clone(spec: &CheckoutSpec, allow_reflink: bool) -> Result<()> {
    let src_git = spec.discovery_path.join(".git");
    ensure!(
        fs::symlink_metadata(&src_git).is_ok_and(|m| m.is_dir()),
        "discovery repository {} must contain a self-contained .git directory",
        spec.discovery_path.display()
    );

    let parent = spec
        .canonical_path
        .parent()
        .context("checkout has no parent directory")?;
    fs::create_dir_all(parent)?;
    let staging = checkout_staging_directory(parent, &spec.workspace_repo_id)?;
    let staged_repo = staging.path().join("repo");
    fs::create_dir(&staged_repo)?;
    let dst_git = staged_repo.join(".git");

    let cloned_via_reflink = allow_reflink && try_reflink_copy_git_dir(&src_git, &dst_git);
    if !cloned_via_reflink {
        if fs::symlink_metadata(&dst_git).is_ok() {
            fs::remove_dir_all(&dst_git)?;
        }
        clone_git_dir_hardlink(&src_git, &dst_git)?;
    }

    sanitize_cloned_git_dir(&dst_git)?;

    ensure!(
        dst_git.is_dir(),
        "clean clone {} must have a self-contained .git directory",
        spec.canonical_path.display()
    );

    // Working tree starts completely empty (only `.git` was cloned), so checking out `base_oid`
    // explicitly bound to `dst_git` + `staged_repo` with hooks suppressed materializes only the
    // pinned tracked files—never touching discovery files, ignored artifacts, or hook outputs.
    let no_hooks = staging.path().join("no-hooks");
    fs::create_dir(&no_hooks)?;
    let mut hooks_cfg = OsString::from("core.hooksPath=");
    hooks_cfg.push(&no_hooks);
    git_checked_bound(
        &dst_git,
        &staged_repo,
        [
            OsStr::new("-c"),
            OsStr::new("core.bare=false"),
            OsStr::new("-c"),
            OsStr::new("core.sparseCheckout=false"),
            OsStr::new("-c"),
            hooks_cfg.as_os_str(),
            OsStr::new("checkout"),
            OsStr::new("--force"),
            OsStr::new("-B"),
            OsStr::new(&spec.branch_name),
            OsStr::new(&spec.base_oid),
        ],
    )?;

    ensure!(
        !checkout_path_exists(&spec.canonical_path)?,
        "An existing checkout occupies {}",
        spec.canonical_path.display()
    );
    fs::rename(staged_repo, &spec.canonical_path).context("publish session checkout")?;
    Ok(())
}

fn try_reflink_copy_git_dir(src_git: &Path, dst_git: &Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        Command::new("cp")
            .arg("-cR")
            .arg(src_git)
            .arg(dst_git)
            .output()
            .is_ok_and(|out| out.status.success())
    }
    #[cfg(not(target_os = "macos"))]
    {
        Command::new("cp")
            .args(["--reflink=always", "-R"])
            .arg(src_git)
            .arg(dst_git)
            .output()
            .is_ok_and(|out| out.status.success())
    }
}

/// Copies a `.git` directory without walking the working tree:
/// - Hardlinks immutable content-addressed files under `objects/` (falling back to `fs::copy`
///   across devices) so multi-GB packfiles require near-zero I/O on Linux ext4.
/// - Copies mutable refs, config, hooks, and metadata so the clone is 100% self-contained.
/// - Skips transient index, worktrees, lock files, and in-progress merge/rebase state.
pub fn clone_git_dir_hardlink(src_git: &Path, dst_git: &Path) -> Result<()> {
    fs::create_dir_all(dst_git)?;
    copy_git_tree(src_git, dst_git, Path::new(""))
}

fn copy_git_tree(src_root: &Path, dst_root: &Path, rel: &Path) -> Result<()> {
    let src_dir = if rel.as_os_str().is_empty() {
        src_root.to_path_buf()
    } else {
        src_root.join(rel)
    };
    let dst_dir = if rel.as_os_str().is_empty() {
        dst_root.to_path_buf()
    } else {
        dst_root.join(rel)
    };
    fs::create_dir_all(&dst_dir)?;

    for entry in fs::read_dir(&src_dir)? {
        let entry = entry?;
        let file_name = entry.file_name();
        let name = file_name.to_string_lossy();
        let child_rel = if rel.as_os_str().is_empty() {
            PathBuf::from(&file_name)
        } else {
            rel.join(&file_name)
        };

        if should_skip_git_entry(&child_rel, &name) {
            continue;
        }

        let src_path = entry.path();
        let dst_path = dst_dir.join(&file_name);
        let file_type = entry.file_type()?;

        if file_type.is_dir() {
            copy_git_tree(src_root, dst_root, &child_rel)?;
        } else if file_type.is_file() {
            if is_immutable_git_object(&child_rel) {
                if fs::hard_link(&src_path, &dst_path).is_err() {
                    fs::copy(&src_path, &dst_path)?;
                }
            } else {
                fs::copy(&src_path, &dst_path)?;
            }
        } else if file_type.is_symlink() {
            let target = fs::read_link(&src_path)?;
            #[cfg(unix)]
            {
                let _ = std::os::unix::fs::symlink(target, &dst_path);
            }
        }
    }
    Ok(())
}

fn should_skip_git_entry(rel: &Path, name: &str) -> bool {
    if name.ends_with(".lock") {
        return true;
    }
    if rel == Path::new("info/sparse-checkout") {
        return true;
    }
    if rel.parent().is_none_or(|p| p.as_os_str().is_empty()) {
        return matches!(
            name,
            "index"
                | "config.worktree"
                | "worktrees"
                | "FETCH_HEAD"
                | "ORIG_HEAD"
                | "MERGE_HEAD"
                | "MERGE_MSG"
                | "MERGE_MODE"
                | "CHERRY_PICK_HEAD"
                | "REVERT_HEAD"
                | "rebase-merge"
                | "rebase-apply"
        );
    }
    false
}

fn is_immutable_git_object(rel: &Path) -> bool {
    let mut comps = rel.components();
    let Some(first) = comps.next() else {
        return false;
    };
    if first.as_os_str() != "objects" {
        return false;
    }
    let Some(second) = comps.next() else {
        return false;
    };
    // `objects/info` (alternates, packs, commit-graph) may be rewritten; keep independent copies.
    second.as_os_str() != "info"
}

fn sanitize_cloned_git_dir(dst_git: &Path) -> Result<()> {
    for rel in [
        "index",
        "config.worktree",
        "info/sparse-checkout",
        "FETCH_HEAD",
        "ORIG_HEAD",
        "MERGE_HEAD",
        "MERGE_MSG",
        "MERGE_MODE",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
    ] {
        let p = dst_git.join(rel);
        if fs::symlink_metadata(&p).is_ok() {
            let _ = fs::remove_file(&p);
        }
    }
    for dir_rel in ["worktrees", "rebase-merge", "rebase-apply"] {
        let p = dst_git.join(dir_rel);
        if fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir()) {
            let _ = fs::remove_dir_all(&p);
        }
    }
    strip_lock_files(dst_git)?;
    sanitize_cloned_git_config(&dst_git.join("config"))?;
    Ok(())
}

/// Removes path-bearing, worktree-redirecting, and sparse-checkout configuration from a cloned
/// `.git/config` so neither checkout materialization nor subsequent Git commands inside the
/// clone/snapshot can target the canonical checkout (for example via an absolute `core.worktree`,
/// `config.worktree`, or `include.path`), omit tracked files via sparse checkout, or invoke
/// external hooks/fsmonitor helpers.
fn sanitize_cloned_git_config(config_path: &Path) -> Result<()> {
    if !fs::symlink_metadata(config_path).is_ok_and(|m| m.is_file()) {
        return Ok(());
    }

    for key in [
        "core.worktree",
        "core.bare",
        "core.hooksPath",
        "core.fsmonitor",
        "core.sparseCheckout",
        "core.sparseCheckoutCone",
        "extensions.worktreeConfig",
        "index.sparse",
        "include.path",
    ] {
        git_config_unset_all_if_present(config_path, key)?;
    }

    // Also strip any conditional `includeIf.<cond>.path` entries that could re-introduce
    // `core.worktree` or hook paths from an external config file.
    let include_if_output = Command::new("git")
        .env("GIT_TERMINAL_PROMPT", "0")
        .arg("config")
        .arg("--file")
        .arg(config_path)
        .args(["--name-only", "--get-regexp", r"^includeif\..*\.path$"])
        .output()
        .with_context(|| format!("inspect includeIf entries in {}", config_path.display()))?;
    if include_if_output.status.success() {
        let mut keys: Vec<String> = String::from_utf8_lossy(&include_if_output.stdout)
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        keys.sort();
        keys.dedup();
        for key in keys {
            git_config_unset_all_if_present(config_path, &key)?;
        }
    } else if include_if_output.status.code() != Some(1) {
        anyhow::bail!(
            "git config --get-regexp failed on {}: {}",
            config_path.display(),
            String::from_utf8_lossy(&include_if_output.stderr)
        );
    }

    git_config_set_bool(config_path, "core.bare", false)?;
    git_config_set_bool(config_path, "core.sparseCheckout", false)?;
    Ok(())
}

fn git_config_set_bool(config_path: &Path, key: &str, value: bool) -> Result<()> {
    let val = if value { "true" } else { "false" };
    let output = Command::new("git")
        .env("GIT_TERMINAL_PROMPT", "0")
        .arg("config")
        .arg("--file")
        .arg(config_path)
        .args(["--bool", key, val])
        .output()
        .with_context(|| format!("set {key}={val} in {}", config_path.display()))?;
    ensure!(
        output.status.success(),
        "git config {key}={val} failed on {}: {}",
        config_path.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

fn git_config_unset_all_if_present(config_path: &Path, key: &str) -> Result<()> {
    let output = Command::new("git")
        .env("GIT_TERMINAL_PROMPT", "0")
        .arg("config")
        .arg("--file")
        .arg(config_path)
        .args(["--unset-all", key])
        .output()
        .with_context(|| format!("unset '{key}' in {}", config_path.display()))?;
    // Exit code 5 means the key/section did not exist.
    if output.status.success() || output.status.code() == Some(5) {
        return Ok(());
    }
    anyhow::bail!(
        "git config --unset-all '{key}' failed on {}: {}",
        config_path.display(),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn strip_lock_files(dir: &Path) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let ft = entry.file_type()?;
        if ft.is_dir() {
            strip_lock_files(&entry.path())?;
        } else if ft.is_file() && entry.file_name().to_string_lossy().ends_with(".lock") {
            let _ = fs::remove_file(entry.path());
        }
    }
    Ok(())
}

fn checkout_staging_directory(parent: &Path, repository_id: &str) -> Result<tempfile::TempDir> {
    let prefix = format!(".checkout-{repository_id}-");
    for entry in fs::read_dir(parent)? {
        let entry = entry?;
        if entry.file_name().to_string_lossy().starts_with(&prefix) && entry.file_type()?.is_dir() {
            let marker = entry.path().join(CHECKOUT_CREATION_MARKER);
            if fs::symlink_metadata(&marker).is_ok_and(|metadata| metadata.is_file())
                && fs::read_to_string(marker).is_ok_and(|contents| contents == repository_id)
            {
                fs::remove_dir_all(entry.path()).context("remove interrupted checkout staging")?;
            }
        }
    }
    let staging = tempfile::Builder::new()
        .prefix(&prefix)
        .tempdir_in(parent)?;
    fs::write(staging.path().join(CHECKOUT_CREATION_MARKER), repository_id)?;
    Ok(staging)
}

fn checkout_path_exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("inspect {}", path.display())),
    }
}

pub fn strategy_by_id(id: &str) -> Box<dyn CheckoutStrategy> {
    match id {
        "linked_worktree" => Box::new(LinkedWorktreeStrategy),
        "hardlink_clone" => Box::new(HardlinkCloneStrategy),
        _ => Box::new(CopyOnWriteCloneStrategy),
    }
}

fn validate_checkout_git_state(
    spec: &CheckoutSpec,
    require_self_contained_git: bool,
) -> Result<bool> {
    if !fs::symlink_metadata(&spec.canonical_path).is_ok_and(|metadata| metadata.is_dir()) {
        return Ok(false);
    }
    let git_entry = spec.canonical_path.join(".git");
    let Ok(metadata) = fs::symlink_metadata(&git_entry) else {
        return Ok(false);
    };
    if !metadata.is_dir() && (require_self_contained_git || !metadata.is_file()) {
        return Ok(false);
    }
    let Ok(branch) = git_checked(&spec.canonical_path, ["rev-parse", "--abbrev-ref", "HEAD"])
    else {
        return Ok(false);
    };
    if branch.trim() != spec.branch_name {
        return Ok(false);
    }
    let ancestor = Command::new("git")
        .arg("-C")
        .arg(&spec.canonical_path)
        .args(["merge-base", "--is-ancestor", &spec.base_oid, "HEAD"])
        .status();
    Ok(ancestor.is_ok_and(|s| s.success()))
}

/// Resolve an explicit `base_ref` without falling back to the default branch:
/// Resolves strictly in order:
/// 1. Exact OID / detached `HEAD`
/// 2. Local branch `refs/heads/<ref>` (or full `refs/...`)
/// 3. Remote branch `refs/remotes/origin/<ref>`
///
/// Fails with `HostError::InvalidArgument` if unresolvable—never silently falling back.
pub fn resolve_explicit_base_ref(
    discovery_path: &Path,
    explicit_ref: &str,
) -> Result<(String, String), HostError> {
    let explicit = explicit_ref.trim();
    if explicit.is_empty() || explicit.starts_with('-') {
        return Err(HostError::InvalidArgument(
            "base_ref must not be empty or start with '-'".to_owned(),
        ));
    }

    // 1. Exact OID / detached HEAD.
    if explicit == "HEAD" {
        if let Ok(oid) = git_checked(
            discovery_path,
            ["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
        ) {
            return Ok(("HEAD".to_owned(), oid.trim().to_owned()));
        }
    } else if looks_like_hex_oid(explicit) {
        let target = format!("{explicit}^{{commit}}");
        if let Ok(oid) = git_checked(
            discovery_path,
            ["rev-parse", "--verify", "--quiet", &target],
        ) {
            let oid = oid.trim().to_owned();
            if oid.starts_with(&explicit.to_ascii_lowercase()) {
                return Ok((oid.clone(), oid));
            }
        }
    }

    // 2. Local branch `refs/heads/<ref>` (or explicit full `refs/...`).
    if explicit.starts_with("refs/") {
        let target = format!("{explicit}^{{commit}}");
        if let Ok(oid) = git_checked(
            discovery_path,
            ["rev-parse", "--verify", "--quiet", &target],
        ) {
            return Ok((explicit.to_owned(), oid.trim().to_owned()));
        }
        return Err(HostError::InvalidArgument(format!(
            "unable to resolve explicit base_ref '{explicit}' in {}",
            discovery_path.display()
        )));
    }
    let local_target = format!("refs/heads/{explicit}^{{commit}}");
    if let Ok(oid) = git_checked(
        discovery_path,
        ["rev-parse", "--verify", "--quiet", &local_target],
    ) {
        return Ok((explicit.to_owned(), oid.trim().to_owned()));
    }

    // 3. Remote branch `refs/remotes/origin/<ref>`.
    let remote_branch = explicit.strip_prefix("origin/").unwrap_or(explicit);
    let remote_target = format!("refs/remotes/origin/{remote_branch}^{{commit}}");
    if let Ok(oid) = git_checked(
        discovery_path,
        ["rev-parse", "--verify", "--quiet", &remote_target],
    ) {
        return Ok((format!("origin/{remote_branch}"), oid.trim().to_owned()));
    }

    Err(HostError::InvalidArgument(format!(
        "unable to resolve explicit base_ref '{explicit}' in {}",
        discovery_path.display()
    )))
}

/// Default base commit resolution when no explicit `base_ref` is requested:
/// `origin/<default_branch>` -> local `<default_branch>` -> `HEAD`.
pub fn resolve_default_base_ref(
    discovery_path: &Path,
    default_branch: &str,
) -> Result<(String, String), HostError> {
    let candidates = [
        (
            format!("origin/{default_branch}"),
            format!("refs/remotes/origin/{default_branch}^{{commit}}"),
        ),
        (
            default_branch.to_owned(),
            format!("refs/heads/{default_branch}^{{commit}}"),
        ),
        ("HEAD".to_owned(), "HEAD^{commit}".to_owned()),
    ];

    for (display_ref, target) in candidates {
        if let Ok(oid) = git_checked(
            discovery_path,
            ["rev-parse", "--verify", "--quiet", &target],
        ) {
            return Ok((display_ref, oid.trim().to_owned()));
        }
    }

    Err(HostError::FailedPrecondition(format!(
        "unable to resolve default base commit for {}",
        discovery_path.display()
    )))
}

fn looks_like_hex_oid(value: &str) -> bool {
    (4..=64).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_hexdigit())
}

pub struct CheckoutManager<'a> {
    db: &'a WorkspaceDb,
    git_identity: Option<ProfileGitIdentity>,
}

impl<'a> CheckoutManager<'a> {
    pub fn new(db: &'a WorkspaceDb) -> Self {
        Self {
            db,
            git_identity: None,
        }
    }

    pub(crate) fn with_git_identity(mut self, identity: ProfileGitIdentity) -> Self {
        self.git_identity = Some(identity);
        self
    }

    pub fn resolve_base_ref(
        &self,
        discovery_path: &Path,
        default_branch: &str,
        requested_base_ref: Option<&str>,
    ) -> Result<(String, String), HostError> {
        if let Some(explicit) = requested_base_ref.filter(|r| !r.trim().is_empty()) {
            resolve_explicit_base_ref(discovery_path, explicit)
        } else {
            resolve_default_base_ref(discovery_path, default_branch)
        }
    }

    pub fn prepare_session_checkouts(
        &self,
        session_id: &str,
        session_root: &Path,
        repos: &[RepoSelection],
        strategy: &dyn CheckoutStrategy,
        fail_on_repo: Option<&str>,
    ) -> Result<PrepareOutcome> {
        let repos_dir = session_root.join("repos");
        fs::create_dir_all(&repos_dir)?;
        let existing_rows = self.db.list_session_repos(session_id)?;

        let mut specs = Vec::with_capacity(repos.len());
        let mut failed_repos = Vec::new();
        for repo in repos {
            let existing = existing_rows
                .iter()
                .find(|row| row.workspace_repo_id == repo.workspace_repo_id);

            let canonical_path = repos_dir.join(&repo.repo_name);
            let canonical_rel_path = format!("sessions/{session_id}/repos/{}", repo.repo_name);
            let branch_name = existing
                .filter(|row| !row.base_oid.is_empty())
                .map(|row| row.branch_name.clone())
                .or_else(|| repo.requested_branch.clone())
                .unwrap_or_else(|| {
                    format!(
                        "devcroft/{}",
                        session_id
                            .trim_start_matches("ses-")
                            .chars()
                            .take(12)
                            .collect::<String>()
                    )
                });
            let base = match existing {
                Some(row) if !row.base_oid.is_empty() => {
                    Ok((row.base_ref.clone(), row.base_oid.clone()))
                }
                _ => self.resolve_base_ref(
                    &repo.discovery_path,
                    &repo.default_branch,
                    repo.requested_base_ref.as_deref(),
                ),
            };
            let (base_ref, base_oid) = match base {
                Ok(base) => base,
                Err(error) => {
                    self.db.upsert_session_repo(
                        session_id,
                        &repo.workspace_repo_id,
                        strategy.id(),
                        &canonical_rel_path,
                        &branch_name,
                        repo.requested_base_ref.as_deref().unwrap_or_default(),
                        "",
                        "failed",
                        Some(&error.to_string()),
                    )?;
                    failed_repos.push(repo.repo_name.clone());
                    continue;
                }
            };
            let spec = CheckoutSpec {
                session_id: session_id.to_owned(),
                workspace_repo_id: repo.workspace_repo_id.clone(),
                repo_name: repo.repo_name.clone(),
                discovery_path: repo.discovery_path.clone(),
                canonical_path,
                canonical_rel_path,
                branch_name,
                base_ref,
                base_oid,
            };

            if !existing.is_some_and(|row| row.checkout_phase == "ready") {
                self.db.upsert_session_repo(
                    session_id,
                    &spec.workspace_repo_id,
                    strategy.id(),
                    &spec.canonical_rel_path,
                    &spec.branch_name,
                    &spec.base_ref,
                    &spec.base_oid,
                    "pending",
                    None,
                )?;
            }
            specs.push(spec);
        }

        let mut reused_repos = Vec::new();
        let mut materialized_repos = Vec::new();

        for spec in specs {
            let prepare = || -> Result<bool> {
                if checkout_path_exists(&spec.canonical_path)? {
                    ensure!(
                        strategy.validate(&spec)?,
                        "The existing {} checkout differs from its recorded branch or base. Move it out of the session or restore its branch before retrying.",
                        spec.repo_name
                    );
                    if let Some(identity) = &self.git_identity {
                        identity
                            .apply_to_repo(&spec.canonical_path)
                            .map_err(|err| anyhow::anyhow!("{err}"))?;
                    }
                    return Ok(true);
                }
                ensure!(
                    fail_on_repo != Some(spec.repo_name.as_str()),
                    "injected checkout failure for {}",
                    spec.repo_name
                );
                strategy.materialize(&spec)?;
                if let Some(identity) = &self.git_identity {
                    identity
                        .apply_to_repo(&spec.canonical_path)
                        .map_err(|err| anyhow::anyhow!("{err}"))?;
                }
                Ok(false)
            };
            match prepare() {
                Ok(reused) => {
                    self.db.upsert_session_repo(
                        session_id,
                        &spec.workspace_repo_id,
                        strategy.id(),
                        &spec.canonical_rel_path,
                        &spec.branch_name,
                        &spec.base_ref,
                        &spec.base_oid,
                        "ready",
                        None,
                    )?;
                    if reused {
                        reused_repos.push(spec.repo_name);
                    } else {
                        materialized_repos.push(spec.repo_name);
                    }
                }
                Err(error) => {
                    let msg = format!("{error:#}");
                    self.db.upsert_session_repo(
                        session_id,
                        &spec.workspace_repo_id,
                        strategy.id(),
                        &spec.canonical_rel_path,
                        &spec.branch_name,
                        &spec.base_ref,
                        &spec.base_oid,
                        "failed",
                        Some(&msg),
                    )?;
                    failed_repos.push(spec.repo_name);
                }
            }
        }

        let ready = failed_repos.is_empty();
        Ok(PrepareOutcome {
            ready,
            reused_repos,
            materialized_repos,
            failed_repos,
        })
    }

    /// Captures a hidden Git ref (`refs/devcroft/checkpoints/<attempt_id>/<phase>`) covering
    /// staged, unstaged, and untracked files without modifying `.git/index` or the worktree.
    pub fn capture_checkpoint(
        &self,
        repo_path: &Path,
        canonical_rel_path: &str,
        attempt_id: &str,
        workspace_repo_id: &str,
        phase: &str,
    ) -> Result<(String, String)> {
        ensure!(
            phase == "before" || phase == "after",
            "checkpoint phase must be 'before' or 'after'"
        );
        let tree_oid = snapshot_worktree_tree_oid(repo_path)?;

        let parent_head = git_output(repo_path, ["rev-parse", "--verify", "HEAD"])
            .ok()
            .map(|s| s.trim().to_owned());

        let commit_oid = if let Some(parent) = &parent_head {
            git_commit_tree(
                repo_path,
                &[
                    "commit-tree",
                    &tree_oid,
                    "-p",
                    parent,
                    "-m",
                    &format!("devcroft checkpoint {attempt_id} {phase}"),
                ],
            )?
        } else {
            git_commit_tree(
                repo_path,
                &[
                    "commit-tree",
                    &tree_oid,
                    "-m",
                    &format!("devcroft checkpoint {attempt_id} {phase}"),
                ],
            )?
        };
        let commit_oid = commit_oid.trim().to_owned();
        let head_oid = parent_head.unwrap_or_else(|| commit_oid.clone());

        let ref_name = format!("refs/devcroft/checkpoints/{attempt_id}/{phase}");
        git_checked(repo_path, ["update-ref", &ref_name, &commit_oid])?;

        if phase == "before" {
            self.db.record_attempt_checkpoint_before(
                attempt_id,
                workspace_repo_id,
                canonical_rel_path,
                &ref_name,
                &commit_oid,
                &head_oid,
            )?;
        } else {
            self.db.record_attempt_checkpoint_after(
                attempt_id,
                workspace_repo_id,
                &ref_name,
                &commit_oid,
                &head_oid,
            )?;
        }

        Ok((ref_name, commit_oid))
    }
}

/// Captures a pre-dispatch `before` baseline checkpoint ref (`refs/devcroft/checkpoints/<attempt_id>/before`)
/// covering staged, unstaged, and untracked files via a temporary `GIT_INDEX_FILE` without touching
/// `.git/index` or the worktree. Reuses `HEAD` directly when the working tree is clean.
pub fn capture_baseline_checkpoint(
    repo_path: &Path,
    attempt_id: &str,
) -> Result<BaselineCheckpoint> {
    let head_oid = git_checked(repo_path, ["rev-parse", "--verify", "HEAD^{commit}"])?
        .trim()
        .to_owned();
    let head_tree_oid = git_checked(repo_path, ["rev-parse", "--verify", "HEAD^{tree}"])?
        .trim()
        .to_owned();
    let worktree_oid = snapshot_worktree_tree_oid(repo_path)?;

    let before_oid = if worktree_oid == head_tree_oid {
        head_oid.clone()
    } else {
        git_commit_tree(
            repo_path,
            &[
                "commit-tree",
                &worktree_oid,
                "-p",
                &head_oid,
                "-m",
                &format!("devcroft checkpoint {attempt_id} before"),
            ],
        )?
        .trim()
        .to_owned()
    };

    let before_ref = format!("refs/devcroft/checkpoints/{attempt_id}/before");
    git_checked(repo_path, ["update-ref", &before_ref, &before_oid])?;

    Ok(BaselineCheckpoint {
        before_ref,
        before_oid,
        before_head_oid: head_oid,
    })
}

/// Computes the post-stop working tree state against the persisted pre-dispatch baseline:
/// - If both working tree (`tree_oid`) and `HEAD` match the baseline, returns `Unchanged` so the
///   caller can prune the no-op baseline row and ref cleanly.
/// - Otherwise writes `refs/devcroft/checkpoints/<attempt_id>/after` (reusing `HEAD` when the
///   post-stop tree is clean, or creating a synthetic commit parented on `HEAD` when dirty) and
///   returns `Changed`.
pub fn finalize_checkpoint_on_disk(
    repo_path: &Path,
    attempt_id: &str,
    before_oid: &str,
    before_head_oid: &str,
) -> Result<FinalizedCheckpoint> {
    let head_oid = git_checked(repo_path, ["rev-parse", "--verify", "HEAD^{commit}"])?
        .trim()
        .to_owned();
    let head_tree_oid = git_checked(repo_path, ["rev-parse", "--verify", "HEAD^{tree}"])?
        .trim()
        .to_owned();
    let before_tree_spec = format!("{before_oid}^{{tree}}");
    let before_tree_oid = git_checked(repo_path, ["rev-parse", "--verify", &before_tree_spec])?
        .trim()
        .to_owned();
    let worktree_oid = snapshot_worktree_tree_oid(repo_path)?;

    if worktree_oid == before_tree_oid && head_oid == before_head_oid {
        return Ok(FinalizedCheckpoint::Unchanged);
    }

    let after_oid = if worktree_oid == head_tree_oid {
        head_oid.clone()
    } else {
        git_commit_tree(
            repo_path,
            &[
                "commit-tree",
                &worktree_oid,
                "-p",
                &head_oid,
                "-m",
                &format!("devcroft checkpoint {attempt_id} after"),
            ],
        )?
        .trim()
        .to_owned()
    };

    let after_ref = format!("refs/devcroft/checkpoints/{attempt_id}/after");
    git_checked(repo_path, ["update-ref", &after_ref, &after_oid])?;

    Ok(FinalizedCheckpoint::Changed {
        after_ref,
        after_oid,
        head_oid,
    })
}

/// Deletes a hidden Devcroft checkpoint ref (`refs/devcroft/checkpoints/...`) if present.
pub fn delete_checkpoint_ref(repo_path: &Path, ref_name: &str) -> Result<()> {
    ensure!(
        ref_name.starts_with("refs/devcroft/checkpoints/"),
        "refusing to delete non-checkpoint git ref '{ref_name}'"
    );
    if !fs::symlink_metadata(repo_path).is_ok_and(|m| m.is_dir()) {
        return Ok(());
    }
    if git_output(repo_path, ["show-ref", "--verify", "--quiet", ref_name]).is_ok() {
        let _ = git_output(repo_path, ["update-ref", "-d", ref_name]);
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdleReviewPin {
    pub pinned_oid: String,
    pub head_oid: String,
    pub dirty: bool,
    pub modified: bool,
    pub review_ref: Option<String>,
    pub pin_source: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewSnapshotRepoSpec {
    pub workspace_repo_id: String,
    pub repo_name: String,
    pub canonical_path: PathBuf,
    pub pinned_oid: String,
}

const REVIEW_SNAPSHOT_STAGING_MARKER: &str = ".devcroft-review-snapshot-staging";

/// Pins an IDLE session repository (`write_lock_attempt_id IS NULL`) for an independent `session_review`
/// without mutating `.git/index` or the canonical working tree:
/// - Dirty working tree (staged, unstaged, or untracked edits): captures a synthetic commit under
///   `refs/devcroft/reviews/<conversation_id>/<repo_name>` parented on `HEAD` and pins that OID.
/// - Clean working tree: pins `HEAD` directly (covering both agent checkpoints and clean manual
///   commits) and writes protective `refs/devcroft/reviews/<conversation_id>/<repo_name>` pointing
///   to `HEAD` whenever `HEAD` is not already retained by a finalized `attempt_checkpoints` row.
pub fn pin_idle_repo_for_review<F>(
    repo_path: &Path,
    conversation_id: &str,
    repo_name: &str,
    base_oid: &str,
    is_oid_retained_by_checkpoint: F,
) -> Result<IdleReviewPin, HostError>
where
    F: FnOnce(&str) -> Result<bool, HostError>,
{
    let head_oid = git_checked(repo_path, ["rev-parse", "--verify", "HEAD^{commit}"])?
        .trim()
        .to_owned();
    let head_tree_oid = git_checked(repo_path, ["rev-parse", "--verify", "HEAD^{tree}"])?
        .trim()
        .to_owned();
    let worktree_oid = snapshot_worktree_tree_oid(repo_path)?;
    let ref_name = format!("refs/devcroft/reviews/{conversation_id}/{repo_name}");

    if worktree_oid != head_tree_oid {
        let pinned_oid = git_commit_tree(
            repo_path,
            &[
                "commit-tree",
                &worktree_oid,
                "-p",
                &head_oid,
                "-m",
                &format!("devcroft review {conversation_id} {repo_name}"),
            ],
        )?
        .trim()
        .to_owned();
        git_checked(repo_path, ["update-ref", &ref_name, &pinned_oid])?;
        Ok(IdleReviewPin {
            pinned_oid,
            head_oid,
            dirty: true,
            modified: true,
            review_ref: Some(ref_name),
            pin_source: "worktree_snapshot",
        })
    } else {
        let retained = is_oid_retained_by_checkpoint(&head_oid)?;
        let review_ref = if retained {
            None
        } else {
            git_checked(repo_path, ["update-ref", &ref_name, &head_oid])?;
            Some(ref_name)
        };
        let modified = !base_oid.is_empty() && head_oid != base_oid;
        Ok(IdleReviewPin {
            pinned_oid: head_oid.clone(),
            head_oid,
            dirty: false,
            modified,
            review_ref,
            pin_source: "head",
        })
    }
}

/// Deletes a hidden Devcroft review ref (`refs/devcroft/reviews/...`) if present (used for
/// rollback if persisting a review conversation fails).
pub fn delete_review_ref(repo_path: &Path, ref_name: &str) -> Result<()> {
    ensure!(
        ref_name.starts_with("refs/devcroft/reviews/"),
        "refusing to delete non-review git ref '{ref_name}'"
    );
    if !fs::symlink_metadata(repo_path).is_ok_and(|m| m.is_dir()) {
        return Ok(());
    }
    if git_output(repo_path, ["show-ref", "--verify", "--quiet", ref_name]).is_ok() {
        let _ = git_output(repo_path, ["update-ref", "-d", ref_name]);
    }
    Ok(())
}

/// Materializes a full-layout disposable review snapshot at `snapshot_dir` containing every repo
/// in `repos` checked out detached at its pinned OID via clean `.git`-clone (APFS `clonefile` /
/// Linux `--reflink=always` with hardlinked `.git/objects` fallback) and suppressed hooks.
/// Preserves relative cross-repo paths (such as `../shared`) without ever walking or copying the
/// canonical working trees.
pub fn materialize_review_snapshot(
    snapshot_dir: &Path,
    repos: &[ReviewSnapshotRepoSpec],
) -> Result<()> {
    ensure!(
        !repos.is_empty(),
        "review snapshot manifest must include at least one repository"
    );
    let parent = snapshot_dir
        .parent()
        .context("review snapshot path has no parent directory")?;
    ensure!(
        parent.file_name().is_some_and(|n| n == "review-snapshots"),
        "review snapshot parent '{}' must be named 'review-snapshots'",
        parent.display()
    );
    fs::create_dir_all(parent)?;

    let staging = tempfile::Builder::new()
        .prefix(".snapshot-")
        .tempdir_in(parent)?;
    fs::write(staging.path().join(REVIEW_SNAPSHOT_STAGING_MARKER), "1")?;

    let staged_root = staging.path().join("snapshot");
    fs::create_dir(&staged_root)?;
    let no_hooks = staging.path().join("no-hooks");
    fs::create_dir(&no_hooks)?;
    let mut hooks_cfg = OsString::from("core.hooksPath=");
    hooks_cfg.push(&no_hooks);

    for repo in repos {
        validate_single_repo_segment(&repo.repo_name)?;
        let src_git = repo.canonical_path.join(".git");
        ensure!(
            fs::symlink_metadata(&src_git).is_ok_and(|m| m.is_dir()),
            "canonical session repository '{}' at {} must contain a self-contained .git directory",
            repo.repo_name,
            repo.canonical_path.display()
        );

        let staged_repo = staged_root.join(&repo.repo_name);
        fs::create_dir(&staged_repo)?;
        let dst_git = staged_repo.join(".git");

        let cloned_via_reflink = try_reflink_copy_git_dir(&src_git, &dst_git);
        if !cloned_via_reflink {
            if fs::symlink_metadata(&dst_git).is_ok() {
                fs::remove_dir_all(&dst_git)?;
            }
            clone_git_dir_hardlink(&src_git, &dst_git)?;
        }
        sanitize_cloned_git_dir(&dst_git)?;

        git_checked_bound(
            &dst_git,
            &staged_repo,
            [
                OsStr::new("-c"),
                OsStr::new("core.bare=false"),
                OsStr::new("-c"),
                OsStr::new("core.sparseCheckout=false"),
                OsStr::new("-c"),
                hooks_cfg.as_os_str(),
                OsStr::new("checkout"),
                OsStr::new("--force"),
                OsStr::new("--detach"),
                OsStr::new(&repo.pinned_oid),
            ],
        )
        .with_context(|| {
            format!(
                "checkout pinned commit '{}' for review repo '{}'",
                repo.pinned_oid, repo.repo_name
            )
        })?;
    }

    if let Ok(meta) = fs::symlink_metadata(snapshot_dir) {
        if meta.file_type().is_symlink() || meta.is_file() {
            fs::remove_file(snapshot_dir)?;
        } else {
            fs::remove_dir_all(snapshot_dir)?;
        }
    }
    fs::rename(&staged_root, snapshot_dir).with_context(|| {
        format!(
            "publish disposable review snapshot at {}",
            snapshot_dir.display()
        )
    })?;
    Ok(())
}

/// Removes a disposable review snapshot working directory (`sessions/<session_id>/review-snapshots/<id>`)
/// after validating that `snapshot_rel_path` stays strictly within `review-snapshots/`.
/// Never touches `refs/devcroft/reviews/*` inside canonical session checkouts.
pub fn remove_review_snapshot_dir(ws_dir: &Path, snapshot_rel_path: &str) -> Result<()> {
    validate_review_snapshot_rel_path(snapshot_rel_path)?;
    let full_path = ws_dir.join(snapshot_rel_path);
    match fs::symlink_metadata(&full_path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || meta.is_file() {
                fs::remove_file(&full_path)?;
            } else {
                fs::remove_dir_all(&full_path)?;
            }
            Ok(())
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err).with_context(|| format!("inspect {}", full_path.display())),
    }
}

/// Sweeps orphaned disposable review snapshot directories (and interrupted `.snapshot-*` staging
/// directories) under `<ws_dir>/sessions/*/review-snapshots/*` whose relative path is not in
/// `active_snapshot_rel_paths` (active or `uncertain` review attempts).
pub fn reconcile_orphaned_review_snapshots_in_workspace(
    ws_dir: &Path,
    active_snapshot_rel_paths: &HashSet<String>,
) -> Result<usize> {
    let tasks_dir = ws_dir.join("sessions");
    if !fs::symlink_metadata(&tasks_dir).is_ok_and(|m| m.is_dir()) {
        return Ok(0);
    }

    let mut removed = 0;
    for session_entry in fs::read_dir(&tasks_dir)? {
        let session_entry = session_entry?;
        if !session_entry.file_type()?.is_dir() {
            continue;
        }
        let session_name = session_entry.file_name();
        let Some(session_id) = session_name.to_str() else {
            continue;
        };
        let snapshots_dir = session_entry.path().join("review-snapshots");
        if !fs::symlink_metadata(&snapshots_dir).is_ok_and(|m| m.is_dir()) {
            continue;
        }
        for snap_entry in fs::read_dir(&snapshots_dir)? {
            let snap_entry = snap_entry?;
            let entry_name = snap_entry.file_name();
            let rel_path = entry_name
                .to_str()
                .map(|name| format!("sessions/{session_id}/review-snapshots/{name}"));
            if let Some(rel) = rel_path.as_deref()
                && active_snapshot_rel_paths.contains(rel)
            {
                continue;
            }
            let path = snap_entry.path();
            let ft = snap_entry.file_type()?;
            if ft.is_dir() {
                fs::remove_dir_all(&path).with_context(|| {
                    format!("remove orphaned review snapshot {}", path.display())
                })?;
            } else {
                fs::remove_file(&path).with_context(|| {
                    format!("remove orphaned review snapshot entry {}", path.display())
                })?;
            }
            removed += 1;
        }
    }
    Ok(removed)
}

fn validate_single_repo_segment(name: &str) -> Result<()> {
    let trimmed = name.trim();
    ensure!(
        !trimmed.is_empty() && trimmed == name,
        "invalid repository name '{name}'"
    );
    let mut comps = Path::new(name).components();
    match (comps.next(), comps.next()) {
        (Some(Component::Normal(_)), None) => Ok(()),
        _ => anyhow::bail!("repository name '{name}' must be a single path segment"),
    }
}

fn validate_review_snapshot_rel_path(rel_path: &str) -> Result<()> {
    let comps: Vec<Component<'_>> = Path::new(rel_path).components().collect();
    ensure!(
        comps.len() == 4
            && matches!(comps[0], Component::Normal(s) if s == "sessions")
            && matches!(comps[1], Component::Normal(_))
            && matches!(comps[2], Component::Normal(s) if s == "review-snapshots")
            && matches!(comps[3], Component::Normal(_)),
        "invalid review snapshot relative path '{rel_path}'"
    );
    Ok(())
}

fn snapshot_worktree_tree_oid(repo_path: &Path) -> Result<String> {
    let temp_dir = tempfile::tempdir()?;
    let temp_index = temp_dir.path().join("checkpoint.index");
    prepare_worktree_snapshot_index(repo_path, &temp_index)?;
    let tree_oid = git_checked_with_index(repo_path, &temp_index, ["write-tree"])?;
    Ok(tree_oid.trim().to_owned())
}

fn prepare_worktree_snapshot_index(repo_path: &Path, temp_index: &Path) -> Result<()> {
    // Seed the disposable index from the repository's real index when present so force-added
    // ignored files (`git add -f`) remain tracked in checkpoints without ever mutating or
    // locking the user's real `.git/index`.
    let real_index_path = git_output(repo_path, ["rev-parse", "--git-path", "index"])
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .map(|raw| {
            let p = PathBuf::from(raw);
            if p.is_absolute() {
                p
            } else {
                repo_path.join(p)
            }
        });

    if let Some(index_path) = real_index_path.filter(|p| p.is_file()) {
        fs::copy(&index_path, temp_index).with_context(|| {
            format!(
                "copy git index '{}' to temporary checkpoint index '{}'",
                index_path.display(),
                temp_index.display()
            )
        })?;
        // Normalize flags (`assume-unchanged` / `skip-worktree`) strictly inside the disposable
        // copy so `git add --sparse -A` observes real tracked worktree changes (including files
        // present on disk outside a sparse cone) while preserving absent sparse-excluded entries
        // and keeping the user's `.git/index` untouched.
        clear_hidden_index_flags(repo_path, temp_index)?;
    } else if git_output(repo_path, ["rev-parse", "--verify", "HEAD"]).is_ok() {
        git_checked_with_index(repo_path, temp_index, ["read-tree", "HEAD"])?;
    }
    git_checked_with_index(repo_path, temp_index, ["add", "--sparse", "-A"])?;
    Ok(())
}

fn clear_hidden_index_flags(repo_path: &Path, temp_index: &Path) -> Result<()> {
    let sparse_checkout = git_output(
        repo_path,
        ["config", "--bool", "--get", "core.sparseCheckout"],
    )
    .ok()
    .is_some_and(|v| v.trim() == "true");
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .env("GIT_INDEX_FILE", temp_index)
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["ls-files", "-v", "-z"])
        .output()
        .with_context(|| format!("inspect disposable git index in {}", repo_path.display()))?;
    ensure!(
        output.status.success(),
        "git ls-files -v -z failed in {}: {}",
        repo_path.display(),
        String::from_utf8_lossy(&output.stderr)
    );

    let mut assume_unchanged_paths = Vec::new();
    let mut skip_worktree_paths = Vec::new();
    for entry in output.stdout.split(|&b| b == 0) {
        if entry.len() > 2 && entry[1] == b' ' {
            let tag = entry[0];
            let path = &entry[2..];
            if tag.is_ascii_lowercase() {
                assume_unchanged_paths.extend_from_slice(path);
                assume_unchanged_paths.push(0);
            }
            // In sparse-checkout repos, entries omitted by the sparse cone have `skip-worktree`
            // set and are intentionally absent from the working tree; preserve their bit when
            // absent on disk so `git add -A` does not stage them as deletions.
            if matches!(tag, b'S' | b's')
                && (!sparse_checkout || git_path_exists_on_disk(repo_path, path))
            {
                skip_worktree_paths.extend_from_slice(path);
                skip_worktree_paths.push(0);
            }
        }
    }

    // `git update-index` applies only one flag-clearing mode per invocation, so clear
    // `--no-assume-unchanged` and `--no-skip-worktree` in separate calls when present.
    if !assume_unchanged_paths.is_empty() {
        git_checked_with_index_stdin(
            repo_path,
            temp_index,
            ["update-index", "--no-assume-unchanged", "-z", "--stdin"],
            &assume_unchanged_paths,
        )?;
    }
    if !skip_worktree_paths.is_empty() {
        git_checked_with_index_stdin(
            repo_path,
            temp_index,
            ["update-index", "--no-skip-worktree", "-z", "--stdin"],
            &skip_worktree_paths,
        )?;
    }
    Ok(())
}

fn git_path_exists_on_disk(repo_path: &Path, raw_path: &[u8]) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let rel = Path::new(OsStr::from_bytes(raw_path));
        fs::symlink_metadata(repo_path.join(rel)).is_ok()
    }
    #[cfg(not(unix))]
    {
        std::str::from_utf8(raw_path)
            .ok()
            .is_some_and(|rel| fs::symlink_metadata(repo_path.join(rel)).is_ok())
    }
}

/// Inspects a session checkout for uncommitted changes (staged, unstaged, untracked) and
/// unpushed local-only commits across `HEAD` and all user-owned refs (`refs/heads/*`,
/// `refs/tags/*`, `refs/stash`, etc.) ahead of remotes and the session's pinned `base_oid`,
/// while excluding internal `refs/devcroft/*` checkpoint/review refs.
pub fn inspect_repo_cleanup_warnings(repo_path: &Path, base_oid: &str) -> Result<(i32, i32)> {
    if !fs::symlink_metadata(repo_path).is_ok_and(|m| m.is_dir()) {
        return Ok((0, 0));
    }
    let uncommitted_files = repo_status_porcelain(repo_path)?.lines().count() as i32;

    let mut args = vec![
        "rev-list",
        "--count",
        "--exclude=refs/devcroft/*",
        "--exclude=refs/remotes/*",
        "--all",
        "HEAD",
        "--not",
        "--remotes",
    ];
    if !base_oid.trim().is_empty() {
        args.push(base_oid.trim());
    }
    args.push("--");
    let local_commits = git_checked(repo_path, args)?
        .trim()
        .parse()
        .context("parse local commit count for cleanup")?;

    Ok((uncommitted_files, local_commits))
}

/// Inspects a discovery repository to produce a concise staleness-aware Repository Index entry.
pub fn inspect_repo_index_entry(repo_name: &str, repo_path: &Path) -> Result<RepoIndexEntry> {
    let head_sha = git_checked(repo_path, ["rev-parse", "--verify", "HEAD^{commit}"])?
        .trim()
        .to_owned();
    let branch = git_output(repo_path, ["rev-parse", "--abbrev-ref", "HEAD"])
        .map(|s| s.trim().to_owned())
        .unwrap_or_else(|_| "HEAD".to_owned());

    let heading = read_readme_heading(repo_path);
    let mut manifests = Vec::new();
    for candidate in [
        "Cargo.toml",
        "package.json",
        "go.mod",
        "pyproject.toml",
        "Makefile",
        "mise.toml",
    ] {
        if repo_path.join(candidate).is_file() {
            manifests.push(candidate.to_owned());
        }
    }

    let mut top_level_entries = Vec::new();
    if let Ok(entries) = fs::read_dir(repo_path) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.')
                || matches!(
                    name.as_str(),
                    "node_modules" | "target" | "dist" | "build" | "__pycache__"
                )
            {
                continue;
            }
            let suffix = if entry.file_type().is_ok_and(|ft| ft.is_dir()) {
                "/"
            } else {
                ""
            };
            top_level_entries.push(format!("{name}{suffix}"));
        }
    }
    top_level_entries.sort();
    top_level_entries.truncate(24);

    Ok(RepoIndexEntry {
        repo_name: repo_name.to_owned(),
        branch,
        head_sha,
        heading,
        manifests,
        top_level_entries,
    })
}

fn read_readme_heading(repo_path: &Path) -> Option<String> {
    for name in ["README.md", "readme.md", "README"] {
        let path = repo_path.join(name);
        if let Ok(contents) = fs::read_to_string(&path) {
            for line in contents.lines() {
                let trimmed = line.trim();
                if let Some(rest) = trimmed.strip_prefix('#') {
                    let heading = rest.trim_start_matches('#').trim();
                    if !heading.is_empty() {
                        return Some(heading.to_owned());
                    }
                }
            }
        }
    }
    None
}

pub fn repo_head_oid(repo_path: &Path) -> Result<String> {
    Ok(
        git_checked(repo_path, ["rev-parse", "--verify", "HEAD^{commit}"])?
            .trim()
            .to_owned(),
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepoBranchState {
    Branch(String),
    Detached,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedBaseBranch {
    /// Canonical display/storage ref (`<branch>` for local, `origin/<branch>` for remote).
    pub base_ref: String,
    /// Exact full git ref (`refs/heads/<branch>` or `refs/remotes/origin/<branch>`).
    pub full_ref: String,
    /// Resolved commit OID.
    pub oid: String,
}

fn check_ref_format(repo_path: &Path, full_ref: &str) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args(["--no-optional-locks", "check-ref-format", full_ref])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn verify_exact_branch_ref(repo_path: &Path, full_ref: &str) -> Option<String> {
    if !check_ref_format(repo_path, full_ref) {
        return None;
    }
    let exists = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args([
            "--no-optional-locks",
            "show-ref",
            "--verify",
            "--quiet",
            full_ref,
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !exists {
        return None;
    }
    let target = format!("{full_ref}^{{commit}}");
    git_checked(
        repo_path,
        [
            "--no-optional-locks",
            "rev-parse",
            "--verify",
            "--quiet",
            &target,
        ],
    )
    .ok()
    .map(|oid| oid.trim().to_owned())
    .filter(|oid| !oid.is_empty())
}

/// Resolves a user-selected base branch ref strictly against real local (`refs/heads/*`) or
/// origin tracking (`refs/remotes/origin/*`) branch refs. Rejects revision expressions (such as
/// `main~1` or `main^`), raw commit OIDs, `HEAD`, and non-branch refs.
pub fn resolve_base_branch_ref(
    repo_path: &Path,
    requested_ref: &str,
) -> Result<ResolvedBaseBranch, HostError> {
    let trimmed = requested_ref.trim();
    if trimmed.is_empty() || trimmed.starts_with('-') || trimmed.chars().any(char::is_whitespace) {
        return Err(HostError::InvalidArgument(
            "base_ref must be a valid branch name".to_owned(),
        ));
    }
    if trimmed == "HEAD" {
        return Err(HostError::InvalidArgument(
            "HEAD cannot be used as a base branch; choose a branch name".to_owned(),
        ));
    }

    if let Some(local) = trimmed.strip_prefix("refs/heads/") {
        if local.is_empty() {
            return Err(HostError::InvalidArgument(format!(
                "invalid base branch ref '{trimmed}'"
            )));
        }
        let full_ref = format!("refs/heads/{local}");
        if !check_ref_format(repo_path, &full_ref) {
            return Err(HostError::InvalidArgument(format!(
                "invalid base branch name '{trimmed}'"
            )));
        }
        let oid = verify_exact_branch_ref(repo_path, &full_ref).ok_or_else(|| {
            HostError::InvalidArgument(format!(
                "base branch '{trimmed}' was not found in {}",
                repo_path.display()
            ))
        })?;
        return Ok(ResolvedBaseBranch {
            base_ref: local.to_owned(),
            full_ref,
            oid,
        });
    }

    if let Some(remote) = trimmed.strip_prefix("refs/remotes/origin/") {
        if remote.is_empty() {
            return Err(HostError::InvalidArgument(format!(
                "invalid base branch ref '{trimmed}'"
            )));
        }
        let full_ref = format!("refs/remotes/origin/{remote}");
        if !check_ref_format(repo_path, &full_ref) {
            return Err(HostError::InvalidArgument(format!(
                "invalid base branch name '{trimmed}'"
            )));
        }
        let oid = verify_exact_branch_ref(repo_path, &full_ref).ok_or_else(|| {
            HostError::InvalidArgument(format!(
                "base branch '{trimmed}' was not found in {}",
                repo_path.display()
            ))
        })?;
        return Ok(ResolvedBaseBranch {
            base_ref: format!("origin/{remote}"),
            full_ref,
            oid,
        });
    }

    if trimmed.starts_with("refs/") {
        return Err(HostError::InvalidArgument(format!(
            "base_ref '{trimmed}' must be a local branch or origin tracking branch"
        )));
    }

    if let Some(remote) = trimmed.strip_prefix("origin/") {
        if remote.is_empty() {
            return Err(HostError::InvalidArgument(format!(
                "invalid base branch name '{trimmed}'"
            )));
        }
        let remote_full_ref = format!("refs/remotes/origin/{remote}");
        if !check_ref_format(repo_path, &remote_full_ref) {
            return Err(HostError::InvalidArgument(format!(
                "invalid base branch name '{trimmed}'"
            )));
        }
        if let Some(oid) = verify_exact_branch_ref(repo_path, &remote_full_ref) {
            return Ok(ResolvedBaseBranch {
                base_ref: format!("origin/{remote}"),
                full_ref: remote_full_ref,
                oid,
            });
        }
        let literal_local_ref = format!("refs/heads/{trimmed}");
        if let Some(oid) = verify_exact_branch_ref(repo_path, &literal_local_ref) {
            return Ok(ResolvedBaseBranch {
                base_ref: trimmed.to_owned(),
                full_ref: literal_local_ref,
                oid,
            });
        }
        return Err(HostError::InvalidArgument(format!(
            "base branch '{trimmed}' was not found in {}",
            repo_path.display()
        )));
    }

    let local_full_ref = format!("refs/heads/{trimmed}");
    if !check_ref_format(repo_path, &local_full_ref) {
        return Err(HostError::InvalidArgument(format!(
            "invalid base branch name '{trimmed}'"
        )));
    }
    if let Some(oid) = verify_exact_branch_ref(repo_path, &local_full_ref) {
        return Ok(ResolvedBaseBranch {
            base_ref: trimmed.to_owned(),
            full_ref: local_full_ref,
            oid,
        });
    }

    let remote_full_ref = format!("refs/remotes/origin/{trimmed}");
    if let Some(oid) = verify_exact_branch_ref(repo_path, &remote_full_ref) {
        return Ok(ResolvedBaseBranch {
            base_ref: format!("origin/{trimmed}"),
            full_ref: remote_full_ref,
            oid,
        });
    }

    Err(HostError::InvalidArgument(format!(
        "base branch '{trimmed}' was not found in {}",
        repo_path.display()
    )))
}

/// Checks whether a commit object exists in `repo_path`'s local object database.
pub fn repo_has_commit_object(repo_path: &Path, oid: &str) -> bool {
    let trimmed = oid.trim();
    if trimmed.is_empty() || trimmed.starts_with('-') {
        return false;
    }
    let spec = format!("{trimmed}^{{commit}}");
    Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args(["--no-optional-locks", "cat-file", "-e", &spec])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Fetches a single branch ref from a local repository (such as the workspace discovery mirror)
/// into `repo_path` without forcing or modifying existing refs, ensuring its commit objects exist
/// in `repo_path`.
pub fn fetch_branch_ref_from_local_repo(
    repo_path: &Path,
    source_repo_path: &Path,
    full_ref: &str,
) -> Result<(), HostError> {
    if !full_ref.starts_with("refs/heads/") && !full_ref.starts_with("refs/remotes/origin/") {
        return Err(HostError::InvalidArgument(format!(
            "refusing to fetch non-branch ref '{full_ref}'"
        )));
    }
    if !check_ref_format(repo_path, full_ref) {
        return Err(HostError::InvalidArgument(format!(
            "invalid ref '{full_ref}'"
        )));
    }
    let refspec = format!("{full_ref}:{full_ref}");
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args(["-c", "core.hooksPath=/dev/null", "fetch", "--no-tags", "--"])
        .arg(source_repo_path)
        .arg(&refspec)
        .output()
        .map_err(|err| {
            HostError::FailedPrecondition(format!(
                "failed to fetch base ref '{full_ref}' into {}: {err}",
                repo_path.display()
            ))
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(HostError::FailedPrecondition(format!(
            "failed to fetch base ref '{full_ref}' from {} into {}: {stderr}",
            source_repo_path.display(),
            repo_path.display()
        )));
    }
    Ok(())
}

/// Inspects the current branch state of `repo_path` by reading the full symbolic ref of `HEAD`
/// and explicitly stripping `refs/heads/` (avoiding ambiguous Git short names when a branch and
/// tag share a name). Distinguishes detached `HEAD` from Git errors.
pub fn inspect_repo_current_branch(repo_path: &Path) -> Result<RepoBranchState> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .args(["--no-optional-locks", "symbolic-ref", "--quiet", "HEAD"])
        .output()
        .with_context(|| {
            format!(
                "failed to invoke git symbolic-ref in {}",
                repo_path.display()
            )
        })?;
    if output.status.success() {
        let full_ref = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if let Some(branch) = full_ref.strip_prefix("refs/heads/")
            && !branch.is_empty()
        {
            return Ok(RepoBranchState::Branch(branch.to_owned()));
        }
        anyhow::bail!(
            "HEAD in {} points to non-branch symbolic ref '{full_ref}'",
            repo_path.display()
        );
    }
    if output.status.code() == Some(1)
        && git_checked(repo_path, ["--no-optional-locks", "rev-parse", "--git-dir"]).is_ok()
    {
        return Ok(RepoBranchState::Detached);
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    anyhow::bail!(
        "git symbolic-ref HEAD failed in {} (status {:?}): {stderr}",
        repo_path.display(),
        output.status.code()
    )
}

/// Returns the local branch name (`refs/heads/*` stripped) of the currently checked-out branch,
/// or `None` if detached or unreadable.
pub fn repo_current_branch(repo_path: &Path) -> Option<String> {
    match inspect_repo_current_branch(repo_path) {
        Ok(RepoBranchState::Branch(branch)) => Some(branch),
        Ok(RepoBranchState::Detached) | Err(_) => None,
    }
}

/// Lists all local branch names (`refs/heads/*` stripped) in the repository checkout.
pub fn list_local_branches(repo_path: &Path) -> Vec<String> {
    git_checked(
        repo_path,
        [
            "--no-optional-locks",
            "for-each-ref",
            "--format=%(refname)",
            "refs/heads",
        ],
    )
    .ok()
    .map(|out| {
        out.lines()
            .map(str::trim)
            .filter_map(|line| line.strip_prefix("refs/heads/"))
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect()
    })
    .unwrap_or_default()
}

/// Resolves the effective base commit OID for diffing `target_rev` against `base_ref`:
/// uses `merge-base(base_ref, target_rev)` when `base_ref` resolves in `repo_path` (excluding
/// literal `"HEAD"`), falling back to `fallback_base_oid` when `base_ref` cannot be resolved.
pub fn resolve_effective_base_oid_for_target(
    repo_path: &Path,
    base_ref: &str,
    target_rev: &str,
    fallback_base_oid: &str,
) -> String {
    let trimmed = base_ref.trim();
    let target = target_rev.trim();
    if !trimmed.is_empty()
        && trimmed != "HEAD"
        && !target.is_empty()
        && let Ok((_, resolved_oid)) = resolve_explicit_base_ref(repo_path, trimmed)
    {
        if let Ok(mb) = git_checked(
            repo_path,
            ["--no-optional-locks", "merge-base", &resolved_oid, target],
        ) {
            let mb = mb.trim();
            if !mb.is_empty() {
                return mb.to_owned();
            }
        }
        return resolved_oid;
    }
    fallback_base_oid.to_owned()
}

/// Resolves the effective base commit OID for diffing `HEAD` against `base_ref`:
/// uses `merge-base(base_ref, HEAD)` when `base_ref` resolves in `repo_path` (excluding literal
/// `"HEAD"`), falling back to `fallback_base_oid` when `base_ref` cannot be resolved.
pub fn resolve_effective_base_oid(
    repo_path: &Path,
    base_ref: &str,
    fallback_base_oid: &str,
) -> String {
    resolve_effective_base_oid_for_target(repo_path, base_ref, "HEAD", fallback_base_oid)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoRefState {
    pub ref_name: String,
    pub head_oid: String,
    pub detached: bool,
}

pub fn inspect_repo_head(repo_path: &Path) -> Result<RepoRefState> {
    let head_oid = repo_head_oid(repo_path)?;
    match inspect_repo_current_branch(repo_path) {
        Ok(RepoBranchState::Branch(branch)) => Ok(RepoRefState {
            ref_name: branch,
            head_oid,
            detached: false,
        }),
        Ok(RepoBranchState::Detached) | Err(_) => Ok(RepoRefState {
            ref_name: "HEAD".to_owned(),
            head_oid,
            detached: true,
        }),
    }
}

pub(crate) fn fetch_discovery_repo(
    repo_path: &Path,
    ssh_command: Option<&str>,
) -> Result<(), HostError> {
    git_output_with_ssh(
        repo_path,
        [
            "-c",
            "core.hooksPath=/dev/null",
            "fetch",
            "--prune",
            "origin",
        ],
        ssh_command,
    )
    .map_err(|err| HostError::FailedPrecondition(format!("git fetch origin failed: {err:#}")))?;
    Ok(())
}

pub fn repo_status_porcelain(repo_path: &Path) -> Result<String> {
    git_checked(
        repo_path,
        [
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
        ],
    )
}

/// Fast boolean dirty check for sidebar indicators. Uses `--untracked-files=normal`
/// so large untracked build directories are reported as a single `?? dir/` entry
/// instead of walking every file inside them.
pub fn repo_has_uncommitted_changes(repo_path: &Path) -> Result<bool> {
    let out = git_checked(
        repo_path,
        [
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "--untracked-files=normal",
        ],
    )?;
    Ok(!out.is_empty())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoDiffResult {
    pub base_oid: String,
    pub head_oid: String,
    pub unified_patch: String,
    pub lines_added: i32,
    pub lines_deleted: i32,
    pub dirty: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoDiffStat {
    pub head_oid: String,
    pub lines_added: i32,
    pub lines_deleted: i32,
    pub dirty: bool,
    pub has_diff: bool,
}

pub fn repo_diff_against_ref(repo_path: &Path, base_ref: &str) -> Result<String> {
    let temp_dir = tempfile::tempdir()?;
    let temp_index = temp_dir.path().join("diff.index");
    prepare_worktree_snapshot_index(repo_path, &temp_index)?;
    git_checked_with_index(
        repo_path,
        &temp_index,
        [
            "diff",
            "--no-ext-diff",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--cached",
            base_ref,
            "--",
        ],
    )
}

/// Computes a unified diff and line stats from `base_oid` to the current working tree
/// (including commits ahead of `base_oid`, staged edits, unstaged edits, and untracked files)
/// using a disposable `GIT_INDEX_FILE` without modifying `.git/index`. Also preserves staged
/// changes from the real index when opposing unstaged edits restored a file to `base_oid`.
pub fn compute_repo_diff_against_base(repo_path: &Path, base_oid: &str) -> Result<RepoDiffResult> {
    let head_oid = repo_head_oid(repo_path)?;
    let temp_dir = tempfile::tempdir()?;
    let temp_index = temp_dir.path().join("diff.index");
    prepare_worktree_snapshot_index(repo_path, &temp_index)?;
    let mut unified_patch = git_checked_with_index(
        repo_path,
        &temp_index,
        [
            "diff",
            "--no-ext-diff",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--cached",
            "--no-color",
            base_oid,
            "--",
        ],
    )?;
    let numstat = git_output_bytes_with_index(
        repo_path,
        &temp_index,
        ["diff", "--cached", "--numstat", "-z", base_oid, "--"],
    )?;
    let (mut lines_added, mut lines_deleted) = parse_numstat_z(&numstat);

    let missing_staged = missing_staged_paths_against(repo_path, &temp_index, base_oid)?;
    if !missing_staged.is_empty() {
        let (staged_patch, s_added, s_deleted) =
            diff_real_index_paths(repo_path, base_oid, &missing_staged)?;
        append_patch(&mut unified_patch, &staged_patch);
        lines_added = lines_added.saturating_add(s_added);
        lines_deleted = lines_deleted.saturating_add(s_deleted);
    }

    let dirty = !git_index_diff_quiet(repo_path, &temp_index, "HEAD")?
        || !git_real_index_diff_quiet(repo_path, "HEAD")?;
    Ok(RepoDiffResult {
        base_oid: base_oid.to_owned(),
        head_oid,
        unified_patch,
        lines_added,
        lines_deleted,
        dirty,
    })
}

/// Computes a unified diff and line stats of uncommitted working-tree changes (staged, unstaged,
/// and untracked files) relative to `HEAD` without modifying `.git/index`. Also preserves staged
/// changes from the real index when opposing unstaged edits restored a file to `HEAD`.
pub fn compute_repo_diff_uncommitted(repo_path: &Path) -> Result<RepoDiffResult> {
    let head_oid = repo_head_oid(repo_path)?;
    let temp_dir = tempfile::tempdir()?;
    let temp_index = temp_dir.path().join("diff.index");
    prepare_worktree_snapshot_index(repo_path, &temp_index)?;
    let mut unified_patch = git_checked_with_index(
        repo_path,
        &temp_index,
        [
            "diff",
            "--no-ext-diff",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--cached",
            "--no-color",
            "HEAD",
            "--",
        ],
    )?;
    let numstat = git_output_bytes_with_index(
        repo_path,
        &temp_index,
        ["diff", "--cached", "--numstat", "-z", "HEAD", "--"],
    )?;
    let (mut lines_added, mut lines_deleted) = parse_numstat_z(&numstat);

    let missing_staged = missing_staged_paths_against(repo_path, &temp_index, "HEAD")?;
    if !missing_staged.is_empty() {
        let (staged_patch, s_added, s_deleted) =
            diff_real_index_paths(repo_path, "HEAD", &missing_staged)?;
        append_patch(&mut unified_patch, &staged_patch);
        lines_added = lines_added.saturating_add(s_added);
        lines_deleted = lines_deleted.saturating_add(s_deleted);
    }

    let dirty = !unified_patch.is_empty() || !git_real_index_diff_quiet(repo_path, "HEAD")?;
    Ok(RepoDiffResult {
        base_oid: head_oid.clone(),
        head_oid,
        unified_patch,
        lines_added,
        lines_deleted,
        dirty,
    })
}

/// Computes line stats `(lines_added, lines_deleted)` between two immutable Git commits using
/// `--numstat -z` without allocating or formatting a full unified patch.
pub fn compute_repo_numstat_commits(
    repo_path: &Path,
    before_oid: &str,
    after_oid: &str,
) -> Result<(i32, i32)> {
    let numstat = git_output_bytes(
        repo_path,
        [
            "--no-optional-locks",
            "diff",
            "--numstat",
            "-z",
            before_oid,
            after_oid,
            "--",
        ],
    )?;
    Ok(parse_numstat_z(&numstat))
}

/// Computes a unified diff and line stats between two immutable Git commits (e.g., an attempt
/// checkpoint's `before_oid` and `after_oid`).
pub fn compute_repo_diff_commits(
    repo_path: &Path,
    before_oid: &str,
    after_oid: &str,
    committed_head_oid: Option<&str>,
) -> Result<RepoDiffResult> {
    let unified_patch = git_checked(
        repo_path,
        [
            "diff",
            "--no-ext-diff",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--no-color",
            before_oid,
            after_oid,
            "--",
        ],
    )?;
    let numstat = git_output_bytes(
        repo_path,
        ["diff", "--numstat", "-z", before_oid, after_oid, "--"],
    )?;
    let (lines_added, lines_deleted) = parse_numstat_z(&numstat);
    let dirty = committed_head_oid.is_some_and(|h| !h.is_empty() && h != after_oid);
    Ok(RepoDiffResult {
        base_oid: before_oid.to_owned(),
        head_oid: after_oid.to_owned(),
        unified_patch,
        lines_added,
        lines_deleted,
        dirty,
    })
}

/// Computes lightweight against-base diff stats (line counts, dirty flag, and whether any diff
/// exists) strictly read-only without copying `.git/index`, running `git add`, or writing loose
/// objects to `.git/objects`. Accounts for real-index staged changes even when opposing unstaged
/// edits restored the worktree to match `HEAD`/`base_oid`.
pub fn compute_repo_stat_against_base(repo_path: &Path, base_oid: &str) -> Result<RepoDiffStat> {
    let head_oid = repo_head_oid(repo_path)?;
    let numstat = git_output_bytes(
        repo_path,
        [
            "--no-optional-locks",
            "diff",
            "--numstat",
            "-z",
            base_oid,
            "--",
        ],
    )?;
    let (mut lines_added, mut lines_deleted, numstat_paths) = parse_numstat_z_with_paths(&numstat);
    let mut has_diff = !numstat.is_empty();

    let status_bytes = git_output_bytes(
        repo_path,
        [
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
        ],
    )?;
    let dirty = !status_bytes.is_empty();

    let mut missing_staged = Vec::new();
    let mut seen_missing = std::collections::HashSet::<Vec<u8>>::new();
    let mut push_missing = |raw: &[u8]| {
        if !raw.is_empty() && !numstat_paths.contains(raw) && seen_missing.insert(raw.to_vec()) {
            missing_staged.push(bytes_to_os_string(raw));
        }
    };

    let mut status_iter = status_bytes.split(|&b| b == 0);
    while let Some(entry) = status_iter.next() {
        if entry.len() < 4 || entry[2] != b' ' {
            continue;
        }
        let x = entry[0];
        let y = entry[1];
        let path = &entry[3..];
        let orig_path = if matches!(x, b'R' | b'C') || matches!(y, b'R' | b'C') {
            status_iter.next()
        } else {
            None
        };

        if x == b'?' && y == b'?' {
            has_diff = true;
            let full_path = repo_path.join(bytes_to_os_string(path));
            lines_added = lines_added.saturating_add(count_untracked_file_lines(&full_path));
        } else if !matches!(x, b' ' | b'?' | b'!' | b'U') && !matches!(y, b' ' | b'U') {
            push_missing(path);
            if x == b'R'
                && let Some(orig) = orig_path
            {
                push_missing(orig);
            }
        }
    }

    if !missing_staged.is_empty() {
        let (s_added, s_deleted) = numstat_real_index_paths(repo_path, base_oid, &missing_staged)?;
        lines_added = lines_added.saturating_add(s_added);
        lines_deleted = lines_deleted.saturating_add(s_deleted);
        has_diff = true;
    }

    if !has_diff {
        has_diff = !git_worktree_diff_quiet(repo_path, base_oid)?
            || (dirty && !git_real_index_diff_quiet(repo_path, base_oid)?);
    }

    Ok(RepoDiffStat {
        head_oid,
        lines_added,
        lines_deleted,
        dirty,
        has_diff,
    })
}

const UNTRACKED_BINARY_SNIFF_BYTES: usize = 8 * 1024;
const UNTRACKED_LINE_COUNT_CAP_BYTES: usize = 16 * 1024 * 1024;

fn count_untracked_file_lines(path: &Path) -> i32 {
    use std::io::Read as _;

    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if !meta.is_file() || meta.len() == 0 {
        return 0;
    }
    let Ok(mut file) = fs::File::open(path) else {
        return 0;
    };
    let mut buf = [0u8; UNTRACKED_BINARY_SNIFF_BYTES];
    let mut total_read: usize = 0;
    let mut newlines: i64 = 0;
    let mut last_byte: u8 = b'\n';

    while total_read < UNTRACKED_LINE_COUNT_CAP_BYTES {
        let remaining = UNTRACKED_LINE_COUNT_CAP_BYTES - total_read;
        let to_read = buf.len().min(remaining);
        let n = match file.read(&mut buf[..to_read]) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => return 0,
        };
        let chunk = &buf[..n];
        if total_read < UNTRACKED_BINARY_SNIFF_BYTES {
            let sniff_end = (UNTRACKED_BINARY_SNIFF_BYTES - total_read).min(n);
            if chunk[..sniff_end].contains(&0) {
                return 0;
            }
        }
        newlines = newlines.saturating_add(chunk.iter().filter(|&&b| b == b'\n').count() as i64);
        last_byte = chunk[n - 1];
        total_read += n;
    }

    if total_read == 0 {
        return 0;
    }
    if last_byte != b'\n' {
        newlines = newlines.saturating_add(1);
    }
    newlines.min(i32::MAX as i64) as i32
}

fn append_patch(dst: &mut String, extra: &str) {
    if extra.is_empty() {
        return;
    }
    if !dst.is_empty() && !dst.ends_with('\n') {
        dst.push('\n');
    }
    dst.push_str(extra);
}

/// Computes a pure working-tree diff from an arbitrary commit `base_oid` to `temp_index`
/// (matching `finalize_checkpoint_on_disk` semantics for unfinalized attempt checkpoints).
pub fn compute_repo_diff_worktree_against_oid(
    repo_path: &Path,
    base_oid: &str,
) -> Result<RepoDiffResult> {
    let head_oid = repo_head_oid(repo_path)?;
    let temp_dir = tempfile::tempdir()?;
    let temp_index = temp_dir.path().join("diff.index");
    prepare_worktree_snapshot_index(repo_path, &temp_index)?;
    let unified_patch = git_checked_with_index(
        repo_path,
        &temp_index,
        [
            "diff",
            "--no-ext-diff",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--cached",
            "--no-color",
            base_oid,
            "--",
        ],
    )?;
    let numstat = git_output_bytes_with_index(
        repo_path,
        &temp_index,
        ["diff", "--cached", "--numstat", "-z", base_oid, "--"],
    )?;
    let (lines_added, lines_deleted) = parse_numstat_z(&numstat);
    let dirty = !git_index_diff_quiet(repo_path, &temp_index, "HEAD")?;
    Ok(RepoDiffResult {
        base_oid: base_oid.to_owned(),
        head_oid,
        unified_patch,
        lines_added,
        lines_deleted,
        dirty,
    })
}

/// Finds paths staged in the repository's real `.git/index` relative to `HEAD` that do not
/// appear in `temp_index` relative to `target_ref` (which occurs when a user stages an edit or
/// rename and then reverts the working tree back to `HEAD`/`base_oid` without unstaging).
/// Uses `--name-status -z` on both indices so both endpoints of staged renames are preserved.
fn missing_staged_paths_against(
    repo_path: &Path,
    temp_index: &Path,
    target_ref: &str,
) -> Result<Vec<OsString>> {
    if git_real_index_diff_quiet(repo_path, "HEAD")? {
        return Ok(Vec::new());
    }
    let real_bytes = git_output_bytes(
        repo_path,
        ["diff", "--cached", "--name-status", "-z", "HEAD", "--"],
    )?;
    let temp_bytes = git_output_bytes_with_index(
        repo_path,
        temp_index,
        ["diff", "--cached", "--name-status", "-z", target_ref, "--"],
    )?;
    let temp_set = collect_name_status_z_paths(&temp_bytes);
    let mut seen = std::collections::HashSet::<Vec<u8>>::new();
    let mut missing = Vec::new();
    let mut push_path = |raw: &[u8]| {
        if raw.is_empty() || !seen.insert(raw.to_vec()) {
            return;
        }
        missing.push(bytes_to_os_string(raw));
    };

    let mut iter = real_bytes.split(|&b| b == 0);
    while let Some(status) = iter.next() {
        if status.is_empty() {
            continue;
        }
        match status[0] {
            b'R' => {
                let Some(old_path) = iter.next() else {
                    break;
                };
                let Some(new_path) = iter.next() else {
                    break;
                };
                if !temp_set.contains(old_path) {
                    push_path(old_path);
                }
                if !temp_set.contains(new_path) {
                    push_path(new_path);
                }
            }
            b'C' => {
                let Some(_old_path) = iter.next() else {
                    break;
                };
                let Some(new_path) = iter.next() else {
                    break;
                };
                if !temp_set.contains(new_path) {
                    push_path(new_path);
                }
            }
            _ => {
                let Some(path) = iter.next() else {
                    break;
                };
                if !temp_set.contains(path) {
                    push_path(path);
                }
            }
        }
    }
    Ok(missing)
}

fn collect_name_status_z_paths(stdout: &[u8]) -> std::collections::HashSet<&[u8]> {
    let mut out = std::collections::HashSet::new();
    let mut iter = stdout.split(|&b| b == 0);
    while let Some(status) = iter.next() {
        if status.is_empty() {
            continue;
        }
        match status[0] {
            b'R' | b'C' => {
                if let Some(old_path) = iter.next()
                    && !old_path.is_empty()
                {
                    out.insert(old_path);
                }
                if let Some(new_path) = iter.next()
                    && !new_path.is_empty()
                {
                    out.insert(new_path);
                }
            }
            _ => {
                if let Some(path) = iter.next()
                    && !path.is_empty()
                {
                    out.insert(path);
                }
            }
        }
    }
    out
}

fn bytes_to_os_string(raw: &[u8]) -> OsString {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        OsStr::from_bytes(raw).to_os_string()
    }
    #[cfg(not(unix))]
    {
        OsString::from(String::from_utf8_lossy(raw).into_owned())
    }
}

fn diff_real_index_paths(
    repo_path: &Path,
    target_ref: &str,
    paths: &[OsString],
) -> Result<(String, i32, i32)> {
    // Pass `--literal-pathspecs` so filenames containing globs (`*.txt`) or pathspec magic
    // (`:(...)`) never match sibling files and double-count their diffs.
    let mut patch_args: Vec<&OsStr> = vec![
        OsStr::new("--literal-pathspecs"),
        OsStr::new("diff"),
        OsStr::new("--no-ext-diff"),
        OsStr::new("--src-prefix=a/"),
        OsStr::new("--dst-prefix=b/"),
        OsStr::new("--cached"),
        OsStr::new("--no-color"),
        OsStr::new(target_ref),
        OsStr::new("--"),
    ];
    patch_args.extend(paths.iter().map(OsString::as_os_str));
    let patch = git_checked(repo_path, patch_args)?;
    let (added, deleted) = numstat_real_index_paths(repo_path, target_ref, paths)?;
    Ok((patch, added, deleted))
}

fn numstat_real_index_paths(
    repo_path: &Path,
    target_ref: &str,
    paths: &[OsString],
) -> Result<(i32, i32)> {
    let mut args: Vec<&OsStr> = vec![
        OsStr::new("--no-optional-locks"),
        OsStr::new("--literal-pathspecs"),
        OsStr::new("diff"),
        OsStr::new("--cached"),
        OsStr::new("--numstat"),
        OsStr::new("-z"),
        OsStr::new(target_ref),
        OsStr::new("--"),
    ];
    args.extend(paths.iter().map(OsString::as_os_str));
    let numstat = git_output_bytes(repo_path, args)?;
    Ok(parse_numstat_z(&numstat))
}

/// Returns `Ok(true)` if the working tree matches `target_ref` (no tracked differences),
/// `Ok(false)` if differences exist, and `Err` on actual Git failure.
fn git_worktree_diff_quiet(repo_path: &Path, target_ref: &str) -> Result<bool> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["--no-optional-locks", "diff", "--quiet", target_ref, "--"])
        .output()
        .with_context(|| format!("execute git diff --quiet in {}", repo_path.display()))?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => anyhow::bail!(
            "git diff --quiet {target_ref} failed in {}: {}",
            repo_path.display(),
            String::from_utf8_lossy(&output.stderr)
        ),
    }
}

/// Returns `Ok(true)` if the repository's real `.git/index` matches `target_ref` (no staged
/// differences), `Ok(false)` if staged differences exist, and `Err` on actual Git failure.
fn git_real_index_diff_quiet(repo_path: &Path, target_ref: &str) -> Result<bool> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .env("GIT_TERMINAL_PROMPT", "0")
        .args([
            "--no-optional-locks",
            "diff",
            "--cached",
            "--quiet",
            target_ref,
            "--",
        ])
        .output()
        .with_context(|| {
            format!(
                "execute git diff --cached --quiet in {}",
                repo_path.display()
            )
        })?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => anyhow::bail!(
            "git diff --cached --quiet {target_ref} failed in {}: {}",
            repo_path.display(),
            String::from_utf8_lossy(&output.stderr)
        ),
    }
}

fn parse_numstat_z(stdout: &[u8]) -> (i32, i32) {
    let (added, deleted, _) = parse_numstat_z_with_paths(stdout);
    (added, deleted)
}

fn parse_numstat_z_with_paths(stdout: &[u8]) -> (i32, i32, std::collections::HashSet<&[u8]>) {
    let mut added: i64 = 0;
    let mut deleted: i64 = 0;
    let mut paths = std::collections::HashSet::new();
    let mut iter = stdout.split(|&b| b == 0);
    while let Some(rec) = iter.next() {
        if rec.is_empty() {
            continue;
        }
        let mut tabs = rec
            .iter()
            .enumerate()
            .filter_map(|(idx, &b)| (b == b'\t').then_some(idx));
        let Some(t1) = tabs.next() else {
            continue;
        };
        let Some(t2) = tabs.next() else {
            continue;
        };
        if let Ok(a_str) = std::str::from_utf8(&rec[..t1])
            && let Ok(a) = a_str.parse::<i64>()
        {
            added = added.saturating_add(a);
        }
        if let Ok(d_str) = std::str::from_utf8(&rec[t1 + 1..t2])
            && let Ok(d) = d_str.parse::<i64>()
        {
            deleted = deleted.saturating_add(d);
        }
        // In `-z` mode, renames/copies emit `<added>\t<deleted>\t\0<old>\0<new>\0`.
        if t2 + 1 == rec.len() {
            if let Some(old_path) = iter.next()
                && !old_path.is_empty()
            {
                paths.insert(old_path);
            }
            if let Some(new_path) = iter.next()
                && !new_path.is_empty()
            {
                paths.insert(new_path);
            }
        } else {
            let path = &rec[t2 + 1..];
            if !path.is_empty() {
                paths.insert(path);
            }
        }
    }
    (
        added.min(i32::MAX as i64) as i32,
        deleted.min(i32::MAX as i64) as i32,
        paths,
    )
}

fn git_output_bytes<I, S>(repo_path: &Path, args: I) -> Result<Vec<u8>>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(args)
        .output()
        .with_context(|| format!("execute git in {}", repo_path.display()))?;
    ensure!(
        output.status.success(),
        "git failed in {}: {}",
        repo_path.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(output.stdout)
}

fn git_output_bytes_with_index<I, S>(
    repo_path: &Path,
    index_path: &Path,
    args: I,
) -> Result<Vec<u8>>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .env("GIT_INDEX_FILE", index_path)
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(args)
        .output()
        .with_context(|| format!("execute git with temp index in {}", repo_path.display()))?;
    ensure!(
        output.status.success(),
        "git failed in {}: {}",
        repo_path.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(output.stdout)
}

/// Returns `Ok(true)` if `temp_index` matches `target_ref` (no differences),
/// `Ok(false)` if differences exist, and `Err` on actual Git failure.
fn git_index_diff_quiet(repo_path: &Path, index_path: &Path, target_ref: &str) -> Result<bool> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .env("GIT_INDEX_FILE", index_path)
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["diff", "--cached", "--quiet", target_ref, "--"])
        .output()
        .with_context(|| format!("execute git diff --quiet in {}", repo_path.display()))?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => anyhow::bail!(
            "git diff --cached --quiet {target_ref} failed in {}: {}",
            repo_path.display(),
            String::from_utf8_lossy(&output.stderr)
        ),
    }
}

fn git_output<I, S>(repo_path: &Path, args: I) -> Result<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    git_output_with_ssh(repo_path, args, None)
}

fn git_output_with_ssh<I, S>(repo_path: &Path, args: I, ssh_command: Option<&str>) -> Result<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(repo_path).env("GIT_TERMINAL_PROMPT", "0");
    if let Some(ssh) = ssh_command.map(str::trim).filter(|s| !s.is_empty()) {
        cmd.env("GIT_SSH_COMMAND", ssh);
    }
    let output = cmd
        .args(args)
        .output()
        .with_context(|| format!("execute git in {}", repo_path.display()))?;
    ensure!(
        output.status.success(),
        "git failed in {}: {}",
        repo_path.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn git_checked<I, S>(repo_path: &Path, args: I) -> Result<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    git_output(repo_path, args)
}

/// Runs `git` explicitly bound to `git_dir` and `work_tree` (`--git-dir` + `--work-tree`),
/// overriding any `core.worktree` or ambient Git directory discovery so forced checkouts can
/// never touch a canonical checkout outside the destination directory.
fn git_checked_bound<I, S>(git_dir: &Path, work_tree: &Path, args: I) -> Result<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    let output = Command::new("git")
        .arg("--git-dir")
        .arg(git_dir)
        .arg("--work-tree")
        .arg(work_tree)
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(args)
        .output()
        .with_context(|| {
            format!(
                "execute bound git (git-dir={}, work-tree={})",
                git_dir.display(),
                work_tree.display()
            )
        })?;
    ensure!(
        output.status.success(),
        "bound git failed in {}: {}",
        work_tree.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn git_checked_with_index<I, S>(repo_path: &Path, index_path: &Path, args: I) -> Result<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .env("GIT_INDEX_FILE", index_path)
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(args)
        .output()
        .with_context(|| format!("execute git with temp index in {}", repo_path.display()))?;
    ensure!(
        output.status.success(),
        "git failed in {}: {}",
        repo_path.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn git_checked_with_index_stdin<I, S>(
    repo_path: &Path,
    index_path: &Path,
    args: I,
    stdin_bytes: &[u8],
) -> Result<()>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    use std::io::Write as _;
    use std::process::Stdio;

    let mut child = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .env("GIT_INDEX_FILE", index_path)
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("spawn git with temp index in {}", repo_path.display()))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(stdin_bytes)
            .with_context(|| format!("write stdin to git in {}", repo_path.display()))?;
    }
    let output = child
        .wait_with_output()
        .with_context(|| format!("wait for git with temp index in {}", repo_path.display()))?;
    ensure!(
        output.status.success(),
        "git failed in {}: {}",
        repo_path.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

fn git_commit_tree(repo_path: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .env("GIT_AUTHOR_NAME", "Devcroft Checkpoint")
        .env("GIT_AUTHOR_EMAIL", "checkpoint@devcroft.local")
        .env("GIT_COMMITTER_NAME", "Devcroft Checkpoint")
        .env("GIT_COMMITTER_EMAIL", "checkpoint@devcroft.local")
        .args(args)
        .output()
        .with_context(|| format!("execute git commit-tree in {}", repo_path.display()))?;
    ensure!(
        output.status.success(),
        "git commit-tree failed in {}: {}",
        repo_path.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn validate_repo_rel_path(rel_path: &str) -> Result<PathBuf> {
    // Do NOT trim: filenames with leading or trailing spaces are valid on POSIX filesystems.
    ensure!(!rel_path.is_empty(), "file_path is required");
    ensure!(
        !rel_path.contains('\0'),
        "file_path must not contain NUL bytes"
    );
    let path = Path::new(rel_path);
    ensure!(!path.is_absolute(), "file_path must be relative");
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::Normal(seg) => {
                ensure!(seg != ".git", "cannot modify .git internals");
                normalized.push(seg);
            }
            std::path::Component::CurDir => {}
            _ => anyhow::bail!("file_path '{rel_path}' contains disallowed path components"),
        }
    }
    ensure!(
        !normalized.as_os_str().is_empty(),
        "file_path must point to a file"
    );
    Ok(normalized)
}

fn ensure_parent_contained(repo_path: &Path, rel: &Path) -> Result<()> {
    let canonical_root = fs::canonicalize(repo_path)
        .with_context(|| format!("canonicalize repo root {}", repo_path.display()))?;
    let mut cur = repo_path.to_path_buf();
    if let Some(parent) = rel.parent() {
        for comp in parent.components() {
            cur.push(comp);
            if let Ok(meta) = fs::symlink_metadata(&cur) {
                ensure!(
                    !meta.file_type().is_symlink(),
                    "refusing to traverse symlink parent '{}'",
                    cur.display()
                );
                let canon = fs::canonicalize(&cur)
                    .with_context(|| format!("canonicalize parent {}", cur.display()))?;
                ensure!(
                    canon.starts_with(&canonical_root),
                    "path '{}' escapes repository root",
                    rel.display()
                );
            }
        }
    }
    Ok(())
}

fn git_head_object_type(repo_path: &Path, rel_path: &str) -> Option<String> {
    let out = Command::new("git")
        .arg("--literal-pathspecs")
        .arg("-C")
        .arg(repo_path)
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["cat-file", "-t", &format!("HEAD:{rel_path}")])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn run_git_apply_stdin(
    repo_path: &Path,
    args: &[&str],
    patch_bytes: &[u8],
) -> Result<std::process::Output> {
    use std::io::Write as _;
    use std::process::Stdio;

    let mut child = Command::new("git")
        .arg("--literal-pathspecs")
        .arg("-C")
        .arg(repo_path)
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("spawn git {:?} in {}", args, repo_path.display()))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(patch_bytes)
            .with_context(|| format!("write patch stdin to git in {}", repo_path.display()))?;
    }
    child
        .wait_with_output()
        .with_context(|| format!("wait for git {:?} in {}", args, repo_path.display()))
}

fn verify_patch_targets_only(
    repo_path: &Path,
    expected_rel_path: &str,
    patch_bytes: &[u8],
) -> Result<()> {
    let out = run_git_apply_stdin(repo_path, &["apply", "--numstat", "-z", "-"], patch_bytes)?;
    ensure!(
        out.status.success(),
        "invalid hunk patch: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut paths = Vec::new();
    let raw = &out.stdout;
    let mut i = 0usize;
    while i < raw.len() {
        let Some(tab1) = raw[i..].iter().position(|&b| b == b'\t') else {
            break;
        };
        let after1 = i + tab1 + 1;
        let Some(tab2) = raw[after1..].iter().position(|&b| b == b'\t') else {
            break;
        };
        let path_start = after1 + tab2 + 1;
        if path_start >= raw.len() {
            break;
        }
        if raw[path_start] == 0 {
            // Rename entry: `\0<old>\0<new>\0`
            let old_start = path_start + 1;
            let Some(old_end_rel) = raw[old_start..].iter().position(|&b| b == 0) else {
                break;
            };
            let new_start = old_start + old_end_rel + 1;
            let Some(new_end_rel) = raw[new_start..].iter().position(|&b| b == 0) else {
                break;
            };
            paths.push(
                String::from_utf8_lossy(&raw[old_start..old_start + old_end_rel]).into_owned(),
            );
            paths.push(
                String::from_utf8_lossy(&raw[new_start..new_start + new_end_rel]).into_owned(),
            );
            i = new_start + new_end_rel + 1;
        } else {
            let Some(nul_rel) = raw[path_start..].iter().position(|&b| b == 0) else {
                break;
            };
            paths
                .push(String::from_utf8_lossy(&raw[path_start..path_start + nul_rel]).into_owned());
            i = path_start + nul_rel + 1;
        }
    }
    ensure!(
        paths.len() == 1 && paths[0] == expected_rel_path,
        "hunk patch targets {:?}, expected only '{expected_rel_path}'",
        paths
    );
    Ok(())
}

fn parse_hunk_old_span(line: &str) -> Option<(usize, usize)> {
    let rest = line.strip_prefix("@@ -")?;
    let space = rest.find(' ')?;
    let old_part = &rest[..space];
    if let Some((start_s, count_s)) = old_part.split_once(',') {
        Some((start_s.parse().ok()?, count_s.parse().ok()?))
    } else {
        Some((old_part.parse().ok()?, 1))
    }
}

fn spans_overlap(a: (usize, usize), b: (usize, usize)) -> bool {
    let (a_start, a_count) = a;
    let (b_start, b_count) = b;
    let a_end = a_start + a_count.max(1);
    let b_end = b_start + b_count.max(1);
    a_start < b_end && b_start < a_end
}

fn build_overlapping_staged_u0_patch(
    repo_path: &Path,
    rel_str: &str,
    hunk_patch: &str,
) -> Result<Option<Vec<u8>>> {
    let target_spans: Vec<(usize, usize)> =
        hunk_patch.lines().filter_map(parse_hunk_old_span).collect();
    if target_spans.is_empty() {
        return Ok(None);
    }
    let diff_out = Command::new("git")
        .arg("--literal-pathspecs")
        .arg("-C")
        .arg(repo_path)
        .env("GIT_TERMINAL_PROMPT", "0")
        .args([
            "diff",
            "--cached",
            "--no-ext-diff",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--no-color",
            "-U0",
            "HEAD",
            "--",
            rel_str,
        ])
        .output()
        .with_context(|| format!("git diff --cached -U0 for {rel_str}"))?;
    if !diff_out.status.success() || diff_out.stdout.is_empty() {
        return Ok(None);
    }
    let text = String::from_utf8_lossy(&diff_out.stdout);
    let mut header_lines: Vec<&str> = Vec::new();
    let mut hunks: Vec<((usize, usize), Vec<&str>)> = Vec::new();
    let mut current: Option<((usize, usize), Vec<&str>)> = None;

    for line in text.lines() {
        if let Some(span) = parse_hunk_old_span(line) {
            if let Some(prev) = current.take() {
                hunks.push(prev);
            }
            current = Some((span, vec![line]));
        } else if let Some((_, ref mut lines)) = current {
            lines.push(line);
        } else {
            header_lines.push(line);
        }
    }
    if let Some(prev) = current {
        hunks.push(prev);
    }

    let mut matched_lines: Vec<&str> = Vec::new();
    for (span, lines) in hunks {
        if target_spans.iter().any(|&t| spans_overlap(t, span)) {
            matched_lines.extend(lines);
        }
    }
    if matched_lines.is_empty() {
        return Ok(None);
    }
    let mut out = String::new();
    for l in header_lines {
        out.push_str(l);
        out.push('\n');
    }
    for l in matched_lines {
        out.push_str(l);
        out.push('\n');
    }
    Ok(Some(out.into_bytes()))
}

pub fn discard_file_changes(
    repo_path: &Path,
    file_path: &str,
    old_path: Option<&str>,
) -> Result<()> {
    // Validate ALL paths, containment, and non-directory targets before any mutation.
    let rel = validate_repo_rel_path(file_path)?;
    let rel_str = rel.to_string_lossy().to_string();
    ensure_parent_contained(repo_path, &rel)?;

    let validated_old = if let Some(old) = old_path.filter(|s| !s.is_empty()) {
        let old_rel = validate_repo_rel_path(old)?;
        ensure_parent_contained(repo_path, &old_rel)?;
        let old_str = old_rel.to_string_lossy().to_string();
        if old_str != rel_str {
            let old_target = repo_path.join(&old_rel);
            if let Ok(meta) = fs::symlink_metadata(&old_target) {
                ensure!(
                    !meta.is_dir() || meta.file_type().is_symlink(),
                    "cannot discard directory target '{old_str}'"
                );
            }
            if git_head_object_type(repo_path, &old_str).as_deref() == Some("tree") {
                anyhow::bail!("cannot discard tracked directory target '{old_str}'");
            }
            Some(old_str)
        } else {
            None
        }
    } else {
        None
    };

    let target = repo_path.join(&rel);
    if let Ok(meta) = fs::symlink_metadata(&target) {
        ensure!(
            !meta.is_dir() || meta.file_type().is_symlink(),
            "cannot discard directory target '{rel_str}'"
        );
    }
    let head_type = git_head_object_type(repo_path, &rel_str);
    ensure!(
        head_type.as_deref() != Some("tree"),
        "cannot discard tracked directory target '{rel_str}'"
    );
    let in_head = head_type.is_some();

    if in_head {
        let output = Command::new("git")
            .arg("--literal-pathspecs")
            .arg("-C")
            .arg(repo_path)
            .env("GIT_TERMINAL_PROMPT", "0")
            .args(["checkout", "HEAD", "--", &rel_str])
            .output()
            .with_context(|| format!("git checkout HEAD -- {rel_str}"))?;
        ensure!(
            output.status.success(),
            "git checkout HEAD -- {rel_str} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    } else {
        // Untracked or newly staged file: unstage if needed and remove from worktree.
        let _ = Command::new("git")
            .arg("--literal-pathspecs")
            .arg("-C")
            .arg(repo_path)
            .env("GIT_TERMINAL_PROMPT", "0")
            .args([
                "rm",
                "--cached",
                "--force",
                "--ignore-unmatch",
                "--",
                &rel_str,
            ])
            .output();
        if fs::symlink_metadata(&target).is_ok() {
            fs::remove_file(&target)
                .with_context(|| format!("remove untracked file {}", target.display()))?;
        }
    }

    if let Some(old_str) = validated_old {
        if git_head_object_type(repo_path, &old_str).as_deref() == Some("blob") {
            let output = Command::new("git")
                .arg("--literal-pathspecs")
                .arg("-C")
                .arg(repo_path)
                .env("GIT_TERMINAL_PROMPT", "0")
                .args(["checkout", "HEAD", "--", &old_str])
                .output()
                .with_context(|| format!("git checkout HEAD -- {old_str}"))?;
            ensure!(
                output.status.success(),
                "git checkout HEAD -- {old_str} failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }

    Ok(())
}

pub fn discard_hunk_changes(repo_path: &Path, file_path: &str, hunk_patch: &str) -> Result<()> {
    let rel = validate_repo_rel_path(file_path)?;
    let rel_str = rel.to_string_lossy().to_string();
    ensure_parent_contained(repo_path, &rel)?;
    ensure!(!hunk_patch.trim().is_empty(), "hunk_patch is required");

    let target = repo_path.join(&rel);
    if let Ok(meta) = fs::symlink_metadata(&target) {
        ensure!(
            !meta.is_dir() || meta.file_type().is_symlink(),
            "cannot discard directory target '{rel_str}'"
        );
    }

    let mut patch_bytes = hunk_patch.as_bytes().to_vec();
    if !patch_bytes.ends_with(b"\n") {
        patch_bytes.push(b'\n');
    }

    // Bind the patch strictly to the validated target path before checking or applying.
    verify_patch_targets_only(repo_path, &rel_str, &patch_bytes)?;

    // Precheck both worktree and index applicability BEFORE mutating anything.
    let worktree_check = run_git_apply_stdin(
        repo_path,
        &["apply", "--check", "-R", "--whitespace=nowarn", "-"],
        &patch_bytes,
    )?;
    let index_check = run_git_apply_stdin(
        repo_path,
        &[
            "apply",
            "--check",
            "-R",
            "--cached",
            "--whitespace=nowarn",
            "-",
        ],
        &patch_bytes,
    )?;

    let worktree_ok = worktree_check.status.success();
    let index_ok = index_check.status.success();
    ensure!(
        worktree_ok || index_ok,
        "git apply --check -R failed in {}: {}",
        repo_path.display(),
        String::from_utf8_lossy(&worktree_check.stderr)
    );

    if !worktree_ok && index_ok {
        // Staged-only hunk (worktree already matches HEAD): reverse-apply to index only.
        let cached_out = run_git_apply_stdin(
            repo_path,
            &["apply", "-R", "--cached", "--whitespace=nowarn", "-"],
            &patch_bytes,
        )?;
        ensure!(
            cached_out.status.success(),
            "git apply -R --cached failed in {}: {}",
            repo_path.display(),
            String::from_utf8_lossy(&cached_out.stderr)
        );
        return Ok(());
    }

    // Worktree hunk applies cleanly. If the exact same hunk applies to the index, reverse
    // it there too; otherwise check for overlapping staged edits (`HEAD -> index` vs
    // `HEAD -> worktree`) and reverse only the overlapping `-U0` staged hunks.
    let overlapping_staged = if index_ok {
        None
    } else {
        build_overlapping_staged_u0_patch(repo_path, &rel_str, hunk_patch)?
    };
    if let Some(ref staged_patch) = overlapping_staged {
        let check = run_git_apply_stdin(
            repo_path,
            &[
                "apply",
                "--check",
                "-R",
                "--cached",
                "--unidiff-zero",
                "--whitespace=nowarn",
                "-",
            ],
            staged_patch,
        )?;
        ensure!(
            check.status.success(),
            "git apply --check -R --cached failed for overlapping staged hunk: {}",
            String::from_utf8_lossy(&check.stderr)
        );
    }

    if index_ok {
        let cached_out = run_git_apply_stdin(
            repo_path,
            &["apply", "-R", "--cached", "--whitespace=nowarn", "-"],
            &patch_bytes,
        )?;
        ensure!(
            cached_out.status.success(),
            "git apply -R --cached failed in {}: {}",
            repo_path.display(),
            String::from_utf8_lossy(&cached_out.stderr)
        );
    } else if let Some(ref staged_patch) = overlapping_staged {
        let cached_out = run_git_apply_stdin(
            repo_path,
            &[
                "apply",
                "-R",
                "--cached",
                "--unidiff-zero",
                "--whitespace=nowarn",
                "-",
            ],
            staged_patch,
        )?;
        ensure!(
            cached_out.status.success(),
            "git apply -R --cached failed for overlapping staged hunk: {}",
            String::from_utf8_lossy(&cached_out.stderr)
        );
    }

    let output = run_git_apply_stdin(
        repo_path,
        &["apply", "-R", "--whitespace=nowarn", "-"],
        &patch_bytes,
    )?;
    ensure!(
        output.status.success(),
        "git apply -R failed in {}: {}",
        repo_path.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{discard_file_changes, discard_hunk_changes, parse_numstat_z};

    #[test]
    fn parse_numstat_z_handles_normal_binary_and_renames() {
        let mut raw = Vec::new();
        raw.extend_from_slice(b"12\t3\tsrc/main.rs\0");
        raw.extend_from_slice(b"-\t-\tassets/logo.png\0");
        // Rename format under `-z`: `<added>\t<deleted>\t\0<old>\0<new>\0`
        raw.extend_from_slice(b"4\t1\t\0old name.rs\0new name.rs\0");
        // Path with a newline inside it (safe under `-z`)
        raw.extend_from_slice(b"7\t2\tweird\nfile.txt\0");
        assert_eq!(parse_numstat_z(&raw), (23, 6));
    }

    #[test]
    fn discard_file_and_hunk_changes_work_for_modified_and_untracked_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = dir.path();
        let run_git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(repo)
                .env("GIT_AUTHOR_NAME", "Test")
                .env("GIT_AUTHOR_EMAIL", "test@example.com")
                .env("GIT_COMMITTER_NAME", "Test")
                .env("GIT_COMMITTER_EMAIL", "test@example.com")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .args(args)
                .output()
                .expect("run git");
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };
        run_git(&["init", "-b", "main"]);
        let original = "line1\nline2\nline3\nline4\nline5\nline6\nline7\nline8\nline9\nline10\n";
        std::fs::write(repo.join("notes.txt"), original).unwrap();
        run_git(&["add", "notes.txt"]);
        run_git(&["commit", "-m", "initial"]);

        // Modify two separated lines so git produces two distinct hunks.
        let modified = "line1-changed\nline2\nline3\nline4\nline5\nline6\nline7\nline8\nline9\nline10-changed\n";
        std::fs::write(repo.join("notes.txt"), modified).unwrap();

        // Revert only the first hunk.
        let hunk1 = "\
diff --git a/notes.txt b/notes.txt
--- a/notes.txt
+++ b/notes.txt
@@ -1,4 +1,4 @@
-line1
+line1-changed
 line2
 line3
 line4
";
        discard_hunk_changes(repo, "notes.txt", hunk1).expect("discard hunk 1");
        let after_hunk1 = std::fs::read_to_string(repo.join("notes.txt")).unwrap();
        assert!(after_hunk1.starts_with("line1\n"));
        assert!(after_hunk1.ends_with("line10-changed\n"));

        // Revert entire modified file.
        discard_file_changes(repo, "notes.txt", None).expect("discard whole file");
        assert_eq!(
            std::fs::read_to_string(repo.join("notes.txt")).unwrap(),
            original
        );

        // Create and revert an untracked file.
        std::fs::write(repo.join("scratch.txt"), "temp\n").unwrap();
        discard_file_changes(repo, "scratch.txt", None).expect("discard untracked");
        assert!(!repo.join("scratch.txt").exists());
    }

    #[test]
    fn discard_preserves_whitespace_and_literal_paths_and_rejects_symlinks_and_dirs() {
        let dir = tempfile::tempdir().expect("tempdir");
        let outside = tempfile::tempdir().expect("outside");
        let repo = dir.path();
        let run_git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(repo)
                .env("GIT_AUTHOR_NAME", "Test")
                .env("GIT_AUTHOR_EMAIL", "test@example.com")
                .env("GIT_COMMITTER_NAME", "Test")
                .env("GIT_COMMITTER_EMAIL", "test@example.com")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .args(args)
                .output()
                .expect("run git");
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };
        run_git(&["init", "-b", "main"]);
        std::fs::write(repo.join("notes.txt"), "real\n").unwrap();
        std::fs::write(repo.join(" notes.txt"), "spaced\n").unwrap();
        std::fs::write(repo.join("a[1].txt"), "bracket\n").unwrap();
        run_git(&["add", "."]);
        run_git(&["commit", "-m", "init"]);

        // Modify both `notes.txt` and ` notes.txt`; discarding ` notes.txt` must not touch `notes.txt`.
        std::fs::write(repo.join("notes.txt"), "real-edited\n").unwrap();
        std::fs::write(repo.join(" notes.txt"), "spaced-edited\n").unwrap();
        discard_file_changes(repo, " notes.txt", None).expect("discard leading-space file");
        assert_eq!(
            std::fs::read_to_string(repo.join(" notes.txt")).unwrap(),
            "spaced\n"
        );
        assert_eq!(
            std::fs::read_to_string(repo.join("notes.txt")).unwrap(),
            "real-edited\n"
        );

        // Literal pathspec: `a[1].txt` must be discarded literally.
        std::fs::write(repo.join("a[1].txt"), "bracket-edited\n").unwrap();
        discard_file_changes(repo, "a[1].txt", None).expect("discard bracket file");
        assert_eq!(
            std::fs::read_to_string(repo.join("a[1].txt")).unwrap(),
            "bracket\n"
        );

        // Directory target must be rejected instead of recursively deleted.
        std::fs::create_dir(repo.join("untracked-dir")).unwrap();
        std::fs::write(repo.join("untracked-dir/keep.txt"), "keep\n").unwrap();
        assert!(discard_file_changes(repo, "untracked-dir", None).is_err());
        assert!(repo.join("untracked-dir/keep.txt").exists());

        // Symlink parent pointing outside repo must be rejected.
        std::fs::write(outside.path().join("victim.txt"), "safe\n").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.path(), repo.join("escape")).unwrap();
            assert!(discard_file_changes(repo, "escape/victim.txt", None).is_err());
            assert!(outside.path().join("victim.txt").exists());
        }

        // Invalid `old_path` must fail BEFORE mutating `file_path`.
        assert!(discard_file_changes(repo, "notes.txt", Some("../outside")).is_err());
        assert_eq!(
            std::fs::read_to_string(repo.join("notes.txt")).unwrap(),
            "real-edited\n"
        );
    }

    #[test]
    fn discard_handles_pure_rename_and_preserves_index_on_hunk_discard_and_failure() {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = dir.path();
        let run_git = |args: &[&str]| -> String {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(repo)
                .env("GIT_AUTHOR_NAME", "Test")
                .env("GIT_AUTHOR_EMAIL", "test@example.com")
                .env("GIT_COMMITTER_NAME", "Test")
                .env("GIT_COMMITTER_EMAIL", "test@example.com")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .args(args)
                .output()
                .expect("run git");
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        run_git(&["init", "-b", "main"]);
        let original = "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\n";
        std::fs::write(repo.join("old.txt"), original).unwrap();
        run_git(&["add", "old.txt"]);
        run_git(&["commit", "-m", "init"]);

        // Pure rename: `git mv old.txt new.txt`, then discard with old_path="old.txt".
        run_git(&["mv", "old.txt", "new.txt"]);
        discard_file_changes(repo, "new.txt", Some("old.txt")).expect("discard pure rename");
        assert!(repo.join("old.txt").exists());
        assert!(!repo.join("new.txt").exists());
        assert!(run_git(&["status", "--porcelain"]).trim().is_empty());

        // Mixed staged + unstaged hunks: stage hunk 1, leave hunk 2 unstaged.
        let stage1 = "l1-staged\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\n";
        std::fs::write(repo.join("old.txt"), stage1).unwrap();
        run_git(&["add", "old.txt"]);
        let both = "l1-staged\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10-unstaged\n";
        std::fs::write(repo.join("old.txt"), both).unwrap();

        // A stale/invalid hunk patch must fail WITHOUT unstaging hunk 1!
        let stale_patch = "\
diff --git a/old.txt b/old.txt
--- a/old.txt
+++ b/old.txt
@@ -1,3 +1,3 @@
-nonexistent
+bad
 l2
 l3
";
        assert!(discard_hunk_changes(repo, "old.txt", stale_patch).is_err());
        let cached_after_fail = run_git(&["diff", "--cached"]);
        assert!(
            cached_after_fail.contains("+l1-staged"),
            "staged hunk 1 must remain intact after failed hunk discard"
        );

        // Discarding unstaged hunk 2 must keep staged hunk 1 staged!
        let hunk2 = "\
diff --git a/old.txt b/old.txt
--- a/old.txt
+++ b/old.txt
@@ -7,4 +7,4 @@
 l7
 l8
 l9
-l10
+l10-unstaged
";
        discard_hunk_changes(repo, "old.txt", hunk2).expect("discard unstaged hunk 2");
        assert_eq!(
            std::fs::read_to_string(repo.join("old.txt")).unwrap(),
            stage1
        );
        assert!(
            run_git(&["diff", "--cached"]).contains("+l1-staged"),
            "staged hunk 1 must stay staged after reverting unstaged hunk 2"
        );

        // Discarding staged hunk 1 must clean both index and worktree!
        let hunk1 = "\
diff --git a/old.txt b/old.txt
--- a/old.txt
+++ b/old.txt
@@ -1,4 +1,4 @@
-l1
+l1-staged
 l2
 l3
 l4
";
        discard_hunk_changes(repo, "old.txt", hunk1).expect("discard staged hunk 1");
        assert!(run_git(&["status", "--porcelain"]).trim().is_empty());
    }

    #[test]
    fn discard_rejects_tracked_dir_mismatched_patch_and_handles_overlapping_and_staged_only_hunks()
    {
        let dir = tempfile::tempdir().expect("tempdir");
        let repo = dir.path();
        let run_git = |args: &[&str]| -> String {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(repo)
                .env("GIT_AUTHOR_NAME", "Test")
                .env("GIT_AUTHOR_EMAIL", "test@example.com")
                .env("GIT_COMMITTER_NAME", "Test")
                .env("GIT_COMMITTER_EMAIL", "test@example.com")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .args(args)
                .output()
                .expect("run git");
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        run_git(&["init", "-b", "main"]);
        std::fs::create_dir(repo.join("sub")).unwrap();
        std::fs::write(repo.join("sub/a.txt"), "hello\n").unwrap();
        let base = "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\n";
        std::fs::write(repo.join("doc.txt"), base).unwrap();
        std::fs::write(repo.join("other.txt"), "other\n").unwrap();
        run_git(&["add", "."]);
        run_git(&["commit", "-m", "init"]);

        // Tracked directory must be rejected even though `HEAD:sub` exists as a tree.
        std::fs::write(repo.join("sub/a.txt"), "modified\n").unwrap();
        assert!(discard_file_changes(repo, "sub", None).is_err());
        assert_eq!(
            std::fs::read_to_string(repo.join("sub/a.txt")).unwrap(),
            "modified\n"
        );

        // Hunk patch targeting `other.txt` must be rejected when `file_path` is `doc.txt`.
        std::fs::write(repo.join("other.txt"), "other-edited\n").unwrap();
        let wrong_target_patch = "\
diff --git a/other.txt b/other.txt
--- a/other.txt
+++ b/other.txt
@@ -1 +1 @@
-other
+other-edited
";
        assert!(discard_hunk_changes(repo, "doc.txt", wrong_target_patch).is_err());
        assert_eq!(
            std::fs::read_to_string(repo.join("other.txt")).unwrap(),
            "other-edited\n"
        );

        // Overlapping staged + unstaged edit on line 1 (`base` -> `staged` in index -> `worktree`
        // in working tree), while line 10 has an unrelated staged edit that MUST stay staged.
        let staged = "l1-staged\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10-staged\n";
        std::fs::write(repo.join("doc.txt"), staged).unwrap();
        run_git(&["add", "doc.txt"]);
        let worktree = "l1-worktree\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10-staged\n";
        std::fs::write(repo.join("doc.txt"), worktree).unwrap();

        let overlap_hunk = "\
diff --git a/doc.txt b/doc.txt
--- a/doc.txt
+++ b/doc.txt
@@ -1,4 +1,4 @@
-l1
+l1-worktree
 l2
 l3
 l4
";
        discard_hunk_changes(repo, "doc.txt", overlap_hunk)
            .expect("discard overlapping staged+unstaged hunk");
        let after_wt = std::fs::read_to_string(repo.join("doc.txt")).unwrap();
        assert!(after_wt.starts_with("l1\n"));
        assert!(after_wt.ends_with("l10-staged\n"));
        let cached_diff = run_git(&["diff", "--cached", "--", "doc.txt"]);
        assert!(
            !cached_diff.contains("l1-staged"),
            "overlapping staged line 1 must be reverted in index: {cached_diff}"
        );
        assert!(
            cached_diff.contains("+l10-staged"),
            "unrelated staged line 10 must remain staged: {cached_diff}"
        );

        // Staged-only hunk: restore worktree to `base` while line 10 remains staged, then
        // discard the staged-only hunk on line 10.
        std::fs::write(repo.join("doc.txt"), base).unwrap();
        let staged_only_hunk = "\
diff --git a/doc.txt b/doc.txt
--- a/doc.txt
+++ b/doc.txt
@@ -7,4 +7,4 @@
 l7
 l8
 l9
-l10
+l10-staged
";
        discard_hunk_changes(repo, "doc.txt", staged_only_hunk).expect("discard staged-only hunk");
        assert!(
            run_git(&["diff", "--cached", "--", "doc.txt"])
                .trim()
                .is_empty(),
            "staged-only hunk should be cleared from index"
        );
    }
}
