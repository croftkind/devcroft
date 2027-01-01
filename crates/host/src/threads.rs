use std::sync::Arc;

use devcroft_agent_runtime::usage::{ContextUsage, ProviderUsage};
use devcroft_protocol::v1::{
    ArtifactPublication, AttemptRecord, AttemptStatus, ColdWake, ConversationKind,
    ConversationSnapshot, ConversationSummary, CreateConversationRequest, DelegationRecord,
    DelegationStatus, DeleteGeneralChatRequest, DeleteGeneralChatResponse, EventEnvelope,
    GetConversationRequest, ListConversationsRequest, ListConversationsResponse,
    RenameConversationRequest, RuntimeRequestKind, RuntimeRequestRecord, RuntimeRequestStatus,
    SubscribeEventsRequest, TimelineItem, WorkRequestRecord, WorkRequestSource, WorkRequestStatus,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use tokio_stream::wrappers::ReceiverStream;
use tonic::Status;
use uuid::Uuid;

use crate::{
    db::{EventBus, HostDb, WorkspaceRegistry, append_stream_event},
    error::{HostError, now_ms, require_text},
    orchestrator::Orchestrator,
    profiles::ProfileManager,
};

pub(crate) fn attempt_context_event(
    conversation_id: &str,
    attempt_id: &str,
    context: &ContextUsage,
) -> EventEnvelope {
    EventEnvelope {
        seq: 0,
        scope: format!("conversation:{conversation_id}"),
        kind: "attempt_context_updated".to_owned(),
        payload_json: json!({
            "conversation_id": conversation_id,
            "attempt_id": attempt_id,
            "context": context,
        })
        .to_string(),
        resnapshot_required: false,
    }
}

pub(crate) struct AppendedTimelineItem {
    pub item_id: String,
    pub event: EventEnvelope,
}

pub(crate) fn append_system_timeline_item_in_tx(
    tx: &rusqlite::Transaction<'_>,
    conversation_id: &str,
    kind: &str,
    content: &str,
    attempt_id: Option<&str>,
    metadata: &Value,
    now: i64,
) -> Result<AppendedTimelineItem, HostError> {
    let next_seq: i64 = tx.query_row(
        "SELECT COALESCE(MAX(item_seq), 0) + 1
         FROM timeline_items WHERE conversation_id = ?1",
        params![conversation_id],
        |r| r.get(0),
    )?;
    let item_id = format!("item-{}", Uuid::new_v4());
    tx.execute(
        "INSERT INTO main.timeline_items (
             item_id, conversation_id, item_seq, role, kind, content,
             anchors_json, attempt_id, metadata_json, created_at_ms
         ) VALUES (?1, ?2, ?3, 'system', ?4, ?5, '[]', ?6, ?7, ?8)",
        params![
            item_id,
            conversation_id,
            next_seq,
            kind,
            content,
            attempt_id,
            metadata.to_string(),
            now
        ],
    )?;
    tx.execute(
        "UPDATE main.conversations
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
            "role": "system",
            "kind": kind,
            "attempt_id": attempt_id,
        }),
    )?;
    Ok(AppendedTimelineItem { item_id, event })
}

pub struct ThreadManager {
    host_db: Arc<HostDb>,
    workspaces: Arc<WorkspaceRegistry>,
    profiles: Arc<ProfileManager>,
    events: Arc<EventBus>,
    orchestrator: Arc<Orchestrator>,
}

impl ThreadManager {
    pub fn new(
        host_db: Arc<HostDb>,
        workspaces: Arc<WorkspaceRegistry>,
        profiles: Arc<ProfileManager>,
        events: Arc<EventBus>,
        orchestrator: Arc<Orchestrator>,
    ) -> Arc<Self> {
        Arc::new(Self {
            host_db,
            workspaces,
            profiles,
            events,
            orchestrator,
        })
    }

    pub fn list_conversations(
        &self,
        req: &ListConversationsRequest,
    ) -> Result<ListConversationsResponse, HostError> {
        let ws_id = req.workspace_id.trim();
        let profile_id = req.profile_id.trim();
        if ws_id.is_empty() {
            let profile_id =
                require_text(profile_id, "either workspace_id or profile_id is required")?;
            let conversations = self
                .host_db
                .with_conn(|conn| list_general_conversations(conn, profile_id))?;
            return Ok(ListConversationsResponse { conversations });
        }

        let ws_db = self.workspaces.open(ws_id)?;
        let kind_filter = conversation_kind_from_i32(req.kind);
        let session_filter = req.session_id.trim();
        let conversations = ws_db.with_conn(|conn| {
            list_workspace_conversations(conn, ws_id, session_filter, kind_filter)
        })?;
        Ok(ListConversationsResponse { conversations })
    }

    pub fn get_conversation(
        &self,
        req: &GetConversationRequest,
    ) -> Result<ConversationSnapshot, HostError> {
        let conv_id = require_text(&req.conversation_id, "conversation_id is required")?;
        let limit = if req.limit <= 0 {
            100
        } else {
            req.limit.min(500)
        };
        let ws_id = req.workspace_id.trim();
        let mut snapshot = if ws_id.is_empty() {
            self.host_db.with_conn(|conn| {
                load_general_conversation_snapshot(conn, conv_id, limit, req.before_item_seq)
            })?
        } else {
            let ws_db = self.workspaces.open(ws_id)?;
            ws_db.with_conn(|conn| {
                load_workspace_conversation_snapshot(
                    conn,
                    ws_id,
                    conv_id,
                    limit,
                    req.before_item_seq,
                )
            })?
        };
        snapshot.live_trace_json = self.orchestrator.live_trace_json_for_conversation(conv_id);
        Ok(snapshot)
    }

