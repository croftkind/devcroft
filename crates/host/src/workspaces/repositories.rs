use super::*;

pub(super) fn render_repo_index_markdown(entries: &[(String, RepoIndexEntry)]) -> String {
    let mut out = String::from("# Workspace Repository Index\n\n");
    for (_, entry) in entries {
        let short_sha = &entry.head_sha[..entry.head_sha.len().min(12)];
        out.push_str(&format!(
            "## {} (`{}` @ `{}`)\n",
            entry.repo_name, entry.branch, short_sha
        ));
        if let Some(heading) = &entry.heading {
            out.push_str(&format!("- Summary: {heading}\n"));
        }
        if !entry.manifests.is_empty() {
            out.push_str(&format!("- Manifests: {}\n", entry.manifests.join(", ")));
        }
        if !entry.top_level_entries.is_empty() {
            out.push_str(&format!(
                "- Top-level: {}\n",
                entry.top_level_entries.join(", ")
            ));
        }
        out.push('\n');
    }
    out
}

pub(super) fn repository_name(url: &str) -> Result<&str, HostError> {
    let url = require_text(url, "Enter a repository URL")?;
    if let Some((scheme, address)) = url.split_once("://") {
        match scheme {
            "https" | "http" => {
                if address
                    .split('/')
                    .next()
                    .is_some_and(|host| host.contains('@'))
                {
                    return Err(invalid(
                        "Use a Git credential helper for HTTPS authentication",
                    ));
                }
            }
            "ssh" | "file" => {}
            _ => return Err(invalid("Use an HTTPS, SSH, or local Git repository URL")),
        }
    } else if !Path::new(url).is_absolute()
        && !url.split_once(':').is_some_and(|(host, path)| {
            !host.is_empty() && !host.contains('/') && !path.is_empty() && !path.starts_with(':')
        })
    {
        return Err(invalid("Use a Git URL or an absolute repository path"));
    }
    let url = url.trim_end_matches('/');
    let name = url.rsplit(['/', ':']).next().unwrap_or_default();
    let name = name.strip_suffix(".git").unwrap_or(name);
    if name.is_empty() || matches!(name, "." | "..") || name.chars().any(char::is_control) {
        return Err(invalid("Use a URL with a repository name"));
    }
    Ok(name)
}

pub(super) fn clone_repository(
    url: &str,
    name: &str,
    destination: &Path,
    git_identity: &ProfileGitIdentity,
) -> Result<String, HostError> {
    let mut clone_cmd = GitCmd::default()
        .ssh(git_identity.ssh_command())
        .with_operands(
            &[
                "-c",
                "protocol.allow=never",
                "-c",
                "protocol.file.allow=always",
                "-c",
                "protocol.http.allow=always",
                "-c",
                "protocol.https.allow=always",
                "-c",
                "protocol.ssh.allow=always",
                "clone",
                "--no-local",
                "--no-recurse-submodules",
            ],
            [std::ffi::OsStr::new(url), destination.as_os_str()],
        );
    let output = clone_cmd.output().context("start Git clone")?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr).replace(url, name);
        return Err(HostError::FailedPrecondition(format!(
            "Could not clone {name}. {}",
            detail.trim()
        )));
    }
    let head = GitCmd::at(destination)
        .command()
        .args(["symbolic-ref", "--short", "HEAD"])
        .output()
        .context("read repository default branch")?;
    let commit = GitCmd::at(destination)
        .command()
        .args(["rev-parse", "--verify", "HEAD^{commit}"])
        .output()
        .context("read repository HEAD commit")?;
    if !head.status.success() || !commit.status.success() {
        return Err(HostError::FailedPrecondition(format!(
            "{name} needs a default branch with a commit"
        )));
    }
    git_identity.apply_to_repo(destination)?;
    Ok(String::from_utf8_lossy(&head.stdout).trim().to_owned())
}

pub(super) fn validate_directory_prefix(root: &Path, destination: &Path) -> anyhow::Result<()> {
    let relative = destination
        .strip_prefix(root)
        .context("path is outside the data directory")?;
    let mut current = root.to_path_buf();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            anyhow::bail!("invalid path inside the data directory");
        };
        current.push(name);
        match fs::symlink_metadata(&current) {
            Ok(metadata) => ensure!(
                metadata.is_dir(),
                "Expected a directory at {}",
                current.display()
            ),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(error).with_context(|| format!("inspect {}", current.display()));
            }
        }
    }
    Ok(())
}

