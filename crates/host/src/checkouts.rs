use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, bail, ensure};

use crate::db::WorkspaceDb;

/// Default checkout strategy locked in Milestone 1 (updated after empirical benchmark).
pub const DEFAULT_CHECKOUT_STRATEGY_ID: &str = "cow_clone";
const CHECKOUT_CREATION_MARKER: &str = ".devcroft-checkout-creation";

#[derive(Debug, Clone)]
pub struct CheckoutSpec {
    pub task_id: String,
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
}

#[derive(Debug, Clone)]
pub struct PrepareOutcome {
    pub ready: bool,
    pub reused_repos: Vec<String>,
    pub materialized_repos: Vec<String>,
    pub failed_repos: Vec<String>,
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
        git_checked(
            &spec.discovery_path,
            [
                "worktree",
                "add",
                "-B",
                &spec.branch_name,
                &spec.canonical_path.to_string_lossy(),
                &spec.base_oid,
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

#[derive(Debug, Default, Clone, Copy)]
pub struct CopyOnWriteCloneStrategy;

impl CheckoutStrategy for CopyOnWriteCloneStrategy {
    fn id(&self) -> &'static str {
        "cow_clone"
    }

    fn materialize(&self, spec: &CheckoutSpec) -> Result<()> {
        let parent = spec
            .canonical_path
            .parent()
            .context("checkout has no parent directory")?;
        fs::create_dir_all(parent)?;
        let staging = checkout_staging_directory(parent, &spec.workspace_repo_id)?;
        let staged_repo = staging.path().join("repo");
        let cloned_via_cow = try_cow_copy(&spec.discovery_path, &staged_repo);
        if !cloned_via_cow {
            if staged_repo.exists() {
                fs::remove_dir_all(&staged_repo)?;
            }
            let status = Command::new("git")
                .args(["clone", "--local", "--no-hardlinks", "--"])
                .arg(&spec.discovery_path)
                .arg(&staged_repo)
                .output()
                .context("run git local clone fallback")?;
            ensure!(
                status.status.success(),
                "git clone fallback failed: {}",
                String::from_utf8_lossy(&status.stderr)
            );
        }

        // Never leak uncommitted discovery-clone changes or foreign branches into the task checkout.
        ensure!(
            staged_repo.join(".git").is_dir(),
            "CoW clone {} must have a self-contained .git directory",
            spec.canonical_path.display()
        );
        git_checked(
            &staged_repo,
            ["checkout", "-B", &spec.branch_name, &spec.base_oid],
        )?;
        git_checked(&staged_repo, ["reset", "--hard", &spec.base_oid])?;
        git_checked(&staged_repo, ["clean", "-fdx"])?;
        // Publish only after Git has finished preparing this self-contained clone.
        ensure!(
            !checkout_path_exists(&spec.canonical_path)?,
            "An existing checkout occupies {}",
            spec.canonical_path.display()
        );
        fs::rename(staged_repo, &spec.canonical_path).context("publish task checkout")?;
        Ok(())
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
        _ => Box::new(CopyOnWriteCloneStrategy),
    }
}

fn try_cow_copy(src: &Path, dst: &Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        Command::new("cp")
            .arg("-cR")
            .arg(src)
            .arg(dst)
            .output()
            .is_ok_and(|out| out.status.success())
    }
    #[cfg(not(target_os = "macos"))]
    {
        Command::new("cp")
            .args(["--reflink=auto", "-R"])
            .arg(src)
            .arg(dst)
            .output()
            .is_ok_and(|out| out.status.success())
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

pub struct CheckoutManager<'a> {
    db: &'a WorkspaceDb,
}

impl<'a> CheckoutManager<'a> {
    pub fn new(db: &'a WorkspaceDb) -> Self {
        Self { db }
    }

    pub fn resolve_base_ref(
        &self,
        discovery_path: &Path,
        default_branch: &str,
        requested_base_ref: Option<&str>,
    ) -> Result<(String, String)> {
        // Offline-tolerant fetch: proceed cleanly with local refs if remote is unreachable.
        let _ = git_output(discovery_path, ["fetch", "--quiet", "origin"]);

        let mut candidates = Vec::new();
        if let Some(explicit) = requested_base_ref {
            candidates.push(explicit.to_owned());
        }
        candidates.push(format!("origin/{default_branch}"));
        candidates.push(default_branch.to_owned());
        candidates.push("HEAD".to_owned());

        for candidate in candidates {
            let target = format!("{candidate}^{{commit}}");
            if let Ok(oid) = git_checked(discovery_path, ["rev-parse", "--verify", &target]) {
                return Ok((candidate, oid.trim().to_owned()));
            }
        }
        bail!(
            "unable to resolve base commit for {}",
            discovery_path.display()
        )
    }

    pub fn prepare_task_checkouts(
        &self,
        task_id: &str,
        task_root: &Path,
        repos: &[RepoSelection],
        strategy: &dyn CheckoutStrategy,
        fail_on_repo: Option<&str>,
    ) -> Result<PrepareOutcome> {
        let repos_dir = task_root.join("repos");
        fs::create_dir_all(&repos_dir)?;
        let existing_rows = self.db.list_task_repos(task_id)?;

        let mut specs = Vec::with_capacity(repos.len());
        let mut failed_repos = Vec::new();
        for repo in repos {
            let existing = existing_rows
                .iter()
                .find(|row| row.workspace_repo_id == repo.workspace_repo_id);

            let canonical_path = repos_dir.join(&repo.repo_name);
            let canonical_rel_path = format!("tasks/{task_id}/repos/{}", repo.repo_name);
            let branch_name = existing
                .map(|row| row.branch_name.clone())
                .unwrap_or_else(|| format!("devcroft-next/{task_id}"));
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
                    self.db.upsert_task_repo(
                        task_id,
                        &repo.workspace_repo_id,
                        strategy.id(),
                        &canonical_rel_path,
                        &branch_name,
                        "",
                        "",
                        "failed",
                        Some(&error.to_string()),
                    )?;
                    failed_repos.push(repo.repo_name.clone());
                    continue;
                }
            };
            let spec = CheckoutSpec {
                task_id: task_id.to_owned(),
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
                self.db.upsert_task_repo(
                    task_id,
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
                        "The existing {} checkout differs from its recorded branch or base. Move it out of the task or restore its branch before retrying.",
                        spec.repo_name
                    );
                    return Ok(true);
                }
                ensure!(
                    fail_on_repo != Some(spec.repo_name.as_str()),
                    "injected checkout failure for {}",
                    spec.repo_name
                );
                strategy.materialize(&spec)?;
                Ok(false)
            };
            match prepare() {
                Ok(reused) => {
                    self.db.upsert_task_repo(
                        task_id,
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
                    self.db.upsert_task_repo(
                        task_id,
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

    pub fn add_repo_to_task(
        &self,
        task_id: &str,
        task_root: &Path,
        repo: RepoSelection,
        strategy: &dyn CheckoutStrategy,
    ) -> Result<PrepareOutcome> {
        let mut selected = Vec::new();
        for existing in self.db.list_task_repos(task_id)? {
            selected.push(RepoSelection {
                workspace_repo_id: existing.workspace_repo_id,
                repo_name: existing.repo_name,
                discovery_path: self.db.workspace_dir().join(&existing.discovery_rel_path),
                default_branch: existing.default_branch,
                requested_base_ref: Some(existing.base_ref),
            });
        }
        if !selected
            .iter()
            .any(|item| item.workspace_repo_id == repo.workspace_repo_id)
        {
            selected.push(repo);
        }
        self.prepare_task_checkouts(task_id, task_root, &selected, strategy, None)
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
        let temp_dir = tempfile::tempdir()?;
        let temp_index = temp_dir.path().join("checkpoint.index");

        if git_output(repo_path, ["rev-parse", "--verify", "HEAD"]).is_ok() {
            git_checked_with_index(repo_path, &temp_index, ["read-tree", "HEAD"])?;
        }
        git_checked_with_index(repo_path, &temp_index, ["add", "-A"])?;
        let tree_oid = git_checked_with_index(repo_path, &temp_index, ["write-tree"])?;
        let tree_oid = tree_oid.trim().to_owned();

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

pub fn repo_status_porcelain(repo_path: &Path) -> Result<String> {
    git_checked(
        repo_path,
        ["status", "--porcelain=v1", "--untracked-files=all"],
    )
}

pub fn repo_diff_against_ref(repo_path: &Path, base_ref: &str) -> Result<String> {
    let temp_dir = tempfile::tempdir()?;
    let temp_index = temp_dir.path().join("diff.index");
    if git_output(repo_path, ["rev-parse", "--verify", "HEAD"]).is_ok() {
        git_checked_with_index(repo_path, &temp_index, ["read-tree", "HEAD"])?;
    }
    git_checked_with_index(repo_path, &temp_index, ["add", "-A"])?;
    git_checked_with_index(repo_path, &temp_index, ["diff", "--cached", base_ref])
}

fn git_output<I, S>(repo_path: &Path, args: I) -> Result<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_path)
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

fn git_checked_with_index<I, S>(repo_path: &Path, index_path: &Path, args: I) -> Result<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .env("GIT_INDEX_FILE", index_path)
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
