use super::*;

pub(super) fn check_ref_format(repo_path: &Path, full_ref: &str) -> bool {
    GitCmd::at(repo_path)
        .command()
        .args(["--no-optional-locks", "check-ref-format", full_ref])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

pub(super) fn verify_exact_branch_ref(repo_path: &Path, full_ref: &str) -> Option<String> {
    if !check_ref_format(repo_path, full_ref) {
        return None;
    }
    let exists = GitCmd::at(repo_path)
        .command()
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
    GitCmd::at(repo_path)
        .command()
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
    let output = GitCmd::at(repo_path)
        .with_operands(
            &["fetch", "--no-tags"],
            [source_repo_path.as_os_str(), OsStr::new(&refspec)],
        )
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
    let output = GitCmd::at(repo_path)
        .command()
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
    inspect_local_branches(repo_path).1
}

pub fn inspect_local_branches(repo_path: &Path) -> (Option<RepoBranchState>, Vec<String>, String) {
    let mut branches = Vec::new();
    let mut current = None;
    let mut upstream = String::new();
    if let Ok(out) = git_checked(
        repo_path,
        [
            "--no-optional-locks",
            "for-each-ref",
            "--format=%(HEAD)%09%(refname)%09%(upstream:short)",
            "refs/heads",
        ],
    ) {
        for line in out.lines() {
            let mut fields = line.split('\t');
            let head = fields.next();
            let Some(name) = fields.next().and_then(|r| r.strip_prefix("refs/heads/")) else {
                continue;
            };
            if head == Some("*") {
                current = Some(RepoBranchState::Branch(name.to_owned()));
                upstream = fields.next().unwrap_or_default().to_owned();
            }
            branches.push(name.to_owned());
        }
    }
    // An unborn branch has no ref yet and looks like detached HEAD in the listing.
    (
        current.or_else(|| inspect_repo_current_branch(repo_path).ok()),
        branches,
        upstream,
    )
}

/// Lists linked git worktrees attached to `repo_path` as `(path, branch_name)` pairs.
/// Returns immediately without spawning `git` when `.git/worktrees` does not exist or is empty.
pub fn list_linked_worktrees(repo_path: &Path) -> Vec<(PathBuf, Option<String>)> {
    let worktrees_dir = repo_path.join(".git").join("worktrees");
    let has_entries = fs::read_dir(&worktrees_dir)
        .ok()
        .and_then(|mut entries| entries.next())
        .is_some();
    if !has_entries {
        return Vec::new();
    }
    let Ok(out) = git_checked(
        repo_path,
        ["--no-optional-locks", "worktree", "list", "--porcelain"],
    ) else {
        return Vec::new();
    };
    let main_canonical = fs::canonicalize(repo_path).ok();
    let mut linked = Vec::new();
    let mut current_path: Option<PathBuf> = None;
    let mut current_branch: Option<String> = None;
    let mut skip = false;

    let flush = |linked: &mut Vec<(PathBuf, Option<String>)>,
                 path: &mut Option<PathBuf>,
                 branch: &mut Option<String>,
                 skip: &mut bool| {
        if let Some(p) = path.take() {
            let b = branch.take();
            if !*skip && p.is_dir() {
                let is_main = main_canonical
                    .as_ref()
                    .zip(fs::canonicalize(&p).ok())
                    .is_some_and(|(m, c)| *m == c);
                if !is_main {
                    linked.push((p, b));
                }
            }
        }
        *branch = None;
        *skip = false;
    };

    for line in out.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            flush(
                &mut linked,
                &mut current_path,
                &mut current_branch,
                &mut skip,
            );
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("worktree ") {
            flush(
                &mut linked,
                &mut current_path,
                &mut current_branch,
                &mut skip,
            );
            current_path = Some(PathBuf::from(rest.trim()));
        } else if let Some(rest) = trimmed.strip_prefix("branch ") {
            if let Some(name) = rest.trim().strip_prefix("refs/heads/") {
                if !name.is_empty() {
                    current_branch = Some(name.to_owned());
                }
            }
        } else if trimmed == "bare" || trimmed.starts_with("prunable") {
            skip = true;
        }
    }
    flush(
        &mut linked,
        &mut current_path,
        &mut current_branch,
        &mut skip,
    );
    linked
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
    git_output_with_ssh(repo_path, ["fetch", "--prune", "--", "origin"], ssh_command).map_err(
        |err| HostError::FailedPrecondition(format!("git fetch origin failed: {err:#}")),
    )?;
    Ok(())
}