impl WorkspaceManager {
    pub fn add_repo(&self, req: AddWorkspaceRepoRequest) -> Result<Workspace, HostError> {
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let url = require_text(&req.clone_url, "Enter a repository URL")?;
        let repo_name = repository_name(url)?.to_owned();

        let ws_db = self.registry.open(workspace_id)?;

        ws_db.with_conn(|conn| {
            let conflict: Option<String> = conn
                .query_row(
                    "SELECT repo_name FROM workspace_repos
                     WHERE removed_at_ms IS NULL AND repo_name = ?1 COLLATE NOCASE",
                    params![repo_name],
                    |row| row.get(0),
                )
                .optional()?;
            if conflict.is_some() {
                return Err(HostError::InvalidArgument(format!(
                    "repository '{repo_name}' is already active in workspace '{workspace_id}'"
                )));
            }
            Ok(())
        })?;

        let repos_root = ws_db.workspace_dir().join("repos");
        validate_directory_prefix(self.registry.data_root(), &repos_root)?;
        fs::create_dir_all(&repos_root)?;
        let destination = repos_root.join(&repo_name);
        if fs::symlink_metadata(&destination).is_ok() {
            return Err(HostError::FailedPrecondition(format!(
                "directory {} already exists on disk",
                destination.display()
            )));
        }

        let git_identity = self.workspace_git_identity(&ws_db)?;
        let staging = tempfile::Builder::new()
            .prefix(".add-repo-")
            .tempdir_in(&repos_root)
            .context("create repo clone staging directory")?;
        let staged_dest = staging.path().join(&repo_name);
        let default_branch = clone_repository(url, &repo_name, &staged_dest, &git_identity)?;
        fs::rename(&staged_dest, &destination).context("publish added repository clone")?;

        let repo_id = format!("repo-{}", Uuid::new_v4());
        let discovery_rel_path = format!("repos/{repo_name}");

        let insert_res = ws_db.with_tx_post_commit(
            |tx| {
                let now = now_ms();
                tx.execute(
                    "INSERT INTO main.workspace_repos (
                         workspace_repo_id, repo_name, clone_url, discovery_rel_path,
                         default_branch, indexed_commit_sha, removed_at_ms, created_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, NULL, NULL, ?6)",
                    params![
                        repo_id,
                        repo_name,
                        url,
                        discovery_rel_path,
                        default_branch,
                        now
                    ],
                )?;
                tx.execute("UPDATE main.workspaces SET updated_at_ms = ?1 WHERE workspace_id=current_workspace()", params![now])?;

                let evt = append_stream_event(
                    tx,
                    &format!("workspace:{workspace_id}"),
                    "workspace_repo_added",
                    &json!({ "workspace_repo_id": repo_id, "repo_name": repo_name }),
                )?;

                Ok(Some(evt))
            },
            |evt| {
                if let Some(evt) = evt {
                    self.events.publish_workspace(workspace_id, evt.clone());
                }
                Ok(())
            },
        );

