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
        allow_reflink: bool,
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
                        DEFAULT_CHECKOUT_STRATEGY_ID,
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
                    DEFAULT_CHECKOUT_STRATEGY_ID,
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
                        validate_checkout_git_state(&spec)?,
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
                materialize_clean_git_clone(&spec, allow_reflink)?;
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
                        DEFAULT_CHECKOUT_STRATEGY_ID,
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
                        DEFAULT_CHECKOUT_STRATEGY_ID,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoRefState {
    pub ref_name: String,
    pub head_oid: String,
    pub detached: bool,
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

const UNTRACKED_BINARY_SNIFF_BYTES: usize = 8 * 1024;
const UNTRACKED_LINE_COUNT_CAP_BYTES: usize = 16 * 1024 * 1024;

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

pub(crate) fn git_output<I, S>(repo_path: &Path, args: I) -> Result<String>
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

#[cfg(test)]
mod tests {
    use super::{diff::parse_numstat_z, discard_file_changes, discard_hunk_changes};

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

mod materialize;
pub use materialize::clone_git_dir_hardlink;
use materialize::{
    checkout_path_exists, materialize_clean_git_clone, sanitize_cloned_git_dir,
    try_reflink_copy_git_dir, validate_checkout_git_state,
};
pub(crate) use materialize::{clone_clean_git_dir, git_config_unset_all_if_present};
mod checkpoints;
pub use checkpoints::{
    capture_baseline_checkpoint, delete_checkpoint_ref, finalize_checkpoint_on_disk,
};
use checkpoints::{prepare_worktree_snapshot_index, snapshot_worktree_tree_oid};
mod reviews;
pub use reviews::{
    delete_review_ref, materialize_review_snapshot, pin_idle_repo_for_review,
    reconcile_orphaned_review_snapshots_in_workspace, remove_review_snapshot_dir,
};
mod branches;
pub(crate) use branches::fetch_discovery_repo;
pub use branches::{
    fetch_branch_ref_from_local_repo, inspect_repo_current_branch, inspect_repo_head,
    list_linked_worktrees, list_local_branches, repo_current_branch, repo_has_commit_object,
    resolve_base_branch_ref, resolve_effective_base_oid, resolve_effective_base_oid_for_target,
};
mod diff;
pub use diff::{
    compute_repo_diff_against_base, compute_repo_diff_commits, compute_repo_diff_uncommitted,
    compute_repo_diff_worktree_against_oid, compute_repo_numstat_commits,
    compute_repo_stat_against_base, repo_diff_against_ref,
};
mod discard;
pub use discard::{discard_file_changes, discard_hunk_changes};
