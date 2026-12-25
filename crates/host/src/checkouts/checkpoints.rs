use super::*;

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

pub(super) fn snapshot_worktree_tree_oid(repo_path: &Path) -> Result<String> {
    let temp_dir = tempfile::tempdir()?;
    let temp_index = temp_dir.path().join("checkpoint.index");
    prepare_worktree_snapshot_index(repo_path, &temp_index)?;
    let tree_oid = git_checked_with_index(repo_path, &temp_index, ["write-tree"])?;
    Ok(tree_oid.trim().to_owned())
}

pub(super) fn prepare_worktree_snapshot_index(repo_path: &Path, temp_index: &Path) -> Result<()> {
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

pub(super) fn clear_hidden_index_flags(repo_path: &Path, temp_index: &Path) -> Result<()> {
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

pub(super) fn git_path_exists_on_disk(repo_path: &Path, raw_path: &[u8]) -> bool {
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
