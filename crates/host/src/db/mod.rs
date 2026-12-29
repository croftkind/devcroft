pub mod host_db;
pub mod workspace;

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::{Context, Result};
use devcroft_protocol::v1::EventEnvelope;
use rusqlite::{Connection, Transaction, params};
use tokio::sync::broadcast;

use crate::error::{HostError, event_ring_size, now_ms};

pub use host_db::HostDb;
pub use workspace::{AttemptCheckpointRow, SessionRepoRow, WorkspaceDb};

pub const WORKSPACE_CREATION_MARKER: &str = ".devcroft-workspace-creation";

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

// Each handle sees only its workspace, or the general conversation scope for the host.
// Reads use connection-local views. Writes explicitly address main so SQLite retains
// normal row counts, UPSERT, RETURNING and foreign-key semantics.
pub fn configure_scope(conn: &Connection, workspace: Option<&str>) -> Result<()> {
    bind_scope(conn, workspace)?;
    install_views(conn)
}

// rusqlite callbacks must be Send. The pool owns each connection exclusively
// while changing its scope or executing SQL, so this mutex is uncontended.
type Scope = Arc<Mutex<Option<String>>>;

fn bind_scope(conn: &Connection, workspace: Option<&str>) -> rusqlite::Result<Scope> {
    let scope = Arc::new(Mutex::new(workspace.map(str::to_owned)));
    let current = scope.clone();
    conn.create_scalar_function(
        "current_workspace",
        0,
        rusqlite::functions::FunctionFlags::SQLITE_UTF8
            | rusqlite::functions::FunctionFlags::SQLITE_INNOCUOUS,
        move |_| Ok(current.lock().expect("workspace scope").clone()),
    )?;
    Ok(scope)
}