    pub fn delete_general_chat(
        &self,
        req: DeleteGeneralChatRequest,
    ) -> Result<DeleteGeneralChatResponse, HostError> {
        let conv_id = require_text(&req.conversation_id, "conversation_id is required")?;
        let requested_profile_id = req.profile_id.trim();
        // The host DB transaction below also serializes the active check and deletion.
        let _cleanup = self.workspaces.admission.write().unwrap();

        let (response, _,media) = self.host_db.with_tx_post_commit(
            |tx| {

                let profile_id: Option<String> = tx
                    .query_row(
                        "SELECT profile_id FROM conversations WHERE conversation_id = ?1",
                        params![conv_id],
                        |row| row.get(0),
                    )
                    .optional()?;
                let Some(profile_id) = profile_id else {
                    return Err(HostError::NotFound(format!(
                        "general chat '{conv_id}' was not found"
                    )));
                };
                if !requested_profile_id.is_empty() && requested_profile_id != profile_id {
                    return Err(HostError::InvalidArgument(format!(
                        "general chat '{conv_id}' belongs to profile '{profile_id}', not '{requested_profile_id}'"
                    )));
                }
                let has_active_attempts: bool = tx.query_row(
                    "SELECT EXISTS (
                        SELECT 1 FROM attempts a
                        JOIN work_requests w ON w.request_id = a.request_id
                        WHERE w.conversation_id = ?1
                          AND a.status IN ('dispatching', 'running', 'background_running', 'waiting_for_input', 'cancelling', 'uncertain')
                     )",
                    params![conv_id],
                    |row| row.get(0),
                )?;
                if has_active_attempts {
                    return Err(HostError::FailedPrecondition(
                        "Finish, cancel, or resolve the active turn before deleting this general chat."
                            .to_owned(),
                    ));
                }
                let media=crate::content::media::collect_media(tx,None,Some(conv_id))?;
                let now = now_ms();
                let resolved_inbox = tx.execute(
                    "UPDATE inbox_items
                     SET resolved_at_ms = ?1, updated_at_ms = ?1
                     WHERE workspace_id = '' AND conversation_id = ?2 AND resolved_at_ms IS NULL",
                    params![now, conv_id],
                )?;
                tx.execute(
                    "DELETE FROM main.conversations WHERE conversation_id = ?1",
                    params![conv_id],
                )?;
                tx.execute(
                    "DELETE FROM main.stream_events WHERE scope = ?1",
                    params![format!("conversation:{conv_id}")],
                )?;

                let mut events = vec![append_stream_event(
                    tx,
                    &format!("profile:{profile_id}"),
                    "general_chat_deleted",
                    &json!({ "conversation_id": conv_id, "profile_id": profile_id }),
                )?];
                if resolved_inbox > 0 {
                    events.push(append_stream_event(
                        tx,
                        "inbox",
                        "inbox_updated",
                        &json!({ "workspace_id": "", "conversation_id": conv_id }),
                    )?);
                }
                Ok((DeleteGeneralChatResponse { deleted: true }, events,media))
            },
            |(_, events,_)| {
                for evt in events {
                    self.events.publish_host(evt.clone());
                }
                Ok(())
            },
        )?;
        crate::content::media::unlink(&self.workspaces.general(), media);
        Ok(response)
    }

    pub async fn rollover_conversation_context(
        &self,
        req: devcroft_protocol::v1::RolloverConversationContextRequest,
    ) -> Result<TimelineItem, HostError> {
        self.orchestrator
            .rollover_conversation_context(
                require_text(&req.workspace_id, "workspace_id is required")?,
                require_text(&req.conversation_id, "conversation_id is required")?,
            )
            .await
    }

    pub fn rename_conversation(
        &self,
        req: RenameConversationRequest,
    ) -> Result<ConversationSummary, HostError> {
        let conv_id = require_text(&req.conversation_id, "conversation_id is required")?;
        let title = require_text(&req.title, "title is required")?;
        let ws_id = req.workspace_id.trim();
        let requested_profile_id = req.profile_id.trim();

        if ws_id.is_empty() {
            let (summary, _) = self.host_db.with_tx_post_commit(
                |tx| {

                    let profile_id: Option<String> = tx
                        .query_row(
                            "SELECT profile_id FROM conversations WHERE conversation_id = ?1",
                            params![conv_id],
                            |row| row.get(0),
                        )
                        .optional()?;
                    let Some(profile_id) = profile_id else {
                        return Err(HostError::NotFound(format!(
                            "general conversation '{conv_id}' was not found"
                        )));
                    };
                    if !requested_profile_id.is_empty() && requested_profile_id != profile_id {
                        return Err(HostError::InvalidArgument(format!(
                            "general conversation '{conv_id}' belongs to profile '{profile_id}', not '{requested_profile_id}'"
                        )));
                    }
                    let now = now_ms();
                    tx.execute(
                        "UPDATE main.conversations
                         SET title = ?1, revision = revision + 1, updated_at_ms = ?2
                         WHERE conversation_id = ?3",
                        params![title, now, conv_id],
                    )?;

                    let evt = append_stream_event(
                        tx,
                        &format!("conversation:{conv_id}"),
                        "conversation_renamed",
                        &json!({
                            "conversation_id": conv_id,
                            "profile_id": profile_id,
                            "title": title,
                        }),
                    )?;
                    let snap = load_general_conversation_snapshot(tx, conv_id, 1, 0)?;
                    Ok((snap.summary.expect("summary"), Some(evt)))
                },
                |(_, evt)| {
                    if let Some(evt) = evt {
                        self.events.publish_host(evt.clone());
                    }
                    Ok(())
                },
            )?;
            return Ok(summary);
        }

        let ws_db = self.workspaces.open(ws_id)?;
        let (summary, _) = ws_db.with_tx_post_commit(
            |tx| {
                let updated = tx.execute(
                    "UPDATE main.conversations
                     SET title = ?1, revision = revision + 1, updated_at_ms = ?2
                     WHERE conversation_id = ?3",
                    params![title, now_ms(), conv_id],
                )?;
                if updated == 0 {
                    return Err(HostError::NotFound(format!(
                        "conversation '{conv_id}' was not found"
                    )));
                }

                let evt = append_stream_event(
                    tx,
                    &format!("conversation:{conv_id}"),
                    "conversation_renamed",
                    &json!({
                        "workspace_id": ws_id,
                        "conversation_id": conv_id,
                        "title": title,
                    }),
                )?;
                let snap = load_workspace_conversation_snapshot(tx, ws_id, conv_id, 1, 0)?;
                Ok((snap.summary.expect("summary"), Some(evt)))
            },
            |(_, evt)| {
                if let Some(evt) = evt {
                    self.events.publish_workspace(ws_id, evt.clone());
                }
                Ok(())
            },
        )?;
        Ok(summary)
    }

    pub fn create_conversation(
        &self,
        req: CreateConversationRequest,
    ) -> Result<ConversationSnapshot, HostError> {
        let kind = ConversationKind::try_from(req.kind).unwrap_or(ConversationKind::Unspecified);
        let ws_id = req.workspace_id.trim();

        if kind == ConversationKind::General
            || (ws_id.is_empty() && !req.profile_id.trim().is_empty())
        {
            if kind != ConversationKind::General && kind != ConversationKind::Unspecified {
                return Err(HostError::InvalidArgument(
                    "general conversations require kind CONVERSATION_KIND_GENERAL".to_owned(),
                ));
            }
            let profile_id = require_text(
                &req.profile_id,
                "profile_id is required for general conversation",
            )?;
            if !self.profiles.exists(profile_id)? {
                return Err(HostError::NotFound(format!(
                    "profile '{profile_id}' was not found"
                )));
            }

            let (conv_id, _) = self.host_db.with_tx_post_commit(
                |tx| {

                    let conv_id = format!("conv-{}", Uuid::new_v4());
                    let now = now_ms();
                    tx.execute(
                        "INSERT INTO main.conversations (
                             conversation_id, profile_id, title, provider_instance_id,
                             revision, created_at_ms, updated_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, 0, ?5, ?5)",
                        params![
                            conv_id,
                            profile_id,
                            req.title.trim(),
                            req.provider_instance_id.trim(),
                            now
                        ],
                    )?;
                    let evt = append_stream_event(
                        tx,
                        &format!("conversation:{conv_id}"),
                        "conversation_created",
                        &json!({ "conversation_id": conv_id, "kind": "general", "profile_id": profile_id }),
                    )?;

                    Ok((conv_id, Some(evt)))
                },
                |(_, evt)| {
                    if let Some(evt) = evt {
                        self.events.publish_host(evt.clone());
                    }
                    Ok(())
                },
            )?;
            return self.get_conversation(&GetConversationRequest {
                workspace_id: String::new(),
                profile_id: profile_id.to_owned(),
                conversation_id: conv_id,
                limit: 100,
                before_item_seq: 0,
            });
        }

        let ws_id = require_text(ws_id, "workspace_id is required")?;
        let ws_db = self.workspaces.open(ws_id)?;
        let kind_db = workspace_conversation_kind_to_db(kind)?;
        let session_id = non_empty(req.session_id.trim());
        let parent_id = non_empty(req.parent_conversation_id.trim());
        let pr_id = non_empty(req.pull_request_id.trim());

        match kind {
            ConversationKind::SessionMain => {
                if session_id.is_none() || parent_id.is_some() || pr_id.is_some() {
                    return Err(HostError::InvalidArgument(
                        "session_main requires session_id and must not specify parent_conversation_id or pull_request_id".to_owned(),
                    ));
                }
            }
            ConversationKind::SessionChild | ConversationKind::SessionReview => {
                if session_id.is_none() || pr_id.is_some() {
                    return Err(HostError::InvalidArgument(
                        "session_child and session_review require session_id and must not specify pull_request_id".to_owned(),
                    ));
                }
            }
            ConversationKind::PrReview => {
                if session_id.is_some() || pr_id.is_none() {
                    return Err(HostError::InvalidArgument(
                        "pr_review requires pull_request_id and must not specify session_id"
                            .to_owned(),
                    ));
                }
            }
            _ => unreachable!(),
        }

        let (conv_id, _) = ws_db.with_tx_post_commit(
            |tx| {
                let conv_id = format!("conv-{}", Uuid::new_v4());
                let now = now_ms();
                tx.execute(
                    "INSERT INTO main.conversations (
                         conversation_id, kind, session_id, parent_conversation_id, pull_request_id,
                         title, provider_instance_id, pinned_refs_json, snapshot_rel_path,
                         revision, created_at_ms, updated_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, '{}', NULL, 0, ?8, ?8)",
                    params![
                        conv_id,
                        kind_db,
                        session_id,
                        parent_id,
                        pr_id,
                        req.title.trim(),
                        req.provider_instance_id.trim(),
                        now
                    ],
                )?;
                let evt = append_stream_event(
                    tx,
                    &format!("conversation:{conv_id}"),
                    "conversation_created",
                    &json!({
                        "workspace_id": ws_id,
                        "conversation_id": conv_id,
                        "kind": kind_db,
                        "session_id": session_id,
                    }),
                )?;

                Ok((conv_id, Some(evt)))
            },
            |(_, evt)| {
                if let Some(evt) = evt {
                    self.events.publish_workspace(ws_id, evt.clone());
                }
                Ok(())
            },
        )?;

        self.get_conversation(&GetConversationRequest {
            workspace_id: ws_id.to_owned(),
            profile_id: String::new(),
            conversation_id: conv_id,
            limit: 100,
            before_item_seq: 0,
        })
    }

    pub fn subscribe_events(
        &self,
        req: SubscribeEventsRequest,
    ) -> Result<ReceiverStream<Result<EventEnvelope, Status>>, HostError> {
        let ws_id = req.workspace_id.trim();
        if ws_id.is_empty() {
            self.events
                .stream("", req.scope, req.after_seq, |scope, after| {
                    self.host_db.replay_events(scope, after)
                })
        } else {
            let db = self.workspaces.open(ws_id)?;
            self.events
                .stream(ws_id, req.scope, req.after_seq, |scope, after| {
                    db.replay_events(scope, after)
                })
        }
    }
}

