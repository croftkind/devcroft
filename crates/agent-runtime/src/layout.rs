use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};

use crate::{NativeSessionRecord, ProviderDriver, SandboxMode, canonical_or_normalized};

/// Computed effective working directory, sandbox policy, and repo-scope metadata for a task turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskExecutionLayout {
    pub cwd: PathBuf,
    pub task_repos_root: PathBuf,
    pub sandbox: SandboxMode,
    pub locked_repos: Vec<String>,
    pub read_only_sibling_repos: Vec<String>,
    pub is_subset_lock: bool,
}

impl TaskExecutionLayout {
    /// Resolves the effective `cwd` and `SandboxMode` for a task conversation (`task_main` or
    /// `task_child`) according to the threading & Seatbelt enforcement contract:
    ///
    /// - `locked_repos = []` -> `ReadOnly` at `<task-root>/repos`.
    /// - `locked_repos` is a strict subset of task repos on Codex -> `WorkspaceWrite` with
    ///   `cwd = <task-root>/repos/<first-locked-repo>`, remaining locked repos + scratch temp dir
    ///   in `writable_roots`, and `task_repos_root = <task-root>/repos` exposed via
    ///   `DEVCROFT_TASK_ROOT` so Seatbelt permits sibling reads while blocking writes outside the
    ///   locked repos.
    /// - `locked_repos` covers all task repos -> `WorkspaceWrite` at `<task-root>/repos` + scratch
    ///   temp dir.
    pub fn resolve(
        provider: ProviderDriver,
        task_repos_root: &Path,
        all_repo_names: &[String],
        locked_repo_names: &[String],
        scratch_temp_dir: Option<&Path>,
        network_access: bool,
    ) -> Result<Self> {
        let canonical_root = canonical_or_normalized(task_repos_root);
        let mut all_valid = Vec::with_capacity(all_repo_names.len());
        let mut all_set = HashSet::with_capacity(all_repo_names.len());
        for repo in all_repo_names {
            validate_repo_segment(repo)?;
            if all_set.insert(repo.clone()) {
                all_valid.push(repo.clone());
            }
        }

        let mut locked = Vec::with_capacity(locked_repo_names.len());
        let mut locked_set = HashSet::with_capacity(locked_repo_names.len());
        for repo in locked_repo_names {
            validate_repo_segment(repo)?;
            ensure!(
                all_set.contains(repo),
                "locked repo '{repo}' is not in the task repository set"
            );
            if locked_set.insert(repo.clone()) {
                locked.push(repo.clone());
            }
        }

        let read_only_siblings: Vec<String> = all_valid
            .iter()
            .filter(|r| !locked_set.contains(*r))
            .cloned()
            .collect();

        if locked.is_empty() {
            return Ok(Self {
                cwd: canonical_root.clone(),
                task_repos_root: canonical_root,
                sandbox: SandboxMode::ReadOnly { network_access },
                locked_repos: locked,
                read_only_sibling_repos: read_only_siblings,
                is_subset_lock: false,
            });
        }

        let is_subset_lock = locked.len() < all_valid.len();
        let canonical_scratch = scratch_temp_dir.map(canonical_or_normalized);

        let root_meta = fs::symlink_metadata(&canonical_root).with_context(|| {
            format!(
                "inspect task repositories root {}",
                canonical_root.display()
            )
        })?;
        ensure!(
            !root_meta.file_type().is_symlink() && root_meta.is_dir(),
            "task repositories root {} must be a real directory",
            canonical_root.display()
        );

        let mut validated_locked_dirs = Vec::with_capacity(locked.len());
        for repo in &locked {
            validated_locked_dirs.push(resolve_validated_repo_dir(&canonical_root, repo)?);
        }

        if is_subset_lock && provider == ProviderDriver::Codex {
            let first_repo_dir = validated_locked_dirs[0].clone();
            let mut writable_roots = Vec::with_capacity(validated_locked_dirs.len() + 1);
            for repo_dir in validated_locked_dirs {
                if !writable_roots.contains(&repo_dir) {
                    writable_roots.push(repo_dir);
                }
            }
            if let Some(scratch) = canonical_scratch
                && !writable_roots.contains(&scratch)
            {
                writable_roots.push(scratch);
            }
            return Ok(Self {
                cwd: first_repo_dir,
                task_repos_root: canonical_root,
                sandbox: SandboxMode::WorkspaceWrite {
                    writable_roots,
                    network_access,
                },
                locked_repos: locked,
                read_only_sibling_repos: read_only_siblings,
                is_subset_lock: true,
            });
        }

        // Full-task lock (all repos locked) OR non-Codex providers that keep cwd at task root
        // and enforce exact per-repo write locks in tool-permission callbacks.
        let mut writable_roots = if is_subset_lock {
            validated_locked_dirs
        } else {
            vec![canonical_root.clone()]
        };
        if let Some(scratch) = canonical_scratch
            && !writable_roots.contains(&scratch)
        {
            writable_roots.push(scratch);
        }

        Ok(Self {
            cwd: canonical_root.clone(),
            task_repos_root: canonical_root,
            sandbox: SandboxMode::WorkspaceWrite {
                writable_roots,
                network_access,
            },
            locked_repos: locked,
            read_only_sibling_repos: read_only_siblings,
            is_subset_lock,
        })
    }
}

/// Validates that `<canonical_root>/<repo_name>` is an existing, non-symlink direct child
/// directory of `canonical_root` before granting write authority.
fn resolve_validated_repo_dir(canonical_root: &Path, repo_name: &str) -> Result<PathBuf> {
    let candidate = canonical_root.join(repo_name);
    let meta = fs::symlink_metadata(&candidate).with_context(|| {
        format!(
            "locked repository '{}' missing at {}",
            repo_name,
            candidate.display()
        )
    })?;
    ensure!(
        !meta.file_type().is_symlink(),
        "locked repository '{}' at {} must not be a symlink",
        repo_name,
        candidate.display()
    );
    ensure!(
        meta.is_dir(),
        "locked repository '{}' at {} is not a directory",
        repo_name,
        candidate.display()
    );
    let canonical = candidate
        .canonicalize()
        .with_context(|| format!("canonicalize locked repository {}", candidate.display()))?;
    ensure!(
        canonical == candidate && canonical.parent() == Some(canonical_root),
        "locked repository '{}' resolved outside task repositories root ({} -> {})",
        repo_name,
        candidate.display(),
        canonical.display()
    );
    Ok(canonical)
}

/// Selects the latest matching `native_sessions` record for `(conversation_id, provider_instance_id, cwd)`.
///
/// Compares canonicalized paths so macOS `/var` vs `/private/var` or `/tmp` vs `/private/tmp`
/// aliases match accurately, while a genuine `cwd` change (such as root -> subset repo) returns
/// `None` so the runtime starts a fresh native session seeded with bounded conversation context.
pub fn match_native_session<'a>(
    candidates: &'a [NativeSessionRecord],
    conversation_id: &str,
    provider_instance_id: &str,
    target_cwd: &Path,
) -> Option<&'a NativeSessionRecord> {
    let target_canonical = canonical_or_normalized(target_cwd);
    candidates.iter().rev().find(|session| {
        session.conversation_id == conversation_id
            && session.provider_instance_id == provider_instance_id
            && !session.native_ref.trim().is_empty()
            && canonical_or_normalized(&session.cwd) == target_canonical
    })
}

fn validate_repo_segment(name: &str) -> Result<()> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed != name {
        bail!("invalid repository name '{name}'");
    }
    let mut components = Path::new(name).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(_)), None) => Ok(()),
        _ => bail!("repository name '{name}' must be a single path segment"),
    }
}
