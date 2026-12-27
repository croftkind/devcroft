use super::*;

impl WorkspaceManager {
    pub fn inspect_session_cleanup(
        &self,
        req: GetSessionRequest,
    ) -> Result<CleanupSessionResponse, HostError> {
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let session_id = require_text(&req.session_id, "session_id is required")?;
        let ws_db = self.registry.open(workspace_id)?;
        self.check_cleanup_allowed(&ws_db, session_id)?;
        let (phase,session_repos_to_inspect) = ws_db.with_conn(|tx| {
            let phase:String=tx.query_row("SELECT cleanup_phase FROM sessions WHERE session_id=?1",[session_id],|r|r.get(0)).optional()?.ok_or_else(||HostError::NotFound(format!("session '{session_id}' was not found")))?;
            if phase=="archived"{return Ok((phase,Vec::new()))}
                            let mut stmt = tx.prepare(
                                "SELECT tr.workspace_repo_id, wr.repo_name, tr.canonical_rel_path, tr.base_oid
                                 FROM session_repos tr
                                 JOIN workspace_repos wr ON wr.workspace_repo_id = tr.workspace_repo_id
                                 WHERE tr.session_id = ?1 AND tr.checkout_phase='ready'
                                 ORDER BY wr.repo_name ASC",
                            )?;
                            let repos: Vec<(String, String, String, String)> = stmt
                                .query_map(params![session_id], |r| {
                                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                                })?
                                .collect::<Result<Vec<_>, _>>()?;
                            drop(stmt);

Ok((phase,repos))
        })?;
        let mut warnings = Vec::new();
        let warning_repo_ids: Vec<String> = session_repos_to_inspect
            .iter()
            .map(|(repo_id, ..)| repo_id.clone())
            .collect();
        self.checkout_io_locks.with_repo_io_locks(
            workspace_id,
            session_id,
            &warning_repo_ids,
            || -> Result<(), HostError> {
                for (repo_id, repo_name, canonical_rel, base_oid) in &session_repos_to_inspect {
                    let repo_path = ws_db.workspace_dir().join(canonical_rel);
                    let (uncommitted_file_count, local_commits) =
                        inspect_repo_cleanup_warnings(&repo_path, base_oid)?;
                    if uncommitted_file_count > 0 || local_commits > 0 {
                        warnings.push(CleanupDirtyRepoWarning {
                            workspace_repo_id: repo_id.clone(),
                            repo_name: repo_name.clone(),
                            uncommitted_file_count,
                            local_only_commit_count: local_commits,
                        });
                    }
                }
                Ok(())
            },
        )?;

        Ok(CleanupSessionResponse {
            session_id: session_id.into(),
            cleanup_phase: phase,
            warnings,
            artifacts: ws_db.with_conn(|conn| cleanup_artifacts(conn, Some(session_id), None))?,
            ..Default::default()
        })
    }

    fn check_cleanup_allowed(&self, db: &WorkspaceDb, session_id: &str) -> Result<(), HostError> {
        if db.has_active_attempts_for_session(session_id)? {
            return Err(HostError::FailedPrecondition(format!(
                "cannot remove session '{session_id}' while active attempts are running or uncertain"
            )));
        }
        if self
            .terminals
            .has_active_for_session(db.workspace_id(), session_id)
        {
            return Err(HostError::FailedPrecondition(format!(
                "cannot remove session '{session_id}' while session terminals are open"
            )));
        }
        Ok(())
    }

