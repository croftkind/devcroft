use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

use anyhow::Result;
use devcroft_next_protocol::v1::EventEnvelope;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

use crate::{
    db::{
        WORKSPACE_DB_FILE, apply_migration, open_sqlite, query_high_water_seq, replay_stream_events,
    },
    error::{HostError, now_ms},
};

const WORKSPACE_SCHEMA_V1: &str = include_str!("../../migrations/workspace_0001.sql");
const WORKSPACE_SCHEMA_V2: &str = include_str!("../../migrations/workspace_0002.sql");
const WORKSPACE_SCHEMA_V3: &str = include_str!("../../migrations/workspace_0003.sql");
const WORKSPACE_SCHEMA_V4: &str = include_str!("../../migrations/workspace_0004.sql");
const WORKSPACE_SCHEMA_V5: &str = include_str!("../../migrations/workspace_0005.sql");
const WORKSPACE_SCHEMA_V6: &str = include_str!("../../migrations/workspace_0006.sql");
const WORKSPACE_SCHEMA_V7: &str = include_str!("../../migrations/workspace_0007.sql");
const WORKSPACE_SCHEMA_V8: &str = include_str!("../../migrations/workspace_0008.sql");
const WORKSPACE_SCHEMA_V9: &str = include_str!("../../migrations/workspace_0009.sql");
const WORKSPACE_SCHEMA_V10: &str = include_str!("../../migrations/workspace_0010.sql");

#[derive(Debug, Clone)]
pub struct AttemptCheckpointRow {
    pub attempt_id: String,
    pub workspace_repo_id: String,
    pub canonical_rel_path: String,
    pub before_ref: String,
    pub after_ref: Option<String>,
    pub before_oid: String,
    pub before_head_oid: String,
    pub after_oid: Option<String>,
    pub head_oid: Option<String>,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone)]
pub struct TaskRepoRow {
    pub task_id: String,
    pub workspace_repo_id: String,
    pub repo_name: String,
    pub discovery_rel_path: String,
    pub default_branch: String,
    pub strategy: String,
    pub canonical_rel_path: String,
    pub branch_name: String,
    pub base_ref: String,
    pub base_oid: String,
    pub checkout_phase: String,
    pub checkout_error: Option<String>,
    pub write_lock_attempt_id: Option<String>,
    pub updated_at_ms: i64,
}

pub struct WorkspaceDb {
    workspace_id: String,
    workspace_dir: PathBuf,
    conn: Mutex<Connection>,
}

impl WorkspaceDb {
    pub fn open(workspace_id: impl Into<String>, workspace_dir: PathBuf) -> Result<Self> {
        let db_path = workspace_dir.join(WORKSPACE_DB_FILE);
        let mut conn = open_sqlite(&db_path)?;
        let migration = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        apply_migration(&migration, 1, WORKSPACE_SCHEMA_V1)?;
        apply_migration(&migration, 2, WORKSPACE_SCHEMA_V2)?;
        apply_migration(&migration, 3, WORKSPACE_SCHEMA_V3)?;
        apply_migration(&migration, 4, WORKSPACE_SCHEMA_V4)?;
        apply_migration(&migration, 5, WORKSPACE_SCHEMA_V5)?;
        apply_migration(&migration, 6, WORKSPACE_SCHEMA_V6)?;
        apply_migration(&migration, 7, WORKSPACE_SCHEMA_V7)?;
        apply_migration(&migration, 8, WORKSPACE_SCHEMA_V8)?;
        apply_migration(&migration, 9, WORKSPACE_SCHEMA_V9)?;
        apply_migration(&migration, 10, WORKSPACE_SCHEMA_V10)?;
        migration.commit()?;
        Ok(Self {
            workspace_id: workspace_id.into(),
            workspace_dir,
            conn: Mutex::new(conn),
        })
    }

    pub fn workspace_id(&self) -> &str {
        &self.workspace_id
    }

    pub fn workspace_dir(&self) -> &Path {
        &self.workspace_dir
    }

    pub fn db_path(&self) -> PathBuf {
        self.workspace_dir.join(WORKSPACE_DB_FILE)
    }