pub fn load_workspace_conversation_summaries(
    conn: &Connection,
    workspace_id: &str,
    session_id: Option<&str>,
    kind: Option<&str>,
) -> Result<Vec<ConversationSummary>, HostError> {
    let mut stmt = conn.prepare(&format!(
        "{SUMMARY_QUERY}
         WHERE (?1 IS NULL OR c.session_id = ?1)
           AND (?2 IS NULL OR c.kind = ?2)
         ORDER BY c.created_at_ms ASC"
    ))?;
    Ok(stmt
        .query_map(params![session_id, kind], |row| {
            conversation_summary(row, workspace_id)
        })?
        .collect::<rusqlite::Result<_>>()?)
}

const SUMMARY_QUERY: &str = "SELECT c.conversation_id, c.kind, COALESCE(c.session_id, ''),
                COALESCE(c.parent_conversation_id, ''), COALESCE(c.pull_request_id, ''),
                c.title, c.provider_instance_id, c.pinned_refs_json,
                c.revision, c.created_at_ms, c.updated_at_ms,
                (SELECT a.status
                 FROM attempts a
                 JOIN work_requests wr ON wr.request_id = a.request_id
                 WHERE wr.conversation_id = c.conversation_id
                 ORDER BY a.created_at_ms DESC, a.rowid DESC LIMIT 1) AS latest_attempt_status,
                (SELECT COUNT(*) FROM work_requests wr
                 WHERE wr.conversation_id = c.conversation_id AND wr.status = 'queued') AS queued_count,
                (SELECT COUNT(*) FROM runtime_requests rr
                 WHERE rr.conversation_id = c.conversation_id AND rr.status = 'pending') AS pending_req_count,
                EXISTS(SELECT 1 FROM delegations d
                 WHERE d.child_conversation_id = c.conversation_id AND d.status = 'blocked') AS is_blocked,
                (SELECT COUNT(*) FROM background_tasks b WHERE b.conversation_id = c.conversation_id),
                COALESCE(c.profile_id, '')
         FROM conversations c";

