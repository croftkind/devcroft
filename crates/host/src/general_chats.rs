use std::{
    fs,
    future::Future,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use devcroft_next_agent_runtime::{
    ApprovalPolicy, ConversationKindContext, DispatchTurnRequest, LaunchContextInput,
    LaunchContextMaterializer, NativeSessionRecord, ProfileAccountConfig, ProviderAdapter,
    ProviderDriver, ProviderEvent, RuntimeRequestKind as AgentRuntimeRequestKind,
    match_native_session, terminate_process_group,
};
use devcroft_next_protocol::v1::{
    AnswerRequestRequest, AnswerRequestResponse, AttemptRecord, AttemptStatus,
    CancelAttemptRequest, CancelAttemptResponse, EnqueueWorkRequest, EnqueueWorkResponse,
    EventEnvelope, ResolveUncertainAttemptRequest, ResolveUncertainAttemptResponse,
    RetryAttemptRequest, RetryAttemptResponse, RuntimeRequestKind, RuntimeRequestRecord,
    RuntimeRequestStatus, TimelineItem, WorkRequestRecord, WorkRequestSource, WorkRequestStatus,
};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use uuid::Uuid;

use crate::{
    db::{append_stream_event, insert_receipt, lookup_receipt},
    error::{HostError, hash_payload, now_ms, require_text},
    inbox::{COMPLETION_SOURCE, COMPLETION_TITLE},
    mcp::McpAttemptContext,
    orchestrator::{
        ActiveAttemptRuntime, AttemptRecoverySummary, FORCE_KILL_SETTLE_WAIT_MS, Orchestrator,
        SettlementOutcome, execution_supported, is_attempt_process_still_alive, mcp_drain_timeout,
        non_empty, parse_uncertain_resolution, provider_kind_to_driver, resolve_approval_policy,
        resolve_cancel_grace_ms, resolve_conversation_provider_instance, truncate_summary,
        validate_json_object, validate_json_value_or_empty,
    },
};

const MAX_HANDOFF_ITEMS: usize = 20;
const MAX_HANDOFF_CHARS: usize = 8 * 1024;

#[derive(Debug, Clone)]
struct PreparedGeneralDispatch {
    profile_id: String,
    conversation_id: String,
    request_id: String,
    attempt_id: String,
    provider_instance_id: String,
    driver: ProviderDriver,
    account: ProfileAccountConfig,
    profile_instructions_md: String,
    profile_skills_dir: Option<PathBuf>,
    profile_mcp_servers: Vec<devcroft_next_agent_runtime::McpServerSpec>,
    model: String,
    effort: String,
    options_json: String,
    prompt: String,
    attachments: Vec<devcroft_next_agent_runtime::PromptAttachment>,
    cwd: PathBuf,
    approval_policy: ApprovalPolicy,
    resume_session: Option<NativeSessionRecord>,
    conversation_handoff: Option<String>,
    cancel_grace_ms: u64,
    attempt_record: AttemptRecord,
}

#[derive(Debug, Clone)]
struct InFlightGeneralAttempt {
    conversation_id: String,
    request_id: String,
    attempt_id: String,
    status: String,
    provider_instance_id: String,
    cwd: String,
    process_pid: Option<i64>,
    process_start_ms: Option<i64>,
    launch_started_at_ms: Option<i64>,
    requires_session_close: bool,
}

pub(crate) fn ensure_general_scratch_dir(
    data_root: &Path,
    profile_id: &str,
) -> Result<PathBuf, HostError> {
    let dir = data_root.join("general-scratch").join(profile_id);
    if !dir.exists() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .map_err(|err| {
                HostError::Internal(anyhow::anyhow!(
                    "create general scratch directory {}: {err}",
                    dir.display()
                ))
            })?;
    }
    Ok(dir)
}

pub(crate) fn load_general_work_request_record(
    conn: &Connection,
    request_id: &str,
) -> Result<WorkRequestRecord, HostError> {
    conn.query_row(
        "SELECT request_id, command_id, conversation_id, provider_instance_id,
                model, effort, options_json, anchors_json, prompt, status,
                created_at_ms, updated_at_ms, COALESCE(owner_attempt_id,''), source_kind
         FROM general_work_requests
         WHERE request_id = ?1",
        params![request_id],
        row_to_general_work_request,
    )
    .optional()?
    .ok_or_else(|| {
        HostError::NotFound(format!("general work request '{request_id}' was not found"))
    })
}

