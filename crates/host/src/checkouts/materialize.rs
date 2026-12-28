use super::*;

pub(crate) fn clone_clean_git_dir(
    discovery_path: &Path,
    staged_repo: &Path,
    allow_reflink: bool,
) -> Result<()> {
    let src_git = discovery_path.join(".git");
    ensure!(
        fs::symlink_metadata(&src_git).is_ok_and(|m| m.is_dir()),
        "discovery repository {} must contain a self-contained .git directory",
        discovery_path.display()
    );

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
        staged_repo.display()
    );

    Ok(())
}

pub(super) fn materialize_clean_git_clone(spec: &CheckoutSpec, allow_reflink: bool) -> Result<()> {
    let parent = spec
        .canonical_path
        .parent()
        .context("checkout has no parent directory")?;
    fs::create_dir_all(parent)?;
    let staging = checkout_staging_directory(parent, &spec.workspace_repo_id)?;
    let staged_repo = staging.path().join("repo");
    fs::create_dir(&staged_repo)?;
    clone_clean_git_dir(&spec.discovery_path, &staged_repo, allow_reflink)?;
    let dst_git = staged_repo.join(".git");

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

pub(super) fn try_reflink_copy_git_dir(src_git: &Path, dst_git: &Path) -> bool {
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

pub(super) fn copy_git_tree(src_root: &Path, dst_root: &Path, rel: &Path) -> Result<()> {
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

pub(super) fn should_skip_git_entry(rel: &Path, name: &str) -> bool {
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

pub(super) fn is_immutable_git_object(rel: &Path) -> bool {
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

pub(super) fn sanitize_cloned_git_dir(dst_git: &Path) -> Result<()> {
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
pub(super) fn sanitize_cloned_git_config(config_path: &Path) -> Result<()> {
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

pub(super) fn git_config_set_bool(config_path: &Path, key: &str, value: bool) -> Result<()> {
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

pub(crate) fn git_config_unset_all_if_present(config_path: &Path, key: &str) -> Result<()> {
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

pub(super) fn strip_lock_files(dir: &Path) -> Result<()> {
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

pub(super) fn checkout_staging_directory(
    parent: &Path,
    repository_id: &str,
) -> Result<tempfile::TempDir> {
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

pub(super) fn checkout_path_exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("inspect {}", path.display())),
    }
}

pub(super) fn validate_checkout_git_state(spec: &CheckoutSpec) -> Result<bool> {
    if !fs::symlink_metadata(&spec.canonical_path).is_ok_and(|metadata| metadata.is_dir()) {
        return Ok(false);
    }
    let git_entry = spec.canonical_path.join(".git");
    let Ok(metadata) = fs::symlink_metadata(&git_entry) else {
        return Ok(false);
    };
    if !metadata.is_dir() {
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
