use super::*;

pub(crate) fn pr_checkout_dir(workspace_dir: &Path, repo_name: &str, pr_number: i64) -> PathBuf {
    workspace_dir
        .join("pr-checkouts")
        .join(repo_name)
        .join(pr_number.to_string())
}

pub(crate) fn ensure_empty_pr_checkout_dir(
    workspace_dir: &Path,
    repo_name: &str,
    pr_number: i64,
) -> Result<PathBuf, HostError> {
    let dir = pr_checkout_dir(workspace_dir, repo_name, pr_number);
    if !dir.exists() {
        fs::create_dir_all(&dir).map_err(|err| {
            HostError::Internal(anyhow::anyhow!(
                "create PR checkout directory {}: {err}",
                dir.display()
            ))
        })?;
    }
    Ok(dir)
}

pub(super) fn prune_pr_checkout(workspace_dir: &Path, repo_name: &str, pr_number: i64) {
    let dir = pr_checkout_dir(workspace_dir, repo_name, pr_number);
    if fs::symlink_metadata(&dir).is_ok() {
        let _ = fs::remove_dir_all(&dir);
    }
}

pub(super) fn materialize_pr_checkout_blocking(
    checkout_dir: &Path,
    discovery_dir: &Path,
    clone_url: &str,
    pr_number: i64,
    head_oid: &str,
    git_identity: &ProfileGitIdentity,
) -> Result<bool, HostError> {
    fs::create_dir_all(checkout_dir).map_err(|err| {
        HostError::Internal(anyhow::anyhow!(
            "create PR checkout dir {}: {err}",
            checkout_dir.display()
        ))
    })?;

    let ssh_command = git_identity.ssh_command();
    let git_dir = checkout_dir.join(".git");
    if git_dir.exists() {
        if let Ok(out) = StdCommand::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(checkout_dir)
            .output()
            && out.status.success()
            && String::from_utf8_lossy(&out.stdout).trim() == head_oid
        {
            git_identity.apply_to_repo(checkout_dir)?;
            return Ok(true);
        }
    } else {
        run_git(checkout_dir, &["init", "-q"], None)?;
        if discovery_dir.join(".git").exists() {
            let objects = discovery_dir.join(".git/objects");
            if objects.is_dir() {
                let alternates = checkout_dir.join(".git/objects/info/alternates");
                if let Some(parent) = alternates.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                let _ = fs::write(&alternates, format!("{}\n", objects.display()));
            }
        }
        run_git(checkout_dir, &["remote", "add", "origin", clone_url], None)?;
    }

    let refspec = format!("+refs/pull/{pr_number}/head:refs/remotes/origin/pr-{pr_number}");
    // Try fetching from origin first; if the test uses a local discovery clone that already has
    // the commit object (e.g. fake GitHub URL), fall back to checking out directly when present.
    let fetch_res = run_git(
        checkout_dir,
        &["fetch", "--no-tags", "origin", &refspec],
        ssh_command,
    );
    if let Err(fetch_err) = fetch_res {
        let has_obj = StdCommand::new("git")
            .args(["cat-file", "-e", &format!("{head_oid}^{{commit}}")])
            .current_dir(checkout_dir)
            .status()
            .is_ok_and(|s| s.success());
        if !has_obj {
            return Err(fetch_err);
        }
    }
    run_git(
        checkout_dir,
        &["checkout", "--detach", "--force", head_oid],
        None,
    )?;
    git_identity.apply_to_repo(checkout_dir)?;
    Ok(false)
}

pub(super) fn run_git(
    cwd: &Path,
    args: &[&str],
    ssh_command: Option<&str>,
) -> Result<(), HostError> {
    let mut cmd = StdCommand::new("git");
    cmd.args(args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0");
    if let Some(ssh) = ssh_command.map(str::trim).filter(|s| !s.is_empty()) {
        cmd.env("GIT_SSH_COMMAND", ssh);
    }
    let out = cmd
        .output()
        .map_err(|err| HostError::Internal(anyhow::anyhow!("run git {:?}: {err}", args)))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(HostError::FailedPrecondition(format!(
            "git {} failed: {}",
            args.join(" "),
            stderr.trim()
        )));
    }
    Ok(())
}