fn conversation_summary(
    row: &rusqlite::Row<'_>,
    workspace_id: &str,
) -> rusqlite::Result<ConversationSummary> {
    let kind_str: String = row.get(1)?;
    let attempt_status_str: Option<String> = row.get(11)?;
    Ok(ConversationSummary {
        active_background_task_count: row.get(15)?,
        conversation_id: row.get(0)?,
        workspace_id: workspace_id.to_owned(),
        profile_id: row.get(16)?,
        session_id: row.get(2)?,
        parent_conversation_id: row.get(3)?,
        pull_request_id: row.get(4)?,
        kind: conversation_kind_from_db(&kind_str) as i32,
        title: row.get(5)?,
        provider_instance_id: row.get(6)?,
        pinned_refs_json: row.get(7)?,
        active_attempt_status: attempt_status_str
            .as_deref()
            .map(attempt_status_from_db)
            .unwrap_or(AttemptStatus::Unspecified) as i32,
        queued_count: row.get(12)?,
        pending_request_count: row.get(13)?,
        blocked: row.get::<_, i64>(14)? != 0,
        revision: row.get(8)?,
        created_at_ms: row.get(9)?,
        updated_at_ms: row.get(10)?,
    })
}

fn list_workspace_conversations(
    conn: &Connection,
    workspace_id: &str,
    session_filter: &str,
    kind_filter: Option<ConversationKind>,
) -> Result<Vec<ConversationSummary>, HostError> {
    let session_opt = non_empty(session_filter);
    let kind_opt = match kind_filter {
        Some(kind) => Some(workspace_conversation_kind_to_db(kind)?),
        None => None,
    };
    load_workspace_conversation_summaries(conn, workspace_id, session_opt, kind_opt)
}

