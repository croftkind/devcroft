pub mod host_db;
pub mod workspace_db;

use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::{Context, Result};
use devcroft_next_protocol::v1::EventEnvelope;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use tokio::sync::broadcast;

use crate::error::{HostError, event_ring_size, now_ms};

pub use host_db::HostDb;
pub use workspace_db::{AttemptCheckpointRow, SessionRepoRow, WorkspaceDb};

pub const WORKSPACE_CREATION_MARKER: &str = ".devcroft-workspace-creation";
pub const WORKSPACE_DB_FILE: &str = "workspace.db";
pub(crate) const AGENT_SESSIONS_CHANGED: &str = "agent_sessions_changed";
pub(crate) const AGENT_INBOX_SCOPE: &str = "inbox";

pub fn open_sqlite(path: &Path) -> Result<Connection> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("create database parent {}", parent.display()))?;
    }
    let conn = Connection::open(path).with_context(|| format!("open sqlite {}", path.display()))?;
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA foreign_keys = ON;
         PRAGMA synchronous = NORMAL;",
    )?;
    Ok(conn)
}

pub fn apply_migration(conn: &Connection, version: i64, sql: &str) -> Result<()> {
    conn.execute(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
             version INTEGER PRIMARY KEY,
             applied_at_ms INTEGER NOT NULL
         )",
        [],
    )?;
    let applied: Option<i64> = conn
        .query_row(
            "SELECT version FROM schema_migrations WHERE version = ?1",
            params![version],
            |row| row.get(0),
        )
        .optional()?;
    if applied.is_some() {
        return Ok(());
    }
    conn.execute_batch(sql)
        .with_context(|| format!("apply sqlite migration v{version}"))?;
    conn.execute(
        "INSERT INTO schema_migrations (version, applied_at_ms) VALUES (?1, ?2)",
        params![version, now_ms()],
    )?;
    Ok(())
}

