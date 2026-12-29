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
    if !matches!(head_oid.len(), 40 | 64) || !head_oid.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(HostError::InvalidArgument(
            "Expected a full PR head commit ID".into(),
        ));
    }
    fs::create_dir_all(checkout_dir).map_err(|err| {
        HostError::Internal(anyhow::anyhow!(
            "create PR checkout dir {}: {err}",
            checkout_dir.display()
        ))
    })?;

    let ssh_command = git_identity.ssh_command();
    let git_dir = checkout_dir.join(".git");
    if git_dir.exists() {
        if let Ok(out) = GitCmd::at(checkout_dir)
            .command()
            .args(["rev-parse", "HEAD"])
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
        run_git(
            checkout_dir,
            &["remote", "add", "--", "origin", clone_url],
            None,
        )?;
    }

    let refspec = format!("+refs/pull/{pr_number}/head:refs/remotes/origin/pr-{pr_number}");
    // Try fetching from origin first; if the test uses a local discovery clone that already has
    // the commit object (e.g. fake GitHub URL), fall back to checking out directly when present.
    let fetch_res = run_git(
        checkout_dir,
        &["fetch", "--no-tags", "--", "origin", &refspec],
        ssh_command,
    );
    if let Err(fetch_err) = fetch_res {
        let has_obj = GitCmd::at(checkout_dir)
            .command()
            .args(["cat-file", "-e", &format!("{head_oid}^{{commit}}")])
            .status()
            .is_ok_and(|s| s.success());
        if !has_obj {
            return Err(fetch_err);
        }
    }
    run_git(
        checkout_dir,
        &["checkout", "--detach", "--force", head_oid, "--"],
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
    let out = GitCmd::at(cwd)
        .ssh(ssh_command)
        .command()
        .args(args)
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
    /// closed/merged/missing PRs, removed repos, or stale unwatched PRs exceeding the workspace's
    /// configured PR checkout retention policy.
    pub fn reconcile_orphaned_pr_checkouts_on_startup(&self) -> Result<usize, HostError> {
        let scan = self.registry.list()?;
        let mut removed = 0usize;
        for ws_db in scan {
            let (prune_stale, idle_days) = ws_db
                .with_conn(|conn| {
                    let row: Option<(bool, i32)> = conn
                        .query_row(
                            "SELECT prune_stale_pr_checkouts_enabled, pr_checkout_idle_days
                             FROM workspace_cleanup_policies
                             LIMIT 1",
                            [],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    Ok(row.unwrap_or((true, 14)))
                })
                .unwrap_or((true, 14));
            let max_idle_ms =
                prune_stale.then(|| i64::from(idle_days.max(1)).saturating_mul(86_400_000));
            let (count, _) = prune_pr_checkouts_in_workspace(&ws_db, max_idle_ms, false, now_ms())?;
            removed += count;
        }
        Ok(removed)
    }
}

pub(crate) fn prune_pr_checkouts_in_workspace(
    ws_db: &WorkspaceDb,
    max_unwatched_idle_ms: Option<i64>,
    force_all_inactive: bool,
    now_ms_val: i64,
) -> Result<(usize, i64), HostError> {
    let root = ws_db.workspace_dir().join("pr-checkouts");
    if !root.is_dir() {
        return Ok((0, 0));
    }
    let open_prs: HashMap<(String, i64), (bool, i64, bool)> = ws_db
        .with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT wr.repo_name, pr.pr_number, pr.watched,
                        MAX(pr.updated_at_ms, pr.synced_at_ms),
                        EXISTS(
                            SELECT 1
                            FROM conversations c
                            JOIN work_requests w ON w.conversation_id = c.conversation_id
                            JOIN attempts a ON a.request_id = w.request_id
                            WHERE c.pull_request_id = pr.pull_request_id
                              AND c.kind = 'pr_review'
                              AND a.status IN ('dispatching', 'running', 'background_running', 'waiting_for_input', 'cancelling', 'uncertain')
                        )
                 FROM pull_requests pr
                 JOIN workspace_repos wr ON wr.workspace_repo_id = pr.workspace_repo_id
                 WHERE pr.state = 'open' AND wr.removed_at_ms IS NULL",
            )?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        (r.get::<_, String>(0)?, r.get::<_, i64>(1)?),
                        (r.get::<_, bool>(2)?, r.get::<_, i64>(3)?, r.get::<_, bool>(4)?),
                    ))
                })?
                .collect::<Result<HashMap<_, _>, _>>()?;
            Ok(rows)
        })
        .unwrap_or_default();

    let mut removed = 0usize;
    let mut reclaimed_bytes = 0i64;
    let Ok(repo_entries) = fs::read_dir(&root) else {
        return Ok((0, 0));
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
            let should_remove = match open_prs.get(&(repo_name.clone(), pr_num)) {
                None => true,
                Some(&(_, _, true)) => false, // active PR review attempt
                Some(_) if force_all_inactive => true,
                Some(&(watched, db_activity_ms, false)) => {
                    if watched {
                        false
                    } else if let Some(threshold_ms) = max_unwatched_idle_ms {
                        let mtime_ms = fs::metadata(&pr_path)
                            .ok()
                            .and_then(|m| m.modified().ok())
                            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                            .map(|d| d.as_millis().min(i64::MAX as u128) as i64)
                            .unwrap_or(0);
                        let latest_activity_ms = db_activity_ms.max(mtime_ms);
                        latest_activity_ms > 0
                            && now_ms_val.saturating_sub(latest_activity_ms) >= threshold_ms
                    } else {
                        false
                    }
                }
            };
            if should_remove {
                let bytes = crate::workspaces::measure_dir_bytes(&pr_path);
                let del_res = if fs::symlink_metadata(&pr_path)
                    .is_ok_and(|m| m.file_type().is_symlink() || m.is_file())
                {
                    fs::remove_file(&pr_path)
                } else {
                    fs::remove_dir_all(&pr_path)
                };
                if del_res.is_ok() {
                    removed += 1;
                    reclaimed_bytes = reclaimed_bytes.saturating_add(bytes);
                }
            }
        }
        // Remove empty per-repo directory under `pr-checkouts/`.
        if fs::read_dir(&repo_path)
            .ok()
            .is_some_and(|mut it| it.next().is_none())
        {
            let _ = fs::remove_dir(&repo_path);
        }
    }
    Ok((removed, reclaimed_bytes))
}
