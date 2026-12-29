use super::*;

impl WorkspaceManager {
    /// Recovers interrupted workspace creation and deletion.
    pub fn recover_interrupted_operations(&self) -> anyhow::Result<()> {
        let mut errors: Vec<String> = Vec::new();

        // 1. Complete any pending workspace deletions recorded in `host.db`.
        match self.host_db.list_pending_workspace_deletions() {
            Ok(pending_deletions) => {
                for pending in pending_deletions {
                    if let Err(error) = self.recover_single_deletion(&pending) {
                        errors.push(format!(
                            "resume deletion of workspace '{}': {error:#}",
                            pending.workspace_id
                        ));
                    }
                }
            }
            Err(error) => {
                errors.push(format!("list pending workspace deletions: {error:#}"));
            }
        }

        // 2. Reconcile workspace directories carrying `.devcroft-workspace-creation`.
        let workspaces_root = self.registry.workspaces_root();
        let metadata = match fs::symlink_metadata(&workspaces_root) {
            Ok(metadata) => Some(metadata),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => {
                errors.push(format!("inspect workspaces directory: {error}"));
                None
            }
        };

        if let Some(metadata) = metadata {
            if !metadata.is_dir() {
                errors.push(format!(
                    "expected workspaces directory at {}",
                    workspaces_root.display()
                ));
            } else {
                match fs::read_dir(&workspaces_root) {
                    Ok(entries) => {
                        for entry in entries {
                            let entry = match entry {
                                Ok(entry) => entry,
                                Err(error) => {
                                    errors.push(format!("read workspaces entry: {error}"));
                                    continue;
                                }
                            };
                            let name = entry.file_name();
                            let Some(id) = name.to_str().filter(|name| {
                                !name.starts_with('.')
                                    && crate::db::validate_workspace_id(name).is_ok()
                            }) else {
                                continue;
                            };
                            let is_dir = match entry.file_type() {
                                Ok(ft) => ft.is_dir(),
                                Err(error) => {
                                    errors.push(format!("inspect workspace '{id}': {error}"));
                                    continue;
                                }
                            };
                            if !is_dir {
                                continue;
                            }
                            if let Err(error) =
                                self.recover_single_creation_marker(id, &entry.path())
                            {
                                errors
                                    .push(format!("recover workspace creation '{id}': {error:#}"));
                            }
                        }
                    }
                    Err(error) => errors.push(format!("list workspaces directory: {error}")),
                }
            }
        }

        // 3. Sweep orphaned `sessions/<id>` directories for archived or deleted sessions.
        if let Err(error) = self.reconcile_orphaned_session_checkouts() {
            errors.push(format!("sweep orphaned session checkouts: {error:#}"));
        }

        if !errors.is_empty() {
            anyhow::bail!("{}", errors.join("; "));
        }
        Ok(())
    }

    /// Removes orphaned `<ws>/sessions/<id>` directories across all workspaces when the session
    /// is already `archived` or no longer exists in SQLite.
    pub fn reconcile_orphaned_session_checkouts(&self) -> Result<usize, HostError> {
        let workspaces = self.registry.list()?;
        let mut removed = 0usize;
        for ws_db in workspaces {
            removed += self.reconcile_orphaned_session_checkouts_for_db(&ws_db)?;
        }
        Ok(removed)
    }

