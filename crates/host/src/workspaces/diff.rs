use super::*;
use crate::checkouts::resolve_effective_base_oid_for_target;
use devcroft_protocol::v1::TaskPullRequestLink;

// Only infer a parent when the PR chain reaches the checkout's configured base.
// This keeps unrelated manual comparisons and ambiguous branch names intact.
pub(crate) fn stack_parent<'a>(
    prs: &'a [TaskPullRequestLink],
    source: &str,
    branch: &str,
    base: &str,
) -> Option<&'a TaskPullRequestLink> {
    let base = base
        .strip_prefix("refs/remotes/origin/")
        .or_else(|| base.strip_prefix("origin/"))
        .or_else(|| base.strip_prefix("refs/heads/"))
        .unwrap_or(base);
    let select = |head: &str| {
        let candidates = prs.iter().filter(|pr| {
            pr.workspace_repo_id == source && pr.head_ref == head && !pr.base_ref.is_empty()
        });
        let mut open = candidates.clone().filter(|pr| pr.state == "open");
        match (open.next(), open.next()) {
            (Some(pr), None) => Some(pr),
            (None, _) => candidates
                .filter(|pr| pr.state == "merged")
                .max_by_key(|pr| pr.pr_number),
            _ => None,
        }
    };
    let first = select(branch)?;
    if first.base_ref == base {
        return None;
    }
    let mut seen = HashSet::from([branch]);
    let mut current = first.base_ref.as_str();
    while seen.insert(current) {
        if current == base {
            return Some(first);
        }
        current = &select(current)?.base_ref;
    }
    None
}

pub(crate) fn comparison_oid(
    path: &Path,
    target: &str,
    parent: Option<&TaskPullRequestLink>,
    base_ref: &str,
    base_oid: &str,
) -> String {
    let Some(pr) = parent else {
        return resolve_effective_base_oid_for_target(path, base_ref, target, base_oid);
    };
    // A merged parent may have had its branch deleted. Its recorded commit
    // still provides a merge base, even in a fresh checkout of the child.
    let oid = resolve_effective_base_oid_for_target(path, &pr.base_ref, target, "");
    if oid.is_empty()
        && !pr.base_oid.is_empty()
        && pr.base_oid.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return resolve_effective_base_oid_for_target(path, &pr.base_oid, target, "");
    }
    oid
}