pub(crate) fn load_general_work_requests_for_conversation(
    conn: &Connection,
    conversation_id: &str,
) -> Result<Vec<WorkRequestRecord>, HostError> {
    let mut stmt = conn.prepare(
        "SELECT request_id, command_id, conversation_id, provider_instance_id,
                model, effort, options_json, anchors_json, prompt, status,
                created_at_ms, updated_at_ms, COALESCE(owner_attempt_id,''), source_kind
         FROM general_work_requests
         WHERE conversation_id = ?1
         ORDER BY created_at_ms ASC",
    )?;
    let rows = stmt
        .query_map(params![conversation_id], row_to_general_work_request)?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn row_to_general_work_request(row: &rusqlite::Row<'_>) -> rusqlite::Result<WorkRequestRecord> {
    let status_str: String = row.get(9)?;
    Ok(WorkRequestRecord {
        request_id: row.get(0)?,
        command_id: row.get(1)?,
        conversation_id: row.get(2)?,
        owner_attempt_id: row.get(12)?,
        source_kind: if row.get::<_, String>(13)? == "provider_proactive" {
            WorkRequestSource::ProviderProactive
        } else {
            WorkRequestSource::User
        } as i32,
        provider_instance_id: row.get(3)?,
        model: row.get(4)?,
        effort: row.get(5)?,
        options_json: row.get(6)?,
        target_repos: Vec::new(),
        anchors_json: row.get(7)?,
        prompt: row.get(8)?,
        wake_depth: 0,
        status: work_request_status_from_db(&status_str) as i32,
        created_at_ms: row.get(10)?,
        updated_at_ms: row.get(11)?,
    })
}

pub(crate) fn load_general_attempt_record(
    conn: &Connection,
    attempt_id: &str,
) -> Result<AttemptRecord, HostError> {
    conn.query_row(
        "SELECT attempt_id, request_id, attempt_no, status, cwd,
                COALESCE(process_pid, 0), COALESCE(process_start_ms, 0),
                native_conversation_id, native_turn_id, summary, error_message,
                created_at_ms, COALESCE(acknowledged_at_ms, 0), COALESCE(completed_at_ms, 0), usage_json
         FROM general_attempts
         WHERE attempt_id = ?1",
        params![attempt_id],
        row_to_general_attempt,
    )
    .optional()?
    .ok_or_else(|| HostError::NotFound(format!("general attempt '{attempt_id}' was not found")))
}

pub(crate) fn load_general_attempts_for_conversation(
    conn: &Connection,
    conversation_id: &str,
) -> Result<Vec<AttemptRecord>, HostError> {
    let mut stmt = conn.prepare(
        "SELECT a.attempt_id, a.request_id, a.attempt_no, a.status, a.cwd,
                COALESCE(a.process_pid, 0), COALESCE(a.process_start_ms, 0),
                a.native_conversation_id, a.native_turn_id, a.summary, a.error_message,
                a.created_at_ms, COALESCE(a.acknowledged_at_ms, 0), COALESCE(a.completed_at_ms, 0),
                a.usage_json
         FROM general_attempts a
         JOIN general_work_requests wr ON wr.request_id = a.request_id
         WHERE wr.conversation_id = ?1
         ORDER BY a.created_at_ms ASC, a.attempt_no ASC",
    )?;
    let rows = stmt
        .query_map(params![conversation_id], row_to_general_attempt)?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn row_to_general_attempt(row: &rusqlite::Row<'_>) -> rusqlite::Result<AttemptRecord> {
    let status_str: String = row.get(3)?;
    Ok(AttemptRecord {
        attempt_id: row.get(0)?,
        request_id: row.get(1)?,
        attempt_no: row.get(2)?,
        status: attempt_status_from_db(&status_str) as i32,
        cwd: row.get(4)?,
        locked_repos: Vec::new(),
        process_pid: row.get(5)?,
        process_start_ms: row.get(6)?,
        native_conversation_id: row.get(7)?,
        native_turn_id: row.get(8)?,
        summary: row.get(9)?,
        error_message: row.get(10)?,
        created_at_ms: row.get(11)?,
        acknowledged_at_ms: row.get(12)?,
        completed_at_ms: row.get(13)?,
        usage_json: row.get(14)?,
    })
}

pub(crate) fn load_general_runtime_request_record(
    conn: &Connection,
    runtime_request_id: &str,
) -> Result<RuntimeRequestRecord, HostError> {
    conn.query_row(
        "SELECT runtime_request_id, attempt_id, conversation_id, native_request_id,
                kind, status, title, detail, options_json, decision, answer_json,
                created_at_ms, COALESCE(resolved_at_ms, 0)
         FROM general_runtime_requests
         WHERE runtime_request_id = ?1",
        params![runtime_request_id],
        row_to_general_runtime_request,
    )
    .optional()?
    .ok_or_else(|| {
        HostError::NotFound(format!(
            "general runtime request '{runtime_request_id}' was not found"
        ))
    })
}

pub(crate) fn load_pending_general_runtime_requests(
    conn: &Connection,
    conversation_id: &str,
) -> Result<Vec<RuntimeRequestRecord>, HostError> {
    let mut stmt = conn.prepare(
        "SELECT runtime_request_id, attempt_id, conversation_id, native_request_id,
                kind, status, title, detail, options_json, decision, answer_json,
                created_at_ms, COALESCE(resolved_at_ms, 0)
         FROM general_runtime_requests
         WHERE conversation_id = ?1 AND status = 'pending'
         ORDER BY created_at_ms ASC",
    )?;
    let rows = stmt
        .query_map(params![conversation_id], row_to_general_runtime_request)?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn row_to_general_runtime_request(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<RuntimeRequestRecord> {
    let kind_str: String = row.get(4)?;
    let status_str: String = row.get(5)?;
    let options_json: String = row.get(8)?;
    let options: Vec<String> = serde_json::from_str(&options_json).unwrap_or_default();
    Ok(RuntimeRequestRecord {
        runtime_request_id: row.get(0)?,
        attempt_id: row.get(1)?,
        conversation_id: row.get(2)?,
        native_request_id: row.get(3)?,
        kind: match kind_str.as_str() {
            "permission" => RuntimeRequestKind::Permission as i32,
            "question" => RuntimeRequestKind::Question as i32,
            _ => RuntimeRequestKind::Unspecified as i32,
        },
        status: match status_str.as_str() {
            "pending" => RuntimeRequestStatus::Pending as i32,
            "answered" => RuntimeRequestStatus::Answered as i32,
            "expired" => RuntimeRequestStatus::Expired as i32,
            "cancelled" => RuntimeRequestStatus::Cancelled as i32,
            _ => RuntimeRequestStatus::Unspecified as i32,
        },
        title: row.get(6)?,
        detail: row.get(7)?,
        options,
        decision: row.get(9)?,
        answer_json: row.get(10)?,
        created_at_ms: row.get(11)?,
        resolved_at_ms: row.get(12)?,
    })
}

pub(crate) fn load_general_timeline_item_record(
    conn: &Connection,
    item_id: &str,
) -> Result<TimelineItem, HostError> {
    conn.query_row(
        "SELECT item_id, conversation_id, item_seq, role, kind, content,
                anchors_json, COALESCE(attempt_id, ''), metadata_json, created_at_ms
         FROM general_timeline_items
         WHERE item_id = ?1",
        params![item_id],
        |row| {
            Ok(TimelineItem {
                item_id: row.get(0)?,
                conversation_id: row.get(1)?,
                item_seq: row.get(2)?,
                role: row.get(3)?,
                kind: row.get(4)?,
                content: row.get(5)?,
                anchors_json: row.get(6)?,
                attempt_id: row.get(7)?,
                metadata_json: row.get(8)?,
                created_at_ms: row.get(9)?,
            })
        },
    )
    .optional()?
    .ok_or_else(|| HostError::NotFound(format!("general timeline item '{item_id}' was not found")))
}

fn append_general_timeline_item_in_tx(
    tx: &Transaction<'_>,
    conversation_id: &str,
    role: &str,
    kind: &str,
    content: &str,
    anchors_json: &str,
    attempt_id: Option<&str>,
    metadata: &Value,
    now: i64,
) -> Result<(String, i64, EventEnvelope), HostError> {
    let next_seq: i64 = tx.query_row(
        "SELECT COALESCE(MAX(item_seq), 0) + 1
         FROM general_timeline_items WHERE conversation_id = ?1",
        params![conversation_id],
        |r| r.get(0),
    )?;
    let item_id = format!("item-{}", Uuid::new_v4());
    tx.execute(
        "INSERT INTO general_timeline_items (
             item_id, conversation_id, item_seq, role, kind, content,
             anchors_json, attempt_id, metadata_json, created_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            item_id,
            conversation_id,
            next_seq,
            role,
            kind,
            content,
            anchors_json,
            attempt_id,
            metadata.to_string(),
            now
        ],
    )?;
    tx.execute(
        "UPDATE general_conversations
         SET revision = revision + 1, updated_at_ms = ?1
         WHERE conversation_id = ?2",
        params![now, conversation_id],
    )?;
    let event = append_stream_event(
        tx,
        &format!("conversation:{conversation_id}"),
        "timeline_item_added",
        &json!({
            "conversation_id": conversation_id,
            "item_id": item_id,
            "item_seq": next_seq,
            "role": role,
            "kind": kind,
            "attempt_id": attempt_id,
        }),
    )?;
    Ok((item_id, next_seq, event))
}

fn load_general_session_and_handoff(
    conn: &Connection,
    conversation_id: &str,
    provider_instance_id: &str,
    cwd: &Path,
    current_request_id: &str,
) -> Result<(Option<NativeSessionRecord>, Option<String>), HostError> {
    let mut stmt = conn.prepare(
        "SELECT native_session_id, conversation_id, provider_instance_id, cwd, native_ref, coverage_item_seq
         FROM general_native_sessions
         WHERE conversation_id = ?1 AND provider_instance_id = ?2
         ORDER BY updated_at_ms ASC, rowid ASC",
    )?;
    let candidates: Vec<NativeSessionRecord> = stmt
        .query_map(params![conversation_id, provider_instance_id], |row| {
            Ok(NativeSessionRecord {
                native_session_id: row.get(0)?,
                conversation_id: row.get(1)?,
                provider_instance_id: row.get(2)?,
                cwd: PathBuf::from(row.get::<_, String>(3)?),
                native_ref: row.get(4)?,
                coverage_item_seq: row.get(5)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);

    let latest_prior_seq: i64 = conn.query_row(
        "SELECT COALESCE(MAX(ti.item_seq), 0)
         FROM general_timeline_items ti
         LEFT JOIN general_work_requests wr
           ON ti.kind = 'user_message'
          AND wr.request_id = json_extract(ti.metadata_json, '$.request_id')
         WHERE ti.conversation_id = ?1
           AND NOT (ti.kind = 'user_message'
                    AND json_extract(ti.metadata_json, '$.request_id') = ?2)
           AND COALESCE(wr.status, '') != 'queued'",
        params![conversation_id, current_request_id],
        |r| r.get(0),
    )?;

    let matched = match_native_session(&candidates, conversation_id, provider_instance_id, cwd)
        .filter(|session| session.coverage_item_seq >= latest_prior_seq)
        .cloned();

    let mut items_stmt = conn.prepare(
        "SELECT ti.role, ti.kind, ti.content
         FROM general_timeline_items ti
         LEFT JOIN general_work_requests wr
           ON ti.kind = 'user_message'
          AND wr.request_id = json_extract(ti.metadata_json, '$.request_id')
         WHERE ti.conversation_id = ?1
           AND ti.kind IN ('user_message', 'assistant_message')
           AND NOT (ti.kind = 'user_message'
                    AND json_extract(ti.metadata_json, '$.request_id') = ?2)
           AND COALESCE(wr.status, '') != 'queued'
         ORDER BY ti.item_seq DESC LIMIT ?3",
    )?;
    let rows: Vec<(String, String)> = items_stmt
        .query_map(
            params![
                conversation_id,
                current_request_id,
                MAX_HANDOFF_ITEMS as i64
            ],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(2)?)),
        )?
        .collect::<Result<Vec<_>, _>>()?;

    let handoff = crate::orchestrator::format_handoff_from_newest(rows, MAX_HANDOFF_CHARS);
    Ok((matched, handoff))
}

fn upsert_general_native_session_in_tx(
    tx: &Transaction<'_>,
    conversation_id: &str,
    provider_instance_id: &str,
    cwd: &str,
    native_ref: &str,
    now: i64,
) -> Result<(), HostError> {
    let max_seq: i64 = tx.query_row(
        "SELECT COALESCE(MAX(item_seq), 0) FROM general_timeline_items WHERE conversation_id = ?1",
        params![conversation_id],
        |r| r.get(0),
    )?;
    let existing_id: Option<String> = tx
        .query_row(
            "SELECT native_session_id FROM general_native_sessions
             WHERE conversation_id = ?1 AND provider_instance_id = ?2 AND cwd = ?3
             LIMIT 1",
            params![conversation_id, provider_instance_id, cwd],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(id) = existing_id {
        tx.execute(
            "UPDATE general_native_sessions
             SET native_ref = ?1, coverage_item_seq = ?2, updated_at_ms = ?3
             WHERE native_session_id = ?4",
            params![native_ref, max_seq, now, id],
        )?;
    } else {
        tx.execute(
            "INSERT INTO general_native_sessions (
                 native_session_id, conversation_id, provider_instance_id, cwd,
                 native_ref, coverage_item_seq, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
            params![
                format!("ns-{}", Uuid::new_v4()),
                conversation_id,
                provider_instance_id,
                cwd,
                native_ref,
                max_seq,
                now
            ],
        )?;
    }
    Ok(())
}

fn clear_general_native_session_in_tx(
    tx: &Transaction<'_>,
    conversation_id: &str,
    provider_instance_id: &str,
    cwd: &str,
) -> Result<(), HostError> {
    tx.execute(
        "DELETE FROM general_native_sessions
         WHERE conversation_id = ?1 AND provider_instance_id = ?2 AND cwd = ?3",
        params![conversation_id, provider_instance_id, cwd],
    )?;
    Ok(())
}

fn expire_pending_general_runtime_requests_in_tx(
    tx: &Transaction<'_>,
    attempt_id: &str,
    now: i64,
) -> Result<Vec<String>, HostError> {
    let mut stmt = tx.prepare(
        "SELECT runtime_request_id FROM general_runtime_requests
         WHERE attempt_id = ?1 AND status = 'pending'",
    )?;
    let ids: Vec<String> = stmt
        .query_map(params![attempt_id], |r| r.get(0))?
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);
    if !ids.is_empty() {
        tx.execute(
            "UPDATE general_runtime_requests
             SET status = 'expired', resolved_at_ms = ?1
             WHERE attempt_id = ?2 AND status = 'pending'",
            params![now, attempt_id],
        )?;
    }
    Ok(ids)
}

fn work_request_status_from_db(s: &str) -> WorkRequestStatus {
    match s {
        "queued" => WorkRequestStatus::Queued,
        "running" => WorkRequestStatus::Running,
        "completed" => WorkRequestStatus::Completed,
        "failed" => WorkRequestStatus::Failed,
        "cancelled" => WorkRequestStatus::Cancelled,
        "interrupted" => WorkRequestStatus::Interrupted,
        "uncertain" => WorkRequestStatus::Uncertain,
        _ => WorkRequestStatus::Unspecified,
    }
}

fn attempt_status_from_db(s: &str) -> AttemptStatus {
    match s {
        "dispatching" => AttemptStatus::Dispatching,
        "background_running" => AttemptStatus::BackgroundRunning,
        "running" => AttemptStatus::Running,
        "waiting_for_input" => AttemptStatus::WaitingForInput,
        "cancelling" => AttemptStatus::Cancelling,
        "completed" => AttemptStatus::Completed,
        "failed" => AttemptStatus::Failed,
        "cancelled" => AttemptStatus::Cancelled,
        "interrupted" => AttemptStatus::Interrupted,
        "uncertain" => AttemptStatus::Uncertain,
        _ => AttemptStatus::Unspecified,
    }
}

fn load_general_enqueue_receipt_response(
    host_db: &crate::db::HostDb,
    receipt_json: &str,
) -> Result<EnqueueWorkResponse, HostError> {
    let parsed: Value = serde_json::from_str(receipt_json)?;
    let request_id = parsed
        .get("request_id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let user_item_id = parsed
        .get("user_item_id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let conversation_revision = parsed
        .get("conversation_revision")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let (work_request, user_item, attempt) = host_db.with_conn(|conn| {
        let wr = load_general_work_request_record(conn, request_id)?;
        let item = if user_item_id.is_empty() {
            None
        } else {
            load_general_timeline_item_record(conn, user_item_id).ok()
        };
        let att_id: Option<String> = conn
            .query_row(
                "SELECT attempt_id FROM general_attempts WHERE request_id = ?1 ORDER BY attempt_no DESC LIMIT 1",
                params![request_id],
                |r| r.get(0),
            )
            .optional()?;
        let att = match att_id {
            Some(id) => Some(load_general_attempt_record(conn, &id)?),
            None => None,
        };
        Ok((wr, item, att))
    })?;
    Ok(EnqueueWorkResponse {
        work_request: Some(work_request),
        attempt,
        user_item,
        conversation_revision,
        deduplicated: true,
    })
}

impl Orchestrator {
    pub(crate) async fn enqueue_general_work(
        self: &Arc<Self>,
        req: EnqueueWorkRequest,
    ) -> Result<EnqueueWorkResponse, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?.to_owned();
        let conversation_id =
            require_text(&req.conversation_id, "conversation_id is required")?.to_owned();
        let prompt = require_text(&req.prompt, "prompt is required")?.to_owned();
        let options_json = validate_json_object(&req.options_json, "options_json")?;
        let requested_pi_id = req.provider_instance_id.trim().to_owned();
        let requested_model = req.model.trim().to_owned();
        let requested_effort = req.effort.trim().to_owned();
        let mut parsed_anchors = crate::content::parse_message_anchors(&req.anchors_json)?;
        let raw_anchors_json = serde_json::to_string(&parsed_anchors)?;

        let payload_hash = hash_payload(&json!({
            "workspace_id": "",
            "profile_id": req.profile_id.trim(),
            "conversation_id": conversation_id,
            "provider_instance_id": requested_pi_id,
            "model": requested_model,
            "effort": requested_effort,
            "options_json": options_json,
            "prompt": prompt,
            "anchors_json": raw_anchors_json,
            "expected_revision": req.expected_revision,
        }));

        if let Some(receipt_json) = self.host_db.with_conn(|conn| {
            lookup_receipt(conn, &command_id, "enqueue_general_work", &payload_hash)
        })? {
            return load_general_enqueue_receipt_response(&self.host_db, &receipt_json);
        }

        let (profile_id, conv_pi_id) = self.host_db.with_conn(|conn| {
            conn.query_row(
                "SELECT profile_id, provider_instance_id
                 FROM general_conversations WHERE conversation_id = ?1",
                params![conversation_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?
            .ok_or_else(|| {
                HostError::NotFound(format!(
                    "general conversation '{conversation_id}' was not found"
                ))
            })
        })?;
        if !req.profile_id.trim().is_empty() && req.profile_id.trim() != profile_id {
            return Err(HostError::InvalidArgument(format!(
                "general conversation '{conversation_id}' belongs to profile '{profile_id}', not '{}'",
                req.profile_id.trim()
            )));
        }

        let profile = self.profiles.get(&profile_id)?;
        let instance =
            resolve_conversation_provider_instance(&profile, &conv_pi_id, &requested_pi_id)?;
        let driver = provider_kind_to_driver(instance.provider)?;
        if !execution_supported(driver) {
            return Err(HostError::FailedPrecondition(format!(
                "provider '{}' is not executable in this host build",
                driver.as_str()
            )));
        }
        crate::content::validate_provider_attachments(driver, &prompt, &parsed_anchors)?;
        let staged_attachments = crate::content::materialize_file_attachments(
            &self.workspaces.data_root().join("general-attachments"),
            &mut parsed_anchors,
        )?;
        let anchors_json = serde_json::to_string(&parsed_anchors)?;
        let resolved_model = non_empty(&requested_model)
            .or_else(|| non_empty(&instance.default_model))
            .unwrap_or("default")
            .to_owned();
        let resolved_effort = non_empty(&requested_effort)
            .or_else(|| non_empty(&instance.default_effort))
            .unwrap_or("")
            .to_owned();
        let resolved_pi_id = instance.provider_instance_id.clone();

        let ((request_id, user_item_id, conversation_revision, deduplicated), _) =
            self.host_db.with_tx_post_commit(
                |tx| {
                    if let Some(receipt_json) =
                        lookup_receipt(tx, &command_id, "enqueue_general_work", &payload_hash)?
                    {
                        let parsed: Value = serde_json::from_str(&receipt_json)?;
                        return Ok((
                            (
                                parsed["request_id"].as_str().unwrap_or_default().to_owned(),
                                parsed["user_item_id"]
                                    .as_str()
                                    .unwrap_or_default()
                                    .to_owned(),
                                parsed["conversation_revision"].as_i64().unwrap_or(0),
                                true,
                            ),
                            Vec::new(),
                        ));
                    }

                    let (current_rev, current_title): (i64, String) = tx
                        .query_row(
                            "SELECT revision, title FROM general_conversations WHERE conversation_id = ?1",
                            params![conversation_id],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?
                        .ok_or_else(|| {
                            HostError::NotFound(format!(
                                "general conversation '{conversation_id}' was not found"
                            ))
                        })?;

                    if req.expected_revision > 0 && current_rev != req.expected_revision {
                        return Err(HostError::FailedPrecondition(format!(
                            "conversation revision mismatch: expected {}, actual {current_rev}",
                            req.expected_revision
                        )));
                    }

                    let now = now_ms();
                    let request_id = format!("req-{}", Uuid::new_v4());
                    let mut out_events = Vec::new();
                    let prev_pi = conv_pi_id.trim();
                    if !prev_pi.is_empty() && prev_pi != resolved_pi_id {
                        let old_label = profile
                            .provider_instances
                            .iter()
                            .find(|pi| pi.provider_instance_id == prev_pi)
                            .map(|pi| pi.display_name.as_str())
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or(prev_pi);
                        let new_label = if instance.display_name.trim().is_empty() {
                            resolved_pi_id.as_str()
                        } else {
                            instance.display_name.as_str()
                        };
                        let (_switch_id, _switch_seq, switch_evt) =
                            append_general_timeline_item_in_tx(
                                tx,
                                &conversation_id,
                                "system",
                                "provider_switched",
                                &format!("Switched provider from {old_label} to {new_label}"),
                                "[]",
                                None,
                                &json!({
                                    "from_provider_instance_id": prev_pi,
                                    "to_provider_instance_id": resolved_pi_id,
                                }),
                                now,
                            )?;
                        out_events.push(switch_evt);
                    }
                    let (user_item_id, _seq, item_evt) = append_general_timeline_item_in_tx(
                        tx,
                        &conversation_id,
                        "user",
                        "user_message",
                        &prompt,
                        &anchors_json,
                        None,
                        &json!({ "request_id": request_id }),
                        now,
                    )?;
                    out_events.push(item_evt);

                    if current_title.trim().is_empty()
                        || current_title.trim().eq_ignore_ascii_case("New general chat")
                    {
                        let auto_title = truncate_summary(&prompt);
                        if !auto_title.is_empty() {
                            tx.execute(
                                "UPDATE general_conversations
                                 SET title = ?1, provider_instance_id = ?2
                                 WHERE conversation_id = ?3",
                                params![auto_title, resolved_pi_id, conversation_id],
                            )?;
                        } else {
                            tx.execute(
                                "UPDATE general_conversations SET provider_instance_id = ?1 WHERE conversation_id = ?2",
                                params![resolved_pi_id, conversation_id],
                            )?;
                        }
                    } else if conv_pi_id.trim() != resolved_pi_id {
                        tx.execute(
                            "UPDATE general_conversations SET provider_instance_id = ?1 WHERE conversation_id = ?2",
                            params![resolved_pi_id, conversation_id],
                        )?;
                    }

                    tx.execute(
                        "INSERT INTO general_work_requests (
                             request_id, command_id, conversation_id, provider_instance_id,
                             model, effort, options_json, anchors_json, prompt,
                             status, created_at_ms, updated_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'queued', ?10, ?10)",
                        params![
                            request_id,
                            command_id,
                            conversation_id,
                            resolved_pi_id,
                            resolved_model,
                            resolved_effort,
                            options_json,
                            anchors_json,
                            prompt,
                            now
                        ],
                    )?;

                    let new_rev: i64 = tx.query_row(
                        "SELECT revision FROM general_conversations WHERE conversation_id = ?1",
                        params![conversation_id],
                        |r| r.get(0),
                    )?;

                    let wr_evt = append_stream_event(
                        tx,
                        &format!("conversation:{conversation_id}"),
                        "work_request_enqueued",
                        &json!({
                            "conversation_id": conversation_id,
                            "request_id": request_id,
                            "status": "queued",
                        }),
                    )?;

                    insert_receipt(
                        tx,
                        &command_id,
                        "enqueue_general_work",
                        &payload_hash,
                        &json!({
                            "request_id": request_id,
                            "user_item_id": user_item_id,
                            "conversation_revision": new_rev,
                        })
                        .to_string(),
                    )?;

                    out_events.push(wr_evt);
                    Ok(((request_id, user_item_id, new_rev, false), out_events))
                },
                |(_, events)| {
                    for evt in events {
                        self.events.publish_host(evt.clone());
                    }
                    Ok(())
                },
            )?;

        if deduplicated {
            return self.host_db.with_conn(|conn| {
                Ok(EnqueueWorkResponse {
                    work_request: Some(load_general_work_request_record(conn, &request_id)?),
                    attempt: None,
                    user_item: load_general_timeline_item_record(conn, &user_item_id).ok(),
                    conversation_revision,
                    deduplicated: true,
                })
            });
        }
        staged_attachments.commit();

        self.notify_live(&conversation_id);
        let attempt = self
            .try_admit_general_conversation(&conversation_id)
            .await?;
        let (work_request, user_item) = self.host_db.with_conn(|conn| {
            Ok((
                load_general_work_request_record(conn, &request_id)?,
                load_general_timeline_item_record(conn, &user_item_id)?,
            ))
        })?;

        Ok(EnqueueWorkResponse {
            work_request: Some(work_request),
            attempt,
            user_item: Some(user_item),
            conversation_revision,
            deduplicated: false,
        })
    }

    pub(crate) async fn cancel_queued_general_work(
        &self,
        req: devcroft_next_protocol::v1::CancelQueuedWorkRequest,
    ) -> Result<devcroft_next_protocol::v1::CancelQueuedWorkResponse, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?;
        let request_id = require_text(&req.request_id, "request_id is required")?;
        let command_kind = "cancel_queued_general_work";
        let payload_hash = hash_payload(&json!({
            "profile_id": req.profile_id.trim(),
            "request_id": request_id,
        }));
        let ((work_request, deduplicated), _) = self.host_db.with_tx_post_commit(
            |tx| {
                if lookup_receipt(tx, command_id, command_kind, &payload_hash)?.is_some() {
                    let rec = load_general_work_request_record(tx, request_id)?;
                    return Ok(((rec, true), Vec::new()));
                }
                let row: Option<(String, String)> = tx
                    .query_row(
                        "SELECT conversation_id, status FROM general_work_requests WHERE request_id = ?1",
                        params![request_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((conversation_id, status)) = row else {
                    return Err(HostError::NotFound(format!(
                        "general work request '{request_id}' was not found"
                    )));
                };
                if status != "queued" {
                    return Err(HostError::FailedPrecondition(format!(
                        "general work request '{request_id}' is '{status}', not queued"
                    )));
                }
                let now = now_ms();
                tx.execute(
                    "UPDATE general_work_requests SET status = 'cancelled', updated_at_ms = ?1 WHERE request_id = ?2",
                    params![now, request_id],
                )?;
                tx.execute(
                    "DELETE FROM general_timeline_items
                     WHERE conversation_id = ?1
                       AND role = 'user'
                       AND json_extract(metadata_json, '$.request_id') = ?2",
                    params![conversation_id, request_id],
                )?;
                tx.execute(
                    "UPDATE general_conversations SET revision = revision + 1, updated_at_ms = ?1 WHERE conversation_id = ?2",
                    params![now, conversation_id],
                )?;
                let evt = append_stream_event(
                    tx,
                    &format!("conversation:{conversation_id}"),
                    "work_request_cancelled",
                    &json!({
                        "conversation_id": conversation_id,
                        "request_id": request_id,
                    }),
                )?;
                let rec = load_general_work_request_record(tx, request_id)?;
                insert_receipt(
                    tx,
                    command_id,
                    command_kind,
                    &payload_hash,
                    &json!({ "request_id": request_id }).to_string(),
                )?;
                Ok(((rec, false), vec![evt]))
            },
            |(_, evts)| {
                for evt in evts {
                    self.events.publish_host(evt.clone());
                }
                Ok(())
            },
        )?;
        Ok(devcroft_next_protocol::v1::CancelQueuedWorkResponse {
            work_request: Some(work_request),
            deduplicated,
        })
    }

    pub(crate) async fn try_admit_general_conversation(
        self: &Arc<Self>,
        conversation_id: &str,
    ) -> Result<Option<AttemptRecord>, HostError> {
        let maybe_dispatch = self.admit_general_conversation_locked(conversation_id)?;
        let Some(dispatch) = maybe_dispatch else {
            return Ok(None);
        };
        let record = dispatch.attempt_record.clone();
        let orch = Arc::clone(self);
        tokio::spawn(async move {
            orch.spawn_dispatched_general_attempt(dispatch).await;
        });
        Ok(Some(record))
    }

    fn admit_general_conversation_locked(
        &self,
        conversation_id: &str,
    ) -> Result<Option<PreparedGeneralDispatch>, HostError> {
        // Peek candidate first so we can load profile/account info before opening the write tx.
        let candidate: Option<(
            String,
            String,
            String,
            String,
            String,
            String,
            String,
            String,
        )> =
            self.host_db.with_conn(|conn| {
                let has_blocker: bool = conn.query_row(
                    "SELECT EXISTS (
                         SELECT 1 FROM general_attempts a
                         JOIN general_work_requests wr ON wr.request_id = a.request_id
                         WHERE wr.conversation_id = ?1
                           AND a.status IN ('dispatching', 'running', 'background_running', 'waiting_for_input', 'cancelling', 'uncertain')
                     )",
                    params![conversation_id],
                    |r| r.get(0),
                )?;
                if has_blocker {
                    return Ok(None);
                }
                conn.query_row(
                    "SELECT wr.request_id, c.profile_id, wr.provider_instance_id,
                            wr.model, wr.effort, wr.options_json, wr.prompt, wr.anchors_json
                     FROM general_work_requests wr
                     JOIN general_conversations c ON c.conversation_id = wr.conversation_id
                     WHERE wr.conversation_id = ?1 AND wr.status = 'queued'
                     ORDER BY wr.created_at_ms ASC
                     LIMIT 1",
                    params![conversation_id],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, String>(3)?,
                            r.get::<_, String>(4)?,
                            r.get::<_, String>(5)?,
                            r.get::<_, String>(6)?,
                            r.get::<_, String>(7)?,
                        ))
                    },
                )
                .optional()
                .map_err(Into::into)
            })?;

        let Some((
            request_id,
            profile_id,
            pi_id,
            model,
            effort,
            options_json,
            raw_prompt,
            anchors_json,
        )) = candidate
        else {
            return Ok(None);
        };
        let prompt = crate::content::prompt_with_artifact_anchors(raw_prompt, &anchors_json);
        let attachments = crate::content::extract_prompt_attachments(&anchors_json);

        let profile = self.profiles.get(&profile_id)?;
        let instance = profile
            .provider_instances
            .iter()
            .find(|pi| pi.provider_instance_id == pi_id)
            .cloned()
            .ok_or_else(|| {
                HostError::NotFound(format!(
                    "provider instance '{pi_id}' was not found on profile '{profile_id}'"
                ))
            })?;
        let driver = provider_kind_to_driver(instance.provider)?;
        let account = crate::profiles::managed_account(
            self.workspaces.data_root(),
            &profile,
            &instance,
            driver,
        )?;
        let profile_instructions_md = profile.instructions_md.clone();
        let profile_skills_dir = non_empty(&profile.skills_dir).map(PathBuf::from);
        let profile_mcp_servers =
            crate::profiles::parse_profile_mcp_servers(&profile.mcp_servers_json);
        let approval_policy = resolve_approval_policy(&options_json, &instance);
        let cancel_grace_ms = resolve_cancel_grace_ms(&options_json, driver);

        let cwd = ensure_general_scratch_dir(self.workspaces.data_root(), &profile_id)?;
        let attempt_id = format!("att-{}", Uuid::new_v4());
        let cwd_str = cwd.to_string_lossy().into_owned();

        let committed = self.host_db.with_tx_post_commit(
            |tx| {
                let has_blocker: bool = tx.query_row(
                    "SELECT EXISTS (
                         SELECT 1 FROM general_attempts a
                         JOIN general_work_requests wr ON wr.request_id = a.request_id
                         WHERE wr.conversation_id = ?1
                           AND a.status IN ('dispatching', 'running', 'background_running', 'waiting_for_input', 'cancelling', 'uncertain')
                     )",
                    params![conversation_id],
                    |r| r.get(0),
                )?;
                if has_blocker {
                    return Ok((None, Vec::new()));
                }
                let still_queued: Option<String> = tx
                    .query_row(
                        "SELECT status FROM general_work_requests WHERE request_id = ?1",
                        params![request_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                if still_queued.as_deref() != Some("queued") {
                    return Ok((None, Vec::new()));
                }

                let next_attempt_no: i32 = tx.query_row(
                    "SELECT COALESCE(MAX(attempt_no), 0) + 1 FROM general_attempts WHERE request_id = ?1",
                    params![request_id],
                    |r| r.get(0),
                )?;
                let now = now_ms();
                tx.execute(
                    "UPDATE general_work_requests SET status = 'running', updated_at_ms = ?1 WHERE request_id = ?2",
                    params![now, request_id],
                )?;
                crate::orchestrator::promote_admitted_user_item_in_tx(
                    tx,
                    "general_",
                    conversation_id,
                    &request_id,
                    now,
                )?;
                tx.execute(
                    "INSERT INTO general_attempts (
                         attempt_id, request_id, attempt_no, status, cwd, created_at_ms
                     ) VALUES (?1, ?2, ?3, 'dispatching', ?4, ?5)",
                    params![attempt_id, request_id, next_attempt_no, cwd_str, now],
                )?;
                tx.execute(
                    "UPDATE general_conversations SET revision = revision + 1, updated_at_ms = ?1 WHERE conversation_id = ?2",
                    params![now, conversation_id],
                )?;

                let (resume_session, conversation_handoff) = load_general_session_and_handoff(
                    tx,
                    conversation_id,
                    &pi_id,
                    &cwd,
                    &request_id,
                )?;
                let attempt_record = load_general_attempt_record(tx, &attempt_id)?;
                let evt = append_stream_event(
                    tx,
                    &format!("conversation:{conversation_id}"),
                    "attempt_started",
                    &json!({
                        "conversation_id": conversation_id,
                        "request_id": request_id,
                        "attempt_id": attempt_id,
                        "attempt_no": next_attempt_no,
                        "status": "dispatching",
                        "provider_instance_id": pi_id,
                        "model": model,
                    }),
                )?;

                Ok((Some((attempt_record, resume_session, conversation_handoff)), vec![evt]))
            },
            |(_, events)| {
                for evt in events {
                    self.events.publish_host(evt.clone());
                }
                Ok(())
            },
        )?;

        let Some((attempt_record, resume_session, conversation_handoff)) = committed.0 else {
            return Ok(None);
        };

        Ok(Some(PreparedGeneralDispatch {
            profile_id,
            conversation_id: conversation_id.to_owned(),
            request_id,
            attempt_id,
            provider_instance_id: pi_id,
            driver,
            account,
            profile_instructions_md,
            profile_skills_dir,
            profile_mcp_servers,
            model,
            effort,
            options_json,
            prompt,
            attachments,
            cwd,
            approval_policy,
            resume_session,
            conversation_handoff,
            cancel_grace_ms,
            attempt_record,
        }))
    }

    fn spawn_dispatched_general_attempt<'a>(
        self: &'a Arc<Self>,
        mut dispatch: PreparedGeneralDispatch,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            let (stopped_tx, _) = watch::channel(false);
            let runtime = Arc::new(ActiveAttemptRuntime {
                queued: Default::default(),
                workspace_id: String::new(),
                session_id: None,
                conversation_id: dispatch.conversation_id.clone(),
                request_id: dispatch.request_id.clone(),
                attempt_id: dispatch.attempt_id.clone(),
                driver: dispatch.driver,
                cancel_grace_ms: dispatch.cancel_grace_ms,
                handle: Mutex::new(None),
                process_pid: Mutex::new(None),
                live_trace: Mutex::new(crate::orchestrator::trace::TurnTrace::new()),
                cancel_requested: AtomicBool::new(false),
                force_kill_requested: AtomicBool::new(false),
                watchdog_started: AtomicBool::new(false),
                settled: AtomicBool::new(false),
                stopped_tx,
            });

            self.active_attempts
                .lock()
                .expect("active_attempts lock")
                .insert(dispatch.attempt_id.clone(), Arc::clone(&runtime));

            let already_cancelling = self
                .host_db
                .with_conn(|conn| {
                    let st: Option<String> = conn
                        .query_row(
                            "SELECT status FROM general_attempts WHERE attempt_id = ?1",
                            params![dispatch.attempt_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    Ok(st.as_deref() == Some("cancelling"))
                })
                .unwrap_or(false);
            if already_cancelling {
                runtime.mark_provider_stopped();
                self.active_attempts
                    .lock()
                    .expect("active_attempts lock")
                    .remove(&dispatch.attempt_id);
                if runtime.try_claim_settlement() {
                    self.settle_confirmed_general_attempt(
                        &dispatch,
                        SettlementOutcome::Cancelled {
                            partial_text: String::new(),
                        },
                    )
                    .await;
                }
                return;
            }

            let launch_context = match LaunchContextMaterializer::materialize(&LaunchContextInput {
                conversation_kind: Some(ConversationKindContext::General),
                profile_instructions_md: dispatch.profile_instructions_md.clone(),
                profile_skills_dir: dispatch.profile_skills_dir.clone(),
                workspace_dir: None,
                repo_index_md: String::new(),
                workspace_repos_root: None,
                session_repos_root: None,
                checked_out_repos: Vec::new(),
                linked_tasks_md: None,
                locked_repos: Vec::new(),
                read_only_sibling_repos: Vec::new(),
                conversation_handoff: dispatch.conversation_handoff.clone(),
                extra_instructions_md: None,
                current_provider_instance_id: Some(dispatch.provider_instance_id.clone()),
                current_model: non_empty(&dispatch.model).map(str::to_owned),
                current_effort: non_empty(&dispatch.effort).map(str::to_owned),
                profile_providers: Vec::new(),
            }) {
                Ok(ctx) => ctx,
                Err(err) => {
                    runtime.mark_provider_stopped();
                    self.active_attempts
                        .lock()
                        .expect("active_attempts lock")
                        .remove(&dispatch.attempt_id);
                    if runtime.try_claim_settlement() {
                        self.settle_confirmed_general_attempt(
                            &dispatch,
                            SettlementOutcome::Failed {
                                message: format!("failed to materialize launch context: {err:#}"),
                                partial_text: String::new(),
                            },
                        )
                        .await;
                    }
                    return;
                }
            };

            let launch_boundary = self.host_db.with_tx(|tx| {
                let now = now_ms();
                let updated = tx.execute(
                    "UPDATE general_attempts
                 SET launch_started_at_ms = ?1, requires_session_close = ?3
                 WHERE attempt_id = ?2 AND status = 'dispatching'",
                    params![
                        now,
                        dispatch.attempt_id,
                        dispatch.driver == ProviderDriver::Antigravity
                    ],
                )?;
                Ok(updated > 0)
            });
            match launch_boundary {
                Ok(true) => {}
                Ok(false) => {
                    runtime.mark_provider_stopped();
                    self.active_attempts
                        .lock()
                        .expect("active_attempts lock")
                        .remove(&dispatch.attempt_id);
                    if runtime.try_claim_settlement() {
                        self.settle_confirmed_general_attempt(
                            &dispatch,
                            SettlementOutcome::Cancelled {
                                partial_text: String::new(),
                            },
                        )
                        .await;
                    }
                    return;
                }
                Err(err) => {
                    runtime.mark_provider_stopped();
                    self.active_attempts
                        .lock()
                        .expect("active_attempts lock")
                        .remove(&dispatch.attempt_id);
                    if runtime.try_claim_settlement() {
                        self.settle_confirmed_general_attempt(
                            &dispatch,
                            SettlementOutcome::Failed {
                                message: format!(
                                    "failed to record provider launch boundary: {err}"
                                ),
                                partial_text: String::new(),
                            },
                        )
                        .await;
                    }
                    return;
                }
            }

            if runtime.is_settled() {
                runtime.mark_provider_stopped();
                self.active_attempts
                    .lock()
                    .expect("active_attempts lock")
                    .remove(&dispatch.attempt_id);
                return;
            }
            if runtime.cancel_requested.load(Ordering::Acquire) {
                runtime.mark_provider_stopped();
                self.active_attempts
                    .lock()
                    .expect("active_attempts lock")
                    .remove(&dispatch.attempt_id);
                if runtime.try_claim_settlement() {
                    self.settle_confirmed_general_attempt(
                        &dispatch,
                        SettlementOutcome::Cancelled {
                            partial_text: String::new(),
                        },
                    )
                    .await;
                }
                return;
            }

            if let Err(err) = self.mcp.ensure_started().await
                && dispatch.driver != ProviderDriver::Scripted
            {
                runtime.mark_provider_stopped();
                self.active_attempts
                    .lock()
                    .expect("active_attempts lock")
                    .remove(&dispatch.attempt_id);
                if runtime.try_claim_settlement() {
                    self.settle_confirmed_general_attempt(
                        &dispatch,
                        SettlementOutcome::Failed {
                            message: format!("failed to start embedded MCP server: {err:#}"),
                            partial_text: String::new(),
                        },
                    )
                    .await;
                }
                return;
            }

            let mcp_lease = match self.mcp.register_attempt(McpAttemptContext {
                provider: dispatch.driver.as_str().into(),
                workspace_id: String::new(),
                profile_id: Some(dispatch.profile_id.clone()),
                pull_request_id: None,
                conversation_id: dispatch.conversation_id.clone(),
                conversation_kind: "general".to_owned(),
                session_id: None,
                attempt_id: dispatch.attempt_id.clone(),
            }) {
                Ok(lease) => lease,
                Err(err) => {
                    runtime.mark_provider_stopped();
                    self.active_attempts
                        .lock()
                        .expect("active_attempts lock")
                        .remove(&dispatch.attempt_id);
                    if runtime.try_claim_settlement() {
                        let outcome = if runtime.cancel_requested.load(Ordering::Acquire)
                            || self.mcp.is_attempt_fenced(&dispatch.attempt_id)
                        {
                            SettlementOutcome::Cancelled {
                                partial_text: String::new(),
                            }
                        } else {
                            SettlementOutcome::Failed {
                                message: format!("failed to register attempt MCP fence: {err}"),
                                partial_text: String::new(),
                            }
                        };
                        self.settle_confirmed_general_attempt(&dispatch, outcome)
                            .await;
                    }
                    return;
                }
            };

            if runtime.is_settled() || runtime.cancel_requested.load(Ordering::Acquire) {
                self.mcp.fence_attempt_immediate(
                    &dispatch.conversation_id,
                    &dispatch.attempt_id,
                    false,
                );
                runtime.mark_provider_stopped();
                self.active_attempts
                    .lock()
                    .expect("active_attempts lock")
                    .remove(&dispatch.attempt_id);
                if !runtime.is_settled() && runtime.try_claim_settlement() {
                    self.settle_confirmed_general_attempt(
                        &dispatch,
                        SettlementOutcome::Cancelled {
                            partial_text: String::new(),
                        },
                    )
                    .await;
                }
                return;
            }

            let mut mcp_servers: Vec<_> = match mcp_lease
                .server_spec
                .into_iter()
                .map(|spec| {
                    if dispatch.driver == ProviderDriver::Antigravity {
                        crate::mcp::stdio_bridge(spec, crate::mcp::allowed_tool_names("general"))
                    } else {
                        Ok(spec)
                    }
                })
                .collect::<anyhow::Result<Vec<_>>>()
            {
                Ok(servers) => servers,
                Err(err) => {
                    self.mcp.fence_attempt_immediate(
                        &dispatch.conversation_id,
                        &dispatch.attempt_id,
                        false,
                    );
                    runtime.mark_provider_stopped();
                    self.active_attempts
                        .lock()
                        .expect("active_attempts lock")
                        .remove(&dispatch.attempt_id);
                    if runtime.try_claim_settlement() {
                        self.settle_confirmed_general_attempt(
                            &dispatch,
                            SettlementOutcome::Failed {
                                message: format!("failed to prepare MCP server bridge: {err:#}"),
                                partial_text: String::new(),
                            },
                        )
                        .await;
                    }
                    return;
                }
            };
            for custom in &dispatch.profile_mcp_servers {
                if dispatch.driver == ProviderDriver::Antigravity {
                    let is_abs_stdio = custom
                        .command
                        .as_deref()
                        .is_some_and(|c| std::path::Path::new(c).is_absolute());
                    if !is_abs_stdio {
                        eprintln!(
                            "devcroft-next-host: skipping custom MCP server '{}' for Antigravity (requires a resolved stdio executable)",
                            custom.name
                        );
                        continue;
                    }
                }
                mcp_servers.push(custom.clone());
            }

            let (tx, mut rx) = mpsc::unbounded_channel::<ProviderEvent>();
            let turn_req = DispatchTurnRequest {
                attempt_id: dispatch.attempt_id.clone(),
                conversation_id: dispatch.conversation_id.clone(),
                provider_instance_id: dispatch.provider_instance_id.clone(),
                account: dispatch.account.clone(),
                cwd: dispatch.cwd.clone(),
                approval_policy: dispatch.approval_policy,
                model: non_empty(&dispatch.model).map(str::to_owned),
                effort: non_empty(&dispatch.effort).map(str::to_owned),
                prompt: dispatch.prompt.clone(),
                attachments: dispatch.attachments.clone(),
                launch_context,
                resume_session: dispatch.resume_session.clone(),
                mcp_servers,
                options_json: dispatch.options_json.clone(),
                ephemeral: false,
            };

            let mut session = None;
            let dispatch_res =
                if crate::orchestrator::live::enabled(dispatch.driver, &dispatch.options_json) {
                    self.launch_live(&runtime, turn_req, None, tx)
                        .map(|(handle, live)| {
                            session = live;
                            handle
                        })
                } else {
                    match dispatch.driver {
                        ProviderDriver::Scripted => self.scripted.dispatch_turn(turn_req, tx),
                        ProviderDriver::Codex => self.codex.dispatch_turn(turn_req, tx),
                        ProviderDriver::Claude => self.claude.dispatch_turn(turn_req, tx),
                        ProviderDriver::Antigravity => self.antigravity.dispatch_turn(turn_req, tx),
                    }
                };

            match dispatch_res {
                Ok(handle) => {
                    runtime.set_handle(handle);
                    if let Some((pid, start_ms)) = runtime.process_info() {
                        let _ = self.host_db.with_tx(|tx| {
                            tx.execute(
                                "UPDATE general_attempts
                             SET process_pid = COALESCE(process_pid, ?1),
                                 process_start_ms = COALESCE(process_start_ms, ?2)
                             WHERE attempt_id = ?3",
                                params![pid as i64, start_ms, dispatch.attempt_id],
                            )?;
                            Ok(())
                        });
                    }
                }
                Err(err) => {
                    self.mcp.fence_attempt_immediate(
                        &dispatch.conversation_id,
                        &dispatch.attempt_id,
                        false,
                    );
                    runtime.mark_provider_stopped();
                    self.active_attempts
                        .lock()
                        .expect("active_attempts lock")
                        .remove(&dispatch.attempt_id);
                    if runtime.try_claim_settlement() {
                        self.settle_confirmed_general_attempt(
                            &dispatch,
                            SettlementOutcome::Failed {
                                message: format!("provider dispatch failed: {err:#}"),
                                partial_text: String::new(),
                            },
                        )
                        .await;
                    }
                    return;
                }
            }

            let mut streamed_text = String::new();
            let mut terminal_outcome: Option<SettlementOutcome> = None;
            let mut stop_unconfirmed: Option<(u32, String)> = None;

            while let Some(event) = crate::orchestrator::live::next(
                self,
                &runtime,
                &mut session,
                &mut rx,
                &mut dispatch.request_id,
                &mut streamed_text,
            )
            .await
            {
                match event {
                    ProviderEvent::TitleUpdated(_) => {}
                    ProviderEvent::UsageUpdated(usage) => {
                        if let Some(details) = usage.attempt_details() {
                            let stored = self.host_db.with_tx(|tx| {
                                tx.execute(
                                    "UPDATE general_attempts
                                     SET usage_json = json_patch(COALESCE(usage_json, '{}'), ?1)
                                     WHERE attempt_id = ?2",
                                    params![serde_json::to_string(&details)?, dispatch.attempt_id],
                                )?;
                                Ok(())
                            });
                            if let Err(error) = stored {
                                eprintln!("Could not store general attempt usage: {error}");
                            } else if let Some(context) = &details.context {
                                self.events
                                    .publish_host(crate::threads::attempt_context_event(
                                        &dispatch.conversation_id,
                                        &dispatch.attempt_id,
                                        context,
                                    ));
                            }
                        }
                        if let Err(error) = self.profiles.record_usage(
                            &dispatch.provider_instance_id,
                            dispatch.driver,
                            usage,
                        ) {
                            eprintln!(
                                "Failed to persist usage for provider instance '{}': {error}",
                                dispatch.provider_instance_id
                            );
                        }
                    }
                    ProviderEvent::ProcessStarted {
                        process_pid,
                        process_start_ms,
                    } => {
                        runtime.record_process(process_pid, process_start_ms);
                        let _ = self.host_db.with_tx(|tx| {
                            tx.execute(
                                "UPDATE general_attempts
                             SET process_pid = ?1, process_start_ms = ?2
                             WHERE attempt_id = ?3",
                                params![process_pid as i64, process_start_ms, dispatch.attempt_id],
                            )?;
                            Ok(())
                        });
                    }
                    ProviderEvent::Acknowledged {
                        native_conversation_id,
                        native_turn_id,
                        cwd,
                    } => {
                        let now = now_ms();
                        let cwd_str = cwd.to_string_lossy().into_owned();
                        let _ = self.host_db.with_tx_post_commit(
                        |tx| {
                            tx.execute(
                                "UPDATE general_attempts
                                 SET status = CASE WHEN status = 'dispatching' THEN 'running' ELSE status END,
                                     native_conversation_id = ?1,
                                     native_turn_id = ?2,
                                     acknowledged_at_ms = COALESCE(acknowledged_at_ms, ?3)
                                 WHERE attempt_id = ?4",
                                params![
                                    native_conversation_id,
                                    native_turn_id,
                                    now,
                                    dispatch.attempt_id
                                ],
                            )?;
                            if !native_conversation_id.trim().is_empty() {
                                upsert_general_native_session_in_tx(
                                    tx,
                                    &dispatch.conversation_id,
                                    &dispatch.provider_instance_id,
                                    &cwd_str,
                                    &native_conversation_id,
                                    now,
                                )?;
                            }
                            let evt = append_stream_event(
                                tx,
                                &format!("conversation:{0}", dispatch.conversation_id),
                                "attempt_acknowledged",
                                &json!({
                                    "conversation_id": dispatch.conversation_id,
                                    "attempt_id": dispatch.attempt_id,
                                    "native_conversation_id": native_conversation_id,
                                    "native_turn_id": native_turn_id,
                                }),
                            )?;
                            Ok(evt)
                        },
                        |evt| {
                            self.events.publish_host(evt.clone());
                            Ok(())
                        },
                    );
                    }
                    ProviderEvent::ThoughtDelta { text } => {
                        if !text.is_empty() {
                            let now = now_ms();
                            runtime
                                .live_trace
                                .lock()
                                .expect("live_trace lock")
                                .push_thought(&text, now);
                            self.events.publish_host(EventEnvelope {
                                seq: 0,
                                scope: format!("conversation:{}", dispatch.conversation_id),
                                kind: "thought_delta".to_owned(),
                                payload_json: json!({
                                    "conversation_id": dispatch.conversation_id,
                                    "attempt_id": dispatch.attempt_id,
                                    "text": text,
                                    "timestamp_ms": now,
                                })
                                .to_string(),
                                resnapshot_required: false,
                            });
                        }
                    }
                    ProviderEvent::TextDelta { text } => {
                        if !text.is_empty() {
                            let now = now_ms();
                            streamed_text.push_str(&text);
                            runtime
                                .live_trace
                                .lock()
                                .expect("live_trace lock")
                                .push_text(&text, now);
                            self.events.publish_host(EventEnvelope {
                                seq: 0,
                                scope: format!("conversation:{}", dispatch.conversation_id),
                                kind: "text_delta".to_owned(),
                                payload_json: json!({
                                    "conversation_id": dispatch.conversation_id,
                                    "attempt_id": dispatch.attempt_id,
                                    "text": text,
                                    "timestamp_ms": now,
                                })
                                .to_string(),
                                resnapshot_required: false,
                            });
                        }
                    }
                    ProviderEvent::ToolCallStarted {
                        tool_call_id,
                        kind,
                        title,
                        target,
                    } => {
                        let now = now_ms();
                        runtime
                            .live_trace
                            .lock()
                            .expect("live_trace lock")
                            .tool_started(
                                tool_call_id.clone(),
                                kind,
                                title.clone(),
                                target.clone(),
                                now,
                            );
                        self.events.publish_host(EventEnvelope {
                            seq: 0,
                            scope: format!("conversation:{}", dispatch.conversation_id),
                            kind: "tool_call".to_owned(),
                            payload_json: json!({
                                "conversation_id": dispatch.conversation_id,
                                "attempt_id": dispatch.attempt_id,
                                "phase": "started",
                                "tool_call_id": tool_call_id,
                                "kind": kind.as_str(),
                                "title": title,
                                "target": target,
                                "timestamp_ms": now,
                            })
                            .to_string(),
                            resnapshot_required: false,
                        });
                    }
                    ProviderEvent::ToolCallUpdated {
                        tool_call_id,
                        title,
                        target,
                        detail,
                    } => {
                        let now = now_ms();
                        runtime
                            .live_trace
                            .lock()
                            .expect("live_trace lock")
                            .tool_updated(
                                &tool_call_id,
                                title.clone(),
                                target.clone(),
                                detail.clone(),
                            );
                        self.events.publish_host(EventEnvelope {
                            seq: 0,
                            scope: format!("conversation:{}", dispatch.conversation_id),
                            kind: "tool_call".to_owned(),
                            payload_json: json!({
                                "conversation_id": dispatch.conversation_id,
                                "attempt_id": dispatch.attempt_id,
                                "phase": "updated",
                                "tool_call_id": tool_call_id,
                                "title": title,
                                "target": target,
                                "detail": detail,
                                "timestamp_ms": now,
                            })
                            .to_string(),
                            resnapshot_required: false,
                        });
                    }
                    ProviderEvent::ToolCallFinished {
                        tool_call_id,
                        status,
                        exit_code,
                        output,
                    } => {
                        let now = now_ms();
                        runtime
                            .live_trace
                            .lock()
                            .expect("live_trace lock")
                            .tool_finished(&tool_call_id, status, exit_code, output.clone(), now);
                        self.events.publish_host(EventEnvelope {
                            seq: 0,
                            scope: format!("conversation:{}", dispatch.conversation_id),
                            kind: "tool_call".to_owned(),
                            payload_json: json!({
                                "conversation_id": dispatch.conversation_id,
                                "attempt_id": dispatch.attempt_id,
                                "phase": "finished",
                                "tool_call_id": tool_call_id,
                                "status": status.as_str(),
                                "exit_code": exit_code,
                                "output": output,
                                "timestamp_ms": now,
                            })
                            .to_string(),
                            resnapshot_required: false,
                        });
                    }
                    ProviderEvent::RuntimeRequest {
                        native_request_id,
                        kind,
                        title,
                        detail,
                        options,
                        metadata_json,
                    } => {
                        self.handle_general_runtime_request(
                            &dispatch,
                            &native_request_id,
                            kind,
                            &title,
                            &detail,
                            &options,
                            &metadata_json,
                        );
                    }
                    ProviderEvent::Completed { final_text } => {
                        let steps = runtime.finalize_trace(&final_text, now_ms());
                        terminal_outcome = Some(SettlementOutcome::completed_with_steps(
                            &streamed_text,
                            final_text,
                            steps,
                        ));
                        break;
                    }
                    ProviderEvent::Failed { message } => {
                        terminal_outcome = Some(SettlementOutcome::Failed {
                            message,
                            partial_text: streamed_text.clone(),
                        });
                        break;
                    }
                    ProviderEvent::Cancelled => {
                        terminal_outcome = Some(SettlementOutcome::Cancelled {
                            partial_text: streamed_text.clone(),
                        });
                        break;
                    }
                    ProviderEvent::BackgroundTaskStarted { .. }
                    | ProviderEvent::BackgroundTaskUpdated { .. }
                    | ProviderEvent::BackgroundTaskCompleted { .. }
                    | ProviderEvent::ProactiveTurnPending { .. }
                    | ProviderEvent::TurnCompleted { .. }
                    | ProviderEvent::TurnFailed { .. }
                    | ProviderEvent::TurnCancelled
                    | ProviderEvent::SessionClosed => {
                        unreachable!("session event on one-shot adapter")
                    }
                    ProviderEvent::SessionStopUnconfirmed {
                        process_pid,
                        message,
                    }
                    | ProviderEvent::StopUnconfirmed {
                        process_pid,
                        message,
                    } => {
                        stop_unconfirmed = Some((process_pid, message));
                        break;
                    }
                }
            }

            runtime.mark_provider_stopped();
            self.active_attempts
                .lock()
                .expect("active_attempts lock")
                .remove(&dispatch.attempt_id);

            if let Some((pid, message)) = stop_unconfirmed {
                self.mcp.fence_attempt_immediate(
                    &dispatch.conversation_id,
                    &dispatch.attempt_id,
                    false,
                );
                if runtime.try_claim_settlement() {
                    let _ = self.mark_general_attempt_uncertain_db(
                        &dispatch.conversation_id,
                        &dispatch.request_id,
                        &dispatch.attempt_id,
                        &dispatch.provider_instance_id,
                        &dispatch.cwd.to_string_lossy(),
                        if pid > 0 { Some(pid as i64) } else { None },
                        &message,
                    );
                }
                return;
            }

            let outcome = terminal_outcome.unwrap_or_else(|| {
                if runtime.cancel_requested.load(Ordering::Acquire) {
                    SettlementOutcome::Cancelled {
                        partial_text: streamed_text,
                    }
                } else {
                    SettlementOutcome::Interrupted {
                        message: "provider event stream closed unexpectedly".to_owned(),
                    }
                }
            });

            if runtime.try_claim_settlement() {
                self.settle_confirmed_general_attempt(&dispatch, outcome)
                    .await;
            }
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_general_runtime_request(
        &self,
        dispatch: &PreparedGeneralDispatch,
        native_request_id: &str,
        kind: AgentRuntimeRequestKind,
        title: &str,
        detail: &str,
        options: &[String],
        _metadata_json: &str,
    ) {
        let rr_id = format!("rr-{}", Uuid::new_v4());
        let kind_str = kind.as_str();
        let options_json = serde_json::to_string(options).unwrap_or_else(|_| "[]".to_owned());
        let now = now_ms();

        let inserted = self.host_db.with_tx_post_commit(
            |tx| {
                let existing: Option<String> = tx
                    .query_row(
                        "SELECT runtime_request_id FROM general_runtime_requests
                         WHERE attempt_id = ?1 AND native_request_id = ?2",
                        params![dispatch.attempt_id, native_request_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                if existing.is_some() {
                    return Ok((false, None));
                }

                tx.execute(
                    "INSERT INTO general_runtime_requests (
                         runtime_request_id, attempt_id, conversation_id, native_request_id,
                         kind, status, title, detail, options_json, created_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, 'pending', ?6, ?7, ?8, ?9)",
                    params![
                        rr_id,
                        dispatch.attempt_id,
                        dispatch.conversation_id,
                        native_request_id,
                        kind_str,
                        title,
                        detail,
                        options_json,
                        now
                    ],
                )?;
                tx.execute(
                    "UPDATE general_attempts
                     SET status = CASE WHEN status IN ('dispatching', 'running') THEN 'waiting_for_input' ELSE status END
                     WHERE attempt_id = ?1",
                    params![dispatch.attempt_id],
                )?;
                let evt = append_stream_event(
                    tx,
                    &format!("conversation:{}", dispatch.conversation_id),
                    "runtime_request_created",
                    &json!({
                        "conversation_id": dispatch.conversation_id,
                        "attempt_id": dispatch.attempt_id,
                        "runtime_request_id": rr_id,
                        "kind": kind_str,
                        "title": title,
                    }),
                )?;
                Ok((true, Some(evt)))
            },
            |(_, evt)| {
                if let Some(evt) = evt {
                    self.events.publish_host(evt.clone());
                }
                Ok(())
            },
        );

        if matches!(inserted, Ok((true, _))) {
            let inbox_title = if title.trim().is_empty() {
                format!("Pending {kind_str} request")
            } else {
                title.to_owned()
            };
            let _ = self.inbox.upsert_live_item(
                "",
                "",
                &dispatch.conversation_id,
                "runtime_request",
                &rr_id,
                "attention",
                &inbox_title,
                detail,
            );
        }
    }

    async fn settle_confirmed_general_attempt(
        self: &Arc<Self>,
        dispatch: &PreparedGeneralDispatch,
        outcome: SettlementOutcome,
    ) {
        let drained = self
            .mcp
            .fence_and_drain_attempt(
                &dispatch.conversation_id,
                &dispatch.attempt_id,
                outcome.is_clean_completion(),
                mcp_drain_timeout(),
            )
            .await;
        if !drained {
            let _ = self.mark_general_attempt_uncertain_db(
                &dispatch.conversation_id,
                &dispatch.request_id,
                &dispatch.attempt_id,
                &dispatch.provider_instance_id,
                &dispatch.cwd.to_string_lossy(),
                None,
                "in-flight MCP handler did not drain before settlement timeout",
            );
            return;
        }

        let now = now_ms();
        let status_str = outcome.status_str();
        let (assistant_text, summary_text, error_msg) = match &outcome {
            SettlementOutcome::Completed { final_text, .. } => (
                Some(final_text.clone()),
                truncate_summary(final_text),
                String::new(),
            ),
            SettlementOutcome::Failed {
                message,
                partial_text,
            } => (
                (!partial_text.trim().is_empty()).then(|| partial_text.clone()),
                String::new(),
                message.clone(),
            ),
            SettlementOutcome::Cancelled { partial_text } => (
                (!partial_text.trim().is_empty()).then(|| partial_text.clone()),
                String::new(),
                "Attempt cancelled".to_owned(),
            ),
            SettlementOutcome::Interrupted { message } => (None, String::new(), message.clone()),
        };

        let cwd_str = dispatch.cwd.to_string_lossy().into_owned();
        let settled = self.host_db.with_tx_post_commit(
            |tx| {
                let (already_completed,proactive):(bool,bool)=tx.query_row("SELECT status='completed',source_kind='provider_proactive' FROM general_work_requests WHERE request_id=?1",[&dispatch.request_id],|r|Ok((r.get(0)?,r.get(1)?)))?;
                let mut events = Vec::new();
                if !already_completed && let Some(text) = &assistant_text
                    && !text.trim().is_empty()
                {
                    let mut metadata = json!({
                        "request_id": dispatch.request_id,
                        "status": status_str,
                        "progress": outcome.progress(),
                    });
                    if !outcome.steps().is_empty() {
                        metadata["steps"] = json!(outcome.steps());
                    }
                    let (_, _, item_evt) = append_general_timeline_item_in_tx(
                        tx,
                        &dispatch.conversation_id,
                        "assistant",
                        "assistant_message",
                        text,
                        "[]",
                        Some(&dispatch.attempt_id),
                        &metadata,
                        now,
                    )?;
                    events.push(item_evt);
                }

                if !outcome.is_clean_completion() {
                    clear_general_native_session_in_tx(
                        tx,
                        &dispatch.conversation_id,
                        &dispatch.provider_instance_id,
                        &cwd_str,
                    )?;
                } else {
                    let max_seq: i64 = tx.query_row(
                        "SELECT COALESCE(MAX(item_seq), 0) FROM general_timeline_items WHERE conversation_id = ?1",
                        params![dispatch.conversation_id],
                        |r| r.get(0),
                    )?;
                    tx.execute(
                        "UPDATE general_native_sessions
                         SET coverage_item_seq = ?1, updated_at_ms = ?2
                         WHERE conversation_id = ?3 AND provider_instance_id = ?4 AND cwd = ?5",
                        params![
                            max_seq,
                            now,
                            dispatch.conversation_id,
                            dispatch.provider_instance_id,
                            cwd_str
                        ],
                    )?;
                }

                let expired_rr_ids =
                    expire_pending_general_runtime_requests_in_tx(tx, &dispatch.attempt_id, now)?;

                tx.execute(
                    "UPDATE general_attempts
                     SET status = ?1, summary = ?2, error_message = ?3, completed_at_ms = ?4
                     WHERE attempt_id = ?5",
                    params![status_str, summary_text, error_msg, now, dispatch.attempt_id],
                )?;
                tx.execute(
                    "UPDATE general_work_requests
                     SET status = ?1, updated_at_ms = ?2
                     WHERE request_id = ?3 AND status != 'completed'",
                    params![status_str, now, dispatch.request_id],
                )?;
                tx.execute(
                    "UPDATE general_conversations
                     SET revision = revision + 1, updated_at_ms = ?1
                     WHERE conversation_id = ?2",
                    params![now, dispatch.conversation_id],
                )?;

                let settle_evt = append_stream_event(
                    tx,
                    &format!("conversation:{}", dispatch.conversation_id),
                    "attempt_settled",
                    &json!({
                        "conversation_id": dispatch.conversation_id,
                        "request_id": dispatch.request_id,
                        "attempt_id": dispatch.attempt_id,
                        "status": status_str,
                        "summary": summary_text,
                        "error_message": error_msg,
                    }),
                )?;
                events.push(settle_evt);

                Ok((expired_rr_ids, events,already_completed,proactive))
            },
            |(_, events,_,_)| {
                for evt in events {
                    self.events.publish_host(evt.clone());
                }
                Ok(())
            },
        );

        if let Ok((expired_rr_ids, _, already_completed, proactive)) = settled {
            for rr_id in expired_rr_ids {
                let _ = self
                    .inbox
                    .resolve_live_source("", "runtime_request", &rr_id);
            }
            if outcome.is_clean_completion() && !already_completed {
                let _ = self.inbox.upsert_live_item(
                    "",
                    "",
                    &dispatch.conversation_id,
                    COMPLETION_SOURCE,
                    &dispatch.attempt_id,
                    "info",
                    if proactive {
                        crate::inbox::BACKGROUND_TITLE
                    } else {
                        COMPLETION_TITLE
                    },
                    &summary_text,
                );
            }
            let orch = Arc::clone(self);
            let conv_id = dispatch.conversation_id.clone();
            tokio::spawn(async move {
                let _ = orch.try_admit_general_conversation(&conv_id).await;
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn mark_general_attempt_uncertain_db(
        &self,
        conversation_id: &str,
        request_id: &str,
        attempt_id: &str,
        provider_instance_id: &str,
        cwd: &str,
        process_pid: Option<i64>,
        reason: &str,
    ) -> Result<(), HostError> {
        let now = now_ms();
        let (expired_rr_ids, _) = self.host_db.with_tx_post_commit(
            |tx| {
                clear_general_native_session_in_tx(tx, conversation_id, provider_instance_id, cwd)?;
                let expired = expire_pending_general_runtime_requests_in_tx(tx, attempt_id, now)?;
                tx.execute(
                    "UPDATE general_attempts
                     SET status = 'uncertain',
                         process_pid = COALESCE(process_pid, ?1),
                         error_message = ?2
                     WHERE attempt_id = ?3",
                    params![process_pid, reason, attempt_id],
                )?;
                tx.execute(
                    "UPDATE general_work_requests
                     SET status = 'uncertain', updated_at_ms = ?1
                     WHERE request_id = ?2 AND status != 'completed'",
                    params![now, request_id],
                )?;
                tx.execute(
                    "UPDATE general_conversations
                     SET revision = revision + 1, updated_at_ms = ?1
                     WHERE conversation_id = ?2",
                    params![now, conversation_id],
                )?;
                let (_, _, sys_evt) = append_general_timeline_item_in_tx(
                    tx,
                    conversation_id,
                    "system",
                    "attempt_uncertain",
                    reason,
                    "[]",
                    Some(attempt_id),
                    &json!({ "attempt_id": attempt_id }),
                    now,
                )?;
                let evt = append_stream_event(
                    tx,
                    &format!("conversation:{conversation_id}"),
                    "attempt_uncertain",
                    &json!({
                        "conversation_id": conversation_id,
                        "request_id": request_id,
                        "attempt_id": attempt_id,
                        "error_message": reason,
                    }),
                )?;
                Ok((expired, vec![sys_evt, evt]))
            },
            |(_, events)| {
                for evt in events {
                    self.events.publish_host(evt.clone());
                }
                Ok(())
            },
        )?;

        for rr_id in expired_rr_ids {
            let _ = self
                .inbox
                .resolve_live_source("", "runtime_request", &rr_id);
        }
        let _ = self.inbox.upsert_live_item(
            "",
            "",
            conversation_id,
            "uncertain_attempt",
            attempt_id,
            "error",
            "Uncertain attempt requires resolution",
            reason,
        );
        Ok(())
    }

    pub(crate) async fn cancel_general_attempt(
        self: &Arc<Self>,
        req: CancelAttemptRequest,
    ) -> Result<CancelAttemptResponse, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?.to_owned();
        let attempt_id = require_text(&req.attempt_id, "attempt_id is required")?.to_owned();
        let payload_hash = hash_payload(&json!({
            "workspace_id": "",
            "profile_id": req.profile_id.trim(),
            "attempt_id": attempt_id,
        }));

        if self
            .host_db
            .with_conn(|conn| {
                lookup_receipt(conn, &command_id, "cancel_general_attempt", &payload_hash)
            })?
            .is_some()
        {
            let attempt = self
                .host_db
                .with_conn(|conn| load_general_attempt_record(conn, &attempt_id))?;
            return Ok(CancelAttemptResponse {
                attempt: Some(attempt),
                deduplicated: true,
            });
        }

        let pre_tx_pid = self
            .active_attempts
            .lock()
            .expect("active_attempts lock")
            .get(&attempt_id)
            .and_then(|rt| rt.process_info());

        let ((attempt, conversation_id_opt, should_signal, deduplicated), _) =
            self.host_db.with_tx_post_commit(
                |tx| {
                    if lookup_receipt(tx, &command_id, "cancel_general_attempt", &payload_hash)?
                        .is_some()
                    {
                        let att = load_general_attempt_record(tx, &attempt_id)?;
                        return Ok(((att, None, false, true), None));
                    }

                    let row: Option<(String, String, Option<i64>, Option<i64>)> = tx
                        .query_row(
                            "SELECT a.status, wr.conversation_id, a.process_pid, a.process_start_ms
                             FROM general_attempts a
                             JOIN general_work_requests wr ON wr.request_id = a.request_id
                             WHERE a.attempt_id = ?1",
                            params![attempt_id],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                        )
                        .optional()?;
                    let Some((status, conversation_id, db_pid, db_start_ms)) = row else {
                        return Err(HostError::NotFound(format!(
                            "general attempt '{attempt_id}' was not found"
                        )));
                    };

                    match status.as_str() {
                        "dispatching" | "running" | "background_running" | "waiting_for_input" => {
                            let pid = db_pid.or_else(|| pre_tx_pid.map(|(p, _)| p as i64));
                            let start_ms = db_start_ms.or_else(|| pre_tx_pid.map(|(_, s)| s));
                            tx.execute(
                                "UPDATE general_attempts
                                 SET status = 'cancelling',
                                     process_pid = COALESCE(process_pid, ?1),
                                     process_start_ms = COALESCE(process_start_ms, ?2)
                                 WHERE attempt_id = ?3",
                                params![pid, start_ms, attempt_id],
                            )?;
                            let evt = append_stream_event(
                                tx,
                                &format!("conversation:{conversation_id}"),
                                "attempt_cancelling",
                                &json!({
                                    "conversation_id": conversation_id,
                                    "attempt_id": attempt_id,
                                    "process_pid": pid.unwrap_or(0),
                                    "process_start_ms": start_ms.unwrap_or(0),
                                }),
                            )?;
                            insert_receipt(
                                tx,
                                &command_id,
                                "cancel_general_attempt",
                                &payload_hash,
                                &json!({ "attempt_id": attempt_id }).to_string(),
                            )?;
                            let att = load_general_attempt_record(tx, &attempt_id)?;
                            Ok(((att, Some(conversation_id), true, false), Some(evt)))
                        }
                        "cancelling" | "cancelled" => {
                            insert_receipt(
                                tx,
                                &command_id,
                                "cancel_general_attempt",
                                &payload_hash,
                                &json!({ "attempt_id": attempt_id }).to_string(),
                            )?;
                            let att = load_general_attempt_record(tx, &attempt_id)?;
                            Ok((
                                (att, Some(conversation_id), status == "cancelling", false),
                                None,
                            ))
                        }
                        other => Err(HostError::FailedPrecondition(format!(
                            "general attempt '{attempt_id}' in status '{other}' cannot be cancelled"
                        ))),
                    }
                },
                |(_, evt)| {
                    if let Some(evt) = evt {
                        self.events.publish_host(evt.clone());
                    }
                    Ok(())
                },
            )?;

        if should_signal {
            if let Some(conv_id) = conversation_id_opt.as_deref() {
                self.mcp
                    .fence_attempt_immediate(conv_id, &attempt_id, false);
            }
            let rt_opt = self
                .active_attempts
                .lock()
                .expect("active_attempts lock")
                .get(&attempt_id)
                .cloned();
            if let Some(rt) = rt_opt {
                rt.request_cancel();
                self.ensure_general_cancel_watchdog(rt);
            }
        }

        Ok(CancelAttemptResponse {
            attempt: Some(attempt),
            deduplicated,
        })
    }

    fn ensure_general_cancel_watchdog(self: &Arc<Self>, runtime: Arc<ActiveAttemptRuntime>) {
        if runtime.watchdog_started.swap(true, Ordering::AcqRel) {
            return;
        }
        let orch = Arc::clone(self);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(runtime.cancel_grace_ms)).await;
            if runtime.is_settled() {
                return;
            }
            runtime.request_force_kill();
            if !runtime
                .wait_provider_stopped(Duration::from_millis(FORCE_KILL_SETTLE_WAIT_MS))
                .await
                && let Some((pid, _)) = runtime.process_info()
                && pid > 0
            {
                let _ = tokio::task::spawn_blocking(move || {
                    terminate_process_group(pid, Duration::from_millis(FORCE_KILL_SETTLE_WAIT_MS))
                })
                .await;
            }
            if runtime.is_settled() {
                return;
            }
            if runtime.try_claim_settlement() {
                orch.mcp.fence_attempt_immediate(
                    &runtime.conversation_id,
                    &runtime.attempt_id,
                    false,
                );
                let meta: Option<(String, String)> = orch
                    .host_db
                    .with_conn(|conn| {
                        conn.query_row(
                            "SELECT wr.provider_instance_id, a.cwd
                             FROM general_attempts a
                             JOIN general_work_requests wr ON wr.request_id = a.request_id
                             WHERE a.attempt_id = ?1",
                            params![runtime.attempt_id],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()
                        .map_err(Into::into)
                    })
                    .ok()
                    .flatten();
                if let Some((pi_id, cwd)) = meta {
                    let _ = orch.mark_general_attempt_uncertain_db(
                        &runtime.conversation_id,
                        &runtime.request_id,
                        &runtime.attempt_id,
                        &pi_id,
                        &cwd,
                        runtime.process_info().map(|(p, _)| p as i64),
                        "cancel grace period elapsed without confirmed provider stop",
                    );
                }
            }
        });
    }

    pub(crate) async fn retry_general_attempt(
        self: &Arc<Self>,
        req: RetryAttemptRequest,
    ) -> Result<RetryAttemptResponse, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?.to_owned();
        let request_id = require_text(&req.request_id, "request_id is required")?.to_owned();
        let payload_hash = hash_payload(&json!({
            "workspace_id": "",
            "profile_id": req.profile_id.trim(),
            "request_id": request_id,
        }));

        if let Some(receipt_json) = self.host_db.with_conn(|conn| {
            lookup_receipt(conn, &command_id, "retry_general_attempt", &payload_hash)
        })? {
            let parsed: Value = serde_json::from_str(&receipt_json)?;
            let prior = parsed["prior_max_attempt_no"].as_i64().unwrap_or(0);
            let (wr, att) = self.host_db.with_conn(|conn| {
                let wr = load_general_work_request_record(conn, &request_id)?;
                let att_id: Option<String> = conn
                    .query_row(
                        "SELECT attempt_id FROM general_attempts
                         WHERE request_id = ?1 AND attempt_no > ?2
                         ORDER BY attempt_no DESC LIMIT 1",
                        params![request_id, prior],
                        |r| r.get(0),
                    )
                    .optional()?;
                let att = match att_id {
                    Some(id) => Some(load_general_attempt_record(conn, &id)?),
                    None => None,
                };
                Ok((wr, att))
            })?;
            return Ok(RetryAttemptResponse {
                work_request: Some(wr),
                attempt: att,
                deduplicated: true,
            });
        }

        let ((conversation_id, deduplicated), _) = self.host_db.with_tx_post_commit(
            |tx| {
                if lookup_receipt(tx, &command_id, "retry_general_attempt", &payload_hash)?
                    .is_some()
                {
                    return Ok(((String::new(), true), None));
                }

                let row: Option<(String, String)> = tx
                    .query_row(
                        "SELECT conversation_id, status FROM general_work_requests WHERE request_id = ?1",
                        params![request_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((conversation_id, status)) = row else {
                    return Err(HostError::NotFound(format!(
                        "general work request '{request_id}' was not found"
                    )));
                };

                match status.as_str() {
                    "failed" | "cancelled" | "interrupted" => {}
                    "uncertain" => {
                        return Err(HostError::FailedPrecondition(format!(
                            "general work request '{request_id}' is uncertain; call ResolveUncertainAttempt before retrying"
                        )));
                    }
                    other => {
                        return Err(HostError::FailedPrecondition(format!(
                            "general work request '{request_id}' in status '{other}' cannot be retried"
                        )));
                    }
                }

                let prior_max: i64 = tx.query_row(
                    "SELECT COALESCE(MAX(attempt_no), 0) FROM general_attempts WHERE request_id = ?1",
                    params![request_id],
                    |r| r.get(0),
                )?;
                let now = now_ms();
                tx.execute(
                    "UPDATE general_work_requests SET status = 'queued', updated_at_ms = ?1 WHERE request_id = ?2",
                    params![now, request_id],
                )?;
                let evt = append_stream_event(
                    tx,
                    &format!("conversation:{conversation_id}"),
                    "work_request_retried",
                    &json!({
                        "conversation_id": conversation_id,
                        "request_id": request_id,
                        "status": "queued",
                    }),
                )?;
                insert_receipt(
                    tx,
                    &command_id,
                    "retry_general_attempt",
                    &payload_hash,
                    &json!({
                        "request_id": request_id,
                        "prior_max_attempt_no": prior_max,
                    })
                    .to_string(),
                )?;
                Ok(((conversation_id, false), Some(evt)))
            },
            |(_, evt)| {
                if let Some(evt) = evt {
                    self.events.publish_host(evt.clone());
                }
                Ok(())
            },
        )?;

        let attempt = if !deduplicated && !conversation_id.is_empty() {
            self.try_admit_general_conversation(&conversation_id)
                .await?
        } else {
            None
        };
        let work_request = self
            .host_db
            .with_conn(|conn| load_general_work_request_record(conn, &request_id))?;

        Ok(RetryAttemptResponse {
            work_request: Some(work_request),
            attempt,
            deduplicated,
        })
    }

    pub(crate) async fn resolve_uncertain_general_attempt(
        self: &Arc<Self>,
        req: ResolveUncertainAttemptRequest,
    ) -> Result<ResolveUncertainAttemptResponse, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?.to_owned();
        let attempt_id = require_text(&req.attempt_id, "attempt_id is required")?.to_owned();
        let target_status = parse_uncertain_resolution(&req.resolution)?;
        let note = req.note.trim().to_owned();

        let payload_hash = hash_payload(&json!({
            "workspace_id": "",
            "profile_id": req.profile_id.trim(),
            "attempt_id": attempt_id,
            "resolution": target_status,
            "note": note,
        }));

        if self
            .host_db
            .with_conn(|conn| {
                lookup_receipt(
                    conn,
                    &command_id,
                    "resolve_uncertain_general_attempt",
                    &payload_hash,
                )
            })?
            .is_some()
        {
            let attempt = self
                .host_db
                .with_conn(|conn| load_general_attempt_record(conn, &attempt_id))?;
            return Ok(ResolveUncertainAttemptResponse {
                attempt: Some(attempt),
                released_repos: Vec::new(),
                deduplicated: true,
            });
        }

        let (status, conversation_id, request_id, db_pid, db_start_ms) =
            self.host_db.with_conn(|conn| {
                conn.query_row(
                    "SELECT a.status, wr.conversation_id, a.request_id,
                            a.process_pid, a.process_start_ms
                     FROM general_attempts a
                     JOIN general_work_requests wr ON wr.request_id = a.request_id
                     WHERE a.attempt_id = ?1",
                    params![attempt_id],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, Option<i64>>(3)?,
                            r.get::<_, Option<i64>>(4)?,
                        ))
                    },
                )
                .optional()?
                .ok_or_else(|| {
                    HostError::NotFound(format!("general attempt '{attempt_id}' was not found"))
                })
            })?;

        if status != "uncertain" {
            return Err(HostError::FailedPrecondition(format!(
                "general attempt '{attempt_id}' is in status '{status}', not 'uncertain'"
            )));
        }

        let live_rt = self
            .active_attempts
            .lock()
            .expect("active_attempts lock")
            .get(&attempt_id)
            .cloned();
        let mut live_pid = None;
        if let Some(rt) = live_rt {
            rt.request_force_kill();
            if !rt.wait_provider_stopped(Duration::from_millis(500)).await {
                return Err(HostError::FailedPrecondition(format!(
                    "in-process provider for uncertain general attempt '{attempt_id}' is still active"
                )));
            }
            live_pid = rt.process_info();
        }

        let pid_to_check = db_pid
            .filter(|&p| p > 0)
            .map(|p| (p as u32, db_start_ms))
            .or_else(|| live_pid.map(|(p, s)| (p, Some(s))));
        if let Some((pid, start_ms)) = pid_to_check {
            let still_alive = tokio::task::spawn_blocking(move || {
                if !is_attempt_process_still_alive(pid, start_ms) {
                    return false;
                }
                let _ = terminate_process_group(pid, Duration::from_millis(500));
                is_attempt_process_still_alive(pid, start_ms)
            })
            .await
            .map_err(|err| HostError::Internal(anyhow::anyhow!("process check worker: {err}")))?;
            if still_alive {
                return Err(HostError::FailedPrecondition(format!(
                    "provider process group {pid} for uncertain general attempt '{attempt_id}' is still alive"
                )));
            }
        }

        let now = now_ms();
        let ((attempt, deduplicated), _) = self.host_db.with_tx_post_commit(
            |tx| {
                if lookup_receipt(
                    tx,
                    &command_id,
                    "resolve_uncertain_general_attempt",
                    &payload_hash,
                )?
                .is_some()
                {
                    let att = load_general_attempt_record(tx, &attempt_id)?;
                    return Ok(((att, true), Vec::new()));
                }

                let error_text = if note.is_empty() {
                    format!("Resolved uncertain attempt as {target_status}")
                } else {
                    note.clone()
                };
                tx.execute(
                    "UPDATE general_attempts
                     SET status = ?1, error_message = ?2, completed_at_ms = COALESCE(completed_at_ms, ?3)
                     WHERE attempt_id = ?4",
                    params![target_status, error_text, now, attempt_id],
                )?;
                tx.execute(
                    "UPDATE general_work_requests
                     SET status = ?1, updated_at_ms = ?2
                     WHERE request_id = ?3 AND status != 'completed'",
                    params![target_status, now, request_id],
                )?;
                tx.execute(
                    "UPDATE general_conversations
                     SET revision = revision + 1, updated_at_ms = ?1
                     WHERE conversation_id = ?2",
                    params![now, conversation_id],
                )?;
                let (_, _, sys_evt) = append_general_timeline_item_in_tx(
                    tx,
                    &conversation_id,
                    "system",
                    "attempt_resolved",
                    &error_text,
                    "[]",
                    Some(&attempt_id),
                    &json!({ "resolution": target_status }),
                    now,
                )?;
                let settle_evt = append_stream_event(
                    tx,
                    &format!("conversation:{conversation_id}"),
                    "attempt_settled",
                    &json!({
                        "conversation_id": conversation_id,
                        "request_id": request_id,
                        "attempt_id": attempt_id,
                        "status": target_status,
                    }),
                )?;
                insert_receipt(
                    tx,
                    &command_id,
                    "resolve_uncertain_general_attempt",
                    &payload_hash,
                    &json!({ "attempt_id": attempt_id }).to_string(),
                )?;
                let att = load_general_attempt_record(tx, &attempt_id)?;
                Ok(((att, false), vec![sys_evt, settle_evt]))
            },
            |(_, events)| {
                for evt in events {
                    self.events.publish_host(evt.clone());
                }
                Ok(())
            },
        )?;

        if !deduplicated {
            let _ = self
                .inbox
                .resolve_live_source("", "uncertain_attempt", &attempt_id);
            let _ = self.try_admit_general_conversation(&conversation_id).await;
        }

        Ok(ResolveUncertainAttemptResponse {
            attempt: Some(attempt),
            released_repos: Vec::new(),
            deduplicated,
        })
    }

    pub(crate) async fn answer_general_request(
        self: &Arc<Self>,
        req: AnswerRequestRequest,
    ) -> Result<AnswerRequestResponse, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?.to_owned();
        let runtime_request_id =
            require_text(&req.runtime_request_id, "runtime_request_id is required")?.to_owned();
        let decision = req.decision.trim().to_owned();
        let answer_json = validate_json_value_or_empty(&req.answer_json, "answer_json")?;
        if decision.is_empty() && answer_json == "{}" {
            return Err(HostError::InvalidArgument(
                "either decision or answer_json is required".to_owned(),
            ));
        }

        let payload_hash = hash_payload(&json!({
            "workspace_id": "",
            "profile_id": req.profile_id.trim(),
            "runtime_request_id": runtime_request_id,
            "decision": decision,
            "answer_json": answer_json,
        }));

        if self
            .host_db
            .with_conn(|conn| {
                lookup_receipt(conn, &command_id, "answer_general_request", &payload_hash)
            })?
            .is_some()
        {
            let record = self
                .host_db
                .with_conn(|conn| load_general_runtime_request_record(conn, &runtime_request_id))?;
            return Ok(AnswerRequestResponse {
                request: Some(record),
                deduplicated: true,
            });
        }

        let (attempt_id, native_request_id) = self.host_db.with_conn(|conn| {
            conn.query_row(
                "SELECT attempt_id, native_request_id
                 FROM general_runtime_requests WHERE runtime_request_id = ?1",
                params![runtime_request_id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?
            .ok_or_else(|| {
                HostError::NotFound(format!(
                    "general runtime_request '{runtime_request_id}' was not found"
                ))
            })
        })?;

        let runtime = self
            .active_attempts
            .lock()
            .expect("active_attempts lock")
            .get(&attempt_id)
            .cloned()
            .ok_or_else(|| {
                HostError::FailedPrecondition(format!(
                    "general attempt '{attempt_id}' is no longer live; cannot deliver answer"
                ))
            })?;

        let ((record, deduplicated), _) = self.host_db.with_tx_post_commit(
            |tx| {
                if lookup_receipt(tx, &command_id, "answer_general_request", &payload_hash)?
                    .is_some()
                {
                    let rec = load_general_runtime_request_record(tx, &runtime_request_id)?;
                    return Ok(((rec, true), None));
                }

                let row: Option<(String, String, String)> = tx
                    .query_row(
                        "SELECT rr.status, rr.conversation_id, a.status
                         FROM general_runtime_requests rr
                         JOIN general_attempts a ON a.attempt_id = rr.attempt_id
                         WHERE rr.runtime_request_id = ?1",
                        params![runtime_request_id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let Some((rr_status, conversation_id, attempt_status)) = row else {
                    return Err(HostError::NotFound(format!(
                        "general runtime_request '{runtime_request_id}' was not found"
                    )));
                };
                if rr_status != "pending" {
                    return Err(HostError::FailedPrecondition(format!(
                        "general runtime_request '{runtime_request_id}' is already '{rr_status}'"
                    )));
                }
                if !matches!(
                    attempt_status.as_str(),
                    "dispatching" | "running" | "waiting_for_input"
                ) {
                    return Err(HostError::FailedPrecondition(format!(
                        "general attempt '{attempt_id}' in status '{attempt_status}' cannot accept answers"
                    )));
                }

                let now = now_ms();
                tx.execute(
                    "UPDATE general_runtime_requests
                     SET status = 'answered', decision = ?1, answer_json = ?2, resolved_at_ms = ?3
                     WHERE runtime_request_id = ?4",
                    params![decision, answer_json, now, runtime_request_id],
                )?;
                let remaining_pending: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM general_runtime_requests
                     WHERE attempt_id = ?1 AND status = 'pending'",
                    params![attempt_id],
                    |r| r.get(0),
                )?;
                if remaining_pending == 0 {
                    tx.execute(
                        "UPDATE general_attempts
                         SET status = CASE WHEN status = 'waiting_for_input' THEN 'running' ELSE status END
                         WHERE attempt_id = ?1",
                        params![attempt_id],
                    )?;
                }
                let evt = append_stream_event(
                    tx,
                    &format!("conversation:{conversation_id}"),
                    "runtime_request_answered",
                    &json!({
                        "conversation_id": conversation_id,
                        "attempt_id": attempt_id,
                        "runtime_request_id": runtime_request_id,
                        "decision": decision,
                    }),
                )?;
                insert_receipt(
                    tx,
                    &command_id,
                    "answer_general_request",
                    &payload_hash,
                    &json!({ "runtime_request_id": runtime_request_id }).to_string(),
                )?;
                let rec = load_general_runtime_request_record(tx, &runtime_request_id)?;
                Ok(((rec, false), Some(evt)))
            },
            |(_, evt)| {
                if let Some(evt) = evt {
                    self.events.publish_host(evt.clone());
                }
                Ok(())
            },
        )?;

        if !deduplicated {
            let _ = runtime.answer_request(&native_request_id, &decision, &answer_json);
            let _ = self
                .inbox
                .resolve_live_source("", "runtime_request", &runtime_request_id);
        }

        Ok(AnswerRequestResponse {
            request: Some(record),
            deduplicated,
        })
    }

    pub(crate) fn recover_general_attempts_on_startup(
        &self,
        summary: &mut AttemptRecoverySummary,
    ) -> Result<(), HostError> {
        let rows: Vec<InFlightGeneralAttempt> = self.host_db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT wr.conversation_id, a.request_id, a.attempt_id, a.status,
                        wr.provider_instance_id, a.cwd,
                        a.process_pid, a.process_start_ms,
                        a.launch_started_at_ms, a.requires_session_close
                 FROM general_attempts a
                 JOIN general_work_requests wr ON wr.request_id = a.request_id
                 WHERE a.status IN ('dispatching', 'running', 'background_running', 'waiting_for_input', 'cancelling')",
            )?;
            let items = stmt
                .query_map([], |r| {
                    Ok(InFlightGeneralAttempt {
                        conversation_id: r.get(0)?,
                        request_id: r.get(1)?,
                        attempt_id: r.get(2)?,
                        status: r.get(3)?,
                        provider_instance_id: r.get(4)?,
                        cwd: r.get(5)?,
                        process_pid: r.get(6)?,
                        process_start_ms: r.get(7)?,
                        launch_started_at_ms: r.get(8)?,
                        requires_session_close: r.get::<_, i64>(9)? != 0,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(items)
        })?;

        for row in rows {
            let mut uncertain_reason: Option<String> = None;

            if row.requires_session_close {
                uncertain_reason = Some(
                    "host restarted while an interactive provider session was open; verify stopped and resolve"
                        .to_owned(),
                );
            } else if let Some(pid) = row.process_pid.filter(|&p| p > 0) {
                let pid_u32 = pid as u32;
                if row.status == "background_running"
                    && is_attempt_process_still_alive(pid_u32, row.process_start_ms)
                {
                    uncertain_reason =
                        Some("Background process group still alive after restart".into());
                } else if is_attempt_process_still_alive(pid_u32, row.process_start_ms) {
                    let _ = terminate_process_group(pid_u32, Duration::from_millis(500));
                    if is_attempt_process_still_alive(pid_u32, row.process_start_ms) {
                        uncertain_reason = Some(format!(
                            "provider process group {pid_u32} is still alive after host restart"
                        ));
                    }
                }
            } else if row.status == "background_running" || row.launch_started_at_ms.is_some() {
                uncertain_reason = Some(
                    "host restarted after provider launch began but before PID was recorded"
                        .to_owned(),
                );
            }

            if let Some(reason) = uncertain_reason {
                let _ = self.mark_general_attempt_uncertain_db(
                    &row.conversation_id,
                    &row.request_id,
                    &row.attempt_id,
                    &row.provider_instance_id,
                    &row.cwd,
                    row.process_pid,
                    &reason,
                );
                summary.uncertain += 1;
                continue;
            }

            let target_status = if row.status == "cancelling" {
                "cancelled"
            } else {
                "interrupted"
            };
            let message = if target_status == "cancelled" {
                "Attempt cancelled before host restart"
            } else {
                "Attempt interrupted by host restart"
            };
            let now = now_ms();

            let (expired_rr_ids, _) = self.host_db.with_tx_post_commit(
                |tx| {
                    clear_general_native_session_in_tx(
                        tx,
                        &row.conversation_id,
                        &row.provider_instance_id,
                        &row.cwd,
                    )?;
                    let expired =
                        expire_pending_general_runtime_requests_in_tx(tx, &row.attempt_id, now)?;
                    tx.execute(
                        "UPDATE general_attempts
                         SET status = ?1, error_message = ?2, completed_at_ms = ?3
                         WHERE attempt_id = ?4",
                        params![target_status, message, now, row.attempt_id],
                    )?;
                    tx.execute(
                        "UPDATE general_work_requests
                         SET status = ?1, updated_at_ms = ?2
                         WHERE request_id = ?3 AND status != 'completed'",
                        params![target_status, now, row.request_id],
                    )?;
                    tx.execute(
                        "UPDATE general_conversations
                         SET revision = revision + 1, updated_at_ms = ?1
                         WHERE conversation_id = ?2",
                        params![now, row.conversation_id],
                    )?;
                    let (_, _, sys_evt) = append_general_timeline_item_in_tx(
                        tx,
                        &row.conversation_id,
                        "system",
                        "attempt_recovered",
                        message,
                        "[]",
                        Some(&row.attempt_id),
                        &json!({ "status": target_status }),
                        now,
                    )?;
                    let evt = append_stream_event(
                        tx,
                        &format!("conversation:{}", row.conversation_id),
                        "attempt_settled",
                        &json!({
                            "conversation_id": row.conversation_id,
                            "request_id": row.request_id,
                            "attempt_id": row.attempt_id,
                            "status": target_status,
                        }),
                    )?;
                    Ok((expired, vec![sys_evt, evt]))
                },
                |(_, events)| {
                    for evt in events {
                        self.events.publish_host(evt.clone());
                    }
                    Ok(())
                },
            )?;

            for rr_id in expired_rr_ids {
                let _ = self
                    .inbox
                    .resolve_live_source("", "runtime_request", &rr_id);
            }
            if target_status == "cancelled" {
                summary.cancelled += 1;
            } else {
                summary.interrupted += 1;
            }
        }

        Ok(())
    }

    pub(crate) async fn schedule_queued_general_work_after_startup(self: &Arc<Self>) -> usize {
        let conv_ids: Vec<String> = self
            .host_db
            .with_conn(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT DISTINCT conversation_id
                     FROM general_work_requests
                     WHERE status = 'queued'",
                )?;
                let ids = stmt
                    .query_map([], |r| r.get(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(ids)
            })
            .unwrap_or_default();

        let mut admitted = 0usize;
        for conv_id in conv_ids {
            if let Ok(Some(_)) = self.try_admit_general_conversation(&conv_id).await {
                admitted += 1;
            }
        }
        admitted
    }
}