fn install_views(conn: &Connection) -> Result<()> {
    for table in [
        "workspace_cleanup_policies",
        "workspace_repos",
        "sessions",
        "session_repos",
        "checkout_sources",
        "tasks",
        "task_images",
        "session_tasks",
        "pull_requests",
        "task_pull_requests",
        "conversations",
        "task_comments",
        "delegations",
        "attempt_checkpoints",
        "timeline_items",
        "native_sessions",
        "runtime_requests",
        "artifacts",
        "artifact_revisions",
        "command_receipts",
        "artifact_revision_assets",
        "session_artifacts",
        "task_artifacts",
        "pr_draft_comments",
        "pr_watch_rules",
        "stream_events",
        "work_requests",
        "attempts",
    ] {
        conn.execute_batch(&format!(
            "CREATE TEMP VIEW {table} AS SELECT rowid AS rowid, * FROM main.{table}
            WHERE workspace_id IS current_workspace();"
        ))?;
        if table != "stream_events" && !conn.is_readonly("main")? {
            for op in ["UPDATE", "DELETE"] {
                conn.execute_batch(&format!("CREATE TEMP TRIGGER scope_{op}_{table} BEFORE {op} ON main.{table}
                    WHEN OLD.workspace_id IS NOT current_workspace()
                    AND (OLD.workspace_id IS NULL OR EXISTS (SELECT 1 FROM workspaces WHERE workspace_id=OLD.workspace_id))
                    BEGIN SELECT RAISE(IGNORE); END;"))?;
            }
        }
    }
    conn.execute_batch("CREATE TEMP VIEW checkout_repos AS
        SELECT c.checkout_id AS workspace_repo_id, c.checkout_name AS repo_name,
               c.source_repo_id, w.discovery_rel_path, w.default_branch, w.clone_url, w.removed_at_ms
        FROM checkout_sources c JOIN workspace_repos w ON w.workspace_repo_id = c.source_repo_id")?;
    conn.execute_batch("CREATE TEMP VIEW workspace_meta AS SELECT * FROM main.workspaces WHERE workspace_id IS current_workspace()")?;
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
        "INSERT INTO main.stream_events (scope, kind, payload_json, created_at_ms, workspace_id)
         VALUES (?1, ?2, ?3, ?4, CASE WHEN ?1 LIKE 'host:%' THEN NULL ELSE current_workspace() END)",
        params![scope, kind, payload_json, now_ms()],
    )?;
    let seq = tx.last_insert_rowid();
    static RING: std::sync::LazyLock<i64> = std::sync::LazyLock::new(event_ring_size);
    let interval = (*RING / 8).clamp(1, 64);
    // Use the inserted row's scope: workspace transactions can also emit host events.
    let (workspace, pending): (String, i64) = tx
        .prepare_cached(
            "INSERT INTO stream_retention(scope_key, pending)
         SELECT COALESCE(workspace_id, ''), 1 % ?2 FROM main.stream_events WHERE seq = ?1
         ON CONFLICT(scope_key) DO UPDATE SET pending = (pending + 1) % ?2
         RETURNING scope_key, pending",
        )?
        .query_row(params![seq, interval], |r| Ok((r.get(0)?, r.get(1)?)))?;
    if pending == 0 {
        let cutoff: Option<i64> = tx
            .prepare_cached(
                "SELECT (SELECT seq FROM main.stream_events WHERE workspace_id IS NULLIF(?1, '')
                     ORDER BY seq DESC LIMIT 1 OFFSET ?2)",
            )?
            .query_row(params![workspace, *RING], |r| r.get(0))?;
        if let Some(cutoff) = cutoff {
            tx.execute(
                "DELETE FROM main.stream_events WHERE workspace_id IS NULLIF(?1, '') AND seq <= ?2",
                params![workspace, cutoff],
            )?;
            tx.execute(
                "UPDATE stream_retention SET pruned_through = ?2 WHERE scope_key = ?1",
                params![workspace, cutoff],
            )?;
        }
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
    if after_seq > 0
        && conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM stream_retention
         WHERE scope_key = COALESCE(current_workspace(), '') AND pruned_through > ?1)",
            [after_seq],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Ok((true, Vec::new()));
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
        conn.query_row("SELECT MAX(seq) FROM main.stream_events", [], |row| {
            row.get(0)
        })?;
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
        if workspace_id.is_empty() {
            return self.publish_host(event);
        }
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

pub struct WorkspaceRegistry {
    // Admission and cleanup share a fence across the host and workspace databases.
    pub(crate) admission: std::sync::RwLock<()>,
    data_root: PathBuf,
    host_db: Arc<HostDb>,
}

impl WorkspaceRegistry {
    pub fn new(data_root: PathBuf, host_db: Arc<HostDb>) -> Self {
        Self {
            data_root,
            host_db,
            admission: Default::default(),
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

    pub fn list(&self) -> Result<Vec<Arc<WorkspaceDb>>, HostError> {
        self.host_db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT workspace_id FROM workspaces
                WHERE workspace_id NOT IN (SELECT workspace_id FROM workspace_deletions)
                ORDER BY workspace_id",
            )?;
            stmt.query_map([], |r| r.get::<_, String>(0))?
                .map(|id| {
                    let id = id?;
                    let dir = self.workspace_dir(&id)?;
                    Ok(Arc::new(WorkspaceDb::new(self.host_db.clone(), id, dir)))
                })
                .collect()
        })
    }

    pub(crate) fn general(&self) -> Arc<WorkspaceDb> {
        Arc::new(WorkspaceDb::new(
            self.host_db.clone(),
            String::new(),
            self.data_root.join("general-scratch"),
        ))
    }

    pub(crate) fn conversation_db(
        &self,
        workspace_id: &str,
    ) -> Result<Arc<WorkspaceDb>, HostError> {
        if workspace_id.is_empty() {
            Ok(self.general())
        } else {
            self.open(workspace_id)
        }
    }

    pub fn open(&self, workspace_id: &str) -> Result<Arc<WorkspaceDb>, HostError> {
        let dir = self.workspace_dir(workspace_id)?;
        if !self.host_db.workspace_exists(workspace_id)? {
            return Err(HostError::NotFound(format!(
                "workspace '{workspace_id}' was not found"
            )));
        }
        Ok(Arc::new(WorkspaceDb::new(
            self.host_db.clone(),
            workspace_id.to_owned(),
            dir,
        )))
    }
}

pub fn validate_workspace_id(workspace_id: &str) -> Result<(), HostError> {
    if !devcroft_protocol::valid_workspace_id(workspace_id) {
        return Err(HostError::InvalidArgument(format!(
            "invalid workspace_id '{workspace_id}'"
        )));
    }
    Ok(())
}