impl WorkspaceManager {
    pub fn get_session_diff(
        &self,
        req: &GetSessionDiffRequest,
    ) -> Result<GetSessionDiffResponse, HostError> {
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let session_id = require_text(&req.session_id, "session_id is required")?;
        let requested_mode = SessionDiffMode::try_from(req.mode).map_err(|_| {
            HostError::InvalidArgument(format!("invalid SessionDiffMode value {}", req.mode))
        })?;
        let effective_mode = match requested_mode {
            SessionDiffMode::Unspecified => SessionDiffMode::AgainstBase,
            other => other,
        };
        let repo_filter = non_empty(req.workspace_repo_id.trim());

        let ws_db = self.registry.open(workspace_id)?;
        let (cleanup_phase, session_repos, prs) = ws_db.with_conn(|conn| {
            let phase: Option<String> = conn
                .query_row(
                    "SELECT cleanup_phase FROM sessions WHERE session_id = ?1",
                    params![session_id],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(phase) = phase else {
                return Err(HostError::NotFound(format!(
                    "session '{session_id}' was not found"
                )));
            };
            let repos = crate::db::workspace::load_session_repos_conn(conn, session_id)?;
            let prs = if effective_mode == SessionDiffMode::AgainstBase {
                crate::tasks::session_pull_requests(conn, session_id)?
            } else {
                Vec::new()
            };
            Ok((phase, repos, prs))
        })?;

        if !matches!(cleanup_phase.as_str(), "active") {
            return Err(HostError::FailedPrecondition(format!(
                "session '{session_id}' checkouts are unavailable while cleanup_phase is '{cleanup_phase}'"
            )));
        }

        if let Some(filter_id) = repo_filter
            && !session_repos
                .iter()
                .any(|repo| repo.workspace_repo_id == filter_id)
        {
            return Err(HostError::NotFound(format!(
                "repository '{filter_id}' was not found in session '{session_id}'"
            )));
        }

        let mut diffs = Vec::new();
        match effective_mode {
            SessionDiffMode::AgainstBase => {
                for crate::db::SessionRepoRow {
                    workspace_repo_id: repo_id,
                    repo_name,
                    canonical_rel_path: canonical_rel,
                    branch_name: stored_branch,
                    base_ref,
                    checkout_phase,
                    base_oid,
                    source_repo_id: source_id,
                    ..
                } in &session_repos
                {
                    if repo_filter.is_some_and(|f| f != repo_id) {
                        continue;
                    }
                    if checkout_phase != "ready" || base_oid.is_empty() {
                        continue;
                    }
                    let repo_path = ws_db.workspace_dir().join(canonical_rel);
                    let computed = self.checkout_io_locks.with_repo_io_locks(
                        workspace_id,
                        session_id,
                        std::slice::from_ref(repo_id),
                        || -> Result<Option<RepoDiff>, HostError> {
                            if !fs::symlink_metadata(&repo_path).is_ok_and(|m| m.is_dir()) {
                                return Ok(None);
                            }
                            let live_branch = match inspect_repo_current_branch(&repo_path) {
                                Ok(RepoBranchState::Branch(branch)) => branch,
                                Ok(RepoBranchState::Detached) => String::new(),
                                Err(_) => stored_branch.clone(),
                            };
                            let parent = stack_parent(&prs, source_id, &live_branch, base_ref);
                            let effective_base_oid = comparison_oid(&repo_path, "HEAD", parent, base_ref, base_oid);
                            if effective_base_oid.is_empty() {
                                return Err(HostError::FailedPrecondition(format!(
                                    "Cannot resolve the parent of '{live_branch}' in '{repo_name}'. Fetch the parent branch to compare local changes."
                                )));
                            }
                            let diff =
                                compute_repo_diff_against_base(&repo_path, &effective_base_oid)?;
                            if diff.unified_patch.is_empty()
                                && !diff.dirty
                                && diff.head_oid == diff.base_oid
                            {
                                return Ok(None);
                            }
                            Ok(Some(RepoDiff {
                                workspace_repo_id: repo_id.clone(),
                                repo_name: repo_name.clone(),
                                base_oid: diff.base_oid,
                                head_oid: diff.head_oid,
                                unified_patch: diff.unified_patch,
                                lines_added: diff.lines_added,
                                lines_deleted: diff.lines_deleted,
                                dirty: diff.dirty,
                                base_ref: parent.map_or(base_ref, |pr| &pr.base_ref).clone(),
                                branch_name: live_branch,
                            }))
                        },
                    )?;
                    if let Some(item) = computed {
                        diffs.push(item);
                    }
                }
            }
            SessionDiffMode::Uncommitted => {
                for crate::db::SessionRepoRow {
                    workspace_repo_id: repo_id,
                    repo_name,
                    canonical_rel_path: canonical_rel,
                    branch_name: stored_branch,
                    base_ref,
                    checkout_phase,
                    ..
                } in &session_repos
                {
                    if repo_filter.is_some_and(|f| f != repo_id) {
                        continue;
                    }
                    if checkout_phase != "ready" {
                        continue;
                    }
                    let repo_path = ws_db.workspace_dir().join(canonical_rel);
                    let computed = self.checkout_io_locks.with_repo_io_locks(
                        workspace_id,
                        session_id,
                        std::slice::from_ref(repo_id),
                        || -> Result<Option<RepoDiff>, HostError> {
                            if !fs::symlink_metadata(&repo_path).is_ok_and(|m| m.is_dir()) {
                                return Ok(None);
                            }
                            let live_branch = match inspect_repo_current_branch(&repo_path) {
                                Ok(RepoBranchState::Branch(branch)) => branch,
                                Ok(RepoBranchState::Detached) => String::new(),
                                Err(_) => stored_branch.clone(),
                            };
                            let diff = compute_repo_diff_uncommitted(&repo_path)?;
                            if diff.unified_patch.is_empty() && !diff.dirty {
                                return Ok(None);
                            }
                            Ok(Some(RepoDiff {
                                workspace_repo_id: repo_id.clone(),
                                repo_name: repo_name.clone(),
                                base_oid: diff.base_oid,
                                head_oid: diff.head_oid,
                                unified_patch: diff.unified_patch,
                                lines_added: diff.lines_added,
                                lines_deleted: diff.lines_deleted,
                                dirty: diff.dirty,
                                base_ref: base_ref.clone(),
                                branch_name: live_branch,
                            }))
                        },
                    )?;
                    if let Some(item) = computed {
                        diffs.push(item);
                    }
                }
            }
            SessionDiffMode::AttemptCheckpoint => {
                let attempt_id = require_text(
                    &req.attempt_id,
                    "attempt_id is required for attempt_checkpoint diff mode",
                )?;
                let checkpoints = ws_db.with_conn(|conn| {
                    let owner_session: Option<Option<String>> = conn
                        .query_row(
                            "SELECT c.session_id
                             FROM attempts a
                             JOIN work_requests wr ON wr.request_id = a.request_id
                             JOIN conversations c ON c.conversation_id = wr.conversation_id
                             WHERE a.attempt_id = ?1",
                            params![attempt_id],
                            |row| row.get(0),
                        )
                        .optional()?;
                    match owner_session {
                        None => {
                            return Err(HostError::NotFound(format!(
                                "attempt '{attempt_id}' was not found"
                            )));
                        }
                        Some(Some(ref owner)) if owner == session_id => {}
                        Some(_) => {
                            return Err(HostError::InvalidArgument(format!(
                                "attempt '{attempt_id}' does not belong to session '{session_id}'"
                            )));
                        }
                    }

                    let mut stmt = conn.prepare(
                        "SELECT ac.workspace_repo_id, wr.repo_name
                         FROM attempt_checkpoints ac
                         JOIN checkout_repos wr ON wr.workspace_repo_id = ac.workspace_repo_id
                         WHERE ac.attempt_id = ?1
                         ORDER BY wr.repo_name ASC",
                    )?;
                    let rows: Vec<(String, String)> = stmt
                        .query_map(params![attempt_id], |row| Ok((row.get(0)?, row.get(1)?)))?
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(rows)
                })?;

                for (repo_id, repo_name) in checkpoints {
                    if repo_filter.is_some_and(|f| f != repo_id) {
                        continue;
                    }
                    let computed = self.checkout_io_locks.with_repo_io_locks(
                        workspace_id,
                        session_id,
                        std::slice::from_ref(&repo_id),
                        || -> Result<Option<RepoDiff>, HostError> {
                            // Reload checkpoint state INSIDE `checkout_io_lock` so we never use a
                            // stale `after_oid = NULL` after concurrent settlement finalized or
                            // pruned the checkpoint while we waited for the lock.
                            let fresh: Option<(
                                String,
                                String,
                                String,
                                Option<String>,
                                Option<String>,
                            )> = ws_db.with_conn(|conn| {
                                conn.query_row(
                                    "SELECT canonical_rel_path, before_oid, before_head_oid,
                                            after_oid, head_oid
                                     FROM attempt_checkpoints
                                     WHERE attempt_id = ?1 AND workspace_repo_id = ?2",
                                    params![attempt_id, repo_id],
                                    |row| {
                                        Ok((
                                            row.get(0)?,
                                            row.get(1)?,
                                            row.get(2)?,
                                            row.get(3)?,
                                            row.get(4)?,
                                        ))
                                    },
                                )
                                .optional()
                                .map_err(HostError::from)
                            })?;
                            let Some((
                                canonical_rel,
                                before_oid,
                                before_head_oid,
                                after_oid,
                                committed_head_oid,
                            )) = fresh
                            else {
                                return Ok(None);
                            };
                            let repo_path = ws_db.workspace_dir().join(&canonical_rel);
                            if !fs::symlink_metadata(&repo_path).is_ok_and(|m| m.is_dir()) {
                                return Ok(None);
                            }
                            let diff = if let Some(after_oid) = after_oid.as_deref() {
                                let d = compute_repo_diff_commits(
                                    &repo_path,
                                    &before_oid,
                                    after_oid,
                                    committed_head_oid.as_deref(),
                                )?;
                                if d.unified_patch.is_empty()
                                    && d.base_oid == d.head_oid
                                    && !d.dirty
                                {
                                    return Ok(None);
                                }
                                d
                            } else {
                                // Attempt is still active or uncertain (no finalized `after_oid`):
                                // diff the persisted pre-dispatch `before_oid` baseline against
                                // the current working tree. Skip when both tree and `HEAD` match
                                // the pre-dispatch baseline (even on a dirty-start repo).
                                let d = compute_repo_diff_worktree_against_oid(
                                    &repo_path,
                                    &before_oid,
                                )?;
                                if d.unified_patch.is_empty() && d.head_oid == before_head_oid {
                                    return Ok(None);
                                }
                                d
                            };
                            Ok(Some(RepoDiff {
                                workspace_repo_id: repo_id.clone(),
                                repo_name: repo_name.clone(),
                                base_oid: diff.base_oid,
                                head_oid: diff.head_oid,
                                unified_patch: diff.unified_patch,
                                lines_added: diff.lines_added,
                                lines_deleted: diff.lines_deleted,
                                dirty: diff.dirty,
                                base_ref: String::new(),
                                branch_name: String::new(),
                            }))
                        },
                    )?;
                    if let Some(item) = computed {
                        diffs.push(item);
                    }
                }
            }
            SessionDiffMode::Unspecified => unreachable!("normalized above"),
        }

        Ok(GetSessionDiffResponse {
            session_id: session_id.to_owned(),
            mode: effective_mode as i32,
            repos: diffs,
        })
    }

    pub fn discard_session_changes(
        &self,
        req: &DiscardSessionChangesRequest,
    ) -> Result<DiscardSessionChangesResponse, HostError> {
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let session_id = require_text(&req.session_id, "session_id is required")?;
        let workspace_repo_id =
            require_text(&req.workspace_repo_id, "workspace_repo_id is required")?;
        // Preserve exact filenames (including leading/trailing spaces).
        let file_path = req.file_path.as_str();
        if file_path.is_empty() {
            return Err(HostError::InvalidArgument(
                "file_path is required".to_owned(),
            ));
        }
        let old_path = (!req.old_path.is_empty()).then_some(req.old_path.as_str());
        let hunk_patch = non_empty(&req.hunk_patch);

        let ws_db = self.registry.open(workspace_id)?;
        let ws_dir = self.registry.workspace_dir(workspace_id)?;
        let repo_ids = vec![workspace_repo_id.to_owned()];

        self.checkout_io_locks
            .with_repo_io_locks(workspace_id, session_id, &repo_ids, || {
                let (cleanup_phase, canonical_rel, checkout_phase, write_lock_attempt_id): (
                    String,
                    String,
                    String,
                    Option<String>,
                ) = ws_db.with_conn(|conn| {
                    let phase: Option<String> = conn
                        .query_row(
                            "SELECT cleanup_phase FROM sessions WHERE session_id = ?1",
                            params![session_id],
                            |row| row.get(0),
                        )
                        .optional()?;
                    let Some(phase) = phase else {
                        return Err(HostError::NotFound(format!(
                            "session '{session_id}' was not found"
                        )));
                    };
                    let repo: Option<(String, String, Option<String>)> = conn
                        .query_row(
                            "SELECT canonical_rel_path, checkout_phase, write_lock_attempt_id
                             FROM session_repos
                             WHERE session_id = ?1 AND workspace_repo_id = ?2",
                            params![session_id, workspace_repo_id],
                            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                        )
                        .optional()?;
                    let Some((rel, cphase, lock_id)) = repo else {
                        return Err(HostError::NotFound(format!(
                            "repository '{workspace_repo_id}' was not found in session '{session_id}'"
                        )));
                    };
                    Ok((phase, rel, cphase, lock_id))
                })?;

                if cleanup_phase != "active" {
                    return Err(HostError::FailedPrecondition(format!(
                        "session '{session_id}' is not active (cleanup_phase='{cleanup_phase}')"
                    )));
                }
                if checkout_phase != "ready" {
                    return Err(HostError::FailedPrecondition(format!(
                        "repository '{workspace_repo_id}' checkout is not ready (phase='{checkout_phase}')"
                    )));
                }
                if let Some(attempt_id) = write_lock_attempt_id {
                    return Err(HostError::FailedPrecondition(format!(
                        "repo_locked_by_agent: repository '{workspace_repo_id}' is write-locked by attempt '{attempt_id}'"
                    )));
                }

                let repo_path = ws_dir.join(canonical_rel);
                let result = if let Some(patch) = hunk_patch {
                    discard_hunk_changes(&repo_path, file_path, patch)
                } else {
                    discard_file_changes(&repo_path, file_path, old_path)
                };
                result.map_err(|err| HostError::FailedPrecondition(format!("{err:#}")))
            })?;

        Ok(DiscardSessionChangesResponse { reverted: true })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stack_parent_requires_a_unique_chain_to_the_configured_base() {
        let pr = |pr_number, head: &str, base: &str, state: &str| TaskPullRequestLink {
            workspace_repo_id: "api".into(),
            pr_number,
            head_ref: head.into(),
            base_ref: base.into(),
            state: state.into(),
            ..Default::default()
        };
        let mut prs = vec![pr(1, "tip", "first", "open")];
        assert!(stack_parent(&prs, "api", "tip", "main").is_none());
        prs.push(pr(2, "first", "tip", "merged"));
        assert!(stack_parent(&prs, "api", "tip", "origin/main").is_none());
        prs.push(pr(3, "first", "main", "merged"));
        assert_eq!(
            stack_parent(&prs, "api", "tip", "origin/main"),
            Some(&prs[0])
        );
        assert!(stack_parent(&prs, "api", "tip", "release").is_none());
        assert!(stack_parent(&prs, "web", "tip", "main").is_none());
        prs.push(pr(4, "tip", "other", "open"));
        assert!(stack_parent(&prs, "api", "tip", "main").is_none());
    }
}