    pub(super) fn archive_session_if_clean(
        &self,
        workspace_id: &str,
        session_id: &str,
    ) -> Result<Result<i64, String>, HostError> {
        let _admission = self.registry.admission.write().unwrap();
        let _terminal_fence = self.terminals.lock_session_cleanup_fence();
        let ws_db = self.registry.open(workspace_id)?;
        if ws_db.has_active_attempts_for_session(session_id)? {
            return Ok(Err("active or uncertain attempts running".to_owned()));
        }
        if self
            .terminals
            .has_active_for_session(workspace_id, session_id)
        {
            return Ok(Err("session terminals are open".to_owned()));
        }

        let (phase, session_rel_path, session_repos) = ws_db.with_conn(|conn| {
            let row: Option<(String, String)> = conn
                .query_row(
                    "SELECT cleanup_phase, session_rel_path FROM sessions WHERE session_id = ?1",
                    params![session_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((phase, rel)) = row else {
                return Err(HostError::NotFound(format!(
                    "session '{session_id}' was not found"
                )));
            };
            let mut stmt = conn.prepare(
                "SELECT workspace_repo_id, canonical_rel_path, base_oid, checkout_phase
                 FROM session_repos
                 WHERE session_id = ?1",
            )?;
            let repos: Vec<(String, String, String, String)> = stmt
                .query_map(params![session_id], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok((phase, rel, repos))
        })?;

        if phase != "active" {
            return Ok(Err(format!("session is already {phase}")));
        }

        let repo_ids: Vec<String> = session_repos.iter().map(|(id, ..)| id.clone()).collect();
        self.checkout_io_locks.with_session_layout_lock(
            workspace_id,
            session_id,
            || -> Result<Result<i64, String>, HostError> {
                self.checkout_io_locks.with_repo_io_locks(
                    workspace_id,
                    session_id,
                    &repo_ids,
                    || -> Result<Result<i64, String>, HostError> {
                        // Re-verify cleanliness inside the cleanup + I/O lock critical section.
                        for (_repo_id, canonical_rel, base_oid, checkout_phase) in &session_repos {
                            if checkout_phase != "ready" {
                                continue;
                            }
                            let repo_path = ws_db.workspace_dir().join(canonical_rel);
                            let (uncommitted, local_commits) =
                                inspect_repo_cleanup_warnings(&repo_path, base_oid)?;
                            if uncommitted > 0 || local_commits > 0 {
                                return Ok(Err(format!(
                                    "{uncommitted} uncommitted file(s), {local_commits} local commit(s)"
                                )));
                            }
                        }

                        let session_dir = ws_db.workspace_dir().join(&session_rel_path);
                        validate_directory_prefix(ws_db.workspace_dir(), &session_dir)?;
                        let reclaimed_bytes = if fs::symlink_metadata(&session_dir).is_ok() {
                            let bytes = storage::measure_dir_bytes(&session_dir);
                            fs::remove_dir_all(&session_dir).with_context(|| {
                                format!("remove session directory {}", session_dir.display())
                            })?;
                            bytes
                        } else {
                            0
                        };

                        ws_db.with_tx_post_commit(
                            |tx| {
                                let now = now_ms();
                                tx.execute(
                                    "UPDATE main.sessions
                                     SET cleanup_op = 'archive', cleanup_phase = 'archived',
                                         updated_at_ms = ?1
                                     WHERE session_id = ?2",
                                    params![now, session_id],
                                )?;
                                append_stream_event(
                                    tx,
                                    &format!("workspace:{workspace_id}"),
                                    "session_archived",
                                    &json!({ "session_id": session_id }),
                                )
                            },
                            |evt| {
                                self.events.publish_workspace(workspace_id, evt.clone());
                                Ok(())
                            },
                        )?;

                        let _ = self.host_db.with_tx_post_commit(
                            |tx| resolve_for_session_in_tx(tx, workspace_id, session_id),
                            |evt| {
                                if let Some(evt) = evt {
                                    self.events.publish_host(evt.clone());
                                }
                                Ok(())
                            },
                        );

                        Ok(Ok(reclaimed_bytes))
                    },
                )
            },
        )
    }

    pub fn archive_session(
        &self,
        req: CleanupSessionRequest,
    ) -> Result<CleanupSessionResponse, HostError> {
        self.cleanup_session(req, "archive")
    }
    pub fn delete_session(
        &self,
        req: CleanupSessionRequest,
    ) -> Result<CleanupSessionResponse, HostError> {
        self.cleanup_session(req, "delete")
    }

    fn cleanup_session(
        &self,
        req: CleanupSessionRequest,
        op: &str,
    ) -> Result<CleanupSessionResponse, HostError> {
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let session_id = require_text(&req.session_id, "session_id is required")?;
        let _admission = self.registry.admission.write().unwrap();
        let _terminal_fence = self.terminals.lock_session_cleanup_fence();
        let ws_db = self.registry.open(workspace_id)?;
        self.check_cleanup_allowed(&ws_db, session_id)?;
        let (session_rel_path, session_repo_ids) = ws_db.with_conn(|conn| {
            let rel: String = conn
                .query_row(
                    "SELECT session_rel_path FROM sessions WHERE session_id = ?1",
                    params![session_id],
                    |row| row.get(0),
                )
                .optional()?
                .ok_or_else(|| {
                    HostError::NotFound(format!("session '{session_id}' was not found"))
                })?;
            let mut stmt =
                conn.prepare("SELECT workspace_repo_id FROM session_repos WHERE session_id = ?1")?;
            let ids: Vec<String> = stmt
                .query_map(params![session_id], |row| row.get(0))?
                .collect::<Result<Vec<_>, _>>()?;
            Ok((rel, ids))
        })?;

        self.checkout_io_locks.with_session_layout_lock(
            workspace_id,
            session_id,
            || -> Result<_, HostError> {
                self.checkout_io_locks.with_repo_io_locks(
                    workspace_id,
                    session_id,
                    &session_repo_ids,
                    || -> Result<_, HostError> {
                        let session_dir = ws_db.workspace_dir().join(&session_rel_path);
                        validate_directory_prefix(ws_db.workspace_dir(), &session_dir)?;
                        if fs::symlink_metadata(&session_dir).is_ok() {
                            fs::remove_dir_all(&session_dir).with_context(|| {
                                format!("remove session directory {}", session_dir.display())
                            })?;
                        }
        let is_delete = op == "delete";
        let response = CleanupSessionResponse {
            session_id: session_id.to_owned(),
            cleanup_op: op.to_owned(),
            cleanup_phase: if is_delete {
                "deleted".to_owned()
            } else {
                "archived".to_owned()
            },
            deleted: is_delete,
            warnings: Vec::new(),
            artifacts: Vec::new(),
        };
        let (_, removed_artifacts) = ws_db.with_tx_post_commit(
            |tx| {
                let now = now_ms();
                let removed_artifacts = if req.delete_artifacts {
                    let artifacts = cleanup_artifacts(tx, Some(session_id), None)?;
                    delete_artifacts_in_tx(tx, &artifacts)?;
                    artifacts
                } else {
                    Vec::new()
                };
                let evt = if is_delete {
                    tx.execute(
                        "DELETE FROM main.stream_events WHERE scope IN (
                            SELECT 'conversation:' || conversation_id FROM conversations WHERE session_id = ?1
                         )",
                        params![session_id],
                    )?;
                    tx.execute("DELETE FROM main.sessions WHERE session_id = ?1", params![session_id])?;
                    append_stream_event(
                        tx,
                        &format!("workspace:{workspace_id}"),
                        "session_deleted",
                        &json!({ "session_id": session_id }),
                    )?
                } else {
                    tx.execute(
                        "UPDATE main.sessions
                         SET cleanup_op = 'archive', cleanup_phase = 'archived',
                             updated_at_ms = ?1
                         WHERE session_id = ?2",
                        params![now, session_id],
                    )?;
                    append_stream_event(
                        tx,
                        &format!("workspace:{workspace_id}"),
                        "session_archived",
                        &json!({ "session_id": session_id }),
                    )?
                };
                Ok((evt, removed_artifacts))
            },
            |(evt, _)| {
                self.events.publish_workspace(workspace_id, evt.clone());
                Ok(())
            },
        )?;
        remove_deleted_artifact_storage(&ws_db, &removed_artifacts);

        let _ = self.host_db.with_tx_post_commit(
            |tx| resolve_for_session_in_tx(tx, workspace_id, session_id),
            |evt| {
                if let Some(evt) = evt {
                    self.events.publish_host(evt.clone());
                }
                Ok(())
            },
        );

        Ok(response)
        })
        })
    }
}