impl PullRequestManager {
    pub async fn materialize_checkout(
        &self,
        req: MaterializePrCheckoutRequest,
    ) -> Result<MaterializePrCheckoutResponse, HostError> {
        let db = self.registry.open(&req.workspace_id)?;
        let id = require_text(&req.pull_request_id, "pull_request_id is required")?;
        let pr = db
            .with_conn(|conn| find_pr_by_id(conn, db.workspace_id(), id))?
            .ok_or_else(|| HostError::NotFound(format!("Pull request '{id}' not found")))?;
        let _guard = self
            .lock(db.workspace_id(), &pr.workspace_repo_id, pr.pr_number)
            .await;

        let (repo_name, discovery_rel_path, clone_url): (String, String, String) =
            db.with_conn(|conn| {
                conn.query_row(
                    "SELECT repo_name, discovery_rel_path, clone_url
                     FROM workspace_repos
                     WHERE workspace_repo_id = ?1 AND removed_at_ms IS NULL",
                    [&pr.workspace_repo_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?
                .ok_or_else(|| {
                    HostError::FailedPrecondition(
                        "The repository is no longer registered in this workspace".into(),
                    )
                })
            })?;

        let git_identity = ProfileGitIdentity::from_profile(&self.workspace_profile(&db)?);
        let checkout_dir = pr_checkout_dir(db.workspace_dir(), &repo_name, pr.pr_number);
        let discovery_dir = db.workspace_dir().join(&discovery_rel_path);
        let head_oid = pr.head_oid.clone();
        let pr_number = pr.pr_number;

        let already_materialized = tokio::task::spawn_blocking(move || {
            materialize_pr_checkout_blocking(
                &checkout_dir,
                &discovery_dir,
                &clone_url,
                pr_number,
                &head_oid,
                &git_identity,
            )
        })
        .await
        .map_err(|err| {
            HostError::Internal(anyhow::anyhow!("materialize PR checkout join: {err}"))
        })??;

        let checkout_path = pr_checkout_dir(db.workspace_dir(), &repo_name, pr.pr_number)
            .to_string_lossy()
            .into_owned();
        Ok(MaterializePrCheckoutResponse {
            checkout_path,
            head_oid: pr.head_oid,
            already_materialized,
        })
    }

    /// Prunes orphaned `<workspace>/pr-checkouts/<repo>/<pr-number>/` directories on startup for
    /// closed/merged/missing PRs or removed repos.
    pub fn reconcile_orphaned_pr_checkouts_on_startup(&self) -> Result<usize, HostError> {
        let scan = self.registry.list()?;
        let mut removed = 0usize;
        for ws_db in scan {
            let root = ws_db.workspace_dir().join("pr-checkouts");
            if !root.is_dir() {
                continue;
            }
            let open_keys: HashSet<(String, i64)> = ws_db
                .with_conn(|conn| {
                    let mut stmt = conn.prepare(
                        "SELECT wr.repo_name, pr.pr_number
                         FROM pull_requests pr
                         JOIN workspace_repos wr ON wr.workspace_repo_id = pr.workspace_repo_id
                         WHERE pr.state = 'open' AND wr.removed_at_ms IS NULL",
                    )?;
                    let rows = stmt
                        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
                        .collect::<Result<HashSet<_>, _>>()?;
                    Ok(rows)
                })
                .unwrap_or_default();

            let Ok(repo_entries) = fs::read_dir(&root) else {
                continue;
            };
            for repo_entry in repo_entries.flatten() {
                let repo_path = repo_entry.path();
                if !repo_path.is_dir() {
                    continue;
                }
                let repo_name = repo_entry.file_name().to_string_lossy().into_owned();
                let Ok(pr_entries) = fs::read_dir(&repo_path) else {
                    continue;
                };
                for pr_entry in pr_entries.flatten() {
                    let pr_path = pr_entry.path();
                    let pr_num = pr_entry
                        .file_name()
                        .to_string_lossy()
                        .parse::<i64>()
                        .unwrap_or(-1);
                    if !open_keys.contains(&(repo_name.clone(), pr_num)) {
                        if fs::remove_dir_all(&pr_path).is_ok() {
                            removed += 1;
                        }
                    }
                }
            }
        }
        Ok(removed)
    }
}