fn list_general_conversations(
    conn: &Connection,
    profile_id: &str,
) -> Result<Vec<ConversationSummary>, HostError> {
    let mut stmt = conn.prepare(&format!(
        "{SUMMARY_QUERY}
         WHERE c.profile_id = ?1 ORDER BY c.updated_at_ms DESC"
    ))?;
    Ok(stmt
        .query_map([profile_id], |row| conversation_summary(row, ""))?
        .collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn load_workspace_conversation_snapshot(
    conn: &Connection,
    workspace_id: &str,
    conversation_id: &str,
    limit: i32,
    before_item_seq: i64,
) -> Result<ConversationSnapshot, HostError> {
    let summary = conn
        .query_row(
            &format!("{SUMMARY_QUERY} WHERE c.conversation_id = ?1"),
            [conversation_id],
            |row| conversation_summary(row, workspace_id),
        )
        .optional()?
        .ok_or_else(|| {
            HostError::NotFound(format!("conversation '{conversation_id}' was not found"))
        })?;

    let high_water_seq: i64 =
        conn.query_row("SELECT COALESCE(MAX(seq), 0) FROM stream_events", [], |r| {
            r.get(0)
        })?;

    let mut items_stmt = conn.prepare(
        "SELECT i.item_id, i.conversation_id, i.item_seq, i.role, i.kind, i.content,
                i.anchors_json, COALESCE(i.attempt_id, ''),
                i.metadata_json, i.created_at_ms
         FROM timeline_items i
         WHERE i.conversation_id = ?1 AND (?2 <= 0 OR i.item_seq < ?2)
         ORDER BY i.item_seq DESC LIMIT ?3",
    )?;
    let mut items = items_stmt
        .query_map(
            params![conversation_id, before_item_seq, limit],
            row_to_timeline_item,
        )?
        .collect::<Result<Vec<_>, _>>()?;
    items.reverse();

    // Keep publication cards on the same page as the surrounding transcript.
    let first_ms = if items.len() == limit as usize {
        items.first().map_or(i64::MIN, |item| item.created_at_ms)
    } else {
        i64::MIN
    };
    let before_ms = if before_item_seq > 0 {
        conn.query_row(
            "SELECT COALESCE(MIN(created_at_ms), ?3) FROM timeline_items
             WHERE conversation_id = ?1 AND item_seq >= ?2",
            params![conversation_id, before_item_seq, i64::MAX],
            |row| row.get::<_, i64>(0),
        )?
    } else {
        i64::MAX
    };
    let mut publication_stmt = conn.prepare(
        "SELECT a.artifact_id, r.rev, r.title, a.mime_type, r.summary, r.created_at_ms
         FROM artifact_revisions r
         JOIN artifacts a ON a.artifact_id = r.artifact_id
         WHERE r.author_conversation_id = ?1 AND r.created_at_ms >= ?2 AND r.created_at_ms < ?3
         ORDER BY r.created_at_ms, r.rowid",
    )?;
    let artifact_publications = publication_stmt
        .query_map(params![conversation_id, first_ms, before_ms], |row| {
            Ok(ArtifactPublication {
                artifact_id: row.get(0)?,
                rev: row.get(1)?,
                title: row.get(2)?,
                mime_type: row.get(3)?,
                summary: row.get(4)?,
                created_at_ms: row.get(5)?,
            })
        })?
        .collect::<Result<_, _>>()?;

    let mut wr_stmt = conn.prepare(&format!(
        "{WORK_REQUEST_SELECT} WHERE wr.conversation_id = ?1 ORDER BY wr.created_at_ms ASC, wr.rowid ASC"
    ))?;
    let mut work_requests = Vec::new();
    let mut rows = wr_stmt.query(params![conversation_id])?;
    while let Some(row) = rows.next()? {
        work_requests.push(map_work_request_record(row)?);
    }

    let mut att_stmt = conn.prepare(
        "SELECT a.attempt_id, a.request_id, a.attempt_no, a.status, a.cwd,
                a.locked_repos_json, COALESCE(a.process_pid, 0), COALESCE(a.process_start_ms, 0),
                a.native_conversation_id, a.native_turn_id, a.summary, a.error_message,
                a.created_at_ms, COALESCE(a.acknowledged_at_ms, 0), COALESCE(a.completed_at_ms, 0),
                a.usage_json
         FROM attempts a
         JOIN work_requests wr ON wr.request_id = a.request_id
         WHERE wr.conversation_id = ?1
         ORDER BY a.created_at_ms ASC, a.rowid ASC",
    )?;
    let attempts = att_stmt
        .query_map(params![conversation_id], map_workspace_attempt)?
        .collect::<Result<Vec<_>, _>>()?;

    let mut req_stmt = conn.prepare(
        "SELECT runtime_request_id, attempt_id, conversation_id, native_request_id,
                kind, status, title, detail, options_json, decision, answer_json,
                created_at_ms, COALESCE(resolved_at_ms, 0)
         FROM runtime_requests
         WHERE conversation_id = ?1 AND status = 'pending'
         ORDER BY created_at_ms ASC",
    )?;
    let mut pending_requests = Vec::new();
    let mut rows = req_stmt.query(params![conversation_id])?;
    while let Some(row) = rows.next()? {
        let kind_str: String = row.get(4)?;
        let status_str: String = row.get(5)?;
        let options_json: String = row.get(8)?;
        pending_requests.push(RuntimeRequestRecord {
            runtime_request_id: row.get(0)?,
            attempt_id: row.get(1)?,
            conversation_id: row.get(2)?,
            native_request_id: crate::orchestrator::trace::stored_id(&row.get::<_, String>(3)?),
            kind: runtime_request_kind_from_db(&kind_str) as i32,
            status: runtime_request_status_from_db(&status_str) as i32,
            title: row.get(6)?,
            detail: row.get(7)?,
            options: serde_json::from_str(&options_json).unwrap_or_default(),
            decision: row.get(9)?,
            answer_json: row.get(10)?,
            created_at_ms: row.get(11)?,
            resolved_at_ms: row.get(12)?,
        });
    }

    let mut pending_child_stmt = conn.prepare(
        "SELECT rr.runtime_request_id
         FROM runtime_requests rr
         JOIN attempts a ON a.attempt_id = rr.attempt_id
         JOIN delegations d ON d.child_request_id = a.request_id
         WHERE d.parent_conversation_id = ?1 AND rr.status = 'pending'",
    )?;
    let pending_child_request_ids = pending_child_stmt
        .query_map(params![conversation_id], |row| row.get(0))?
        .collect::<Result<_, _>>()?;

    let mut del_stmt = conn.prepare(
        "SELECT delegation_id, session_id, parent_conversation_id, COALESCE(parent_attempt_id, ''),
                child_conversation_id, child_request_id, batch_id, wake_parent, status,
                result_summary, created_at_ms, COALESCE(settled_at_ms, 0)
         FROM delegations
         WHERE parent_conversation_id = ?1 OR child_conversation_id = ?1
         ORDER BY created_at_ms ASC",
    )?;
    let mut delegations = Vec::new();
    let mut rows = del_stmt.query(params![conversation_id])?;
    while let Some(row) = rows.next()? {
        let status_str: String = row.get(8)?;
        delegations.push(DelegationRecord {
            delegation_id: row.get(0)?,
            session_id: row.get(1)?,
            parent_conversation_id: row.get(2)?,
            parent_attempt_id: row.get(3)?,
            child_conversation_id: row.get(4)?,
            child_request_id: row.get(5)?,
            batch_id: row.get(6)?,
            wake_parent: row.get::<_, i64>(7)? != 0,
            status: delegation_status_from_db(&status_str) as i32,
            result_summary: row.get(9)?,
            created_at_ms: row.get(10)?,
            settled_at_ms: row.get(11)?,
        });
    }

    let now = now_ms();
    let cold_wake = cold_wake(conn, &summary, &attempts, now)?;
    let warm_compaction_milestone = match (attempts.last(), &cold_wake) {
        (Some(attempt), Some(wake))
            if !wake.cache_likely_expired && wake.last_context_used_tokens >= 60_000 =>
        {
            crate::orchestrator::warm::milestone(conn, conversation_id, &attempt.attempt_id, now)?
        }
        _ => String::new(),
    };
    Ok(ConversationSnapshot {
        warm_compaction_milestone,
        cold_wake,
        background_tasks: load_background_tasks(conn, conversation_id)?,
        summary: Some(summary),
        high_water_seq,
        items,
        work_requests,
        attempts,
        pending_requests,
        pending_child_request_ids,
        delegations,
        artifact_publications,
        live_trace_json: String::new(),
    })
}

// Idle estimates, not a guarantee of provider cache retention.
pub(crate) fn cache_ttl_ms(provider: &str, config: &str, observed: Option<i64>) -> Option<i64> {
    let minutes = serde_json::from_str::<Value>(config)
        .ok()
        .and_then(|config| config["cache_ttl_minutes"].as_i64());
    let default_minutes = if provider == "claude" { 5 } else { 60 };
    match minutes {
        Some(0) => None,
        Some(n @ 1..=crate::profiles::MAX_CACHE_MINUTES) => Some(n * 60_000),
        _ => Some(
            observed
                .filter(|ttl| *ttl > 0)
                .unwrap_or(default_minutes * 60_000),
        ),
    }
}

fn cold_wake(
    conn: &Connection,
    summary: &ConversationSummary,
    attempts: &[AttemptRecord],
    now: i64,
) -> Result<Option<ColdWake>, HostError> {
    // Rollover clears native sessions but retains historical attempt usage.
    let native = conn
        .query_row(
            "SELECT n.native_ref, n.cwd, n.updated_at_ms, p.provider, p.config_json, n.observed_cache_ttl_ms
         FROM native_sessions n JOIN provider_instances p USING(provider_instance_id)
         WHERE n.conversation_id = ?1 AND n.provider_instance_id = ?2
         ORDER BY n.updated_at_ms DESC, n.rowid DESC LIMIT 1",
            params![summary.conversation_id, summary.provider_instance_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    cache_ttl_ms(&r.get::<_, String>(3)?, &r.get::<_, String>(4)?, r.get(5)?),
                ))
            },
        )
        .optional()?;
    let Some((native_ref, cwd, last_activity_at_ms, Some(cache_ttl_ms))) = native else {
        return Ok(None);
    };
    Ok(attempts.iter().rev().find_map(|attempt| {
        if attempt.native_conversation_id != native_ref || attempt.cwd != cwd {
            return None;
        }
        let context = serde_json::from_str::<ProviderUsage>(attempt.usage_json.as_deref()?)
            .ok()?
            .context?;
        Some(ColdWake {
            last_activity_at_ms,
            last_context_used_tokens: context.used_tokens?,
            last_context_capacity_tokens: context.capacity_tokens,
            cache_ttl_ms,
            cache_likely_expired: now.saturating_sub(last_activity_at_ms) > cache_ttl_ms,
        })
    }))
}

