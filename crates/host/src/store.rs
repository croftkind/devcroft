use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result};
use devcroft_next_protocol::v1::{
    AnswerRequestRequest, AnswerRequestResponse, CancelRunRequest, CancelRunResponse,
    CreateTaskRequest, EventEnvelope, RunRecord, RunStatus, RuntimeRequestKind,
    RuntimeRequestRecord, RuntimeRequestStatus, StartRunRequest, StartRunResponse, Task,
    TaskCheckout, TaskSummary, ThreadKind, ThreadSnapshot, TimelineItem, Workspace,
    WorkspaceRepository, WorkspaceSummary, WriteMode,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::providers::DispatchTurnRequest;

const MIGRATION_0001: &str = include_str!("../migrations/0001_initial.sql");
const DEFAULT_EVENT_RING_SIZE: usize = 1000;

#[derive(Debug)]
pub enum StoreError {
    CommandConflict(String),
    NotFound(String),
    InvalidArgument(String),
    InvalidState(String),
    Internal(anyhow::Error),
}

impl From<anyhow::Error> for StoreError {
    fn from(value: anyhow::Error) -> Self {
        Self::Internal(value)
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(value: rusqlite::Error) -> Self {
        Self::Internal(value.into())
    }
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::CommandConflict(msg)
            | Self::NotFound(msg)
            | Self::InvalidArgument(msg)
            | Self::InvalidState(msg) => f.write_str(msg),
            Self::Internal(err) => write!(f, "{err:#}"),
        }
    }
}