    pub(super) fn reconcile_orphaned_session_checkouts_for_db(
        &self,
        ws_db: &WorkspaceDb,
    ) -> Result<usize, HostError> {
        let sessions_root = ws_db.workspace_dir().join("sessions");
        if !fs::symlink_metadata(&sessions_root).is_ok_and(|m| m.is_dir()) {
            return Ok(0);
        }
        let active_ids: HashSet<String> = ws_db.with_conn(|conn| {
            let mut stmt =
                conn.prepare("SELECT session_id FROM sessions WHERE cleanup_phase = 'active'")?;
            let rows = stmt
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<Result<HashSet<_>, _>>()?;
            Ok(rows)
        })?;

        let mut removed = 0usize;
        for entry in fs::read_dir(&sessions_root).context("read workspace sessions directory")? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(id) = name.to_str() else {
                continue;
            };
            if id.starts_with('.') || active_ids.contains(id) {
                continue;
            }
            // Initial checkouts are installed before the transaction publishes
            // the session. Recheck after taking the same layout lock as creation.
            self.checkout_io_locks.with_session_layout_lock(
                ws_db.workspace_id(),
                id,
                || -> Result<(), HostError> {
                    let active = ws_db.with_conn(|conn| {
                        Ok(conn.query_row(
                            "SELECT EXISTS(SELECT 1 FROM sessions
                             WHERE session_id = ?1 AND cleanup_phase = 'active')",
                            [id],
                            |row| row.get::<_, bool>(0),
                        )?)
                    })?;
                    if active {
                        return Ok(());
                    }
                    let path = entry.path();
                    validate_directory_prefix(ws_db.workspace_dir(), &path)?;
                    let meta = fs::symlink_metadata(&path)?;
                    if meta.file_type().is_symlink() || meta.is_file() {
                        fs::remove_file(&path).with_context(|| {
                            format!("remove orphaned session entry {}", path.display())
                        })?;
                    } else {
                        fs::remove_dir_all(&path).with_context(|| {
                            format!("remove orphaned session directory {}", path.display())
                        })?;
                    }
                    removed += 1;
                    Ok(())
                },
            )?;
        }
        Ok(removed)
    }

    pub(super) fn recover_single_deletion(
        &self,
        pending: &crate::db::host_db::PendingWorkspaceDeletion,
    ) -> anyhow::Result<()> {
        self.events.remove_workspace(&pending.workspace_id);
        let ws_dir = self.registry.workspace_dir(&pending.workspace_id)?;
        validate_directory_prefix(self.registry.data_root(), &ws_dir)?;
        if fs::symlink_metadata(&ws_dir).is_ok() {
            fs::remove_dir_all(&ws_dir)
                .with_context(|| format!("remove workspace directory {}", ws_dir.display()))?;
        }
        self.host_db.with_tx_post_commit(
            |tx| {
                tx.execute(
                    "DELETE FROM workspaces WHERE workspace_id=?1",
                    [&pending.workspace_id],
                )?;
                let evts = resolve_for_workspace_in_tx(tx, &pending.workspace_id)?;

                tx.execute(
                    "DELETE FROM workspace_deletions WHERE workspace_id = ?1",
                    params![pending.workspace_id],
                )?;
                Ok(evts)
            },
            |evts| {
                for evt in evts {
                    self.events.publish_host(evt.clone());
                }
                Ok(())
            },
        )?;
        Ok(())
    }

    pub(super) fn recover_single_creation_marker(
        &self,
        id: &str,
        dir: &Path,
    ) -> anyhow::Result<()> {
        let create_marker = dir.join(WORKSPACE_CREATION_MARKER);
        if !fs::symlink_metadata(&create_marker).is_ok_and(|m| m.is_file()) {
            return Ok(());
        }
        let raw_marker = fs::read_to_string(&create_marker)
            .with_context(|| format!("read {}", create_marker.display()))?;
        let Some((marker_ws_id, _marker_command_id)) = parse_creation_marker(&raw_marker) else {
            return Ok(());
        };
        if marker_ws_id != id {
            return Ok(());
        }

        let published = self.host_db.workspace_exists(id)?;
        if !published {
            // Publication never committed in host.db; clean up so retry will not duplicate.
            fs::remove_dir_all(dir).context("remove unpublished workspace creation")?;
            return Ok(());
        }

        fs::remove_file(&create_marker)
            .with_context(|| format!("remove stale creation marker {}", create_marker.display()))?;
        Ok(())
    }
}