pub fn load_delegation_record(
    conn: &Connection,
    delegation_id: &str,
) -> Result<DelegationRecord, HostError> {
    let row = conn
        .query_row(
            "SELECT delegation_id, session_id, parent_conversation_id, COALESCE(parent_attempt_id, ''),
                    child_conversation_id, child_request_id, batch_id, wake_parent, status,
                    result_summary, created_at_ms, COALESCE(settled_at_ms, 0)
             FROM delegations
             WHERE delegation_id = ?1",
            params![delegation_id],
            |row| {
                let status_str: String = row.get(8)?;
                Ok(DelegationRecord {
                    delegation_id: row.get(0)?,
                    session_id: row.get(1)?,
                    parent_conversation_id: row.get(2)?,
                    parent_attempt_id: row.get(3)?,
                    child_conversation_id: row.get(4)?,
                    child_request_id: row.get(5)?,
                    batch_id: row.get(6)?,
                    wake_parent: row.get::<_, i64>(7)? != 0,
                    status: delegation_status_from_db(&status_str) as i32,
                    result_summary: row.get(9)?,
                    created_at_ms: row.get(10)?,
                    settled_at_ms: row.get(11)?,
                })
            },
        )
        .optional()?;
    row.ok_or_else(|| HostError::NotFound(format!("delegation '{delegation_id}' was not found")))
}

fn load_general_conversation_snapshot(
    conn: &Connection,
    conversation_id: &str,
    limit: i32,
    before_item_seq: i64,
) -> Result<ConversationSnapshot, HostError> {
    load_workspace_conversation_snapshot(conn, "", conversation_id, limit, before_item_seq)
}

fn row_to_timeline_item(row: &rusqlite::Row<'_>) -> rusqlite::Result<TimelineItem> {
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
}

const WORK_REQUEST_SELECT: &str = "
    SELECT wr.request_id, wr.command_id, wr.conversation_id, wr.source_kind,
           wr.provider_instance_id, wr.model, wr.effort, wr.options_json,
           wr.target_repos_json, wr.anchors_json, wr.prompt, wr.wake_depth,
           wr.status, wr.created_at_ms, wr.updated_at_ms, COALESCE(wr.owner_attempt_id, ''),
           (wr.status = 'cancelled' AND (
               wr.cancelled_while_queued != 0
               OR (wr.owner_attempt_id IS NULL
                   AND NOT EXISTS(SELECT 1 FROM attempts a WHERE a.request_id = wr.request_id))
           )) AS cancelled_while_queued,
           (
               (
                   wr.status IN ('failed', 'interrupted')
                   OR (wr.status = 'cancelled' AND (
                       wr.source_kind <> 'user'
                       OR ((wr.owner_attempt_id IS NOT NULL
                            OR EXISTS(SELECT 1 FROM attempts a WHERE a.request_id = wr.request_id))
                           AND EXISTS(SELECT 1 FROM timeline_items t
                                      WHERE t.conversation_id = wr.conversation_id
                                        AND t.role = 'user'
                                        AND json_valid(t.metadata_json)
                                        AND CAST(json_extract(t.metadata_json, '$.request_id') AS TEXT) = wr.request_id))
                   ))
                   OR (wr.status = 'completed' AND EXISTS(
                       SELECT 1 FROM delegations d
                       WHERE d.child_request_id = wr.request_id AND d.status = 'blocked'
                   ))
               )
               AND (c.session_id IS NULL
                    OR EXISTS(SELECT 1 FROM sessions s
                              WHERE s.session_id = c.session_id AND s.cleanup_phase = 'active'))
               AND NOT EXISTS(SELECT 1 FROM attempts a
                              WHERE a.request_id = wr.request_id
                                AND a.status IN ('dispatching', 'running', 'background_running', 'waiting_for_input', 'cancelling', 'uncertain'))
           ) AS retryable
    FROM work_requests wr
    JOIN conversations c ON c.conversation_id = wr.conversation_id";

fn map_work_request_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<WorkRequestRecord> {
    let source_str: String = row.get(3)?;
    let target_repos_json: String = row.get(8)?;
    let status_str: String = row.get(12)?;
    Ok(WorkRequestRecord {
        owner_attempt_id: row.get(15)?,
        request_id: row.get(0)?,
        command_id: row.get(1)?,
        conversation_id: row.get(2)?,
        source_kind: work_request_source_from_db(&source_str) as i32,
        provider_instance_id: row.get(4)?,
        model: row.get(5)?,
        effort: row.get(6)?,
        options_json: row.get(7)?,
        target_repos: serde_json::from_str(&target_repos_json).unwrap_or_default(),
        anchors_json: row.get(9)?,
        prompt: row.get(10)?,
        wake_depth: row.get(11)?,
        status: work_request_status_from_db(&status_str) as i32,
        created_at_ms: row.get(13)?,
        updated_at_ms: row.get(14)?,
        cancelled_while_queued: row.get(16)?,
        retryable: row.get(17)?,
    })
}

