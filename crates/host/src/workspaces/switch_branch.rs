use super::*;
use crate::checkouts::git_output;
use devcroft_protocol::v1::{SwitchSessionPrBranchRequest, TaskPullRequestLink};

impl WorkspaceManager {
    pub fn switch_session_pr_branch(
        &self,
        req: &SwitchSessionPrBranchRequest,
    ) -> Result<Session, HostError> {
        let workspace = require_text(&req.workspace_id, "workspace_id is required")?;
        let session = require_text(&req.session_id, "session_id is required")?;
        let id = require_text(&req.workspace_repo_id, "workspace_repo_id is required")?;
        let db = self.registry.open(workspace)?;
        let locks = &self.checkout_io_locks;
        let event = locks.with_session_layout_lock(workspace, session, || {
            locks.with_repo_io_locks(workspace, session, &[id.to_owned()], || {
                let snapshot = self.get_session_db_only(workspace, session)?;
                let (repo, pr) = switch_target(&snapshot, id, &req.pull_request_id)?;
                let path = db.workspace_dir().join(&repo.canonical_rel_path);
                switch_pr_branch(&path, &req.expected_branch, &pr.head_ref, pr.pr_number)?;
                db.with_tx(|tx| {
                    tx.execute(
                        "UPDATE main.session_repos SET branch_name = ?1, updated_at_ms = ?2
                         WHERE session_id = ?3 AND workspace_repo_id = ?4",
                        params![pr.head_ref, now_ms(), session, id],
                    )?;
                    append_stream_event(tx, &format!("workspace:{workspace}"), "session_updated",
                        &json!({"session_id":session, "workspace_repo_id":id, "branch_name":pr.head_ref}))
                })
            })
        })?;
        self.events.publish_workspace(workspace, event);
        self.get_session(&GetSessionRequest {
            workspace_id: workspace.into(),
            session_id: session.into(),
        })
    }
}

fn switch_target<'a>(
    session: &'a Session,
    id: &str,
    pr_id: &str,
) -> Result<(&'a SessionRepo, &'a TaskPullRequestLink), HostError> {
    let repo = session
        .repos
        .iter()
        .find(|r| r.workspace_repo_id == id)
        .ok_or_else(|| HostError::NotFound("Checkout no longer exists".into()))?;
    if session
        .summary
        .as_ref()
        .is_none_or(|s| s.cleanup_phase != "active")
        || repo.checkout_phase != "ready"
    {
        return Err(HostError::FailedPrecondition(
            "Checkout is unavailable".into(),
        ));
    }
    let pr = session
        .pull_requests
        .iter()
        .find(|p| {
            p.pull_request_id == pr_id
                && p.workspace_repo_id == repo.source_repo_id
                && matches!(p.state.as_str(), "open" | "merged")
        })
        .ok_or_else(|| {
            HostError::FailedPrecondition("PR is no longer linked to this repository".into())
        })?;
    if !repo.write_lock_attempt_id.is_empty() {
        return Err(HostError::FailedPrecondition(
            "An agent is using this checkout. Wait for it to finish before switching branches."
                .into(),
        ));
    }
    if session.repos.iter().any(|r| {
        r.source_repo_id == repo.source_repo_id
            && r.workspace_repo_id != id
            && r.branch_name == pr.head_ref
            && r.checkout_phase == "ready"
    }) {
        return Err(HostError::FailedPrecondition(
            "This branch is already checked out. Refresh the session.".into(),
        ));
    }
    Ok((repo, pr))
}

fn switch_pr_branch(
    path: &Path,
    expected: &str,
    branch: &str,
    number: i64,
) -> Result<(), HostError> {
    if !fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
        return Err(HostError::FailedPrecondition(
            "Checkout directory is unavailable".into(),
        ));
    }
    let local_ref = format!("refs/heads/{branch}");
    if number <= 0
        || branch.starts_with('-')
        || branch == "HEAD"
        || git_output(path, ["check-ref-format", &local_ref]).is_err()
    {
        return Err(invalid("Invalid PR branch"));
    }
    let check_clean = || -> Result<(), HostError> {
        if !matches!(inspect_repo_current_branch(path)?, RepoBranchState::Branch(name) if name == expected)
        {
            return Err(HostError::FailedPrecondition("Checkout changed or HEAD is detached. Refresh the session before switching branches.".into()));
        }
        if repo_has_uncommitted_changes(path)? {
            return Err(HostError::FailedPrecondition(
                "Commit or stash changes and untracked files before switching branches.".into(),
            ));
        }
        Ok(())
    };
    check_clean()?;
    // Never reset a local branch, even if the remote PR has moved. Only fetch
    // the pull ref when creating a missing branch (including fork PRs).
    let mut args = vec!["switch", "--no-guess", "--no-overwrite-ignore"];
    let pr_ref = format!("refs/devcroft/pull/{number}/head");
    if resolve_base_branch_ref(path, &local_ref).is_ok() {
        args.push(branch);
    } else {
        git_output(
            path,
            [
                "fetch",
                "--no-tags",
                "--no-recurse-submodules",
                "--no-write-fetch-head",
                "origin",
                &format!("+refs/pull/{number}/head:{pr_ref}"),
            ],
        )?;
        check_clean()?;
        args.extend(["--no-track", "-c", branch, &pr_ref]);
    }
    git_output(path, args)?;
    Ok(())
}
