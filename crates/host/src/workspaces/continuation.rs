use super::*;
use crate::checkouts::{
    CheckoutSpec, DEFAULT_CHECKOUT_STRATEGY_ID, clone_clean_git_dir,
    git_config_unset_all_if_present, git_output,
};

/// Prepare Git outside the database transaction. Only publish a complete checkout,
/// before the initial user turn becomes visible to admission.
pub(crate) struct StagedContinuation {
    pub(super) spec: CheckoutSpec,
    _staging: tempfile::TempDir,
    destination: PathBuf,
    installed: bool,
}

impl StagedContinuation {
    pub(crate) fn publish(&self, tx: &rusqlite::Transaction<'_>) -> Result<(), HostError> {
        let spec = &self.spec;
        tx.execute(
            "INSERT INTO main.session_repos (session_id, workspace_repo_id, strategy,
             canonical_rel_path, branch_name, base_ref, base_oid, checkout_phase, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'ready', ?8)",
            params![
                spec.session_id,
                spec.workspace_repo_id,
                DEFAULT_CHECKOUT_STRATEGY_ID,
                spec.canonical_rel_path,
                spec.branch_name,
                spec.base_ref,
                spec.base_oid,
                now_ms()
            ],
        )?;
        Ok(())
    }

    pub(crate) fn install(&mut self) -> Result<(), HostError> {
        if self.destination.try_exists()? {
            return Err(HostError::FailedPrecondition(format!(
                "Checkout already exists at {}",
                self.destination.display()
            )));
        }
        fs::create_dir_all(self.destination.parent().unwrap())?;
        fs::rename(&self.spec.canonical_path, &self.destination)?;
        self.installed = true;
        Ok(())
    }

    pub(crate) fn commit(&mut self) {
        self.installed = false;
    }
}

impl Drop for StagedContinuation {
    fn drop(&mut self) {
        if self.installed {
            // On transaction failure move our checkout back under the TempDir.
            if let Err(err) = fs::rename(&self.destination, &self.spec.canonical_path) {
                eprintln!(
                    "Could not roll back continuation at {}: {err}",
                    self.destination.display()
                );
            }
        }
    }
}

impl WorkspaceManager {
    pub(crate) fn stage_continuation(
        &self,
        workspace_id: &str,
        session_id: &str,
        req: &CheckoutRepoSpec,
        checkout: Option<(&str, &str)>,
    ) -> Result<StagedContinuation, HostError> {
        let branch = require_text(&req.branch_name, "continue_branch requires branch_name")?;
        if !req.continue_branch
            || branch.starts_with('-')
            || branch == "HEAD"
            || !GitCmd::default()
                .command()
                .args(["check-ref-format", &format!("refs/heads/{branch}")])
                .output()?
                .status
                .success()
        {
            return Err(invalid(format!("invalid continuation branch '{branch}'")));
        }
        if req.pr_number < 0 || (req.pr_number != 0 && !req.source_session_id.is_empty()) {
            return Err(invalid("Select either a session or a positive PR number"));
        }
        let db = self.registry.open(workspace_id)?;
        let repo = self.resolve_active_repo(workspace_id, &req.workspace_repo_id)?;
        let (id, name) = checkout.unwrap_or((&repo.workspace_repo_id, &repo.repo_name));
        let discovery_path = db.workspace_dir().join(repo.discovery_rel_path);
        let staging = tempfile::Builder::new()
            .prefix(".devcroft-continuation-")
            .tempdir_in(db.workspace_dir())?;
        let staged_repo = staging.path().join("repo");
        let path = staged_repo.as_path();
        fs::create_dir(path)?;
        clone_clean_git_dir(&discovery_path, path, true)?;
        self.workspace_git_identity(&db)?.apply_to_repo(path)?;
        let head = format!("refs/heads/{branch}");
        let remote = format!("refs/remotes/origin/{branch}");
        let source = non_empty(&req.source_session_id);
        let (from, refspec) = if let Some(source_id) = source {
            let matches = db.list_session_repos(source_id)?.into_iter()
                .filter(|r| r.source_repo_id == repo.workspace_repo_id && r.checkout_phase == "ready")
                .map(|r| db.workspace_dir().join(r.canonical_rel_path))
                .filter(|p| {
                    if source_id == session_id {
                        // An additional checkout may use a local branch left behind
                        // by a switch in this session. Only copy committed work.
                        resolve_base_branch_ref(p, &head).is_ok()
                    } else {
                        matches!(inspect_repo_current_branch(p), Ok(RepoBranchState::Branch(b)) if b == branch)
                    }
                })
                .collect::<Vec<_>>();
            let [source_path] = matches.as_slice() else {
                return Err(HostError::FailedPrecondition(format!(
                    "Expected one checkout of '{branch}' in session '{source_id}'. Refresh the session or select an origin branch."
                )));
            };
            (source_path.to_string_lossy().into_owned(), head.clone())
        } else if req.pr_number > 0 {
            (
                "origin".to_owned(),
                format!(
                    "+refs/pull/{}/head:refs/devcroft/continued-pr",
                    req.pr_number
                ),
            )
        } else {
            ("origin".to_owned(), format!("+{head}:{remote}"))
        };
        // Fetch into only the disposable clone. Never reset a live checkout or
        // fall back to a stale mirror ref when the requested branch is missing.
        let mut fetch = vec![
            "fetch",
            "--no-tags",
            "--no-recurse-submodules",
            "--prune",
            "--",
            &from,
            &refspec,
        ];
        if req.pr_number > 0 {
            // The PR may be from a fork. Track origin only if its branch actually
            // points to the PR commit.
            fetch.push("+refs/heads/*:refs/remotes/origin/*");
        }
        git_output(path, fetch).map_err(|err| {
            HostError::FailedPrecondition(format!(
                "Cannot continue '{branch}' from {from}: {err:#}"
            ))
        })?;
        let (base_ref, base_oid) = CheckoutManager::new(&db).resolve_base_ref(
            path,
            &repo.default_branch,
            non_empty(&req.base_ref),
        )?;
        let target = if req.pr_number > 0 {
            "refs/devcroft/continued-pr"
        } else {
            "FETCH_HEAD"
        };
        let oid = git_output(
            path,
            ["rev-parse", "--verify", &format!("{target}^{{commit}}")],
        )?;
        git_output(
            path,
            [
                "checkout",
                "--force",
                "--no-track",
                "-B",
                branch,
                oid.trim(),
                "--",
            ],
        )?;
        for key in ["remote", "merge", "pushRemote"] {
            git_config_unset_all_if_present(
                &path.join(".git/config"),
                &format!("branch.{branch}.{key}"),
            )?;
        }
        if source.is_none()
            && git_output(path, ["rev-parse", "--verify", &remote])
                .is_ok_and(|remote_oid| remote_oid.trim() == oid.trim())
        {
            git_output(
                path,
                [
                    "branch",
                    &format!("--set-upstream-to={remote}"),
                    "--",
                    branch,
                ],
            )?;
        }
        let spec = CheckoutSpec {
            session_id: session_id.to_owned(),
            workspace_repo_id: id.to_owned(),
            repo_name: name.to_owned(),
            discovery_path,
            canonical_path: staged_repo,
            canonical_rel_path: format!("sessions/{session_id}/repos/{name}"),
            branch_name: branch.to_owned(),
            base_ref,
            base_oid,
        };
        let destination = db.workspace_dir().join(&spec.canonical_rel_path);
        Ok(StagedContinuation {
            spec,
            _staging: staging,
            destination,
            installed: false,
        })
    }
}
