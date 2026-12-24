use std::{collections::HashSet, sync::Arc};

use devcroft_next_protocol::v1::{
    AgentSession, EventEnvelope, InboxItem, InboxPageCursor, ListAgentSessionsResponse,
    ListInboxRequest, ListInboxResponse, MarkInboxReadRequest, SubscribeInboxRequest,
};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::json;
use tokio::sync::{broadcast, mpsc};
use tokio_stream::wrappers::ReceiverStream;
use tonic::Status;
use uuid::Uuid;

use crate::{
    db::{
        AGENT_INBOX_SCOPE, EventBus, HostDb, WorkspaceRegistry, append_stream_event,
        insert_receipt, lookup_receipt, query_high_water_seq, scope_matches,
    },
    error::{HostError, hash_payload, now_ms, require_text},
};

const GLOBAL_INBOX_SCOPE: &str = "global-inbox";
// The same source names classify persisted rows and determine the stream that carries their updates.
const AGENT_SOURCES: &[&str] = &[
    "runtime_request",
    "delegation_blocker",
    "child_blocker",
    "delegation_failed",
    "wake_limit_reached",
    "uncertain_attempt",
    COMPLETION_SOURCE,
];
pub(crate) const COMPLETION_SOURCE: &str = "attempt_completion";
pub(crate) const BACKGROUND_TITLE: &str = "Background update";
pub(crate) const COMPLETION_TITLE: &str = "Turn completed";