        if let Err(error) = insert_res {
            let _ = fs::remove_dir_all(destination);
            return Err(error);
        }
        self.get(workspace_id)
    }

    /// Include every branch checkout of each attached source, just as remove_repo does.
    pub fn repo_usage(
        &self,
        workspace_id: &str,
    ) -> Result<devcroft_protocol::v1::WorkspaceRepoUsage, HostError> {
        let db = self.registry.open(workspace_id)?;
        let checkouts = db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT c.source_repo_id, c.checkout_id, c.checkout_name
                 FROM checkout_sources c JOIN workspace_repos r ON r.workspace_repo_id = c.source_repo_id
                 WHERE r.removed_at_ms IS NULL",
            )?;
            Ok(stmt
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?))
                })?
                .collect::<Result<Vec<_>, _>>()?)
        })?;
        let mut agents = HashSet::new();
        let mut terminals = HashSet::new();
        for (source, id, name) in checkouts {
            if db.has_active_attempts_for_repo(&id, &name)? {
                agents.insert(source.clone());
            }
            if self.terminals.has_active_for_repo(workspace_id, &name) {
                terminals.insert(source);
            }
        }
        Ok(devcroft_protocol::v1::WorkspaceRepoUsage {
            agent_repo_ids: agents.into_iter().collect(),
            terminal_repo_ids: terminals.into_iter().collect(),
        })
    }

    pub fn remove_repo(&self, req: RemoveWorkspaceRepoRequest) -> Result<Workspace, HostError> {
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let workspace_repo_id =
            require_text(&req.workspace_repo_id, "workspace_repo_id is required")?;

        let ws_db = self.registry.open(workspace_id)?;

        self.with_repo_locks(workspace_id, &[workspace_repo_id.to_owned()], || {
            let (repo_name, discovery_rel_path) = ws_db.with_conn(|conn| {
                conn.query_row(
                    "SELECT repo_name, discovery_rel_path
                     FROM workspace_repos
                     WHERE workspace_repo_id = ?1 AND removed_at_ms IS NULL",
                    params![workspace_repo_id],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
                )
                .optional()?
                .ok_or_else(|| {
                    HostError::NotFound(format!(
                        "active workspace repository '{workspace_repo_id}' was not found"
                    ))
                })
            })?;

            let checkouts = ws_db.with_conn(|conn| {
                let mut stmt = conn.prepare("SELECT checkout_id, checkout_name FROM checkout_sources WHERE source_repo_id = ?1")?;
                Ok(stmt.query_map([workspace_repo_id], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?
                    .collect::<Result<Vec<_>, _>>()?)
            })?;
            for (id, name) in &checkouts {
                if ws_db.has_active_attempts_for_repo(id, name)? {
                    return Err(HostError::FailedPrecondition(format!(
                        "cannot remove repository '{repo_name}' while an active attempt references it"
                    )));
                }
            }
            let _term_repo_fence = self.terminals.lock_repo_removal_fence();
            if checkouts.iter().any(|(_, name)| self.terminals.has_active_for_repo(workspace_id, name)) {
                return Err(HostError::FailedPrecondition(format!(
                    "cannot remove repository '{repo_name}' while an active terminal references it"
                )));
            }

            let discovery_path = ws_db.workspace_dir().join(&discovery_rel_path);
            validate_directory_prefix(ws_db.workspace_dir(), &discovery_path)?;
            if fs::symlink_metadata(&discovery_path).is_ok() {
                fs::remove_dir_all(&discovery_path)
                    .context("remove workspace repository discovery clone")?;
            }
            let pr_checkouts_repo_dir = ws_db.workspace_dir().join("pr-checkouts").join(&repo_name);
            if fs::symlink_metadata(&pr_checkouts_repo_dir).is_ok() {
                let _ = fs::remove_dir_all(&pr_checkouts_repo_dir);
            }

            // Clean up existing session checkouts for this removed repository when safe
            // (already archived sessions or clean checkouts with no uncommitted edits / local commits).
            // Dirty session checkouts are preserved on disk so user work is never silently discarded.
            let session_checkouts =
                ws_db.with_conn(|conn| {
                    let mut stmt = conn.prepare(
                        "SELECT sr.session_id, sr.canonical_rel_path, sr.base_oid, s.cleanup_phase, sr.workspace_repo_id
                         FROM session_repos sr
                         JOIN sessions s ON s.session_id = sr.session_id
                         JOIN checkout_sources c ON c.checkout_id = sr.workspace_repo_id WHERE c.source_repo_id = ?1",
                    )?;
                    let rows = stmt
                        .query_map(params![workspace_repo_id], |row| {
                            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, String>(3)?, row.get::<_, String>(4)?))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(rows)
                })?;

            let mut cleaned_checkouts = Vec::new();
            for (session_id, canonical_rel_path, base_oid, cleanup_phase, checkout_id) in session_checkouts {
                let repo_id_slice = [checkout_id.clone()];
                let cleaned = self.checkout_io_locks.with_repo_io_locks(
                    workspace_id,
                    &session_id,
                    &repo_id_slice,
                    || -> Result<bool, HostError> {
                        let checkout_path = ws_db.workspace_dir().join(&canonical_rel_path);
                        validate_directory_prefix(ws_db.workspace_dir(), &checkout_path)?;
                        if fs::symlink_metadata(&checkout_path).is_err() {
                            return Ok(true);
                        }
                        if cleanup_phase != "archived" {
                            let (uncommitted, local_commits) =
                                inspect_repo_cleanup_warnings(&checkout_path, &base_oid)?;
                            if uncommitted > 0 || local_commits > 0 {
                                return Ok(false);
                            }
                        }
                        fs::remove_dir_all(&checkout_path).with_context(|| {
                            format!(
                                "remove clean session checkout for removed repo {}",
                                checkout_path.display()
                            )
                        })?;
                        Ok(true)
                    },
                )?;
                if cleaned {
                    cleaned_checkouts.push((session_id, checkout_id));
                }
            }

            ws_db.with_tx_post_commit(
                |tx| {
                    let now = now_ms();
                    for (session_id, checkout_id) in &cleaned_checkouts {
                        tx.execute(
                            "DELETE FROM main.session_repos
                             WHERE session_id = ?1 AND workspace_repo_id = ?2",
                            params![session_id, checkout_id],
                        )?;
                    }
                    tx.execute(
                        "UPDATE main.workspace_repos
                         SET removed_at_ms = ?1
                         WHERE workspace_repo_id = ?2",
                        params![now, workspace_repo_id],
                    )?;
                    tx.execute("UPDATE main.workspaces SET updated_at_ms = ?1 WHERE workspace_id=current_workspace()", params![now])?;
                    let evt = append_stream_event(
                        tx,
                        &format!("workspace:{workspace_id}"),
                        "workspace_repo_removed",
                        &json!({ "workspace_repo_id": workspace_repo_id, "repo_name": repo_name }),
                    )?;

                    Ok(Some(evt))
                },
                |evt| {
                    if let Some(evt) = evt {
                        self.events.publish_workspace(workspace_id, evt.clone());
                    }
                    Ok(())
                },
            )?;

            Ok(())
        })?;

        self.get(workspace_id)
    }

    pub fn refresh_repo_index(&self, req: RefreshRepoIndexRequest) -> Result<Workspace, HostError> {
        self.refresh_repo_index_with_meta(req).map(|(ws, _)| ws)
    }

    pub fn refresh_repo_index_with_meta(
        &self,
        req: RefreshRepoIndexRequest,
    ) -> Result<(Workspace, bool), HostError> {
        self.refresh_repo_index_locked(&req)
    }

    pub(super) fn refresh_repo_index_locked(
        &self,
        req: &RefreshRepoIndexRequest,
    ) -> Result<(Workspace, bool), HostError> {
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let ws_db = self.registry.open(workspace_id)?;

        let identity = self.workspace_git_identity(&ws_db)?;
        let candidate_repo_ids: Vec<String> = ws_db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT workspace_repo_id
                 FROM workspace_repos
                 WHERE removed_at_ms IS NULL
                 ORDER BY workspace_repo_id ASC",
            )?;
            let rows = stmt
                .query_map([], |row| row.get(0))?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })?;

        let deduplicated = self.with_repo_locks(
            workspace_id,
            &candidate_repo_ids,
            || -> Result<bool, HostError> {
                let locked_set: HashSet<&str> =
                    candidate_repo_ids.iter().map(String::as_str).collect();
                // Re-read active repos under the held locks so any repo removed before we
                // acquired its lock is excluded, and keep locks held through DB commit so
                // `RemoveWorkspaceRepo` cannot interleave and leave an obsolete fresh index.
                let active_repos: Vec<(String, String, String)> = ws_db.with_conn(|conn| {
                    let mut stmt = conn.prepare(
                        "SELECT workspace_repo_id, repo_name, discovery_rel_path
                         FROM workspace_repos
                         WHERE removed_at_ms IS NULL
                         ORDER BY repo_name ASC",
                    )?;
                    let rows: Vec<(String, String, String)> = stmt
                        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(rows
                        .into_iter()
                        .filter(|(id, _, _)| locked_set.contains(id.as_str()))
                        .collect())
                })?;

                let mut entries = Vec::with_capacity(active_repos.len());
                for (repo_id, repo_name, rel_path) in &active_repos {
                    let repo_path = ws_db.workspace_dir().join(rel_path);
                    validate_directory_prefix(ws_db.workspace_dir(), &repo_path)?;
                    fetch_discovery_repo(&repo_path, identity.ssh_command())?;
                    let entry = inspect_repo_index_entry(repo_name, &repo_path)?;
                    entries.push((repo_id.clone(), entry));
                }

                let rendered_md = render_repo_index_markdown(&entries);
                let (dedup, _) = ws_db.with_tx_post_commit(
                    |tx| {

                        let now = now_ms();
                        tx.execute(
                            "UPDATE main.workspaces
                             SET repo_index_md = ?1, repo_index_updated_at_ms = ?2, updated_at_ms = ?2 WHERE workspace_id=current_workspace()",
                            params![rendered_md, now],
                        )?;
                        for (repo_id, entry) in &entries {
                            tx.execute(
                                "UPDATE main.workspace_repos
                                 SET indexed_commit_sha = ?1
                                 WHERE workspace_repo_id = ?2",
                                params![entry.head_sha, repo_id],
                            )?;
                        }
                        // Clear indexed SHAs on soft-removed repos so `is_repo_index_stale` reflects
                        // membership removals accurately until the index is refreshed.
                        tx.execute(
                            "UPDATE main.workspace_repos
                             SET indexed_commit_sha = NULL
                             WHERE removed_at_ms IS NOT NULL AND indexed_commit_sha IS NOT NULL",
                            [],
                        )?;
                        let evt = append_stream_event(
                            tx,
                            &format!("workspace:{workspace_id}"),
                            "repo_index_refreshed",
                            &json!({
                                "workspace_id": workspace_id,
                                "repo_count": entries.len(),
                                "updated_at_ms": now,
                            }),
                        )?;

                        Ok((false, Some(evt)))
                    },
                    |(_, evt)| {
                        if let Some(evt) = evt {
                            self.events.publish_workspace(workspace_id, evt.clone());
                        }
                        Ok(())
                    },
                )?;
                Ok(dedup)
            },
        )?;

        Ok((self.get(workspace_id)?, deduplicated))
    }

    pub fn resolve_active_repo(
        &self,
        workspace_id: &str,
        repo_selector: &str,
    ) -> Result<WorkspaceRepoSelectorMatch, HostError> {
        let workspace_id = require_text(workspace_id, "workspace_id is required")?;
        let selector = require_text(repo_selector, "repo is required")?;
        let ws_db = self.registry.open(workspace_id)?;
        ws_db.with_conn(|conn| {
            let found: Option<WorkspaceRepoSelectorMatch> = conn
                .query_row(
                    "SELECT workspace_repo_id, repo_name, discovery_rel_path, default_branch
                     FROM workspace_repos
                     WHERE removed_at_ms IS NULL
                       AND (workspace_repo_id = ?1 OR repo_name = ?1 COLLATE NOCASE)
                     LIMIT 1",
                    params![selector],
                    |row| {
                        Ok(WorkspaceRepoSelectorMatch {
                            workspace_repo_id: row.get(0)?,
                            repo_name: row.get(1)?,
                            discovery_rel_path: row.get(2)?,
                            default_branch: row.get(3)?,
                        })
                    },
                )
                .optional()?;
            found.ok_or_else(|| {
                HostError::NotFound(format!(
                    "active workspace repository '{selector}' was not found in workspace '{workspace_id}'"
                ))
            })
        })
    }

    pub fn query_repo_index(&self, workspace_id: &str) -> Result<RepoIndexQueryResult, HostError> {
        let workspace_id = require_text(workspace_id, "workspace_id is required")?;
        let ws_db = self.registry.open(workspace_id)?;
        let candidate_repo_ids: Vec<String> = ws_db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT workspace_repo_id
                 FROM workspace_repos
                 WHERE removed_at_ms IS NULL
                 ORDER BY workspace_repo_id ASC",
            )?;
            let rows = stmt
                .query_map([], |row| row.get(0))?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })?;

        self.with_repo_locks(workspace_id, &candidate_repo_ids, || {
            let (repo_index_md, updated_at, has_stale_removed, active_repos) =
                ws_db.with_conn(|conn| {
                    let (index_md, updated): (String, Option<i64>) = conn.query_row(
                        "SELECT repo_index_md, repo_index_updated_at_ms FROM workspace_meta LIMIT 1",
                        [],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )?;
                    let stale_removed: bool = conn.query_row(
                        "SELECT EXISTS(
                             SELECT 1 FROM workspace_repos
                             WHERE removed_at_ms IS NOT NULL AND indexed_commit_sha IS NOT NULL
                         )",
                        [],
                        |row| row.get::<_, i64>(0),
                    )? != 0;
                    let mut stmt = conn.prepare(
                        "SELECT workspace_repo_id, repo_name, default_branch,
                                COALESCE(indexed_commit_sha, ''), discovery_rel_path
                         FROM workspace_repos
                         WHERE removed_at_ms IS NULL
                         ORDER BY repo_name ASC",
                    )?;
                    let rows: Vec<(String, String, String, String, String)> = stmt
                        .query_map([], |row| {
                            Ok((
                                row.get(0)?,
                                row.get(1)?,
                                row.get(2)?,
                                row.get(3)?,
                                row.get(4)?,
                            ))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok((index_md, updated, stale_removed, rows))
                })?;

            let mut stale = updated_at.is_none() || has_stale_removed;
            let mut repos = Vec::with_capacity(active_repos.len());
            for (workspace_repo_id, repo_name, default_branch, indexed_commit_sha, rel_path) in
                active_repos
            {
                let discovery_path = ws_db.workspace_dir().join(&rel_path);
                validate_directory_prefix(ws_db.workspace_dir(), &discovery_path)?;
                let head = inspect_repo_head(&discovery_path)?;
                if indexed_commit_sha.is_empty() || indexed_commit_sha != head.head_oid {
                    stale = true;
                }
                repos.push(RepoIndexRepoSummary {
                    workspace_repo_id,
                    repo_name,
                    default_branch,
                    indexed_commit_sha,
                    live_ref_name: head.ref_name,
                    live_oid: head.head_oid,
                });
            }

            Ok(RepoIndexQueryResult {
                workspace_id: workspace_id.to_owned(),
                repo_index_md,
                repo_index_updated_at_ms: updated_at.unwrap_or(0),
                stale,
                repos,
            })
        })
    }

    pub fn is_repo_index_stale(&self, workspace_id: &str) -> Result<bool, HostError> {
        let ws_db = self.registry.open(workspace_id)?;
        let (updated_at, has_stale_removed, repos): (
            Option<i64>,
            bool,
            Vec<(String, String, Option<String>)>,
        ) = ws_db.with_conn(|conn| {
            let updated: Option<i64> = conn.query_row(
                "SELECT repo_index_updated_at_ms FROM workspace_meta LIMIT 1",
                [],
                |row| row.get(0),
            )?;
            let stale_removed: bool = conn.query_row(
                "SELECT EXISTS(
                     SELECT 1 FROM workspace_repos
                     WHERE removed_at_ms IS NOT NULL AND indexed_commit_sha IS NOT NULL
                 )",
                [],
                |row| row.get::<_, i64>(0),
            )? != 0;
            let mut stmt = conn.prepare(
                "SELECT workspace_repo_id, discovery_rel_path, indexed_commit_sha
                 FROM workspace_repos
                 WHERE removed_at_ms IS NULL",
            )?;
            let rows = stmt
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            Ok((updated, stale_removed, rows))
        })?;
        if updated_at.is_none() || has_stale_removed {
            return Ok(true);
        }
        for (_, rel_path, indexed_sha) in repos {
            let Some(indexed) = indexed_sha.filter(|s| !s.is_empty()) else {
                return Ok(true);
            };
            let head = repo_head_oid(&ws_db.workspace_dir().join(&rel_path))?;
            if head != indexed {
                return Ok(true);
            }
        }
        Ok(false)
    }
}
