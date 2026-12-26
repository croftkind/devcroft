use super::*;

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

pub(super) fn validate_single_repo_segment(name: &str) -> Result<()> {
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

pub(super) fn validate_review_snapshot_rel_path(rel_path: &str) -> Result<()> {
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