    pub fn with_conn<F, T>(&self, f: F) -> Result<T, HostError>
    where
        F: FnOnce(&Connection) -> Result<T, HostError>,
    {
        let guard = self.conn.lock().expect("workspace.db lock");
        f(&guard)
    }

    pub fn with_tx<F, T>(&self, f: F) -> Result<T, HostError>
    where
        F: FnOnce(&Transaction<'_>) -> Result<T, HostError>,
    {
        let mut guard = self.conn.lock().expect("workspace.db lock");
        let tx = guard.transaction()?;
        let value = f(&tx)?;
        tx.commit()?;
        Ok(value)
    }

    /// Commits `f` and runs `post_commit` while still holding the `workspace.db` lock so live
    /// event broadcasts serialize strictly in SQLite commit and sequence order.
    pub fn with_tx_post_commit<F, P, T>(&self, f: F, post_commit: P) -> Result<T, HostError>
    where
        F: FnOnce(&Transaction<'_>) -> Result<T, HostError>,
        P: FnOnce(&T) -> Result<(), HostError>,
    {
        let mut guard = self.conn.lock().expect("workspace.db lock");
        let tx = guard.transaction()?;
        let value = f(&tx)?;
        tx.commit()?;
        post_commit(&value)?;
        Ok(value)
    }

    pub fn has_workspace_meta(&self) -> Result<bool, HostError> {
        self.with_conn(|conn| {
            let exists: Option<i64> = conn
                .query_row("SELECT 1 FROM workspace_meta LIMIT 1", [], |row| row.get(0))
                .optional()?;
            Ok(exists.is_some())
        })
    }

    pub fn profile_id(&self) -> Result<Option<String>, HostError> {
        self.with_conn(|conn| {
            let profile_id: Option<String> = conn
                .query_row("SELECT profile_id FROM workspace_meta LIMIT 1", [], |row| {
                    row.get(0)
                })
                .optional()?;
            Ok(profile_id)
        })
    }

    pub fn has_active_attempts(&self) -> Result<bool, HostError> {
        self.with_conn(|conn| {
            let exists: Option<i64> = conn
                .query_row(
                    "SELECT 1 FROM attempts
                     WHERE status IN ('dispatching', 'running', 'waiting_for_input', 'cancelling', 'uncertain')
                     LIMIT 1",
                    [],
                    |row| row.get(0),
                )
                .optional()?;
            Ok(exists.is_some())
        })
    }

    pub fn has_active_attempts_for_task(&self, task_id: &str) -> Result<bool, HostError> {
        self.with_conn(|conn| has_active_attempts_for_task_conn(conn, task_id))
    }

    pub fn has_root_writable_attempt_for_task(&self, task_id: &str) -> Result<bool, HostError> {
        let task_repos_dir = self.workspace_dir.join("tasks").join(task_id).join("repos");
        self.with_conn(|conn| {
            has_root_writable_attempt_for_task_conn(conn, task_id, &task_repos_dir)
        })
    }

    pub fn has_active_attempts_for_repo(
        &self,
        workspace_repo_id: &str,
        repo_name: &str,
    ) -> Result<bool, HostError> {
        self.with_conn(|conn| {
            let locked: Option<i64> = conn
                .query_row(
                    "SELECT 1 FROM task_repos
                     WHERE workspace_repo_id = ?1 AND write_lock_attempt_id IS NOT NULL
                     LIMIT 1",
                    params![workspace_repo_id],
                    |row| row.get(0),
                )
                .optional()?;
            if locked.is_some() {
                return Ok(true);
            }

            let mut stmt = conn.prepare(
                "SELECT a.locked_repos_json, c.kind
                 FROM attempts a
                 JOIN work_requests wr ON wr.request_id = a.request_id
                 JOIN conversations c ON c.conversation_id = wr.conversation_id
                 WHERE a.status IN ('dispatching', 'running', 'waiting_for_input', 'cancelling', 'uncertain')",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let locked_json: String = row.get(0)?;
                let kind: String = row.get(1)?;
                if kind == "workspace_chat" {
                    return Ok(true);
                }
                if let Ok(locked_repos) = serde_json::from_str::<Vec<String>>(&locked_json) {
                    if locked_repos
                        .iter()
                        .any(|item| item == workspace_repo_id || item == repo_name)
                    {
                        return Ok(true);
                    }
                }
            }
            Ok(false)
        })
    }

    pub fn list_task_repos(&self, task_id: &str) -> Result<Vec<TaskRepoRow>, HostError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT tr.task_id, tr.workspace_repo_id, wr.repo_name, wr.discovery_rel_path,
                        wr.default_branch, tr.strategy, tr.canonical_rel_path, tr.branch_name,
                        tr.base_ref, tr.base_oid, tr.checkout_phase, tr.checkout_error,
                        tr.write_lock_attempt_id, tr.updated_at_ms
                 FROM task_repos tr
                 JOIN workspace_repos wr ON wr.workspace_repo_id = tr.workspace_repo_id
                 WHERE tr.task_id = ?1
                 ORDER BY wr.repo_name ASC",
            )?;
            let mut rows = stmt.query(params![task_id])?;
            let mut out = Vec::new();
            while let Some(row) = rows.next()? {
                out.push(TaskRepoRow {
                    task_id: row.get(0)?,
                    workspace_repo_id: row.get(1)?,
                    repo_name: row.get(2)?,
                    discovery_rel_path: row.get(3)?,
                    default_branch: row.get(4)?,
                    strategy: row.get(5)?,
                    canonical_rel_path: row.get(6)?,
                    branch_name: row.get(7)?,
                    base_ref: row.get(8)?,
                    base_oid: row.get(9)?,
                    checkout_phase: row.get(10)?,
                    checkout_error: row.get(11)?,
                    write_lock_attempt_id: row.get(12)?,
                    updated_at_ms: row.get(13)?,
                });
            }
            Ok(out)
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_task_repo(
        &self,
        task_id: &str,
        workspace_repo_id: &str,
        strategy: &str,
        canonical_rel_path: &str,
        branch_name: &str,
        base_ref: &str,
        base_oid: &str,
        checkout_phase: &str,
        checkout_error: Option<&str>,
    ) -> Result<(), HostError> {
        let now = now_ms();
        self.with_tx(|tx| {
            tx.execute(
                "INSERT INTO task_repos (
                     task_id, workspace_repo_id, strategy, canonical_rel_path, branch_name,
                     base_ref, base_oid, checkout_phase, checkout_error, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                 ON CONFLICT(task_id, workspace_repo_id) DO UPDATE SET
                     strategy = excluded.strategy,
                     canonical_rel_path = excluded.canonical_rel_path,
                     branch_name = excluded.branch_name,
                     base_ref = excluded.base_ref,
                     base_oid = excluded.base_oid,
                     checkout_phase = excluded.checkout_phase,
                     checkout_error = excluded.checkout_error,
                     updated_at_ms = excluded.updated_at_ms",
                params![
                    task_id,
                    workspace_repo_id,
                    strategy,
                    canonical_rel_path,
                    branch_name,
                    base_ref,
                    base_oid,
                    checkout_phase,
                    checkout_error,
                    now
                ],
            )?;
            tx.execute(
                "UPDATE tasks SET updated_at_ms = ?1 WHERE task_id = ?2",
                params![now, task_id],
            )?;
            Ok(())
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_attempt_checkpoint_before(
        &self,
        attempt_id: &str,
        workspace_repo_id: &str,
        canonical_rel_path: &str,
        before_ref: &str,
        before_oid: &str,
        before_head_oid: &str,
    ) -> Result<(), HostError> {
        self.with_tx(|tx| {
            tx.execute(
                "INSERT INTO attempt_checkpoints (
                     attempt_id, workspace_repo_id, canonical_rel_path,
                     before_ref, before_oid, before_head_oid, created_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(attempt_id, workspace_repo_id) DO UPDATE SET
                     before_ref = excluded.before_ref,
                     before_oid = excluded.before_oid,
                     before_head_oid = excluded.before_head_oid",
                params![
                    attempt_id,
                    workspace_repo_id,
                    canonical_rel_path,
                    before_ref,
                    before_oid,
                    before_head_oid,
                    now_ms()
                ],
            )?;
            Ok(())
        })
    }

    pub fn record_attempt_checkpoint_after(
        &self,
        attempt_id: &str,
        workspace_repo_id: &str,
        after_ref: &str,
        after_oid: &str,
        head_oid: &str,
    ) -> Result<(), HostError> {
        self.with_tx(|tx| {
            let updated = tx.execute(
                "UPDATE attempt_checkpoints
                 SET after_ref = ?1, after_oid = ?2, head_oid = ?3
                 WHERE attempt_id = ?4 AND workspace_repo_id = ?5",
                params![after_ref, after_oid, head_oid, attempt_id, workspace_repo_id],
            )?;
            if updated == 0 {
                return Err(HostError::NotFound(format!(
                    "checkpoint baseline missing for attempt '{attempt_id}' repo '{workspace_repo_id}'"
                )));
            }
            Ok(())
        })
    }

    pub fn list_attempt_checkpoints(
        &self,
        attempt_id: &str,
    ) -> Result<Vec<AttemptCheckpointRow>, HostError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT attempt_id, workspace_repo_id, canonical_rel_path,
                        before_ref, after_ref, before_oid, before_head_oid,
                        after_oid, head_oid, created_at_ms
                 FROM attempt_checkpoints
                 WHERE attempt_id = ?1
                 ORDER BY workspace_repo_id ASC",
            )?;
            let rows = stmt
                .query_map(params![attempt_id], |row| {
                    Ok(AttemptCheckpointRow {
                        attempt_id: row.get(0)?,
                        workspace_repo_id: row.get(1)?,
                        canonical_rel_path: row.get(2)?,
                        before_ref: row.get(3)?,
                        after_ref: row.get(4)?,
                        before_oid: row.get(5)?,
                        before_head_oid: row.get(6)?,
                        after_oid: row.get(7)?,
                        head_oid: row.get(8)?,
                        created_at_ms: row.get(9)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    pub fn replay_events(
        &self,
        scope: &str,
        after_seq: i64,
    ) -> Result<(bool, Vec<EventEnvelope>), HostError> {
        self.with_conn(|conn| replay_stream_events(conn, scope, after_seq))
    }

    pub fn high_water_seq(&self) -> Result<i64, HostError> {
        self.with_conn(query_high_water_seq)
    }
}

pub fn has_active_attempts_for_task_conn(
    conn: &Connection,
    task_id: &str,
) -> Result<bool, HostError> {
    let exists: Option<i64> = conn
        .query_row(
            "SELECT 1
             FROM attempts a
             JOIN work_requests wr ON wr.request_id = a.request_id
             JOIN conversations c ON c.conversation_id = wr.conversation_id
             WHERE c.task_id = ?1
               AND a.status IN ('dispatching', 'running', 'waiting_for_input', 'cancelling', 'uncertain')
             LIMIT 1",
            params![task_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(exists.is_some())
}

pub fn has_root_writable_attempt_for_task_conn(
    conn: &Connection,
    task_id: &str,
    task_repos_dir: &Path,
) -> Result<bool, HostError> {
    let expected_canonical =
        std::fs::canonicalize(task_repos_dir).unwrap_or_else(|_| task_repos_dir.to_path_buf());
    let mut stmt = conn.prepare(
        "SELECT a.cwd, a.locked_repos_json
         FROM attempts a
         JOIN work_requests wr ON wr.request_id = a.request_id
         JOIN conversations c ON c.conversation_id = wr.conversation_id
         WHERE c.task_id = ?1
           AND a.status IN ('dispatching', 'running', 'waiting_for_input', 'cancelling', 'uncertain')",
    )?;
    let mut rows = stmt.query(params![task_id])?;
    while let Some(row) = rows.next()? {
        let cwd: String = row.get(0)?;
        let locked_json: String = row.get(1)?;
        let locked_repos: Vec<String> = serde_json::from_str(&locked_json).unwrap_or_default();
        if locked_repos.is_empty() {
            continue;
        }
        let cwd_path = PathBuf::from(&cwd);
        let cwd_canonical = std::fs::canonicalize(&cwd_path).unwrap_or(cwd_path);
        if cwd_canonical == expected_canonical || cwd == task_repos_dir.to_string_lossy() {
            return Ok(true);
        }
    }
    Ok(false)
}