impl std::error::Error for StoreError {}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedStartRun {
    run_id: String,
    user_item_id: String,
    thread_revision: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedCancelRun {
    run_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedAnswerRequest {
    request_id: String,
}

#[derive(Debug, Clone)]
pub struct StartRunOutcome {
    pub response: StartRunResponse,
    pub dispatch: Option<DispatchTurnRequest>,
    pub events: Vec<EventEnvelope>,
}

#[derive(Debug, Clone)]
pub struct CancelRunOutcome {
    pub response: CancelRunResponse,
    pub was_queued: bool,
    pub events: Vec<EventEnvelope>,
}

#[derive(Debug, Clone)]
pub struct AnswerRequestOutcome {
    pub response: AnswerRequestResponse,
    pub run_id: String,
    pub native_request_id: String,
    pub should_notify_provider: bool,
    pub events: Vec<EventEnvelope>,
}

#[derive(Debug, Clone)]
pub struct ReconcileOutcome {
    pub events: Vec<EventEnvelope>,
    pub queued_task_ids: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct TaskCheckoutRow {
    pub checkout_id: String,
    pub task_id: String,
    pub workspace_repo_id: String,
    pub repo_name: String,
    pub discovery_path: String,
    pub default_branch: String,
    pub strategy: String,
    pub canonical_path: String,
    pub branch_name: String,
    pub base_ref: String,
    pub base_oid: String,
    pub phase: String,
    pub error_message: Option<String>,
}

pub(crate) struct PreparedRepository {
    pub id: String,
    pub name: String,
    pub clone_url: String,
    pub default_branch: String,
}

pub struct Store {
    conn: Mutex<Connection>,
    ring_retention: usize,
}

impl Store {
    pub fn open(root: &Path) -> Result<Self> {
        let db_path = root.join("state.db");
        let conn = Connection::open(&db_path)
            .with_context(|| format!("open SQLite store at {}", db_path.display()))?;
        if db_path.exists() {
            let _ = fs::set_permissions(&db_path, fs::Permissions::from_mode(0o600));
        }
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA foreign_keys = ON;
             PRAGMA busy_timeout = 5000;",
        )
        .context("configure SQLite pragmas")?;

        let mut store = Self {
            conn: Mutex::new(conn),
            ring_retention: read_ring_retention(),
        };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&mut self) -> Result<()> {
        let mut conn = self.conn.lock().expect("store lock");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                version INTEGER PRIMARY KEY,
                applied_at_ms INTEGER NOT NULL
            );",
        )?;
        let applied: Option<i64> = tx
            .query_row(
                "SELECT version FROM schema_migrations WHERE version = 1",
                [],
                |row| row.get(0),
            )
            .optional()?;
        if applied.is_none() {
            tx.execute_batch(MIGRATION_0001)?;
            tx.execute(
                "INSERT INTO schema_migrations (version, applied_at_ms) VALUES (1, ?1)",
                params![now_ms()],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn reconcile_on_startup(&self) -> Result<ReconcileOutcome> {
        let mut conn = self.conn.lock().expect("store lock");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_ms();
        let mut events = Vec::new();

        // 1. Attempts still in `dispatching` were never acknowledged by the provider.
        // Mark uncertain instead of replaying a potentially delivered write turn.
        let mut uncertain_runs = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT r.run_id, r.thread_id, a.attempt_id
                 FROM runs r
                 JOIN attempts a ON a.run_id = r.run_id
                 WHERE r.status = 'dispatching' OR a.status = 'dispatching'",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?;
            for row in rows {
                uncertain_runs.push(row?);
            }
        }
        for (run_id, thread_id, attempt_id) in uncertain_runs {
            let msg = "Host restarted between provider dispatch and acknowledgment; inspect before retrying";
            tx.execute(
                "UPDATE attempts SET status = 'uncertain', completed_at_ms = ?2 WHERE attempt_id = ?1",
                params![attempt_id, now],
            )?;
            tx.execute(
                "UPDATE runs SET status = 'uncertain', error_message = ?2, completed_at_ms = ?3 WHERE run_id = ?1",
                params![run_id, msg, now],
            )?;
            expire_pending_requests_tx(&tx, &run_id, &thread_id, now, &mut events)?;
            let run = load_run_tx(&tx, &run_id)?;
            events.push(append_event_tx(
                &tx,
                self.ring_retention,
                &thread_scope(&thread_id),
                "run_updated",
                serde_json::json!({
                    "run_id": run.run_id,
                    "thread_id": run.thread_id,
                    "status": "uncertain",
                    "error_message": run.error_message,
                })
                .to_string(),
                now,
            )?);
        }

        // 2. Runs that were actively running/waiting when the host stopped lost their subprocess.
        let mut active_runs = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT run_id, thread_id FROM runs WHERE status IN ('running', 'waiting_for_input')",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in rows {
                active_runs.push(row?);
            }
        }
        for (run_id, thread_id) in active_runs {
            let msg = "Host restarted while run was active";
            tx.execute(
                "UPDATE attempts SET status = 'interrupted', completed_at_ms = ?2
                 WHERE run_id = ?1 AND status IN ('running', 'waiting_for_input')",
                params![run_id, now],
            )?;
            tx.execute(
                "UPDATE runs SET status = 'interrupted', error_message = ?2, completed_at_ms = ?3
                 WHERE run_id = ?1",
                params![run_id, msg, now],
            )?;
            expire_pending_requests_tx(&tx, &run_id, &thread_id, now, &mut events)?;
            events.push(append_event_tx(
                &tx,
                self.ring_retention,
                &thread_scope(&thread_id),
                "run_updated",
                serde_json::json!({
                    "run_id": run_id,
                    "thread_id": thread_id,
                    "status": "interrupted",
                    "error_message": msg,
                })
                .to_string(),
                now,
            )?);
        }

        // 3. Gather task IDs with queued write runs that are proven undispatched.
        let mut queued_task_ids = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT DISTINCT task_id FROM runs
                 WHERE status = 'queued' AND task_id IS NOT NULL AND task_id != ''",
            )?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            for row in rows {
                queued_task_ids.push(row?);
            }
        }

        tx.commit()?;
        Ok(ReconcileOutcome {
            events,
            queued_task_ids,
        })
    }

    pub fn get_thread(
        &self,
        thread_id: &str,
        limit: i32,
        before_item_seq: i64,
    ) -> Result<ThreadSnapshot, StoreError> {
        if thread_id.trim().is_empty() {
            return Err(StoreError::InvalidArgument(
                "thread_id must not be empty".to_owned(),
            ));
        }
        let conn = self.conn.lock().expect("store lock");
        let thread_row: Option<(String, String, i64)> = conn
            .query_row(
                "SELECT COALESCE(task_id, ''), kind, revision FROM threads WHERE thread_id = ?1",
                params![thread_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let high_water_seq: i64 =
            conn.query_row("SELECT COALESCE(MAX(seq), 0) FROM stream_events", [], |r| {
                r.get(0)
            })?;

        let (task_id, kind, revision) = match thread_row {
            Some((task_id, kind, rev)) => (task_id, str_to_thread_kind(&kind), rev),
            None => {
                return Ok(ThreadSnapshot {
                    thread_id: thread_id.to_owned(),
                    task_id: String::new(),
                    kind: ThreadKind::Discovery as i32,
                    revision: 0,
                    high_water_seq,
                    items: Vec::new(),
                    runs: Vec::new(),
                    pending_requests: Vec::new(),
                });
            }
        };

        let bounded_limit = if limit <= 0 { 200 } else { limit.min(5000) } as i64;
        let mut items = Vec::new();
        {
            let mut stmt = if before_item_seq > 0 {
                conn.prepare(
                    "SELECT item_id, thread_id, item_seq, role, kind, content, COALESCE(run_id, ''), created_at_ms, metadata_json
                     FROM (
                       SELECT item_id, thread_id, item_seq, role, kind, content, run_id, created_at_ms, metadata_json
                       FROM timeline_items
                       WHERE thread_id = ?1 AND item_seq < ?2
                       ORDER BY item_seq DESC
                       LIMIT ?3
                     ) ORDER BY item_seq ASC",
                )?
            } else {
                conn.prepare(
                    "SELECT item_id, thread_id, item_seq, role, kind, content, COALESCE(run_id, ''), created_at_ms, metadata_json
                     FROM (
                       SELECT item_id, thread_id, item_seq, role, kind, content, run_id, created_at_ms, metadata_json
                       FROM timeline_items
                       WHERE thread_id = ?1
                       ORDER BY item_seq DESC
                       LIMIT ?2
                     ) ORDER BY item_seq ASC",
                )?
            };
            let mapper = |row: &rusqlite::Row<'_>| -> rusqlite::Result<TimelineItem> {
                Ok(TimelineItem {
                    item_id: row.get(0)?,
                    thread_id: row.get(1)?,
                    item_seq: row.get(2)?,
                    role: row.get(3)?,
                    kind: row.get(4)?,
                    content: row.get(5)?,
                    run_id: row.get(6)?,
                    created_at_ms: row.get(7)?,
                    metadata_json: row.get(8)?,
                })
            };
            if before_item_seq > 0 {
                for row in
                    stmt.query_map(params![thread_id, before_item_seq, bounded_limit], mapper)?
                {
                    items.push(row?);
                }
            } else {
                for row in stmt.query_map(params![thread_id, bounded_limit], mapper)? {
                    items.push(row?);
                }
            }
        }

        let runs = load_thread_runs(&conn, thread_id)?;
        let pending_requests = load_pending_requests(&conn, thread_id)?;

        Ok(ThreadSnapshot {
            thread_id: thread_id.to_owned(),
            task_id,
            kind: kind as i32,
            revision,
            high_water_seq,
            items,
            runs,
            pending_requests,
        })
    }

    pub fn start_run(&self, req: &StartRunRequest) -> Result<StartRunOutcome, StoreError> {
        if req.command_id.trim().is_empty() {
            return Err(StoreError::InvalidArgument(
                "command_id is required".to_owned(),
            ));
        }
        if req.thread_id.trim().is_empty() {
            return Err(StoreError::InvalidArgument(
                "thread_id is required".to_owned(),
            ));
        }
        if req.prompt.trim().is_empty() {
            return Err(StoreError::InvalidArgument(
                "prompt must not be empty".to_owned(),
            ));
        }

        let write_mode_enum = WriteMode::try_from(req.write_mode).unwrap_or(WriteMode::ReadOnly);
        let write_mode_str = write_mode_to_str(write_mode_enum);
        let payload_hash = hash_payload(&serde_json::json!({
            "thread_id": req.thread_id,
            "task_id": req.task_id,
            "provider_instance_id": req.provider_instance_id,
            "model": req.model,
            "write_mode": write_mode_str,
            "prompt": req.prompt,
            "expected_revision": req.expected_revision,
            "script_spec_json": req.script_spec_json,
        }));

        let mut conn = self.conn.lock().expect("store lock");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_ms();

        if let Some(cached_json) =
            check_receipt_tx(&tx, &req.command_id, "start_run", &payload_hash)?
        {
            let cached: CachedStartRun =
                serde_json::from_str(&cached_json).context("decode cached start_run receipt")?;
            let run = load_run_tx(&tx, &cached.run_id)?;
            let user_item = load_timeline_item_tx(&tx, &cached.user_item_id)?;
            return Ok(StartRunOutcome {
                response: StartRunResponse {
                    run: Some(run),
                    user_item: Some(user_item),
                    thread_revision: cached.thread_revision,
                    deduplicated: true,
                },
                dispatch: None,
                events: Vec::new(),
            });
        }

        let thread_exists: Option<i64> = tx
            .query_row(
                "SELECT revision FROM threads WHERE thread_id = ?1",
                params![req.thread_id],
                |row| row.get(0),
            )
            .optional()?;
        let current_revision = match thread_exists {
            Some(rev) => rev,
            None => {
                let kind_str = if req.task_id.is_empty() {
                    "discovery"
                } else {
                    "task_parent"
                };
                tx.execute(
                    "INSERT INTO threads (thread_id, task_id, kind, write_mode, revision, created_at_ms, updated_at_ms)
                     VALUES (?1, NULLIF(?2, ''), ?3, ?4, 0, ?5, ?5)",
                    params![req.thread_id, req.task_id, kind_str, write_mode_str, now],
                )?;
                0
            }
        };

        if req.expected_revision > 0 && current_revision != req.expected_revision {
            return Err(StoreError::InvalidState(format!(
                "thread {} expected revision {} but current is {}",
                req.thread_id, req.expected_revision, current_revision
            )));
        }

        let new_revision = current_revision + 1;
        tx.execute(
            "UPDATE threads SET revision = ?2, updated_at_ms = ?3 WHERE thread_id = ?1",
            params![req.thread_id, new_revision, now],
        )?;

        let next_item_seq: i64 = tx.query_row(
            "SELECT COALESCE(MAX(item_seq), 0) + 1 FROM timeline_items WHERE thread_id = ?1",
            params![req.thread_id],
            |row| row.get(0),
        )?;

        let run_id = format!("run-{}", Uuid::new_v4());
        let item_id = format!("item-{}", Uuid::new_v4());

        let slot_busy = if write_mode_enum == WriteMode::Write && !req.task_id.is_empty() {
            let active_count: i64 = tx.query_row(
                "SELECT COUNT(*) FROM runs
                 WHERE task_id = ?1 AND write_mode = 'write'
                   AND status IN ('dispatching', 'running', 'waiting_for_input')",
                params![req.task_id],
                |row| row.get(0),
            )?;
            active_count > 0
        } else {
            false
        };

        let status_str = if slot_busy { "queued" } else { "dispatching" };
        let provider_instance = if req.provider_instance_id.is_empty() {
            "scripted-default".to_owned()
        } else {
            req.provider_instance_id.clone()
        };
        let model = if req.model.is_empty() {
            "scripted-v1".to_owned()
        } else {
            req.model.clone()
        };

        tx.execute(
            "INSERT INTO runs (
                run_id, thread_id, task_id, provider_instance_id, model, write_mode,
                status, prompt, script_spec_json, error_message, created_at_ms
             ) VALUES (?1, ?2, NULLIF(?3, ''), ?4, ?5, ?6, ?7, ?8, ?9, '', ?10)",
            params![
                run_id,
                req.thread_id,
                req.task_id,
                provider_instance,
                model,
                write_mode_str,
                status_str,
                req.prompt,
                req.script_spec_json,
                now
            ],
        )?;

        let dispatch = if !slot_busy {
            let attempt_id = format!("att-{}", Uuid::new_v4());
            tx.execute(
                "INSERT INTO attempts (attempt_id, run_id, attempt_no, status, created_at_ms)
                 VALUES (?1, ?2, 1, 'dispatching', ?3)",
                params![attempt_id, run_id, now],
            )?;
            Some(DispatchTurnRequest {
                run_id: run_id.clone(),
                attempt_id,
                thread_id: req.thread_id.clone(),
                prompt: req.prompt.clone(),
                write_mode: write_mode_str.to_owned(),
                script_spec_json: req.script_spec_json.clone(),
            })
        } else {
            None
        };

        tx.execute(
            "INSERT INTO timeline_items (item_id, thread_id, item_seq, role, kind, content, run_id, created_at_ms, metadata_json)
             VALUES (?1, ?2, ?3, 'user', 'message', ?4, ?5, ?6, '{}')",
            params![item_id, req.thread_id, next_item_seq, req.prompt, run_id, now],
        )?;

        let run = load_run_tx(&tx, &run_id)?;
        let user_item = load_timeline_item_tx(&tx, &item_id)?;

        let mut events = Vec::new();
        events.push(append_event_tx(
            &tx,
            self.ring_retention,
            &thread_scope(&req.thread_id),
            "timeline_item_added",
            serde_json::json!({
                "item_id": user_item.item_id,
                "thread_id": user_item.thread_id,
                "item_seq": user_item.item_seq,
                "role": user_item.role,
                "kind": user_item.kind,
                "content": user_item.content,
                "run_id": user_item.run_id,
            })
            .to_string(),
            now,
        )?);
        events.push(append_event_tx(
            &tx,
            self.ring_retention,
            &thread_scope(&req.thread_id),
            "run_updated",
            serde_json::json!({
                "run_id": run.run_id,
                "thread_id": run.thread_id,
                "task_id": run.task_id,
                "status": status_str,
                "attempt_id": run.attempt_id,
            })
            .to_string(),
            now,
        )?);

        let cached = serde_json::to_string(&CachedStartRun {
            run_id: run_id.clone(),
            user_item_id: item_id,
            thread_revision: new_revision,
        })
        .context("serialize start_run receipt")?;
        insert_receipt_tx(
            &tx,
            &req.command_id,
            "start_run",
            &payload_hash,
            &cached,
            now,
        )?;

        tx.commit()?;
        Ok(StartRunOutcome {
            response: StartRunResponse {
                run: Some(run),
                user_item: Some(user_item),
                thread_revision: new_revision,
                deduplicated: false,
            },
            dispatch,
            events,
        })
    }

    pub fn mark_run_acknowledged(
        &self,
        run_id: &str,
        attempt_id: &str,
        native_conversation_id: &str,
        native_turn_id: &str,
    ) -> Result<Option<(RunRecord, Vec<EventEnvelope>)>> {
        let mut conn = self.conn.lock().expect("store lock");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current_status: Option<String> = tx
            .query_row(
                "SELECT status FROM runs WHERE run_id = ?1",
                params![run_id],
                |row| row.get(0),
            )
            .optional()?;
        if current_status.as_deref() != Some("dispatching") {
            return Ok(None);
        }
        let now = now_ms();
        tx.execute(
            "UPDATE attempts
             SET status = 'running', native_conversation_id = ?2, native_turn_id = ?3, acknowledged_at_ms = ?4
             WHERE attempt_id = ?1",
            params![attempt_id, native_conversation_id, native_turn_id, now],
        )?;
        tx.execute(
            "UPDATE runs SET status = 'running', acknowledged_at_ms = ?2 WHERE run_id = ?1",
            params![run_id, now],
        )?;
        let run = load_run_tx(&tx, run_id)?;
        let event = append_event_tx(
            &tx,
            self.ring_retention,
            &thread_scope(&run.thread_id),
            "run_updated",
            serde_json::json!({
                "run_id": run.run_id,
                "thread_id": run.thread_id,
                "status": "running",
                "native_conversation_id": run.native_conversation_id,
                "native_turn_id": run.native_turn_id,
            })
            .to_string(),
            now,
        )?;
        tx.commit()?;
        Ok(Some((run, vec![event])))
    }

    pub fn record_runtime_request(
        &self,
        run_id: &str,
        attempt_id: &str,
        native_request_id: &str,
        kind: &str,
        title: &str,
        detail: &str,
        options: &[String],
    ) -> Result<Option<(RuntimeRequestRecord, Vec<EventEnvelope>)>> {
        let mut conn = self.conn.lock().expect("store lock");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let run_meta: Option<(String, String)> = tx
            .query_row(
                "SELECT thread_id, status FROM runs WHERE run_id = ?1",
                params![run_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((thread_id, run_status)) = run_meta else {
            return Ok(None);
        };
        if is_terminal_run_status(&run_status) {
            return Ok(None);
        }

        let existing: Option<String> = tx
            .query_row(
                "SELECT request_id FROM runtime_requests WHERE run_id = ?1 AND native_request_id = ?2",
                params![run_id, native_request_id],
                |row| row.get(0),
            )
            .optional()?;
        if existing.is_some() {
            return Ok(None);
        }

        let now = now_ms();
        let request_id = format!("req-{}", Uuid::new_v4());
        let options_json = serde_json::to_string(options)?;
        tx.execute(
            "INSERT INTO runtime_requests (
                request_id, run_id, attempt_id, thread_id, native_request_id,
                kind, status, title, detail, options_json, created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', ?7, ?8, ?9, ?10)",
            params![
                request_id,
                run_id,
                attempt_id,
                thread_id,
                native_request_id,
                kind,
                title,
                detail,
                options_json,
                now
            ],
        )?;
        tx.execute(
            "UPDATE attempts SET status = 'waiting_for_input' WHERE attempt_id = ?1",
            params![attempt_id],
        )?;
        tx.execute(
            "UPDATE runs SET status = 'waiting_for_input' WHERE run_id = ?1",
            params![run_id],
        )?;

        let record = load_request_tx(&tx, &request_id)?;
        let mut events = Vec::new();
        events.push(append_event_tx(
            &tx,
            self.ring_retention,
            &thread_scope(&thread_id),
            "runtime_request_added",
            serde_json::json!({
                "request_id": record.request_id,
                "run_id": record.run_id,
                "thread_id": record.thread_id,
                "native_request_id": record.native_request_id,
                "kind": kind,
                "title": record.title,
                "detail": record.detail,
                "options": record.options,
            })
            .to_string(),
            now,
        )?);
        events.push(append_event_tx(
            &tx,
            self.ring_retention,
            &thread_scope(&thread_id),
            "run_updated",
            serde_json::json!({
                "run_id": run_id,
                "thread_id": thread_id,
                "status": "waiting_for_input",
            })
            .to_string(),
            now,
        )?);
        tx.commit()?;
        Ok(Some((record, events)))
    }

    pub fn answer_request(
        &self,
        req: &AnswerRequestRequest,
    ) -> Result<AnswerRequestOutcome, StoreError> {
        if req.command_id.trim().is_empty() {
            return Err(StoreError::InvalidArgument(
                "command_id is required".to_owned(),
            ));
        }
        if req.request_id.trim().is_empty() {
            return Err(StoreError::InvalidArgument(
                "request_id is required".to_owned(),
            ));
        }
        let payload_hash = hash_payload(&serde_json::json!({
            "request_id": req.request_id,
            "decision": req.decision,
            "answer_json": req.answer_json,
        }));

        let mut conn = self.conn.lock().expect("store lock");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_ms();

        if let Some(cached_json) =
            check_receipt_tx(&tx, &req.command_id, "answer_request", &payload_hash)?
        {
            let cached: CachedAnswerRequest = serde_json::from_str(&cached_json)
                .context("decode cached answer_request receipt")?;
            let record = load_request_tx(&tx, &cached.request_id)?;
            return Ok(AnswerRequestOutcome {
                run_id: record.run_id.clone(),
                native_request_id: record.native_request_id.clone(),
                response: AnswerRequestResponse {
                    request: Some(record),
                    deduplicated: true,
                },
                should_notify_provider: false,
                events: Vec::new(),
            });
        }

        let current: Option<(String, String, String, String, String)> = tx
            .query_row(
                "SELECT run_id, attempt_id, thread_id, native_request_id, status
                 FROM runtime_requests WHERE request_id = ?1",
                params![req.request_id],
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
            .optional()?;
        let Some((run_id, attempt_id, thread_id, native_request_id, status)) = current else {
            return Err(StoreError::NotFound(format!(
                "runtime request {} not found",
                req.request_id
            )));
        };

        if status != "pending" {
            return Err(StoreError::InvalidState(format!(
                "runtime request {} is already {}",
                req.request_id, status
            )));
        }

        tx.execute(
            "UPDATE runtime_requests
             SET status = 'answered', decision = ?2, answer_json = ?3, resolved_at_ms = ?4
             WHERE request_id = ?1",
            params![req.request_id, req.decision, req.answer_json, now],
        )?;
        tx.execute(
            "UPDATE attempts SET status = 'running' WHERE attempt_id = ?1 AND status = 'waiting_for_input'",
            params![attempt_id],
        )?;
        tx.execute(
            "UPDATE runs SET status = 'running' WHERE run_id = ?1 AND status = 'waiting_for_input'",
            params![run_id],
        )?;

        let record = load_request_tx(&tx, &req.request_id)?;
        let mut events = Vec::new();
        events.push(append_event_tx(
            &tx,
            self.ring_retention,
            &thread_scope(&thread_id),
            "runtime_request_resolved",
            serde_json::json!({
                "request_id": record.request_id,
                "run_id": record.run_id,
                "thread_id": record.thread_id,
                "status": "answered",
                "decision": record.decision,
            })
            .to_string(),
            now,
        )?);
        events.push(append_event_tx(
            &tx,
            self.ring_retention,
            &thread_scope(&thread_id),
            "run_updated",
            serde_json::json!({
                "run_id": run_id,
                "thread_id": thread_id,
                "status": "running",
            })
            .to_string(),
            now,
        )?);

        let cached = serde_json::to_string(&CachedAnswerRequest {
            request_id: req.request_id.clone(),
        })
        .context("serialize answer_request receipt")?;
        insert_receipt_tx(
            &tx,
            &req.command_id,
            "answer_request",
            &payload_hash,
            &cached,
            now,
        )?;
        tx.commit()?;

        Ok(AnswerRequestOutcome {
            response: AnswerRequestResponse {
                request: Some(record),
                deduplicated: false,
            },
            run_id,
            native_request_id,
            should_notify_provider: true,
            events,
        })
    }

    pub fn cancel_run(&self, req: &CancelRunRequest) -> Result<CancelRunOutcome, StoreError> {
        if req.command_id.trim().is_empty() {
            return Err(StoreError::InvalidArgument(
                "command_id is required".to_owned(),
            ));
        }
        if req.run_id.trim().is_empty() {
            return Err(StoreError::InvalidArgument("run_id is required".to_owned()));
        }
        let payload_hash = hash_payload(&serde_json::json!({ "run_id": req.run_id }));

        let mut conn = self.conn.lock().expect("store lock");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_ms();

        if let Some(cached_json) =
            check_receipt_tx(&tx, &req.command_id, "cancel_run", &payload_hash)?
        {
            let cached: CachedCancelRun =
                serde_json::from_str(&cached_json).context("decode cached cancel_run receipt")?;
            let run = load_run_tx(&tx, &cached.run_id)?;
            return Ok(CancelRunOutcome {
                response: CancelRunResponse {
                    run: Some(run),
                    deduplicated: true,
                },
                was_queued: false,
                events: Vec::new(),
            });
        }

        let current: Option<(String, String)> = tx
            .query_row(
                "SELECT thread_id, status FROM runs WHERE run_id = ?1",
                params![req.run_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((thread_id, current_status)) = current else {
            return Err(StoreError::NotFound(format!(
                "run {} not found",
                req.run_id
            )));
        };

        let mut events = Vec::new();
        let was_queued = current_status == "queued";
        if !is_terminal_run_status(&current_status) {
            tx.execute(
                "UPDATE attempts SET status = 'cancelled', completed_at_ms = ?2
                 WHERE run_id = ?1 AND status NOT IN ('completed', 'failed', 'cancelled', 'interrupted', 'uncertain')",
                params![req.run_id, now],
            )?;
            tx.execute(
                "UPDATE runs SET status = 'cancelled', completed_at_ms = ?2 WHERE run_id = ?1",
                params![req.run_id, now],
            )?;
            cancel_pending_requests_tx(
                &tx,
                self.ring_retention,
                &req.run_id,
                &thread_id,
                now,
                &mut events,
            )?;
            events.push(append_event_tx(
                &tx,
                self.ring_retention,
                &thread_scope(&thread_id),
                "run_updated",
                serde_json::json!({
                    "run_id": req.run_id,
                    "thread_id": thread_id,
                    "status": "cancelled",
                })
                .to_string(),
                now,
            )?);
        }

        let run = load_run_tx(&tx, &req.run_id)?;
        let cached = serde_json::to_string(&CachedCancelRun {
            run_id: req.run_id.clone(),
        })
        .context("serialize cancel_run receipt")?;
        insert_receipt_tx(
            &tx,
            &req.command_id,
            "cancel_run",
            &payload_hash,
            &cached,
            now,
        )?;
        tx.commit()?;

        Ok(CancelRunOutcome {
            response: CancelRunResponse {
                run: Some(run),
                deduplicated: false,
            },
            was_queued,
            events,
        })
    }

    pub fn settle_run(
        &self,
        run_id: &str,
        attempt_id: &str,
        terminal_status: &str,
        assistant_content: &str,
        error_message: &str,
    ) -> Result<Option<(RunRecord, Vec<EventEnvelope>)>> {
        let mut conn = self.conn.lock().expect("store lock");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current: Option<(String, String)> = tx
            .query_row(
                "SELECT thread_id, status FROM runs WHERE run_id = ?1",
                params![run_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((thread_id, status)) = current else {
            return Ok(None);
        };
        if is_terminal_run_status(&status) {
            return Ok(None);
        }

        let now = now_ms();
        tx.execute(
            "UPDATE attempts SET status = ?2, completed_at_ms = ?3 WHERE attempt_id = ?1",
            params![attempt_id, terminal_status, now],
        )?;
        tx.execute(
            "UPDATE runs SET status = ?2, error_message = ?3, completed_at_ms = ?4 WHERE run_id = ?1",
            params![run_id, terminal_status, error_message, now],
        )?;

        let mut events = Vec::new();
        cancel_pending_requests_tx(
            &tx,
            self.ring_retention,
            run_id,
            &thread_id,
            now,
            &mut events,
        )?;

        if !assistant_content.is_empty() {
            let next_item_seq: i64 = tx.query_row(
                "SELECT COALESCE(MAX(item_seq), 0) + 1 FROM timeline_items WHERE thread_id = ?1",
                params![thread_id],
                |row| row.get(0),
            )?;
            let item_id = format!("item-{}", Uuid::new_v4());
            tx.execute(
                "INSERT INTO timeline_items (item_id, thread_id, item_seq, role, kind, content, run_id, created_at_ms, metadata_json)
                 VALUES (?1, ?2, ?3, 'assistant', 'message', ?4, ?5, ?6, '{}')",
                params![item_id, thread_id, next_item_seq, assistant_content, run_id, now],
            )?;
            tx.execute(
                "UPDATE threads SET revision = revision + 1, updated_at_ms = ?2 WHERE thread_id = ?1",
                params![thread_id, now],
            )?;
            events.push(append_event_tx(
                &tx,
                self.ring_retention,
                &thread_scope(&thread_id),
                "timeline_item_added",
                serde_json::json!({
                    "item_id": item_id,
                    "thread_id": thread_id,
                    "item_seq": next_item_seq,
                    "role": "assistant",
                    "kind": "message",
                    "content": assistant_content,
                    "run_id": run_id,
                })
                .to_string(),
                now,
            )?);
        }

        let run = load_run_tx(&tx, run_id)?;
        events.push(append_event_tx(
            &tx,
            self.ring_retention,
            &thread_scope(&thread_id),
            "run_updated",
            serde_json::json!({
                "run_id": run.run_id,
                "thread_id": run.thread_id,
                "task_id": run.task_id,
                "status": terminal_status,
                "error_message": run.error_message,
            })
            .to_string(),
            now,
        )?);

        tx.commit()?;
        Ok(Some((run, events)))
    }

    pub fn promote_next_queued_writer(
        &self,
        task_id: &str,
    ) -> Result<Option<(DispatchTurnRequest, Vec<EventEnvelope>)>> {
        if task_id.is_empty() {
            return Ok(None);
        }
        let mut conn = self.conn.lock().expect("store lock");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let active_count: i64 = tx.query_row(
            "SELECT COUNT(*) FROM runs
             WHERE task_id = ?1 AND write_mode = 'write'
               AND status IN ('dispatching', 'running', 'waiting_for_input')",
            params![task_id],
            |row| row.get(0),
        )?;
        if active_count > 0 {
            return Ok(None);
        }

        let next_queued: Option<(String, String, String, String, String)> = tx
            .query_row(
                "SELECT run_id, thread_id, write_mode, prompt, script_spec_json
                 FROM runs
                 WHERE task_id = ?1 AND write_mode = 'write' AND status = 'queued'
                 ORDER BY created_at_ms ASC, rowid ASC
                 LIMIT 1",
                params![task_id],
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
            .optional()?;
        let Some((run_id, thread_id, write_mode, prompt, script_spec_json)) = next_queued else {
            return Ok(None);
        };

        let now = now_ms();
        let attempt_id = format!("att-{}", Uuid::new_v4());
        tx.execute(
            "UPDATE runs SET status = 'dispatching' WHERE run_id = ?1",
            params![run_id],
        )?;
        tx.execute(
            "INSERT INTO attempts (attempt_id, run_id, attempt_no, status, created_at_ms)
             VALUES (?1, ?2, 1, 'dispatching', ?3)",
            params![attempt_id, run_id, now],
        )?;
        let event = append_event_tx(
            &tx,
            self.ring_retention,
            &thread_scope(&thread_id),
            "run_updated",
            serde_json::json!({
                "run_id": run_id,
                "thread_id": thread_id,
                "task_id": task_id,
                "status": "dispatching",
                "attempt_id": attempt_id,
            })
            .to_string(),
            now,
        )?;
        tx.commit()?;

        Ok(Some((
            DispatchTurnRequest {
                run_id,
                attempt_id,
                thread_id,
                prompt,
                write_mode,
                script_spec_json,
            },
            vec![event],
        )))
    }

    pub fn replay_events(&self, scope: &str, after_seq: i64) -> Result<(bool, Vec<EventEnvelope>)> {
        let conn = self.conn.lock().expect("store lock");
        let min_seq: Option<i64> =
            conn.query_row("SELECT MIN(seq) FROM stream_events", [], |r| r.get(0))?;
        let gap = match min_seq {
            Some(min_seq) if after_seq >= 0 && after_seq + 1 < min_seq => true,
            _ => false,
        };
        if gap {
            return Ok((true, Vec::new()));
        }

        let mut events = Vec::new();
        let mut stmt = if scope.is_empty() || scope == "*" {
            conn.prepare(
                "SELECT seq, scope, kind, payload_json FROM stream_events
                 WHERE seq > ?1 ORDER BY seq ASC",
            )?
        } else {
            conn.prepare(
                "SELECT seq, scope, kind, payload_json FROM stream_events
                 WHERE seq > ?1 AND scope = ?2 ORDER BY seq ASC",
            )?
        };
        let mapper = |row: &rusqlite::Row<'_>| -> rusqlite::Result<EventEnvelope> {
            Ok(EventEnvelope {
                seq: row.get(0)?,
                scope: row.get(1)?,
                kind: row.get(2)?,
                payload_json: row.get(3)?,
                resnapshot_required: false,
            })
        };
        if scope.is_empty() || scope == "*" {
            for row in stmt.query_map(params![after_seq], mapper)? {
                events.push(row?);
            }
        } else {
            for row in stmt.query_map(params![after_seq, scope], mapper)? {
                events.push(row?);
            }
        }
        Ok((false, events))
    }

    // --- Workspace, Task & Checkout persistence ---

    pub(crate) fn list_workspaces(&self) -> Result<Vec<WorkspaceSummary>, StoreError> {
        let conn = self.conn.lock().expect("store lock");
        let mut stmt = conn.prepare(
            "SELECT workspace_id, name FROM workspaces ORDER BY created_at_ms DESC, workspace_id",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(WorkspaceSummary {
                workspace_id: row.get(0)?,
                name: row.get(1)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn get_workspace(&self, workspace_id: &str) -> Result<Workspace, StoreError> {
        let conn = self.conn.lock().expect("store lock");
        let name = conn
            .query_row(
                "SELECT name FROM workspaces WHERE workspace_id = ?1",
                [workspace_id],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound("Workspace not found".to_owned()))?;
        let mut repo_stmt = conn.prepare(
            "SELECT workspace_repo_id, repo_name, default_branch FROM workspace_repos
             WHERE workspace_id = ?1 ORDER BY repo_name",
        )?;
        let repositories = repo_stmt
            .query_map([workspace_id], |row| {
                Ok(WorkspaceRepository {
                    repository_id: row.get(0)?,
                    name: row.get(1)?,
                    default_branch: row.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let mut task_stmt = conn.prepare(
            "SELECT task_id, title, prep_phase FROM tasks WHERE workspace_id = ?1
             ORDER BY created_at_ms DESC, task_id",
        )?;
        let tasks = task_stmt
            .query_map([workspace_id], map_task_summary)?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Workspace {
            summary: Some(WorkspaceSummary {
                workspace_id: workspace_id.to_owned(),
                name,
            }),
            repositories,
            tasks,
        })
    }

    pub(crate) fn workspace_creation_receipt(
        &self,
        command_id: &str,
        payload_hash: &str,
    ) -> Result<Option<String>, StoreError> {
        let conn = self.conn.lock().expect("store lock");
        check_receipt_tx(&conn, command_id, "create_workspace", payload_hash)
    }

    pub(crate) fn publish_workspace(
        &self,
        command_id: &str,
        payload_hash: &str,
        workspace_id: &str,
        name: &str,
        root: &Path,
        repositories: &[PreparedRepository],
    ) -> Result<String, StoreError> {
        let mut conn = self.conn.lock().expect("store lock");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(existing) = check_receipt_tx(&tx, command_id, "create_workspace", payload_hash)?
        {
            return Ok(existing);
        }
        let now = now_ms();
        tx.execute(
            "INSERT INTO workspaces (workspace_id, name, profile_id, root_path, created_at_ms)
             VALUES (?1, ?2, 'default', ?3, ?4)",
            params![workspace_id, name, root.to_string_lossy(), now],
        )?;
        for repo in repositories {
            tx.execute(
                "INSERT INTO workspace_repos (
                    workspace_repo_id, workspace_id, repo_name, clone_url, discovery_path, default_branch
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    repo.id,
                    workspace_id,
                    repo.name,
                    repo.clone_url,
                    root.join("repos").join(&repo.name).to_string_lossy(),
                    repo.default_branch,
                ],
            )?;
        }
        insert_receipt_tx(
            &tx,
            command_id,
            "create_workspace",
            payload_hash,
            workspace_id,
            now,
        )?;
        tx.commit()?;
        Ok(workspace_id.to_owned())
    }

    pub(crate) fn reserve_task(
        &self,
        req: &CreateTaskRequest,
        data_root: &Path,
        strategy: &str,
    ) -> Result<String, StoreError> {
        let payload_hash = hash_payload(&serde_json::json!({
            "workspace_id": req.workspace_id,
            "title": req.title,
            "description": req.description,
            "repository_ids": req.repository_ids,
        }));
        let mut conn = self.conn.lock().expect("store lock");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(task_id) = check_receipt_tx(&tx, &req.command_id, "create_task", &payload_hash)?
        {
            return Ok(task_id);
        }
        let workspace_exists = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM workspaces WHERE workspace_id = ?1)",
            [&req.workspace_id],
            |row| row.get::<_, bool>(0),
        )?;
        if !workspace_exists {
            return Err(StoreError::NotFound("Workspace not found".to_owned()));
        }

        let task_id = format!("task-{}", Uuid::new_v4());
        let task_root = data_root
            .join("workspaces")
            .join(&req.workspace_id)
            .join("tasks")
            .join(&task_id);
        let now = now_ms();
        tx.execute(
            "INSERT INTO tasks (task_id, workspace_id, title, description, user_state, prep_phase, task_root, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, 'todo', 'preparing', ?5, ?6, ?6)",
            params![task_id, req.workspace_id, req.title, req.description, task_root.to_string_lossy(), now],
        )?;
        for repository_id in &req.repository_ids {
            let name = tx
                .query_row(
                    "SELECT repo_name FROM workspace_repos WHERE workspace_repo_id = ?1 AND workspace_id = ?2",
                    params![repository_id, req.workspace_id],
                    |row| row.get::<_, String>(0),
                )
                .optional()?
                .ok_or_else(|| StoreError::InvalidArgument("Select repositories from this workspace".to_owned()))?;
            tx.execute(
                "INSERT INTO task_checkouts (
                    checkout_id, task_id, workspace_repo_id, strategy, canonical_path, branch_name,
                    base_ref, base_oid, phase, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, '', '', 'pending', ?7)",
                params![
                    format!("checkout-{}", Uuid::new_v4()),
                    task_id,
                    repository_id,
                    strategy,
                    task_root.join("repos").join(name).to_string_lossy(),
                    format!("devcroft-next/{task_id}"),
                    now,
                ],
            )?;
        }
        insert_receipt_tx(
            &tx,
            &req.command_id,
            "create_task",
            &payload_hash,
            &task_id,
            now,
        )?;
        tx.commit()?;
        Ok(task_id)
    }

    pub(crate) fn get_workspace_task(
        &self,
        workspace_id: &str,
        task_id: &str,
    ) -> Result<Task, StoreError> {
        let conn = self.conn.lock().expect("store lock");
        let (summary, description) = conn
            .query_row(
                "SELECT task_id, title, prep_phase, description FROM tasks
             WHERE workspace_id = ?1 AND task_id = ?2",
                params![workspace_id, task_id],
                |row| Ok((map_task_summary(row)?, row.get(3)?)),
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound("Task not found".to_owned()))?;
        let checkouts = list_task_checkouts(&conn, task_id)?
            .into_iter()
            .map(|row| TaskCheckout {
                repository_id: row.workspace_repo_id,
                name: row.repo_name,
                phase: row.phase,
                branch: row.branch_name,
                base_commit: row.base_oid,
                error: row.error_message.unwrap_or_default(),
            })
            .collect();
        Ok(Task {
            summary: Some(summary),
            workspace_id: workspace_id.to_owned(),
            description,
            checkouts,
        })
    }

    pub fn create_workspace(
        &self,
        workspace_id: &str,
        name: &str,
        profile_id: &str,
        root_path: &Path,
    ) -> Result<()> {
        let conn = self.conn.lock().expect("store lock");
        conn.execute(
            "INSERT OR REPLACE INTO workspaces (workspace_id, name, profile_id, root_path, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                workspace_id,
                name,
                profile_id,
                root_path.to_string_lossy(),
                now_ms()
            ],
        )?;
        Ok(())
    }

    pub fn register_workspace_repo(
        &self,
        workspace_repo_id: &str,
        workspace_id: &str,
        repo_name: &str,
        clone_url: &str,
        discovery_path: &Path,
        default_branch: &str,
    ) -> Result<()> {
        let conn = self.conn.lock().expect("store lock");
        conn.execute(
            "INSERT OR REPLACE INTO workspace_repos (
                workspace_repo_id, workspace_id, repo_name, clone_url, discovery_path, default_branch
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                workspace_repo_id,
                workspace_id,
                repo_name,
                clone_url,
                discovery_path.to_string_lossy(),
                default_branch,
            ],
        )?;
        Ok(())
    }

    pub fn create_task(
        &self,
        task_id: &str,
        workspace_id: &str,
        title: &str,
        description: &str,
        task_root: &Path,
    ) -> Result<()> {
        let conn = self.conn.lock().expect("store lock");
        let now = now_ms();
        conn.execute(
            "INSERT INTO tasks (task_id, workspace_id, title, description, user_state, prep_phase, task_root, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, 'todo', 'preparing', ?5, ?6, ?6)",
            params![
                task_id,
                workspace_id,
                title,
                description,
                task_root.to_string_lossy(),
                now
            ],
        )?;
        Ok(())
    }

    pub fn upsert_task_checkout(
        &self,
        task_id: &str,
        workspace_repo_id: &str,
        strategy: &str,
        canonical_path: &Path,
        branch_name: &str,
        base_ref: &str,
        base_oid: &str,
        phase: &str,
        error_message: Option<&str>,
    ) -> Result<String> {
        let conn = self.conn.lock().expect("store lock");
        let existing_id: Option<String> = conn
            .query_row(
                "SELECT checkout_id FROM task_checkouts WHERE task_id = ?1 AND workspace_repo_id = ?2",
                params![task_id, workspace_repo_id],
                |row| row.get(0),
            )
            .optional()?;
        let checkout_id = existing_id.unwrap_or_else(|| format!("chk-{}", Uuid::new_v4()));
        conn.execute(
            "INSERT INTO task_checkouts (
                checkout_id, task_id, workspace_repo_id, strategy, canonical_path,
                branch_name, base_ref, base_oid, phase, error_message, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(task_id, workspace_repo_id) DO UPDATE SET
                strategy = excluded.strategy,
                canonical_path = excluded.canonical_path,
                branch_name = excluded.branch_name,
                base_ref = excluded.base_ref,
                base_oid = excluded.base_oid,
                phase = excluded.phase,
                error_message = excluded.error_message,
                updated_at_ms = excluded.updated_at_ms",
            params![
                checkout_id,
                task_id,
                workspace_repo_id,
                strategy,
                canonical_path.to_string_lossy(),
                branch_name,
                base_ref,
                base_oid,
                phase,
                error_message,
                now_ms()
            ],
        )?;
        Ok(checkout_id)
    }

    pub fn list_task_checkouts(&self, task_id: &str) -> Result<Vec<TaskCheckoutRow>> {
        let conn = self.conn.lock().expect("store lock");
        list_task_checkouts(&conn, task_id)
    }

    pub fn set_task_prep_phase(&self, task_id: &str, prep_phase: &str) -> Result<()> {
        let conn = self.conn.lock().expect("store lock");
        conn.execute(
            "UPDATE tasks SET prep_phase = ?2, updated_at_ms = ?3 WHERE task_id = ?1",
            params![task_id, prep_phase, now_ms()],
        )?;
        Ok(())
    }

    pub fn get_task_prep_phase(&self, task_id: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().expect("store lock");
        conn.query_row(
            "SELECT prep_phase FROM tasks WHERE task_id = ?1",
            params![task_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn record_turn_checkpoint(
        &self,
        run_id: &str,
        workspace_repo_id: &str,
        before_ref: &str,
        after_ref: Option<&str>,
    ) -> Result<()> {
        let conn = self.conn.lock().expect("store lock");
        let checkpoint_id = format!("ckpt-{}", Uuid::new_v4());
        conn.execute(
            "INSERT INTO turn_checkpoints (checkpoint_id, run_id, workspace_repo_id, before_ref, after_ref, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(run_id, workspace_repo_id) DO UPDATE SET
                after_ref = COALESCE(excluded.after_ref, turn_checkpoints.after_ref)",
            params![checkpoint_id, run_id, workspace_repo_id, before_ref, after_ref, now_ms()],
        )?;
        Ok(())
    }
}

fn map_task_summary(row: &rusqlite::Row<'_>) -> rusqlite::Result<TaskSummary> {
    Ok(TaskSummary {
        task_id: row.get(0)?,
        title: row.get(1)?,
        preparation_phase: row.get(2)?,
    })
}

fn list_task_checkouts(conn: &Connection, task_id: &str) -> Result<Vec<TaskCheckoutRow>> {
    let mut stmt = conn.prepare(
        "SELECT c.checkout_id, c.task_id, c.workspace_repo_id, r.repo_name, r.discovery_path,
                c.strategy, c.canonical_path, c.branch_name, c.base_ref, c.base_oid, c.phase,
                c.error_message, r.default_branch
         FROM task_checkouts c
         JOIN workspace_repos r ON r.workspace_repo_id = c.workspace_repo_id
         WHERE c.task_id = ?1
         ORDER BY r.repo_name ASC",
    )?;
    let rows = stmt.query_map([task_id], |row| {
        Ok(TaskCheckoutRow {
            checkout_id: row.get(0)?,
            task_id: row.get(1)?,
            workspace_repo_id: row.get(2)?,
            repo_name: row.get(3)?,
            discovery_path: row.get(4)?,
            strategy: row.get(5)?,
            canonical_path: row.get(6)?,
            branch_name: row.get(7)?,
            base_ref: row.get(8)?,
            base_oid: row.get(9)?,
            phase: row.get(10)?,
            error_message: row.get(11)?,
            default_branch: row.get(12)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn thread_scope(thread_id: &str) -> String {
    format!("thread:{thread_id}")
}

fn read_ring_retention() -> usize {
    std::env::var("DEVCROFT_NEXT_EVENT_RING_SIZE")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(DEFAULT_EVENT_RING_SIZE)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

pub(crate) fn hash_payload(value: &serde_json::Value) -> String {
    let bytes = serde_json::to_vec(value).unwrap_or_default();
    let digest = Sha256::digest(bytes);
    format!("{digest:x}")
}

fn check_receipt_tx(
    tx: &Connection,
    command_id: &str,
    expected_kind: &str,
    payload_hash: &str,
) -> Result<Option<String>, StoreError> {
    let existing: Option<(String, String, String)> = tx
        .query_row(
            "SELECT command_kind, payload_hash, response_json FROM command_receipts WHERE command_id = ?1",
            params![command_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((kind, existing_hash, response_json)) = existing else {
        return Ok(None);
    };
    if kind != expected_kind || existing_hash != payload_hash {
        return Err(StoreError::CommandConflict(format!(
            "command_id '{command_id}' was already used for a different payload"
        )));
    }
    Ok(Some(response_json))
}

fn insert_receipt_tx(
    tx: &rusqlite::Transaction<'_>,
    command_id: &str,
    kind: &str,
    payload_hash: &str,
    response_json: &str,
    now: i64,
) -> Result<()> {
    tx.execute(
        "INSERT INTO command_receipts (command_id, command_kind, payload_hash, response_json, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![command_id, kind, payload_hash, response_json, now],
    )?;
    Ok(())
}

fn append_event_tx(
    tx: &rusqlite::Transaction<'_>,
    ring_retention: usize,
    scope: &str,
    kind: &str,
    payload_json: String,
    now: i64,
) -> Result<EventEnvelope> {
    tx.execute(
        "INSERT INTO stream_events (scope, kind, payload_json, created_at_ms) VALUES (?1, ?2, ?3, ?4)",
        params![scope, kind, payload_json, now],
    )?;
    let seq = tx.last_insert_rowid();
    let cutoff = seq.saturating_sub(ring_retention as i64);
    if cutoff > 0 {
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

fn expire_pending_requests_tx(
    tx: &rusqlite::Transaction<'_>,
    run_id: &str,
    thread_id: &str,
    now: i64,
    events: &mut Vec<EventEnvelope>,
) -> Result<()> {
    let mut ids = Vec::new();
    {
        let mut stmt = tx.prepare(
            "SELECT request_id FROM runtime_requests WHERE run_id = ?1 AND status = 'pending'",
        )?;
        for row in stmt.query_map(params![run_id], |row| row.get::<_, String>(0))? {
            ids.push(row?);
        }
    }
    tx.execute(
        "UPDATE runtime_requests SET status = 'expired', resolved_at_ms = ?2
         WHERE run_id = ?1 AND status = 'pending'",
        params![run_id, now],
    )?;
    let ring = read_ring_retention();
    for request_id in ids {
        events.push(append_event_tx(
            tx,
            ring,
            &thread_scope(thread_id),
            "runtime_request_resolved",
            serde_json::json!({
                "request_id": request_id,
                "run_id": run_id,
                "thread_id": thread_id,
                "status": "expired",
            })
            .to_string(),
            now,
        )?);
    }
    Ok(())
}

fn cancel_pending_requests_tx(
    tx: &rusqlite::Transaction<'_>,
    ring_retention: usize,
    run_id: &str,
    thread_id: &str,
    now: i64,
    events: &mut Vec<EventEnvelope>,
) -> Result<()> {
    let mut ids = Vec::new();
    {
        let mut stmt = tx.prepare(
            "SELECT request_id FROM runtime_requests WHERE run_id = ?1 AND status = 'pending'",
        )?;
        for row in stmt.query_map(params![run_id], |row| row.get::<_, String>(0))? {
            ids.push(row?);
        }
    }
    tx.execute(
        "UPDATE runtime_requests SET status = 'cancelled', resolved_at_ms = ?2
         WHERE run_id = ?1 AND status = 'pending'",
        params![run_id, now],
    )?;
    for request_id in ids {
        events.push(append_event_tx(
            tx,
            ring_retention,
            &thread_scope(thread_id),
            "runtime_request_resolved",
            serde_json::json!({
                "request_id": request_id,
                "run_id": run_id,
                "thread_id": thread_id,
                "status": "cancelled",
            })
            .to_string(),
            now,
        )?);
    }
    Ok(())
}

fn load_run_tx(conn: &Connection, run_id: &str) -> Result<RunRecord> {
    conn.query_row(
        "SELECT r.run_id, r.thread_id, COALESCE(r.task_id, ''), r.provider_instance_id, r.model,
                r.write_mode, r.status, r.prompt,
                COALESCE(a.attempt_id, ''), COALESCE(a.status, ''),
                COALESCE(a.native_conversation_id, ''), COALESCE(a.native_turn_id, ''),
                r.error_message, r.created_at_ms,
                COALESCE(r.acknowledged_at_ms, 0), COALESCE(r.completed_at_ms, 0)
         FROM runs r
         LEFT JOIN attempts a ON a.run_id = r.run_id
           AND a.attempt_no = (SELECT MAX(attempt_no) FROM attempts WHERE run_id = r.run_id)
         WHERE r.run_id = ?1",
        params![run_id],
        map_run_row,
    )
    .context("load run record")
}

fn load_thread_runs(conn: &Connection, thread_id: &str) -> Result<Vec<RunRecord>> {
    let mut stmt = conn.prepare(
        "SELECT r.run_id, r.thread_id, COALESCE(r.task_id, ''), r.provider_instance_id, r.model,
                r.write_mode, r.status, r.prompt,
                COALESCE(a.attempt_id, ''), COALESCE(a.status, ''),
                COALESCE(a.native_conversation_id, ''), COALESCE(a.native_turn_id, ''),
                r.error_message, r.created_at_ms,
                COALESCE(r.acknowledged_at_ms, 0), COALESCE(r.completed_at_ms, 0)
         FROM runs r
         LEFT JOIN attempts a ON a.run_id = r.run_id
           AND a.attempt_no = (SELECT MAX(attempt_no) FROM attempts WHERE run_id = r.run_id)
         WHERE r.thread_id = ?1
         ORDER BY r.created_at_ms ASC, r.rowid ASC",
    )?;
    let rows = stmt.query_map(params![thread_id], map_run_row)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

fn map_run_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RunRecord> {
    let write_mode: String = row.get(5)?;
    let status: String = row.get(6)?;
    Ok(RunRecord {
        run_id: row.get(0)?,
        thread_id: row.get(1)?,
        task_id: row.get(2)?,
        provider_instance_id: row.get(3)?,
        model: row.get(4)?,
        write_mode: str_to_write_mode(&write_mode) as i32,
        status: str_to_run_status(&status) as i32,
        prompt: row.get(7)?,
        attempt_id: row.get(8)?,
        attempt_status: row.get(9)?,
        native_conversation_id: row.get(10)?,
        native_turn_id: row.get(11)?,
        error_message: row.get(12)?,
        created_at_ms: row.get(13)?,
        acknowledged_at_ms: row.get(14)?,
        completed_at_ms: row.get(15)?,
    })
}

fn load_timeline_item_tx(conn: &Connection, item_id: &str) -> Result<TimelineItem> {
    conn.query_row(
        "SELECT item_id, thread_id, item_seq, role, kind, content, COALESCE(run_id, ''), created_at_ms, metadata_json
         FROM timeline_items WHERE item_id = ?1",
        params![item_id],
        |row| {
            Ok(TimelineItem {
                item_id: row.get(0)?,
                thread_id: row.get(1)?,
                item_seq: row.get(2)?,
                role: row.get(3)?,
                kind: row.get(4)?,
                content: row.get(5)?,
                run_id: row.get(6)?,
                created_at_ms: row.get(7)?,
                metadata_json: row.get(8)?,
            })
        },
    )
    .context("load timeline item")
}

fn load_request_tx(conn: &Connection, request_id: &str) -> Result<RuntimeRequestRecord> {
    conn.query_row(
        "SELECT request_id, run_id, attempt_id, thread_id, native_request_id,
                kind, status, title, detail, options_json, decision, answer_json,
                created_at_ms, COALESCE(resolved_at_ms, 0)
         FROM runtime_requests WHERE request_id = ?1",
        params![request_id],
        map_request_row,
    )
    .context("load runtime request")
}

fn load_pending_requests(conn: &Connection, thread_id: &str) -> Result<Vec<RuntimeRequestRecord>> {
    let mut stmt = conn.prepare(
        "SELECT request_id, run_id, attempt_id, thread_id, native_request_id,
                kind, status, title, detail, options_json, decision, answer_json,
                created_at_ms, COALESCE(resolved_at_ms, 0)
         FROM runtime_requests
         WHERE thread_id = ?1 AND status = 'pending'
         ORDER BY created_at_ms ASC, rowid ASC",
    )?;
    let rows = stmt.query_map(params![thread_id], map_request_row)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

fn map_request_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RuntimeRequestRecord> {
    let kind_str: String = row.get(5)?;
    let status_str: String = row.get(6)?;
    let options_json: String = row.get(9)?;
    let options: Vec<String> = serde_json::from_str(&options_json).unwrap_or_default();
    Ok(RuntimeRequestRecord {
        request_id: row.get(0)?,
        run_id: row.get(1)?,
        attempt_id: row.get(2)?,
        thread_id: row.get(3)?,
        native_request_id: row.get(4)?,
        kind: str_to_request_kind(&kind_str) as i32,
        status: str_to_request_status(&status_str) as i32,
        title: row.get(7)?,
        detail: row.get(8)?,
        options,
        decision: row.get(10)?,
        answer_json: row.get(11)?,
        created_at_ms: row.get(12)?,
        resolved_at_ms: row.get(13)?,
    })
}

fn is_terminal_run_status(status: &str) -> bool {
    matches!(
        status,
        "completed" | "failed" | "cancelled" | "interrupted" | "uncertain"
    )
}

fn str_to_thread_kind(value: &str) -> ThreadKind {
    match value {
        "discovery" => ThreadKind::Discovery,
        "task_parent" => ThreadKind::TaskParent,
        "anchored_reply" => ThreadKind::AnchoredReply,
        "general" => ThreadKind::General,
        _ => ThreadKind::Unspecified,
    }
}

fn write_mode_to_str(mode: WriteMode) -> &'static str {
    match mode {
        WriteMode::Write => "write",
        WriteMode::ReadOnly | WriteMode::Unspecified => "read_only",
    }
}

fn str_to_write_mode(value: &str) -> WriteMode {
    match value {
        "write" => WriteMode::Write,
        "read_only" => WriteMode::ReadOnly,
        _ => WriteMode::Unspecified,
    }
}

fn str_to_run_status(value: &str) -> RunStatus {
    match value {
        "queued" => RunStatus::Queued,
        "dispatching" => RunStatus::Dispatching,
        "running" => RunStatus::Running,
        "waiting_for_input" => RunStatus::WaitingForInput,
        "completed" => RunStatus::Completed,
        "failed" => RunStatus::Failed,
        "cancelled" => RunStatus::Cancelled,
        "interrupted" => RunStatus::Interrupted,
        "uncertain" => RunStatus::Uncertain,
        _ => RunStatus::Unspecified,
    }
}

fn str_to_request_kind(value: &str) -> RuntimeRequestKind {
    match value {
        "permission" => RuntimeRequestKind::Permission,
        "question" => RuntimeRequestKind::Question,
        _ => RuntimeRequestKind::Unspecified,
    }
}

fn str_to_request_status(value: &str) -> RuntimeRequestStatus {
    match value {
        "pending" => RuntimeRequestStatus::Pending,
        "answered" => RuntimeRequestStatus::Answered,
        "expired" => RuntimeRequestStatus::Expired,
        "cancelled" => RuntimeRequestStatus::Cancelled,
        _ => RuntimeRequestStatus::Unspecified,
    }
}