pub fn lookup_receipt(
    conn: &Connection,
    command_id: &str,
    command_kind: &str,
    payload_hash: &str,
) -> Result<Option<String>, HostError> {
    let existing: Option<(String, String, String)> = conn
        .query_row(
            "SELECT command_kind, payload_hash, response_json
             FROM command_receipts
             WHERE command_id = ?1",
            params![command_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((existing_kind, existing_hash, response_json)) = existing else {
        return Ok(None);
    };
    if existing_kind != command_kind || existing_hash != payload_hash {
        return Err(HostError::CommandConflict(format!(
            "command_id '{command_id}' was already used with a different request payload"
        )));
    }
    Ok(Some(response_json))
}

pub fn insert_receipt(
    tx: &Transaction<'_>,
    command_id: &str,
    command_kind: &str,
    payload_hash: &str,
    response_json: &str,
) -> Result<(), HostError> {
    tx.execute(
        "INSERT INTO command_receipts (command_id, command_kind, payload_hash, response_json, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![command_id, command_kind, payload_hash, response_json, now_ms()],
    )?;
    Ok(())
}

pub fn append_stream_event(
    tx: &Transaction<'_>,
    scope: &str,
    kind: &str,
    payload: &serde_json::Value,
) -> Result<EventEnvelope, HostError> {
    let payload_json = serde_json::to_string(payload)?;
    tx.execute(
        "INSERT INTO stream_events (scope, kind, payload_json, created_at_ms)
         VALUES (?1, ?2, ?3, ?4)",
        params![scope, kind, payload_json, now_ms()],
    )?;
    let seq = tx.last_insert_rowid();
    let ring = event_ring_size();
    let cutoff = seq - ring;
    let prune_interval = (ring / 8).clamp(1, 64);
    if cutoff > 0 && seq % prune_interval == 0 {
        tx.execute("DELETE FROM stream_events WHERE seq <= ?1", params![cutoff])?;
    }
    Ok(EventEnvelope {
        seq,
        scope: scope.to_owned(),
        kind: kind.to_owned(),
        payload_json,
        resnapshot_required: false,
    })
}

pub fn replay_stream_events(
    conn: &Connection,
    scope: &str,
    after_seq: i64,
) -> Result<(bool, Vec<EventEnvelope>), HostError> {
    let min_seq: Option<i64> =
        conn.query_row("SELECT MIN(seq) FROM stream_events", [], |row| row.get(0))?;
    if after_seq > 0 {
        if let Some(min_retained) = min_seq {
            if after_seq + 1 < min_retained {
                return Ok((true, Vec::new()));
            }
        }
    }

    let mut events = Vec::new();
    if scope.is_empty() || scope == "*" {
        let mut stmt = conn.prepare(
            "SELECT seq, scope, kind, payload_json
             FROM stream_events
             WHERE seq > ?1
             ORDER BY seq ASC",
        )?;
        let mut rows = stmt.query(params![after_seq])?;
        while let Some(row) = rows.next()? {
            events.push(EventEnvelope {
                seq: row.get(0)?,
                scope: row.get(1)?,
                kind: row.get(2)?,
                payload_json: row.get(3)?,
                resnapshot_required: false,
            });
        }
    } else if let Some(prefix) = scope.strip_suffix('*') {
        let escaped = prefix
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        let pattern = format!("{escaped}%");
        let mut stmt = conn.prepare(
            "SELECT seq, scope, kind, payload_json
             FROM stream_events
             WHERE seq > ?1 AND scope LIKE ?2 ESCAPE '\\'
             ORDER BY seq ASC",
        )?;
        let mut rows = stmt.query(params![after_seq, pattern])?;
        while let Some(row) = rows.next()? {
            events.push(EventEnvelope {
                seq: row.get(0)?,
                scope: row.get(1)?,
                kind: row.get(2)?,
                payload_json: row.get(3)?,
                resnapshot_required: false,
            });
        }
    } else {
        let mut stmt = conn.prepare(
            "SELECT seq, scope, kind, payload_json
             FROM stream_events
             WHERE seq > ?1 AND scope = ?2
             ORDER BY seq ASC",
        )?;
        let mut rows = stmt.query(params![after_seq, scope])?;
        while let Some(row) = rows.next()? {
            events.push(EventEnvelope {
                seq: row.get(0)?,
                scope: row.get(1)?,
                kind: row.get(2)?,
                payload_json: row.get(3)?,
                resnapshot_required: false,
            });
        }
    }
    Ok((false, events))
}

pub fn query_high_water_seq(conn: &Connection) -> Result<i64, HostError> {
    let seq: Option<i64> =
        conn.query_row("SELECT MAX(seq) FROM stream_events", [], |row| row.get(0))?;
    Ok(seq.unwrap_or(0))
}

pub fn scope_matches(subscribed_scope: &str, event_scope: &str) -> bool {
    if subscribed_scope.is_empty() || subscribed_scope == "*" {
        return true;
    }
    if let Some(prefix) = subscribed_scope.strip_suffix('*') {
        return event_scope.starts_with(prefix);
    }
    subscribed_scope == event_scope
}

/// Shared live event bus connecting every durable `stream_events` producer
/// (`ProfileManager`, `WorkspaceManager`, `InboxManager`, `ThreadManager`)
/// to active `SubscribeEvents` and `SubscribeInboxFeed` subscribers.
pub struct EventBus {
    host_tx: broadcast::Sender<EventEnvelope>,
    workspace_txs: Mutex<HashMap<String, broadcast::Sender<EventEnvelope>>>,
}

impl EventBus {
    pub fn new() -> Arc<Self> {
        let (host_tx, _) = broadcast::channel(512);
        Arc::new(Self {
            host_tx,
            workspace_txs: Mutex::new(HashMap::new()),
        })
    }

    pub fn publish_host(&self, event: EventEnvelope) {
        let should_notify_sessions = matches!(
            event.kind.as_str(),
            "attempt_started"
                | "attempt_acknowledged"
                | "attempt_background_running"
                | "attempt_running"
                | "attempt_cancelling"
                | "attempt_uncertain"
                | "attempt_settled"
                | "runtime_request_created"
                | "runtime_request_answered"
                | "general_chat_deleted"
        );
        let _ = self.host_tx.send(event);
        if should_notify_sessions {
            let _ = self.host_tx.send(EventEnvelope {
                seq: 0,
                scope: AGENT_INBOX_SCOPE.to_owned(),
                kind: AGENT_SESSIONS_CHANGED.to_owned(),
                payload_json: "{}".to_owned(),
                resnapshot_required: false,
            });
        }
    }

    pub fn publish_workspace(&self, workspace_id: &str, event: EventEnvelope) {
        if matches!(
            event.kind.as_str(),
            "attempt_started"
                | "attempt_acknowledged"
                | "attempt_background_running"
                | "attempt_running"
                | "attempt_cancelling"
                | "attempt_uncertain"
                | "attempt_settled"
                | "runtime_request_created"
                | "runtime_request_answered"
                | "session_repo_locks_changed"
        ) {
            self.publish_host(EventEnvelope {
                seq: 0,
                scope: AGENT_INBOX_SCOPE.to_owned(),
                kind: AGENT_SESSIONS_CHANGED.to_owned(),
                payload_json: "{}".to_owned(),
                resnapshot_required: false,
            });
        }
        let sender = self.workspace_sender(workspace_id);
        let _ = sender.send(event);
    }

    pub fn subscribe_host(&self) -> broadcast::Receiver<EventEnvelope> {
        self.host_tx.subscribe()
    }

    pub fn subscribe_workspace(&self, workspace_id: &str) -> broadcast::Receiver<EventEnvelope> {
        self.workspace_sender(workspace_id).subscribe()
    }

    pub fn remove_workspace(&self, workspace_id: &str) {
        self.workspace_txs
            .lock()
            .expect("workspace event channels lock")
            .remove(workspace_id);
    }

    fn workspace_sender(&self, workspace_id: &str) -> broadcast::Sender<EventEnvelope> {
        let mut guard = self
            .workspace_txs
            .lock()
            .expect("workspace event channels lock");
        guard
            .entry(workspace_id.to_owned())
            .or_insert_with(|| broadcast::channel(512).0)
            .clone()
    }
}

pub struct WorkspaceScan {
    pub opened: Vec<Arc<WorkspaceDb>>,
    pub failed: Vec<(String, HostError)>,
}

impl WorkspaceScan {
    fn into_opened(self) -> Result<Vec<Arc<WorkspaceDb>>, HostError> {
        if !self.failed.is_empty() {
            let detail = self
                .failed
                .iter()
                .map(|(id, err)| format!("{id} ({err})"))
                .collect::<Vec<_>>()
                .join(", ");
            return Err(HostError::FailedPrecondition(format!(
                "unable to inspect all workspaces: {detail}"
            )));
        }
        Ok(self.opened)
    }
}

pub struct WorkspaceRegistry {
    // Admission and cleanup share a fence across the host and workspace databases.
    pub(crate) admission: std::sync::RwLock<()>,
    data_root: PathBuf,
    host_db: Arc<HostDb>,
    open_dbs: Mutex<HashMap<String, Arc<WorkspaceDb>>>,
}

impl WorkspaceRegistry {
    pub fn new(data_root: PathBuf, host_db: Arc<HostDb>) -> Self {
        Self {
            data_root,
            host_db,
            admission: Default::default(),
            open_dbs: Mutex::new(HashMap::new()),
        }
    }

    pub fn data_root(&self) -> &Path {
        &self.data_root
    }

    pub fn workspaces_root(&self) -> PathBuf {
        self.data_root.join("workspaces")
    }

    pub fn workspace_dir(&self, workspace_id: &str) -> Result<PathBuf, HostError> {
        validate_workspace_id(workspace_id)?;
        Ok(self.workspaces_root().join(workspace_id))
    }

    /// Scans `<data-root>/workspaces/*/workspace.db`, skipping pending deletions and
    /// unpublished creations (while still inspecting committed receipt-backed workspaces
    /// even if a crash-left creation marker remains), and surfacing any unreadable/corrupt
    /// existing `workspace.db` in `WorkspaceScan::failed` rather than silently omitting it.
    pub fn scan_workspaces(&self) -> Result<WorkspaceScan, HostError> {
        let (deleting, committed_creations) = self.host_db.with_conn(|conn| {
            Ok((
                host_db::query_pending_workspace_deletion_ids(conn)?,
                host_db::query_committed_creation_workspace_ids(conn)?,
            ))
        })?;
        self.scan_workspaces_with_state(&deleting, &committed_creations)
    }

    /// Same as [`scan_workspaces`], accepting already-loaded `deleting_ids` and
    /// `committed_creation_ids` so callers inside a `host.db` transaction never re-lock `host.db`.
    pub fn scan_workspaces_with_state(
        &self,
        deleting_ids: &HashSet<String>,
        committed_creation_ids: &HashSet<String>,
    ) -> Result<WorkspaceScan, HostError> {
        let workspaces_root = self.workspaces_root();
        let entries = match fs::read_dir(&workspaces_root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(WorkspaceScan {
                    opened: Vec::new(),
                    failed: Vec::new(),
                });
            }
            Err(error) => return Err(error.into()),
        };

        let mut candidates = Vec::new();
        for entry in entries {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let Some(workspace_id) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if validate_workspace_id(&workspace_id).is_err() {
                continue;
            }
            if deleting_ids.contains(&workspace_id) {
                continue;
            }
            candidates.push((workspace_id, entry.path()));
        }
        candidates.sort_by(|a, b| a.0.cmp(&b.0));

        let mut opened = Vec::new();
        let mut failed = Vec::new();
        for (workspace_id, dir) in candidates {
            let is_committed_creation = committed_creation_ids.contains(&workspace_id);
            // Unpublished creations carry `.devcroft-workspace-creation` until host.db commits.
            // If host.db ALREADY committed a creation receipt for this workspace, never skip it
            // even if a crash-left marker remains on disk.
            match fs::symlink_metadata(dir.join(WORKSPACE_CREATION_MARKER)) {
                Ok(_) if !is_committed_creation => continue,
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => {
                    failed.push((workspace_id, error.into()));
                    continue;
                }
            }

            // Unmanaged folders without a `workspace.db` file are ignored unless host.db
            // committed a creation receipt for them.
            match fs::symlink_metadata(dir.join(WORKSPACE_DB_FILE)) {
                Ok(meta) if meta.is_file() => {}
                Ok(_) => {
                    failed.push((
                        workspace_id,
                        HostError::FailedPrecondition(
                            "workspace.db is not a regular file".to_owned(),
                        ),
                    ));
                    continue;
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound && !is_committed_creation => {
                    continue;
                }
                Err(error) => {
                    failed.push((workspace_id, error.into()));
                    continue;
                }
            }

            match self.open_cached_or_load(&workspace_id, &dir) {
                Ok(db) => match db.has_workspace_meta() {
                    Ok(true) => opened.push(db),
                    Ok(false) => {
                        self.evict(&workspace_id);
                        failed.push((
                            workspace_id,
                            HostError::FailedPrecondition(
                                "workspace.db is missing workspace_meta".to_owned(),
                            ),
                        ));
                    }
                    Err(error) => {
                        self.evict(&workspace_id);
                        failed.push((workspace_id, error));
                    }
                },
                Err(error) => {
                    self.evict(&workspace_id);
                    failed.push((workspace_id, error));
                }
            }
        }

        Ok(WorkspaceScan { opened, failed })
    }

    /// Opens every existing workspace DB, failing with `FailedPrecondition` if any
    /// workspace DB on disk cannot be read (used by guards that require a complete scan).
    pub fn open_all_strict_with_state(
        &self,
        deleting_ids: &HashSet<String>,
        committed_creation_ids: &HashSet<String>,
    ) -> Result<Vec<Arc<WorkspaceDb>>, HostError> {
        let scan = self.scan_workspaces_with_state(deleting_ids, committed_creation_ids)?;
        scan.into_opened()
    }

    /// Task-only workspaces cannot run agents or receive Git config updates.
    /// Destructive operations still require a complete, strict scan.
    pub(crate) fn open_session_workspaces(
        &self,
        deleting_ids: &HashSet<String>,
        committed_creation_ids: &HashSet<String>,
    ) -> Result<Vec<Arc<WorkspaceDb>>, HostError> {
        let mut scan = self.scan_workspaces_with_state(deleting_ids, committed_creation_ids)?;
        scan.failed.retain(|(_, err)| {
            !matches!(err, HostError::Internal(source) if source.is::<workspace_db::PreSessionWorkspace>())
        });
        scan.into_opened()
    }

    pub fn open(&self, workspace_id: &str) -> Result<Arc<WorkspaceDb>, HostError> {
        let dir = self.workspace_dir(workspace_id)?;
        if self.host_db.is_workspace_deleting(workspace_id)? {
            self.evict(workspace_id);
            return Err(HostError::NotFound(format!(
                "workspace '{workspace_id}' is being deleted"
            )));
        }
        if fs::symlink_metadata(dir.join(WORKSPACE_CREATION_MARKER)).is_ok()
            && !self
                .host_db
                .committed_creation_workspace_ids()?
                .contains(workspace_id)
        {
            return Err(HostError::NotFound(format!(
                "workspace '{workspace_id}' was not found"
            )));
        }
        if !fs::symlink_metadata(dir.join(WORKSPACE_DB_FILE)).is_ok_and(|m| m.is_file()) {
            self.evict(workspace_id);
            return Err(HostError::NotFound(format!(
                "workspace '{workspace_id}' was not found"
            )));
        }
        let db = self.open_cached_or_load(workspace_id, &dir)?;
        if !db.has_workspace_meta()? {
            self.evict(workspace_id);
            return Err(HostError::NotFound(format!(
                "workspace '{workspace_id}' was not found"
            )));
        }
        Ok(db)
    }

    pub fn register(&self, workspace_id: String, db: Arc<WorkspaceDb>) {
        self.open_dbs
            .lock()
            .expect("workspace registry lock")
            .insert(workspace_id, db);
    }

    pub fn evict(&self, workspace_id: &str) -> Option<Arc<WorkspaceDb>> {
        self.open_dbs
            .lock()
            .expect("workspace registry lock")
            .remove(workspace_id)
    }

    fn open_cached_or_load(
        &self,
        workspace_id: &str,
        dir: &Path,
    ) -> Result<Arc<WorkspaceDb>, HostError> {
        if let Some(existing) = self
            .open_dbs
            .lock()
            .expect("workspace registry lock")
            .get(workspace_id)
            .cloned()
        {
            return Ok(existing);
        }
        let opened = Arc::new(WorkspaceDb::open(workspace_id, dir.to_path_buf())?);
        let mut guard = self.open_dbs.lock().expect("workspace registry lock");
        Ok(guard
            .entry(workspace_id.to_owned())
            .or_insert_with(|| Arc::clone(&opened))
            .clone())
    }
}

pub fn validate_workspace_id(workspace_id: &str) -> Result<(), HostError> {
    if workspace_id.is_empty()
        || workspace_id.contains('/')
        || workspace_id.contains('\\')
        || workspace_id == "."
        || workspace_id == ".."
        || workspace_id.chars().any(char::is_control)
    {
        return Err(HostError::InvalidArgument(format!(
            "invalid workspace_id '{workspace_id}'"
        )));
    }
    Ok(())
}

/// Live metadata belongs to this host connection. Only the execution owner survives restart.
fn init_background_tasks(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TEMP TABLE background_tasks (
        conversation_id TEXT NOT NULL, task_id TEXT NOT NULL, kind TEXT NOT NULL,
        title TEXT NOT NULL, detail TEXT NOT NULL, started_at_ms INTEGER NOT NULL,
        PRIMARY KEY(conversation_id,task_id))",
    )?;
    Ok(())
}