pub fn load_work_request_record(
    conn: &Connection,
    request_id: &str,
) -> Result<WorkRequestRecord, HostError> {
    conn.query_row(
        &format!("{WORK_REQUEST_SELECT} WHERE wr.request_id = ?1"),
        params![request_id],
        map_work_request_record,
    )
    .optional()?
    .ok_or_else(|| HostError::NotFound(format!("work request '{request_id}' was not found")))
}

pub fn load_attempt_record(
    conn: &Connection,
    attempt_id: &str,
) -> Result<AttemptRecord, HostError> {
    conn.query_row(
        "SELECT attempt_id, request_id, attempt_no, status, cwd,
                locked_repos_json, COALESCE(process_pid, 0), COALESCE(process_start_ms, 0),
                native_conversation_id, native_turn_id, summary, error_message,
                created_at_ms, COALESCE(acknowledged_at_ms, 0), COALESCE(completed_at_ms, 0), usage_json
         FROM attempts
         WHERE attempt_id = ?1",
        params![attempt_id],
        map_workspace_attempt,
    )
    .optional()?
    .ok_or_else(|| HostError::NotFound(format!("attempt '{attempt_id}' was not found")))
}

fn map_workspace_attempt(row: &rusqlite::Row<'_>) -> rusqlite::Result<AttemptRecord> {
    let status_str: String = row.get(3)?;
    let locked_json: String = row.get(5)?;
    Ok(AttemptRecord {
        attempt_id: row.get(0)?,
        request_id: row.get(1)?,
        attempt_no: row.get(2)?,
        status: attempt_status_from_db(&status_str) as i32,
        cwd: row.get(4)?,
        locked_repos: serde_json::from_str(&locked_json).unwrap_or_default(),
        process_pid: row.get(6)?,
        process_start_ms: row.get(7)?,
        native_conversation_id: row
            .get::<_, Option<String>>(8)?
            .filter(|id| crate::orchestrator::trace::safe_native_ref(id))
            .unwrap_or_default(),
        native_turn_id: crate::orchestrator::trace::stored_id(&row.get::<_, String>(9)?),
        summary: row.get(10)?,
        error_message: row.get(11)?,
        created_at_ms: row.get(12)?,
        acknowledged_at_ms: row.get(13)?,
        completed_at_ms: row.get(14)?,
        usage_json: row.get(15)?,
    })
}

pub fn load_timeline_item_record(
    conn: &Connection,
    item_id: &str,
) -> Result<TimelineItem, HostError> {
    conn.query_row(
        "SELECT item_id, conversation_id, item_seq, role, kind, content,
                anchors_json, COALESCE(attempt_id, ''), metadata_json, created_at_ms
         FROM timeline_items
         WHERE item_id = ?1",
        params![item_id],
        row_to_timeline_item,
    )
    .optional()?
    .ok_or_else(|| HostError::NotFound(format!("timeline item '{item_id}' was not found")))
}

pub fn load_runtime_request_record(
    conn: &Connection,
    runtime_request_id: &str,
) -> Result<RuntimeRequestRecord, HostError> {
    conn.query_row(
        "SELECT runtime_request_id, attempt_id, conversation_id, native_request_id,
                kind, status, title, detail, options_json, decision, answer_json,
                created_at_ms, COALESCE(resolved_at_ms, 0)
         FROM runtime_requests
         WHERE runtime_request_id = ?1",
        params![runtime_request_id],
        |row| {
            let kind_str: String = row.get(4)?;
            let status_str: String = row.get(5)?;
            let options_json: String = row.get(8)?;
            Ok(RuntimeRequestRecord {
                runtime_request_id: row.get(0)?,
                attempt_id: row.get(1)?,
                conversation_id: row.get(2)?,
                native_request_id: crate::orchestrator::trace::stored_id(&row.get::<_, String>(3)?),
                kind: runtime_request_kind_from_db(&kind_str) as i32,
                status: runtime_request_status_from_db(&status_str) as i32,
                title: row.get(6)?,
                detail: row.get(7)?,
                options: serde_json::from_str(&options_json).unwrap_or_default(),
                decision: row.get(9)?,
                answer_json: row.get(10)?,
                created_at_ms: row.get(11)?,
                resolved_at_ms: row.get(12)?,
            })
        },
    )
    .optional()?
    .ok_or_else(|| {
        HostError::NotFound(format!(
            "runtime_request '{runtime_request_id}' was not found"
        ))
    })
}

fn non_empty(value: &str) -> Option<&str> {
    if value.is_empty() { None } else { Some(value) }
}

fn conversation_kind_from_i32(raw: i32) -> Option<ConversationKind> {
    match ConversationKind::try_from(raw) {
        Ok(ConversationKind::Unspecified) | Err(_) => None,
        Ok(other) => Some(other),
    }
}

fn workspace_conversation_kind_to_db(kind: ConversationKind) -> Result<&'static str, HostError> {
    match kind {
        ConversationKind::SessionMain => Ok("session_main"),
        ConversationKind::SessionChild => Ok("session_child"),
        ConversationKind::SessionReview => Ok("session_review"),
        ConversationKind::PrReview => Ok("pr_review"),
        ConversationKind::General | ConversationKind::Unspecified => Err(
            HostError::InvalidArgument("invalid workspace conversation kind".to_owned()),
        ),
    }
}

pub fn conversation_kind_from_db(kind: &str) -> ConversationKind {
    match kind {
        "session_main" => ConversationKind::SessionMain,
        "session_child" => ConversationKind::SessionChild,
        "session_review" => ConversationKind::SessionReview,
        "pr_review" => ConversationKind::PrReview,
        "general" => ConversationKind::General,
        _ => ConversationKind::Unspecified,
    }
}