fn inbox_scope(global_notifications: bool) -> &'static str {
    if global_notifications {
        GLOBAL_INBOX_SCOPE
    } else {
        AGENT_INBOX_SCOPE
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ReconcileInboxSummary {
    pub upserted: usize,
    pub resolved: usize,
    pub failed_workspaces: usize,
}

#[derive(Debug)]
struct ReconciledSignal {
    workspace_id: String,
    session_id: String,
    conversation_id: String,
    source_kind: &'static str,
    source_id: String,
    severity: &'static str,
    title: String,
    body: String,
    created_at_ms: Option<i64>,
}

pub struct InboxManager {
    host_db: Arc<HostDb>,
    workspaces: Arc<WorkspaceRegistry>,
    events: Arc<EventBus>,
}

impl InboxManager {
    pub fn new(
        host_db: Arc<HostDb>,
        workspaces: Arc<WorkspaceRegistry>,
        events: Arc<EventBus>,
    ) -> Arc<Self> {
        Arc::new(Self {
            host_db,
            workspaces,
            events,
        })
    }

    /// Reconciles actionable workspace states (pending `runtime_requests`, blocked `delegations`,
    /// and `uncertain` attempts) from all readable `<ws>/workspace.db` stores into
    /// `host.db.inbox_items`. Any workspace whose database cannot be read is preserved untouched
    /// so outstanding attention items are never erroneously resolved.
    pub fn reconcile_on_startup(&self) -> Result<ReconcileInboxSummary, HostError> {
        let scan = self.workspaces.scan_workspaces()?;
        let mut failed_workspace_ids = HashSet::new();
        for (workspace_id, error) in &scan.failed {
            eprintln!(
                "Inbox reconciliation skipped unreadable workspace '{workspace_id}': {error}"
            );
            failed_workspace_ids.insert(workspace_id.clone());
        }

        let mut live_signals = Vec::new();
        for ws_db in scan.opened {
            let workspace_id = ws_db.workspace_id().to_owned();
            let ws_signals = ws_db.with_conn(|conn| {
                let mut collected = Vec::new();

                // 1. Pending approval/question runtime_requests
                let mut req_stmt = conn.prepare(
                    "SELECT rr.runtime_request_id, rr.conversation_id, COALESCE(c.session_id, ''),
                            rr.kind, rr.title, rr.detail
                     FROM runtime_requests rr
                     JOIN conversations c ON c.conversation_id = rr.conversation_id
                     WHERE rr.status = 'pending'",
                )?;
                let mut rows = req_stmt.query([])?;
                while let Some(row) = rows.next()? {
                    let kind: String = row.get(3)?;
                    let raw_title: String = row.get(4)?;
                    let title = if raw_title.trim().is_empty() {
                        format!("Pending {kind} request")
                    } else {
                        raw_title
                    };
                    collected.push(ReconciledSignal {
                        workspace_id: workspace_id.clone(),
                        session_id: row.get(2)?,
                        conversation_id: row.get(1)?,
                        source_kind: "runtime_request",
                        source_id: row.get(0)?,
                        severity: "attention",
                        title,
                        body: row.get(5)?,
                        created_at_ms: None,
                    });
                }

                // 2. Unresolved blocked delegations
                let mut del_stmt = conn.prepare(
                    "SELECT d.delegation_id, d.session_id, d.child_conversation_id, d.result_summary
                     FROM delegations d
                     JOIN sessions t ON t.session_id = d.session_id
                     WHERE d.status = 'blocked' AND t.cleanup_phase != 'archived'",
                )?;
                let mut rows = del_stmt.query([])?;
                while let Some(row) = rows.next()? {
                    let body: String = row.get(3)?;
                    collected.push(ReconciledSignal {
                        workspace_id: workspace_id.clone(),
                        session_id: row.get(1)?,
                        conversation_id: row.get(2)?,
                        source_kind: "delegation_blocker",
                        source_id: row.get(0)?,
                        severity: "attention",
                        title: "Child thread blocked".to_owned(),
                        body,
                        created_at_ms: None,
                    });
                }

                let mut child_blockers = conn.prepare(
                    "SELECT a.attempt_id, ti.conversation_id, c.session_id, ti.content, ti.created_at_ms
                     FROM timeline_items ti
                     JOIN attempts a ON a.attempt_id = ti.attempt_id
                     JOIN conversations c ON c.conversation_id = ti.conversation_id
                     JOIN sessions t ON t.session_id = c.session_id
                     WHERE ti.kind = 'blocker'
                       AND t.cleanup_phase != 'archived'
                       AND NOT EXISTS (SELECT 1 FROM delegations d WHERE d.child_request_id = a.request_id)
                       AND NOT EXISTS (
                           SELECT 1 FROM timeline_items later
                           WHERE later.conversation_id = ti.conversation_id
                             AND later.item_seq > ti.item_seq
                             AND (later.role = 'user' OR (later.kind = 'blocker' AND later.attempt_id = ti.attempt_id))
                       )",
                )?;
                let mut rows = child_blockers.query([])?;
                while let Some(row) = rows.next()? {
                    collected.push(ReconciledSignal {
                        workspace_id: workspace_id.clone(),
                        session_id: row.get(2)?,
                        conversation_id: row.get(1)?,
                        source_kind: "child_blocker",
                        source_id: row.get(0)?,
                        severity: "attention",
                        title: "Child thread blocked".to_owned(),
                        body: row.get(3)?,
                        created_at_ms: row.get(4)?,
                    });
                }

                // 2b. Unresolved failed delegations (on non-archived sessions)
                let mut fail_stmt = conn.prepare(
                    "SELECT d.delegation_id, d.session_id, d.child_conversation_id,
                            d.result_summary, c.title
                     FROM delegations d
                     JOIN conversations c ON c.conversation_id = d.child_conversation_id
                     JOIN sessions t ON t.session_id = d.session_id
                     WHERE d.status = 'failed'
                       AND t.cleanup_phase != 'archived'",
                )?;
                let mut rows = fail_stmt.query([])?;
                while let Some(row) = rows.next()? {
                    let child_conv_id: String = row.get(2)?;
                    let summary: String = row.get(3)?;
                    let child_title: String = row.get(4)?;
                    let body = if !summary.trim().is_empty() {
                        summary
                    } else {
                        let label = if child_title.trim().is_empty() {
                            child_conv_id.as_str()
                        } else {
                            child_title.as_str()
                        };
                        format!("Child thread '{label}' failed.")
                    };
                    collected.push(ReconciledSignal {
                        workspace_id: workspace_id.clone(),
                        session_id: row.get(1)?,
                        conversation_id: child_conv_id,
                        source_kind: "delegation_failed",
                        source_id: row.get(0)?,
                        severity: "attention",
                        title: "Child thread failed".to_owned(),
                        body,
                        created_at_ms: None,
                    });
                }

                // 2c. Automatic wake-limit notices not yet superseded by a subsequent user prompt
                //     in `session_main` (on non-archived sessions)
                let mut wake_stmt = conn.prepare(
                    "SELECT c.session_id, ti.conversation_id, ti.content, ti.metadata_json
                     FROM timeline_items ti
                     JOIN conversations c ON c.conversation_id = ti.conversation_id
                     JOIN sessions t ON t.session_id = c.session_id
                     WHERE ti.kind = 'wake_limit_reached'
                       AND t.cleanup_phase != 'archived'
                       AND NOT EXISTS (
                           SELECT 1 FROM timeline_items later
                           WHERE later.conversation_id = ti.conversation_id
                             AND later.role = 'user'
                             AND later.item_seq > ti.item_seq
                       )",
                )?;
                let mut rows = wake_stmt.query([])?;
                while let Some(row) = rows.next()? {
                    let session_id: String = row.get(0)?;
                    let conv_id: String = row.get(1)?;
                    let title: String = row.get(2)?;
                    let meta_str: String = row.get(3)?;
                    let meta: serde_json::Value =
                        serde_json::from_str(&meta_str).unwrap_or_else(|_| json!({}));
                    let Some(batch_id) = meta
                        .get("batch_id")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    else {
                        continue;
                    };
                    let body = meta
                        .get("body")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .unwrap_or_else(|| {
                            format!(
                                "Batch `{batch_id}` finished after reaching the maximum automatic wake depth. Review child results in Main."
                            )
                        });
                    collected.push(ReconciledSignal {
                        workspace_id: workspace_id.clone(),
                        session_id: session_id.clone(),
                        conversation_id: conv_id,
                        source_kind: "wake_limit_reached",
                        source_id: format!("{session_id}:{batch_id}"),
                        severity: "attention",
                        title,
                        body,
                        created_at_ms: None,
                    });
                }

                // 3. Uncertain attempts retaining locks or needing operator resolution
                let mut att_stmt = conn.prepare(
                    "SELECT a.attempt_id, wr.conversation_id, COALESCE(c.session_id, ''),
                            a.error_message, a.locked_repos_json
                     FROM attempts a
                     JOIN work_requests wr ON wr.request_id = a.request_id
                     JOIN conversations c ON c.conversation_id = wr.conversation_id
                     WHERE a.status = 'uncertain'",
                )?;
                let mut rows = att_stmt.query([])?;
                while let Some(row) = rows.next()? {
                    let err_msg: String = row.get(3)?;
                    let locked_json: String = row.get(4)?;
                    let body = if !err_msg.trim().is_empty() {
                        err_msg
                    } else {
                        format!("Attempt stopped in uncertain state (locked repos: {locked_json})")
                    };
                    collected.push(ReconciledSignal {
                        workspace_id: workspace_id.clone(),
                        session_id: row.get(2)?,
                        conversation_id: row.get(1)?,
                        source_kind: "uncertain_attempt",
                        source_id: row.get(0)?,
                        severity: "error",
                        title: "Uncertain attempt requires resolution".to_owned(),
                        body,
                        created_at_ms: None,
                    });
                }

                // Recover only the latest result per thread, preserving existing read receipts.
                let mut completed = conn.prepare(
                    "SELECT * FROM (SELECT a.attempt_id, wr.conversation_id, COALESCE(c.session_id, ''),
                            a.summary, a.completed_at_ms,
                            (SELECT source_kind FROM work_requests WHERE owner_attempt_id=a.attempt_id ORDER BY created_at_ms DESC,rowid DESC LIMIT 1) IS 'provider_proactive',
                     ROW_NUMBER() OVER (PARTITION BY wr.conversation_id ORDER BY a.completed_at_ms DESC, a.rowid DESC) AS rank
                     FROM attempts a
                     JOIN work_requests wr ON wr.request_id = a.request_id
                     JOIN conversations c ON c.conversation_id = wr.conversation_id
                     WHERE a.status = 'completed' AND a.completed_at_ms IS NOT NULL
                       AND NOT EXISTS (SELECT 1 FROM delegations d WHERE d.child_request_id=wr.request_id
                                       AND d.wake_parent=1 AND d.status='completed')) WHERE rank=1",
                )?;
                let mut rows = completed.query([])?;
                while let Some(row) = rows.next()? {
                    collected.push(ReconciledSignal {
                        workspace_id: workspace_id.clone(),
                        session_id: row.get(2)?,
                        conversation_id: row.get(1)?,
                        source_kind: COMPLETION_SOURCE,
                        source_id: row.get(0)?,
                        severity: "info",
                        title: if row.get::<_,bool>(5)?{BACKGROUND_TITLE}else{COMPLETION_TITLE}.to_owned(),
                        body: row.get(3)?,
                        created_at_ms: row.get(4)?,
                    });
                }

                Ok(collected)
            });

            match ws_signals {
                Ok(mut signals) => live_signals.append(&mut signals),
                Err(error) => {
                    eprintln!(
                        "Inbox reconciliation skipped workspace '{workspace_id}' after query error: {error}"
                    );
                    failed_workspace_ids.insert(workspace_id);
                }
            }
        }

        // Also reconcile actionable General Chat states from `host.db`.
        let general_signals = self.host_db.with_conn(|conn| {
            let mut collected = Vec::new();

            // 1. Pending general approval/question runtime_requests
            let mut req_stmt = conn.prepare(
                "SELECT rr.runtime_request_id, rr.conversation_id, rr.kind, rr.title, rr.detail
                 FROM general_runtime_requests rr
                 WHERE rr.status = 'pending'",
            )?;
            let mut rows = req_stmt.query([])?;
            while let Some(row) = rows.next()? {
                let kind: String = row.get(2)?;
                let raw_title: String = row.get(3)?;
                let title = if raw_title.trim().is_empty() {
                    format!("Pending {kind} request")
                } else {
                    raw_title
                };
                collected.push(ReconciledSignal {
                    workspace_id: String::new(),
                    session_id: String::new(),
                    conversation_id: row.get(1)?,
                    source_kind: "runtime_request",
                    source_id: row.get(0)?,
                    severity: "attention",
                    title,
                    body: row.get(4)?,
                    created_at_ms: None,
                });
            }

            // 2. Uncertain general attempts
            let mut att_stmt = conn.prepare(
                "SELECT a.attempt_id, wr.conversation_id, a.error_message
                 FROM general_attempts a
                 JOIN general_work_requests wr ON wr.request_id = a.request_id
                 WHERE a.status = 'uncertain'",
            )?;
            let mut rows = att_stmt.query([])?;
            while let Some(row) = rows.next()? {
                let err_msg: String = row.get(2)?;
                let body = if !err_msg.trim().is_empty() {
                    err_msg
                } else {
                    "General chat attempt stopped in uncertain state".to_owned()
                };
                collected.push(ReconciledSignal {
                    workspace_id: String::new(),
                    session_id: String::new(),
                    conversation_id: row.get(1)?,
                    source_kind: "uncertain_attempt",
                    source_id: row.get(0)?,
                    severity: "error",
                    title: "Uncertain attempt requires resolution".to_owned(),
                    body,
                    created_at_ms: None,
                });
            }

            // 3. Recover only the latest result per General Chat.
            let mut completed = conn.prepare(
                "SELECT * FROM (SELECT a.attempt_id, wr.conversation_id, a.summary, a.completed_at_ms,
                        (SELECT source_kind FROM general_work_requests WHERE owner_attempt_id=a.attempt_id ORDER BY created_at_ms DESC,rowid DESC LIMIT 1) IS 'provider_proactive',
                     ROW_NUMBER() OVER (PARTITION BY wr.conversation_id ORDER BY a.completed_at_ms DESC, a.rowid DESC) AS rank
                 FROM general_attempts a
                 JOIN general_work_requests wr ON wr.request_id = a.request_id
                 WHERE a.status = 'completed' AND a.completed_at_ms IS NOT NULL) WHERE rank=1",
            )?;
            let mut rows = completed.query([])?;
            while let Some(row) = rows.next()? {
                collected.push(ReconciledSignal {
                    workspace_id: String::new(),
                    session_id: String::new(),
                    conversation_id: row.get(1)?,
                    source_kind: COMPLETION_SOURCE,
                    source_id: row.get(0)?,
                    severity: "info",
                    title: if row.get::<_,bool>(4)?{BACKGROUND_TITLE}else{COMPLETION_TITLE}.to_owned(),
                    body: row.get(2)?,
                    created_at_ms: row.get(3)?,
                });
            }

            Ok(collected)
        })?;
        live_signals.extend(general_signals);

        let live_keys: HashSet<(String, String, String)> = live_signals
            .iter()
            .map(|sig| {
                (
                    sig.workspace_id.clone(),
                    sig.source_kind.to_owned(),
                    sig.source_id.clone(),
                )
            })
            .collect();

        let failed_count = failed_workspace_ids.len();
        let (summary, _) = self.host_db.with_tx_post_commit(
            |tx| {
                let now = now_ms();
                let mut summary = ReconcileInboxSummary {
                    upserted: 0,
                    resolved: 0,
                    failed_workspaces: failed_count,
                };

                for sig in &live_signals {
                    let inbox_item_id = format!("inb-{}", Uuid::new_v4());
                    summary.upserted += tx.execute(
                        "INSERT INTO inbox_items (
                             inbox_item_id, workspace_id, session_id, conversation_id,
                             source_kind, source_id, severity, title, body,
                             read_at_ms, resolved_at_ms, created_at_ms, updated_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL, NULL, ?10, ?10)
                         ON CONFLICT(workspace_id, source_kind, source_id) DO UPDATE SET
                             session_id = excluded.session_id,
                             conversation_id = excluded.conversation_id,
                             severity = excluded.severity,
                             title = excluded.title,
                             body = excluded.body,
                             resolved_at_ms = NULL,
                             updated_at_ms = excluded.updated_at_ms
                         WHERE excluded.source_kind != 'attempt_completion'
                           AND (inbox_items.session_id != excluded.session_id
                             OR inbox_items.conversation_id != excluded.conversation_id
                             OR inbox_items.severity != excluded.severity
                             OR inbox_items.title != excluded.title
                             OR inbox_items.body != excluded.body
                             OR inbox_items.resolved_at_ms IS NOT NULL)",
                        params![
                            inbox_item_id,
                            sig.workspace_id,
                            sig.session_id,
                            sig.conversation_id,
                            sig.source_kind,
                            sig.source_id,
                            sig.severity,
                            sig.title,
                            sig.body,
                            sig.created_at_ms.unwrap_or(now)
                        ],
                    )?;
                }

                let mut existing_stmt = tx.prepare(
                    "SELECT inbox_item_id, workspace_id, source_kind, source_id
                     FROM inbox_items
                     WHERE resolved_at_ms IS NULL
                       AND source_kind IN (
                           'runtime_request',
                           'delegation_blocker',
                           'child_blocker',
                           'delegation_failed',
                           'uncertain_attempt',
                           'wake_limit_reached'
                       )",
                )?;
                let stale_ids: Vec<String> = existing_stmt
                    .query_map([], |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, String>(3)?,
                        ))
                    })?
                    .collect::<Result<Vec<_>, _>>()?
                    .into_iter()
                    .filter(|(_, ws, kind, src)| {
                        !failed_workspace_ids.contains(ws)
                            && !live_keys.contains(&(ws.clone(), kind.clone(), src.clone()))
                    })
                    .map(|(id, _, _, _)| id)
                    .collect();
                drop(existing_stmt);

                for stale_id in stale_ids {
                    tx.execute(
                        "UPDATE inbox_items SET resolved_at_ms = ?1, updated_at_ms = ?1 WHERE inbox_item_id = ?2",
                        params![now, stale_id],
                    )?;
                    summary.resolved += 1;
                }

                let event = if summary.upserted > 0 || summary.resolved > 0 {
                    Some(append_stream_event(
                        tx,
                        AGENT_INBOX_SCOPE,
                        "inbox_reconciled",
                        &json!({
                            "upserted": summary.upserted,
                            "resolved": summary.resolved,
                            "failed_workspaces": summary.failed_workspaces,
                        }),
                    )?)
                } else {
                    None
                };

                Ok((summary, event))
            },
            |(_, evt)| {
                if let Some(evt) = evt {
                    self.events.publish_host(evt.clone());
                }
                Ok(())
            },
        )?;

        Ok(summary)
    }

    pub fn list(&self, req: &ListInboxRequest) -> Result<ListInboxResponse, HostError> {
        let limit = if req.limit <= 0 {
            200
        } else {
            req.limit.min(1000)
        };
        let workspace_filter = req.workspace_id.trim();
        let before_date = req.before.as_ref().map(|cursor| cursor.created_at_ms);
        let before_id = req
            .before
            .as_ref()
            .map(|cursor| cursor.inbox_item_id.as_str());
        self.host_db.with_tx(|conn| {
            let high_water_seq = query_high_water_seq(conn)?;
            let unread_count = unread_count(
                conn,
                workspace_filter,
                req.include_resolved,
                req.global_notifications,
            )?;
            let mut stmt = conn.prepare(
                "SELECT inbox_item_id, workspace_id, session_id, conversation_id,
                        source_kind, source_id, severity, title, body,
                        read_at_ms, resolved_at_ms, created_at_ms, updated_at_ms
                 FROM inbox_items
                 WHERE (?1 = 1 OR resolved_at_ms IS NULL)
                   AND (?2 = 0 OR read_at_ms IS NULL)
                   AND (?3 = '' OR workspace_id = ?3)
                   AND (?4 IS NULL OR (created_at_ms, inbox_item_id) < (?4, ?5))
                   AND (source_kind IN (SELECT value FROM json_each(?7))) != ?8
                 ORDER BY created_at_ms DESC, inbox_item_id DESC
                 LIMIT ?6",
            )?;
            let mut rows = stmt.query(params![
                i64::from(req.include_resolved),
                i64::from(req.unread_only),
                workspace_filter,
                before_date,
                before_id,
                limit + 1,
                serde_json::to_string(AGENT_SOURCES)?,
                req.global_notifications,
            ])?;
            let mut out = Vec::new();
            while let Some(row) = rows.next()? {
                out.push(row_to_inbox_item(row)?);
            }
            let next_page = if out.len() > limit as usize {
                out.pop();
                out.last().map(|item| InboxPageCursor {
                    created_at_ms: item.created_at_ms,
                    inbox_item_id: item.inbox_item_id.clone(),
                })
            } else {
                None
            };
            // Sidebar state must not depend on how far the user paged through history.
            let latest_completions = if !req.global_notifications && before_date.is_none() {
                let mut stmt = conn.prepare(
                    "SELECT inbox_item_id, workspace_id, session_id, conversation_id,
                            source_kind, source_id, severity, title, '',
                            read_at_ms, resolved_at_ms, created_at_ms, updated_at_ms
                     FROM (
                         SELECT *, ROW_NUMBER() OVER (
                             PARTITION BY workspace_id, session_id, conversation_id
                             ORDER BY created_at_ms DESC, inbox_item_id DESC
                         ) AS rank FROM inbox_items
                         WHERE source_kind = ?1 AND resolved_at_ms IS NULL
                           AND (?2 = '' OR workspace_id = ?2)
                     ) WHERE rank = 1",
                )?;
                stmt.query_map(
                    params![COMPLETION_SOURCE, workspace_filter],
                    row_to_inbox_item,
                )?
                .collect::<Result<Vec<_>, _>>()?
            } else {
                Vec::new()
            };
            Ok(ListInboxResponse {
                latest_completions,
                items: out,
                high_water_seq,
                unread_count,
                next_page,
            })
        })
    }

    pub fn list_agent_sessions(&self) -> Result<ListAgentSessionsResponse, HostError> {
        let mut sessions = Vec::new();
        for workspace in self.workspaces.scan_workspaces()?.opened {
            let workspace_id = workspace.workspace_id();
            let rows = workspace.with_conn(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT COALESCE(c.session_id, ''), c.conversation_id, c.title, a.attempt_id,
                            a.status, wr.provider_instance_id, wr.model, a.locked_repos_json,
                            a.created_at_ms
                     FROM attempts a
                     JOIN work_requests wr ON wr.request_id = a.request_id
                     JOIN conversations c ON c.conversation_id = wr.conversation_id
                     WHERE a.status IN ('dispatching', 'running', 'background_running', 'waiting_for_input', 'cancelling')",
                )?;
                Ok(stmt.query_map([], |row| {
                    let repos: String = row.get(7)?;
                    Ok(AgentSession {
                        workspace_id: workspace_id.to_owned(),
                        session_id: row.get(0)?,
                        conversation_id: row.get(1)?,
                        title: row.get(2)?,
                        attempt_id: row.get(3)?,
                        status: row.get(4)?,
                        provider_instance_id: row.get(5)?,
                        model: row.get(6)?,
                        locked_repos: serde_json::from_str(&repos).unwrap_or_default(),
                        created_at_ms: row.get(8)?,
                    })
                })?.collect::<Result<Vec<_>, _>>()?)
            });
            match rows {
                Ok(mut rows) => sessions.append(&mut rows),
                Err(error) => {
                    eprintln!("Agent sessions query skipped workspace '{workspace_id}': {error}")
                }
            }
        }
        let general_sessions = self.host_db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT c.conversation_id, c.title, a.attempt_id, a.status,
                        wr.provider_instance_id, wr.model, a.created_at_ms
                 FROM general_attempts a
                 JOIN general_work_requests wr ON wr.request_id = a.request_id
                 JOIN general_conversations c ON c.conversation_id = wr.conversation_id
                 WHERE a.status IN ('dispatching', 'running', 'background_running', 'waiting_for_input', 'cancelling')",
            )?;
            Ok(stmt
                .query_map([], |row| {
                    Ok(AgentSession {
                        workspace_id: String::new(),
                        session_id: String::new(),
                        conversation_id: row.get(0)?,
                        title: row.get(1)?,
                        attempt_id: row.get(2)?,
                        status: row.get(3)?,
                        provider_instance_id: row.get(4)?,
                        model: row.get(5)?,
                        locked_repos: Vec::new(),
                        created_at_ms: row.get(6)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?)
        })?;
        sessions.extend(general_sessions);
        sessions.sort_by(|a, b| {
            b.created_at_ms
                .cmp(&a.created_at_ms)
                .then(a.attempt_id.cmp(&b.attempt_id))
        });
        let attention = self.host_db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT inbox_item_id, workspace_id, session_id, conversation_id,
                        source_kind, source_id, severity, title, body,
                        read_at_ms, resolved_at_ms, created_at_ms, updated_at_ms
                 FROM inbox_items
                 WHERE resolved_at_ms IS NULL AND source_kind != ?1
                   AND source_kind IN (SELECT value FROM json_each(?2))
                 ORDER BY created_at_ms DESC, inbox_item_id DESC",
            )?;
            Ok(stmt
                .query_map(
                    params![COMPLETION_SOURCE, serde_json::to_string(AGENT_SOURCES)?],
                    row_to_inbox_item,
                )?
                .collect::<Result<Vec<_>, _>>()?)
        })?;
        Ok(ListAgentSessionsResponse {
            sessions,
            attention,
        })
    }

    pub fn mark_read(&self, req: &MarkInboxReadRequest) -> Result<InboxItem, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?;
        let inbox_item_id = require_text(&req.inbox_item_id, "inbox_item_id is required")?;
        let payload_hash = hash_payload(&json!({
            "inbox_item_id": inbox_item_id,
            "read": req.read,
        }));

        let (item, _) = self.host_db.with_tx_post_commit(
            |tx| {
                if lookup_receipt(tx, command_id, "mark_inbox_read", &payload_hash)?.is_some() {
                    let item = load_inbox_item(tx, inbox_item_id)?.ok_or_else(|| {
                        HostError::NotFound(format!("inbox item '{inbox_item_id}' was not found"))
                    })?;
                    return Ok((item, None));
                }

                if load_inbox_item(tx, inbox_item_id)?.is_none() {
                    return Err(HostError::NotFound(format!(
                        "inbox item '{inbox_item_id}' was not found"
                    )));
                }

                let now = now_ms();
                let read_at: Option<i64> = if req.read { Some(now) } else { None };
                tx.execute(
                    "UPDATE inbox_items
                     SET read_at_ms = ?1, updated_at_ms = ?2
                     WHERE inbox_item_id = ?3",
                    params![read_at, now, inbox_item_id],
                )?;
                insert_receipt(
                    tx,
                    command_id,
                    "mark_inbox_read",
                    &payload_hash,
                    &json!({ "inbox_item_id": inbox_item_id, "read": req.read }).to_string(),
                )?;
                let item = load_inbox_item(tx, inbox_item_id)?.ok_or_else(|| {
                    HostError::NotFound(format!("inbox item '{inbox_item_id}' was not found"))
                })?;
                let evt = append_item_event(tx, "inbox_item_updated", &item)?;
                Ok((item, Some(evt)))
            },
            |(_, evt)| {
                if let Some(evt) = evt {
                    self.events.publish_host(evt.clone());
                }
                Ok(())
            },
        )?;

        Ok(item)
    }

    /// Live upsert of an actionable Inbox item (e.g., pending permission/question request or
    /// `uncertain` attempt) keyed by `(workspace_id, source_kind, source_id)`.
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_live_item(
        &self,
        workspace_id: &str,
        session_id: &str,
        conversation_id: &str,
        source_kind: &str,
        source_id: &str,
        severity: &str,
        title: &str,
        body: &str,
    ) -> Result<(), HostError> {
        self.host_db.with_tx_post_commit(
            |tx| {
                let now = now_ms();
                let inbox_item_id = format!("inb-{}", Uuid::new_v4());
                let changed = tx.execute(
                    "INSERT INTO inbox_items (
                         inbox_item_id, workspace_id, session_id, conversation_id,
                         source_kind, source_id, severity, title, body,
                         read_at_ms, resolved_at_ms, created_at_ms, updated_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL, NULL, ?10, ?10)
                     ON CONFLICT(workspace_id, source_kind, source_id) DO UPDATE SET
                         session_id = excluded.session_id,
                         conversation_id = excluded.conversation_id,
                         severity = excluded.severity,
                         title = excluded.title,
                         body = excluded.body,
                         resolved_at_ms = NULL,
                         updated_at_ms = excluded.updated_at_ms
                     WHERE excluded.source_kind != 'attempt_completion'",
                    params![
                        inbox_item_id,
                        workspace_id,
                        session_id,
                        conversation_id,
                        source_kind,
                        source_id,
                        severity,
                        title,
                        body,
                        now
                    ],
                )?;
                if changed == 0 {
                    return Ok(None);
                }
                let item = load_inbox_source(tx, workspace_id, source_kind, source_id)?;
                Ok(Some(append_item_event(tx, "inbox_item_upserted", &item)?))
            },
            |evt| {
                if let Some(evt) = evt {
                    self.events.publish_host(evt.clone());
                }
                Ok(())
            },
        )?;
        Ok(())
    }

    /// Marks an open Inbox item for `(workspace_id, source_kind, source_id)` resolved.
    pub fn resolve_live_source(
        &self,
        workspace_id: &str,
        source_kind: &str,
        source_id: &str,
    ) -> Result<(), HostError> {
        self.host_db.with_tx_post_commit(
            |tx| {
                let now = now_ms();
                let updated = tx.execute(
                    "UPDATE inbox_items
                     SET resolved_at_ms = ?1, updated_at_ms = ?1
                     WHERE workspace_id = ?2
                       AND source_kind = ?3
                       AND source_id = ?4
                       AND resolved_at_ms IS NULL",
                    params![now, workspace_id, source_kind, source_id],
                )?;
                if updated > 0 {
                    let item = load_inbox_source(tx, workspace_id, source_kind, source_id)?;
                    Ok(Some(append_item_event(tx, "inbox_item_resolved", &item)?))
                } else {
                    Ok(None)
                }
            },
            |evt| {
                if let Some(evt) = evt {
                    self.events.publish_host(evt.clone());
                }
                Ok(())
            },
        )?;
        Ok(())
    }

    /// Marks open Inbox items for `(workspace_id, conversation_id, source_kind)` resolved.
    pub fn resolve_conversation_source_kind(
        &self,
        workspace_id: &str,
        conversation_id: &str,
        source_kind: &str,
    ) -> Result<(), HostError> {
        self.host_db.with_tx_post_commit(
            |tx| {
                let now = now_ms();
                let updated = tx.execute(
                    "UPDATE inbox_items
                     SET resolved_at_ms = ?1, updated_at_ms = ?1
                     WHERE workspace_id = ?2
                       AND conversation_id = ?3
                       AND source_kind = ?4
                       AND resolved_at_ms IS NULL",
                    params![now, workspace_id, conversation_id, source_kind],
                )?;
                if updated > 0 {
                    Ok(Some(append_stream_event(
                        tx,
                        inbox_scope(!AGENT_SOURCES.contains(&source_kind)),
                        "inbox_conversation_resolved",
                        &json!({
                            "workspace_id": workspace_id,
                            "conversation_id": conversation_id,
                            "source_kind": source_kind,
                            "count": updated,
                        }),
                    )?))
                } else {
                    Ok(None)
                }
            },
            |evt| {
                if let Some(evt) = evt {
                    self.events.publish_host(evt.clone());
                }
                Ok(())
            },
        )?;
        Ok(())
    }

    pub fn subscribe(
        &self,
        request: SubscribeInboxRequest,
    ) -> Result<ReceiverStream<Result<EventEnvelope, Status>>, HostError> {
        let after_seq = request.after_seq;
        let scope = inbox_scope(request.global_notifications);
        let mut live_rx = self.events.subscribe_host();
        let (resnapshot_required, replay) = self.host_db.replay_events(scope, after_seq)?;
        let (tx, rx) = mpsc::channel(256);

        tokio::spawn(async move {
            if resnapshot_required {
                let _ = tx
                    .send(Ok(EventEnvelope {
                        seq: 0,
                        scope: scope.to_owned(),
                        kind: "resnapshot".to_owned(),
                        payload_json: "{\"reason\":\"cursor_pruned\"}".to_owned(),
                        resnapshot_required: true,
                    }))
                    .await;
                return;
            }

            let mut last_seq = after_seq;
            for evt in replay {
                if evt.seq > last_seq {
                    last_seq = evt.seq;
                }
                if tx.send(Ok(evt)).await.is_err() {
                    return;
                }
            }

            loop {
                let incoming = tokio::select! {
                    incoming = live_rx.recv() => incoming,
                    () = tx.closed() => break,
                };
                match incoming {
                    Ok(evt) => {
                        if !scope_matches(scope, &evt.scope) {
                            continue;
                        }
                        if evt.seq > 0 {
                            if evt.seq <= last_seq {
                                continue;
                            }
                            last_seq = evt.seq;
                        }
                        if tx.send(Ok(evt)).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let _ = tx
                            .send(Ok(EventEnvelope {
                                seq: 0,
                                scope: scope.to_owned(),
                                kind: "resnapshot".to_owned(),
                                payload_json: "{\"reason\":\"stream_lagged\"}".to_owned(),
                                resnapshot_required: true,
                            }))
                            .await;
                        break;
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        });

        Ok(ReceiverStream::new(rx))
    }
}

fn unread_count(
    conn: &rusqlite::Connection,
    workspace_id: &str,
    include_resolved: bool,
    global_notifications: bool,
) -> Result<i64, HostError> {
    Ok(conn.query_row(
        "SELECT COUNT(*) FROM inbox_items
         WHERE read_at_ms IS NULL
           AND (?1 OR resolved_at_ms IS NULL)
           AND (?2 = '' OR workspace_id = ?2)
           AND (source_kind IN (SELECT value FROM json_each(?3))) != ?4",
        params![
            include_resolved,
            workspace_id,
            serde_json::to_string(AGENT_SOURCES)?,
            global_notifications
        ],
        |row| row.get(0),
    )?)
}

fn load_inbox_source(
    tx: &Transaction<'_>,
    workspace_id: &str,
    source_kind: &str,
    source_id: &str,
) -> Result<InboxItem, HostError> {
    Ok(tx.query_row(
        "SELECT inbox_item_id, workspace_id, session_id, conversation_id,
                source_kind, source_id, severity, title, body,
                read_at_ms, resolved_at_ms, created_at_ms, updated_at_ms
         FROM inbox_items WHERE workspace_id = ?1 AND source_kind = ?2 AND source_id = ?3",
        params![workspace_id, source_kind, source_id],
        row_to_inbox_item,
    )?)
}

fn append_item_event(
    tx: &Transaction<'_>,
    kind: &str,
    item: &InboxItem,
) -> Result<EventEnvelope, HostError> {
    let global_notifications = !AGENT_SOURCES.contains(&item.source_kind.as_str());
    append_stream_event(
        tx,
        inbox_scope(global_notifications),
        kind,
        &json!({
            "unreadCount": unread_count(tx, "", false, global_notifications)?,
            "item": {
                "inboxItemId": item.inbox_item_id,
                "workspaceId": item.workspace_id,
                "sessionId": item.session_id,
                "conversationId": item.conversation_id,
                "sourceKind": item.source_kind,
                "sourceId": item.source_id,
                "severity": item.severity,
                "title": item.title,
                "body": item.body,
                "readAtMs": item.read_at_ms,
                "resolvedAtMs": item.resolved_at_ms,
                "createdAtMs": item.created_at_ms,
                "updatedAtMs": item.updated_at_ms,
            },
        }),
    )
}

pub fn resolve_for_workspace_in_tx(
    tx: &Transaction<'_>,
    workspace_id: &str,
) -> Result<Vec<EventEnvelope>, HostError> {
    let now = now_ms();
    let agent_sources = serde_json::to_string(AGENT_SOURCES)?;
    let mut events = Vec::new();
    let agent_updated = tx.execute(
        "UPDATE inbox_items
         SET resolved_at_ms = ?1, updated_at_ms = ?1
         WHERE workspace_id = ?2 AND resolved_at_ms IS NULL
           AND source_kind IN (SELECT value FROM json_each(?3))",
        params![now, workspace_id, agent_sources],
    )?;
    if agent_updated > 0 {
        events.push(append_stream_event(
            tx,
            AGENT_INBOX_SCOPE,
            "inbox_workspace_resolved",
            &json!({ "workspace_id": workspace_id, "count": agent_updated }),
        )?);
    }
    let global_updated = tx.execute(
        "UPDATE inbox_items
         SET resolved_at_ms = ?1, updated_at_ms = ?1
         WHERE workspace_id = ?2 AND resolved_at_ms IS NULL
           AND source_kind NOT IN (SELECT value FROM json_each(?3))",
        params![now, workspace_id, agent_sources],
    )?;
    if global_updated > 0 {
        events.push(append_stream_event(
            tx,
            GLOBAL_INBOX_SCOPE,
            "inbox_workspace_resolved",
            &json!({ "workspace_id": workspace_id, "count": global_updated }),
        )?);
    }
    Ok(events)
}

pub fn resolve_for_session_in_tx(
    tx: &Transaction<'_>,
    workspace_id: &str,
    session_id: &str,
) -> Result<Option<EventEnvelope>, HostError> {
    let now = now_ms();
    let updated = tx.execute(
        "UPDATE inbox_items
         SET resolved_at_ms = ?1, updated_at_ms = ?1
         WHERE workspace_id = ?2 AND session_id = ?3 AND resolved_at_ms IS NULL
           AND source_kind IN (SELECT value FROM json_each(?4))",
        params![
            now,
            workspace_id,
            session_id,
            serde_json::to_string(AGENT_SOURCES)?
        ],
    )?;
    if updated > 0 {
        Ok(Some(append_stream_event(
            tx,
            AGENT_INBOX_SCOPE,
            "inbox_session_resolved",
            &json!({ "workspace_id": workspace_id, "session_id": session_id, "count": updated }),
        )?))
    } else {
        Ok(None)
    }
}

fn load_inbox_item(
    conn: &rusqlite::Connection,
    inbox_item_id: &str,
) -> Result<Option<InboxItem>, HostError> {
    conn.query_row(
        "SELECT inbox_item_id, workspace_id, session_id, conversation_id,
                source_kind, source_id, severity, title, body,
                read_at_ms, resolved_at_ms, created_at_ms, updated_at_ms
         FROM inbox_items
         WHERE inbox_item_id = ?1",
        params![inbox_item_id],
        row_to_inbox_item,
    )
    .optional()
    .map_err(Into::into)
}

fn row_to_inbox_item(row: &rusqlite::Row<'_>) -> rusqlite::Result<InboxItem> {
    Ok(InboxItem {
        inbox_item_id: row.get(0)?,
        workspace_id: row.get(1)?,
        session_id: row.get(2)?,
        conversation_id: row.get(3)?,
        source_kind: row.get(4)?,
        source_id: row.get(5)?,
        severity: row.get(6)?,
        title: row.get(7)?,
        body: row.get(8)?,
        read_at_ms: row.get::<_, Option<i64>>(9)?.unwrap_or(0),
        resolved_at_ms: row.get::<_, Option<i64>>(10)?.unwrap_or(0),
        created_at_ms: row.get(11)?,
        updated_at_ms: row.get(12)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio_stream::StreamExt;

    #[tokio::test]
    async fn both_feeds_replay_only_their_own_items_and_resume_after_disconnect() {
        let root = tempfile::tempdir().unwrap();
        let db = Arc::new(HostDb::open(root.path()).unwrap());
        let registry = Arc::new(WorkspaceRegistry::new(root.path().into(), db.clone()));
        let inbox = InboxManager::new(db, registry, EventBus::new());
        let mut cursors = [0, 0];
        for id in ["first", "second"] {
            for kind in ["runtime_request", "pull_request_update"] {
                inbox
                    .upsert_live_item(
                        "workspace",
                        "session",
                        "conversation",
                        kind,
                        id,
                        "attention",
                        "title",
                        "body",
                    )
                    .unwrap();
            }
            for (i, kind) in ["runtime_request", "pull_request_update"]
                .into_iter()
                .enumerate()
            {
                let mut stream = inbox
                    .subscribe(SubscribeInboxRequest {
                        global_notifications: i == 1,
                        after_seq: cursors[i],
                    })
                    .unwrap();
                let event = tokio::time::timeout(std::time::Duration::from_secs(2), stream.next())
                    .await
                    .unwrap()
                    .unwrap()
                    .unwrap();
                assert_eq!(event.scope, ["inbox", "global-inbox"][i]);
                let payload: serde_json::Value = serde_json::from_str(&event.payload_json).unwrap();
                assert_eq!(payload["item"]["sessionId"], "session");
                assert_eq!(payload["item"]["sourceKind"], kind);
                assert_eq!(payload["item"]["sourceId"], id);
                cursors[i] = event.seq;
            }
        }
    }
}