fn work_request_source_from_db(source: &str) -> WorkRequestSource {
    match source {
        "user" => WorkRequestSource::User,
        "parent_delegation" => WorkRequestSource::ParentDelegation,
        "provider_proactive" => WorkRequestSource::ProviderProactive,
        "child_completion_wake" => WorkRequestSource::ChildCompletionWake,
        _ => WorkRequestSource::Unspecified,
    }
}

fn work_request_status_from_db(status: &str) -> WorkRequestStatus {
    match status {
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

pub fn attempt_status_from_db(status: &str) -> AttemptStatus {
    match status {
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

fn runtime_request_kind_from_db(kind: &str) -> RuntimeRequestKind {
    match kind {
        "permission" => RuntimeRequestKind::Permission,
        "question" => RuntimeRequestKind::Question,
        _ => RuntimeRequestKind::Unspecified,
    }
}

fn runtime_request_status_from_db(status: &str) -> RuntimeRequestStatus {
    match status {
        "pending" => RuntimeRequestStatus::Pending,
        "answered" => RuntimeRequestStatus::Answered,
        "expired" => RuntimeRequestStatus::Expired,
        "cancelled" => RuntimeRequestStatus::Cancelled,
        _ => RuntimeRequestStatus::Unspecified,
    }
}

fn delegation_status_from_db(status: &str) -> DelegationStatus {
    match status {
        "active" => DelegationStatus::Active,
        "completed" => DelegationStatus::Completed,
        "blocked" => DelegationStatus::Blocked,
        "failed" => DelegationStatus::Failed,
        "cancelled" => DelegationStatus::Cancelled,
        _ => DelegationStatus::Unspecified,
    }
}

pub(crate) fn load_background_tasks(
    conn: &Connection,
    id: &str,
) -> rusqlite::Result<Vec<devcroft_protocol::v1::BackgroundTaskRecord>> {
    conn.prepare("SELECT task_id,kind,title,detail,started_at_ms FROM background_tasks WHERE conversation_id=?1 ORDER BY started_at_ms,task_id")?.query_map([id],|r|Ok(devcroft_protocol::v1::BackgroundTaskRecord{
        task_id:r.get(0)?,kind:r.get(1)?,title:r.get(2)?,status:"running".into(),detail:r.get(3)?,started_at_ms:r.get(4)?
    }))?.collect()
}

#[cfg(test)]
mod cold_wake_tests {
    use super::*;

    #[test]
    fn tracks_latest_context_for_live_native_session_and_provider_ttl() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("
            CREATE TABLE native_sessions(conversation_id, provider_instance_id, native_ref, cwd, updated_at_ms, observed_cache_ttl_ms);
            CREATE TABLE provider_instances(provider_instance_id, provider, config_json);
            INSERT INTO provider_instances VALUES ('pi', 'claude', '{}');
            INSERT INTO native_sessions VALUES ('thread', 'pi', 'current', '/repo', 1000, NULL);
        ").unwrap();
        let summary = ConversationSummary {
            conversation_id: "thread".into(),
            provider_instance_id: "pi".into(),
            ..Default::default()
        };
        let attempt = |id: &str, used| AttemptRecord {
            native_conversation_id: id.into(),
            cwd: "/repo".into(),
            usage_json: Some(
                json!({"context":{"usedTokens":used,"capacityTokens":200000}}).to_string(),
            ),
            ..Default::default()
        };
        let attempts = [
            attempt("current", 4000),
            attempt("current", 142000),
            attempt("old", 190000),
        ];
        let wake = |idle: i64| cold_wake(&conn, &summary, &attempts, 1000 + idle).unwrap();
        assert!(!wake(300000).unwrap().cache_likely_expired);
        let cold = wake(300001).unwrap();
        assert!(cold.cache_likely_expired);
        assert_eq!(cold.last_activity_at_ms, 1000);
        assert_eq!(cold.last_context_used_tokens, 142000);
        assert_eq!(cold.last_context_capacity_tokens, 200000);
        conn.execute(
            "UPDATE native_sessions SET observed_cache_ttl_ms=3600000",
            [],
        )
        .unwrap();
        assert_eq!(wake(300001).unwrap().cache_ttl_ms, 3_600_000);
        assert!(!wake(300001).unwrap().cache_likely_expired);
        let configure = |minutes| {
            conn.execute(
                "UPDATE provider_instances SET config_json=json_object('cache_ttl_minutes', ?1)",
                [minutes],
            )
            .unwrap();
        };
        configure(12);
        assert_eq!(wake(0).unwrap().cache_ttl_ms, 720_000);
        assert!(wake(720001).unwrap().cache_likely_expired);
        configure(0);
        assert!(wake(9999999).is_none());
        configure(-1);
        assert_eq!(wake(0).unwrap().cache_ttl_ms, 3_600_000);
        conn.execute("UPDATE native_sessions SET observed_cache_ttl_ms=NULL", [])
            .unwrap();
        conn.execute(
            "UPDATE provider_instances SET provider='codex', config_json='{}'",
            [],
        )
        .unwrap();
        assert!(!wake(3600000).unwrap().cache_likely_expired);
        assert!(wake(3600001).unwrap().cache_likely_expired);
        assert!(cold_wake(&conn, &summary, &[], 9999999).unwrap().is_none());
        conn.execute("DELETE FROM native_sessions", []).unwrap();
        assert!(wake(9999999).is_none());
    }
}

#[test]
fn retry_membership_seeks_both_conversation_and_request() {
    let root = tempfile::tempdir().unwrap();
    let db = crate::db::HostDb::open(root.path()).unwrap();
    db.with_conn(|conn| {
        let mut stmt = conn.prepare(&format!(
            "EXPLAIN QUERY PLAN {WORK_REQUEST_SELECT} WHERE wr.conversation_id = ?1 ORDER BY wr.created_at_ms ASC, wr.rowid ASC"
        ))?;
        let plan = stmt.query_map(["conv"], |row| row.get::<_, String>(3))?
            .collect::<Result<Vec<_>, _>>()?;
        assert!(plan.iter().any(|line| line.contains("idx_user_timeline_request") &&
            line.contains("conversation_id=? AND <expr>=?")), "{plan:#?}");
        Ok(())
    }).unwrap();
}
