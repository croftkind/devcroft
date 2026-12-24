use std::sync::Arc;

use devcroft_next_agent_runtime::usage::ContextUsage;
use devcroft_next_protocol::v1::{
    AnswerRequestRequest, AnswerRequestResponse, ArtifactPublication, AttemptRecord, AttemptStatus,
    CancelAttemptRequest, CancelAttemptResponse, CancelQueuedWorkRequest, CancelQueuedWorkResponse,
    ConversationKind, ConversationSnapshot, ConversationSummary, CreateConversationRequest,
    DelegateChildRequest, DelegateChildResponse, DelegationRecord, DelegationStatus,
    DeleteGeneralChatRequest, DeleteGeneralChatResponse, EnqueueWorkRequest, EnqueueWorkResponse,
    EventEnvelope, GetConversationRequest, ListConversationsRequest, ListConversationsResponse,
    RenameConversationRequest, ResolveUncertainAttemptRequest, ResolveUncertainAttemptResponse,
    RetryAttemptRequest, RetryAttemptResponse, RuntimeRequestKind, RuntimeRequestRecord,
    RuntimeRequestStatus, StartReviewRequest, StartReviewResponse, SubscribeEventsRequest,
    TimelineItem, WorkRequestRecord, WorkRequestSource, WorkRequestStatus,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc};
use tokio_stream::wrappers::ReceiverStream;
use tonic::Status;
use uuid::Uuid;

use crate::{
    db::{
        EventBus, HostDb, WorkspaceDb, WorkspaceRegistry, append_stream_event, insert_receipt,
        lookup_receipt, scope_matches,
    },
    error::{HostError, hash_payload, now_ms, require_text},
    general_chats::{
        load_general_attempts_for_conversation, load_general_work_requests_for_conversation,
        load_pending_general_runtime_requests,
    },
    orchestrator::{AttemptRecoverySummary, Orchestrator},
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

pub(crate) fn append_system_timeline_item_in_tx(
    tx: &rusqlite::Transaction<'_>,
    conversation_id: &str,
    kind: &str,
    content: &str,
    attempt_id: Option<&str>,
    metadata: &Value,
    now: i64,
) -> Result<EventEnvelope, HostError> {
    let next_seq: i64 = tx.query_row(
        "SELECT COALESCE(MAX(item_seq), 0) + 1
         FROM timeline_items WHERE conversation_id = ?1",
        params![conversation_id],
        |r| r.get(0),
    )?;
    let item_id = format!("item-{}", Uuid::new_v4());
    tx.execute(
        "INSERT INTO timeline_items (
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
        "UPDATE conversations
         SET revision = revision + 1, updated_at_ms = ?1
         WHERE conversation_id = ?2",
        params![now, conversation_id],
    )?;
    append_stream_event(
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
    )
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

    pub fn recover_attempts_on_startup(&self) -> Result<AttemptRecoverySummary, HostError> {
        self.orchestrator.recover_attempts_on_startup()
    }

    pub async fn schedule_queued_work_after_startup(&self) -> usize {
        self.orchestrator.schedule_queued_work_after_startup().await
    }

    pub fn terminate_in_memory_handles(&self) {
        self.orchestrator.terminate_in_memory_handles();
    }

    pub async fn enqueue_work(
        &self,
        req: EnqueueWorkRequest,
    ) -> Result<EnqueueWorkResponse, HostError> {
        self.orchestrator.enqueue_work(req).await
    }

    pub async fn cancel_attempt(
        &self,
        req: CancelAttemptRequest,
    ) -> Result<CancelAttemptResponse, HostError> {
        self.orchestrator.cancel_attempt(req).await
    }

    pub async fn cancel_queued_work(
        &self,
        req: CancelQueuedWorkRequest,
    ) -> Result<CancelQueuedWorkResponse, HostError> {
        self.orchestrator.cancel_queued_work(req).await
    }

    pub async fn retry_attempt(
        &self,
        req: RetryAttemptRequest,
    ) -> Result<RetryAttemptResponse, HostError> {
        self.orchestrator.retry_attempt(req).await
    }

    pub async fn resolve_uncertain_attempt(
        &self,
        req: ResolveUncertainAttemptRequest,
    ) -> Result<ResolveUncertainAttemptResponse, HostError> {
        self.orchestrator.resolve_uncertain_attempt(req).await
    }

    pub async fn answer_request(
        &self,
        req: AnswerRequestRequest,
    ) -> Result<AnswerRequestResponse, HostError> {
        self.orchestrator.answer_request(req).await
    }

    pub async fn delegate_child(
        &self,
        req: DelegateChildRequest,
    ) -> Result<DelegateChildResponse, HostError> {
        self.orchestrator.delegate_child(req).await
    }

    pub async fn start_review(
        &self,
        req: StartReviewRequest,
    ) -> Result<StartReviewResponse, HostError> {
        self.orchestrator.start_review(req).await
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
        let command_id = require_text(&req.command_id, "command_id is required")?;
        let conv_id = require_text(&req.conversation_id, "conversation_id is required")?;
        let requested_profile_id = req.profile_id.trim();
        // The host DB transaction below also serializes the active check and deletion.
        let _cleanup = self.workspaces.admission.write().unwrap();
        let command_kind = "delete_general_chat";
        let payload_hash = hash_payload(&json!({
            "profile_id": requested_profile_id,
            "conversation_id": conv_id,
        }));

        let (response, _) = self.host_db.with_tx_post_commit(
            |tx| {
                if lookup_receipt(tx, command_id, command_kind, &payload_hash)?.is_some() {
                    return Ok((DeleteGeneralChatResponse { deleted: true }, Vec::new()));
                }
                let profile_id: Option<String> = tx
                    .query_row(
                        "SELECT profile_id FROM general_conversations WHERE conversation_id = ?1",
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
                        SELECT 1 FROM general_attempts a
                        JOIN general_work_requests w ON w.request_id = a.request_id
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
                let now = now_ms();
                let resolved_inbox = tx.execute(
                    "UPDATE inbox_items
                     SET resolved_at_ms = ?1, updated_at_ms = ?1
                     WHERE workspace_id = '' AND conversation_id = ?2 AND resolved_at_ms IS NULL",
                    params![now, conv_id],
                )?;
                tx.execute(
                    "DELETE FROM general_conversations WHERE conversation_id = ?1",
                    params![conv_id],
                )?;
                tx.execute(
                    "DELETE FROM stream_events WHERE scope = ?1",
                    params![format!("conversation:{conv_id}")],
                )?;
                insert_receipt(tx, command_id, command_kind, &payload_hash, "{}")?;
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
                Ok((DeleteGeneralChatResponse { deleted: true }, events))
            },
            |(_, events)| {
                for evt in events {
                    self.events.publish_host(evt.clone());
                }
                Ok(())
            },
        )?;
        Ok(response)
    }

    pub fn rename_conversation(
        &self,
        req: RenameConversationRequest,
    ) -> Result<ConversationSummary, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?;
        let conv_id = require_text(&req.conversation_id, "conversation_id is required")?;
        let title = require_text(&req.title, "title is required")?;
        let ws_id = req.workspace_id.trim();
        let requested_profile_id = req.profile_id.trim();
        let command_kind = "rename_conversation";
        let payload_hash = hash_payload(&json!({
            "workspace_id": ws_id,
            "profile_id": requested_profile_id,
            "conversation_id": conv_id,
            "title": title,
        }));

        if ws_id.is_empty() {
            let (summary, _) = self.host_db.with_tx_post_commit(
                |tx| {
                    if lookup_receipt(tx, command_id, command_kind, &payload_hash)?.is_some() {
                        let snap = load_general_conversation_snapshot(tx, conv_id, 1, 0)?;
                        return Ok((snap.summary.expect("summary"), None));
                    }
                    let profile_id: Option<String> = tx
                        .query_row(
                            "SELECT profile_id FROM general_conversations WHERE conversation_id = ?1",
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
                        "UPDATE general_conversations
                         SET title = ?1, revision = revision + 1, updated_at_ms = ?2
                         WHERE conversation_id = ?3",
                        params![title, now, conv_id],
                    )?;
                    insert_receipt(tx, command_id, command_kind, &payload_hash, "{}")?;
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
                if lookup_receipt(tx, command_id, command_kind, &payload_hash)?.is_some() {
                    let snap = load_workspace_conversation_snapshot(tx, ws_id, conv_id, 1, 0)?;
                    return Ok((snap.summary.expect("summary"), None));
                }
                let updated = tx.execute(
                    "UPDATE conversations
                     SET title = ?1, revision = revision + 1, updated_at_ms = ?2
                     WHERE conversation_id = ?3",
                    params![title, now_ms(), conv_id],
                )?;
                if updated == 0 {
                    return Err(HostError::NotFound(format!(
                        "conversation '{conv_id}' was not found"
                    )));
                }
                insert_receipt(tx, command_id, command_kind, &payload_hash, "{}")?;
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
        let command_id = require_text(&req.command_id, "command_id is required")?;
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
            let payload_hash = hash_payload(&json!({
                "kind": "general",
                "profile_id": profile_id,
                "title": req.title.trim(),
                "provider_instance_id": req.provider_instance_id.trim(),
            }));
            let (conv_id, _) = self.host_db.with_tx_post_commit(
                |tx| {
                    if let Some(receipt) = lookup_receipt(
                        tx,
                        command_id,
                        "create_general_conversation",
                        &payload_hash,
                    )? {
                        let parsed: serde_json::Value = serde_json::from_str(&receipt)?;
                        if let Some(id) = parsed.get("conversation_id").and_then(|v| v.as_str()) {
                            return Ok((id.to_owned(), None));
                        }
                    }
                    let conv_id = format!("conv-{}", Uuid::new_v4());
                    let now = now_ms();
                    tx.execute(
                        "INSERT INTO general_conversations (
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
                    insert_receipt(
                        tx,
                        command_id,
                        "create_general_conversation",
                        &payload_hash,
                        &json!({ "conversation_id": conv_id }).to_string(),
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

        let payload_hash = hash_payload(&json!({
            "workspace_id": ws_id,
            "kind": kind_db,
            "session_id": session_id,
            "parent_conversation_id": parent_id,
            "pull_request_id": pr_id,
            "title": req.title.trim(),
            "provider_instance_id": req.provider_instance_id.trim(),
        }));

        let (conv_id, _) = ws_db.with_tx_post_commit(
            |tx| {
                if let Some(receipt) =
                    lookup_receipt(tx, command_id, "create_conversation", &payload_hash)?
                {
                    let parsed: serde_json::Value = serde_json::from_str(&receipt)?;
                    if let Some(id) = parsed.get("conversation_id").and_then(|v| v.as_str()) {
                        return Ok((id.to_owned(), None));
                    }
                }
                let conv_id = format!("conv-{}", Uuid::new_v4());
                let now = now_ms();
                tx.execute(
                    "INSERT INTO conversations (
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
                insert_receipt(
                    tx,
                    command_id,
                    "create_conversation",
                    &payload_hash,
                    &json!({ "conversation_id": conv_id }).to_string(),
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
        let scope = req.scope;
        let after_seq = req.after_seq;
        let (mut live_rx, resnapshot_required, replay) = if req.workspace_id.trim().is_empty() {
            let live_rx = self.events.subscribe_host();
            let (resnapshot, replay) = self.host_db.replay_events(&scope, after_seq)?;
            (live_rx, resnapshot, replay)
        } else {
            let ws_id = req.workspace_id.trim();
            let ws_db = self.workspaces.open(ws_id)?;
            let live_rx = self.events.subscribe_workspace(ws_id);
            let (resnapshot, replay) = ws_db.replay_events(&scope, after_seq)?;
            (live_rx, resnapshot, replay)
        };

        let (tx, rx) = mpsc::channel(256);
        tokio::spawn(async move {
            if resnapshot_required {
                let _ = tx
                    .send(Ok(EventEnvelope {
                        seq: 0,
                        scope: scope.clone(),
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
                tokio::select! {
                    biased;
                    _ = tx.closed() => break,
                    recv = live_rx.recv() => match recv {
                        Ok(evt) => {
                            if !scope_matches(&scope, &evt.scope) {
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
                                    scope: scope.clone(),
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
            }
        });

        Ok(ReceiverStream::new(rx))
    }
}

pub fn load_workspace_conversation_summaries(
    conn: &Connection,
    workspace_id: &str,
    session_id: Option<&str>,
    kind: Option<&str>,
) -> Result<Vec<ConversationSummary>, HostError> {
    let mut stmt = conn.prepare(
        "SELECT c.conversation_id, c.kind, COALESCE(c.session_id, ''),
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
                 WHERE d.child_conversation_id = c.conversation_id AND d.status = 'blocked') AS is_blocked
         FROM conversations c
         WHERE (?1 IS NULL OR c.session_id = ?1)
           AND (?2 IS NULL OR c.kind = ?2)
         ORDER BY c.created_at_ms ASC",
    )?;
    let mut rows = stmt.query(params![session_id, kind])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let kind_str: String = row.get(1)?;
        let attempt_status_str: Option<String> = row.get(11)?;
        out.push(ConversationSummary {
            active_background_task_count: conn.query_row(
                "SELECT COUNT(*) FROM background_tasks WHERE conversation_id=?1",
                [row.get::<_, String>(0)?],
                |r| r.get(0),
            )?,
            conversation_id: row.get(0)?,
            workspace_id: workspace_id.to_owned(),
            profile_id: String::new(),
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
        });
    }
    Ok(out)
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
    let mut stmt = conn.prepare(
        "SELECT c.conversation_id, c.profile_id, c.title, c.provider_instance_id,
                c.revision, c.created_at_ms, c.updated_at_ms,
                (SELECT a.status
                 FROM general_attempts a
                 JOIN general_work_requests wr ON wr.request_id = a.request_id
                 WHERE wr.conversation_id = c.conversation_id
                 ORDER BY a.created_at_ms DESC LIMIT 1),
                (SELECT COUNT(*) FROM general_work_requests wr
                 WHERE wr.conversation_id = c.conversation_id AND wr.status = 'queued'),
                (SELECT COUNT(*) FROM general_runtime_requests rr
                 WHERE rr.conversation_id = c.conversation_id AND rr.status = 'pending')
         FROM general_conversations c
         WHERE c.profile_id = ?1
         ORDER BY c.updated_at_ms DESC",
    )?;
    let mut rows = stmt.query(params![profile_id])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        let attempt_status_str: Option<String> = row.get(7)?;
        out.push(ConversationSummary {
            active_background_task_count: conn.query_row(
                "SELECT COUNT(*) FROM background_tasks WHERE conversation_id=?1",
                [row.get::<_, String>(0)?],
                |r| r.get(0),
            )?,
            conversation_id: row.get(0)?,
            workspace_id: String::new(),
            profile_id: row.get(1)?,
            session_id: String::new(),
            parent_conversation_id: String::new(),
            pull_request_id: String::new(),
            kind: ConversationKind::General as i32,
            title: row.get(2)?,
            provider_instance_id: row.get(3)?,
            pinned_refs_json: "{}".to_owned(),
            active_attempt_status: attempt_status_str
                .as_deref()
                .map(attempt_status_from_db)
                .unwrap_or(AttemptStatus::Unspecified) as i32,
            queued_count: row.get(8)?,
            pending_request_count: row.get(9)?,
            blocked: false,
            revision: row.get(4)?,
            created_at_ms: row.get(5)?,
            updated_at_ms: row.get(6)?,
        });
    }
    Ok(out)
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
            "SELECT c.conversation_id, c.kind, COALESCE(c.session_id, ''),
                    COALESCE(c.parent_conversation_id, ''), COALESCE(c.pull_request_id, ''),
                    c.title, c.provider_instance_id, c.pinned_refs_json,
                    c.revision, c.created_at_ms, c.updated_at_ms,
                    (SELECT a.status
                     FROM attempts a
                     JOIN work_requests wr ON wr.request_id = a.request_id
                     WHERE wr.conversation_id = c.conversation_id
                     ORDER BY a.created_at_ms DESC, a.rowid DESC LIMIT 1),
                    (SELECT COUNT(*) FROM work_requests wr
                     WHERE wr.conversation_id = c.conversation_id AND wr.status = 'queued'),
                    (SELECT COUNT(*) FROM runtime_requests rr
                     WHERE rr.conversation_id = c.conversation_id AND rr.status = 'pending'),
                    EXISTS(SELECT 1 FROM delegations d
                     WHERE d.child_conversation_id = c.conversation_id AND d.status = 'blocked')
             FROM conversations c
             WHERE c.conversation_id = ?1",
            params![conversation_id],
            |row| {
                let kind_str: String = row.get(1)?;
                let attempt_status_str: Option<String> = row.get(11)?;
                Ok(ConversationSummary {
                    active_background_task_count: conn.query_row(
                        "SELECT COUNT(*) FROM background_tasks WHERE conversation_id=?1",
                        [row.get::<_, String>(0)?],
                        |r| r.get(0),
                    )?,
                    conversation_id: row.get(0)?,
                    workspace_id: workspace_id.to_owned(),
                    profile_id: String::new(),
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
                        .unwrap_or(AttemptStatus::Unspecified)
                        as i32,
                    queued_count: row.get(12)?,
                    pending_request_count: row.get(13)?,
                    blocked: row.get::<_, i64>(14)? != 0,
                    revision: row.get(8)?,
                    created_at_ms: row.get(9)?,
                    updated_at_ms: row.get(10)?,
                })
            },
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
                CASE WHEN receipt.command_id IS NULL THEN i.metadata_json ELSE
                    json_set(i.metadata_json, '$.session_id', json_extract(receipt.response_json, '$.session_id'))
                END, i.created_at_ms
         FROM timeline_items i
         LEFT JOIN command_receipts receipt
             ON i.kind = 'session_draft'
             AND receipt.command_id = 'accept-session-draft:' || json_extract(i.metadata_json, '$.draft_id')
             AND receipt.command_kind = 'create_session'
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
        "SELECT a.artifact_id, r.rev, a.title, a.mime_type, r.summary, r.created_at_ms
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

    let mut wr_stmt = conn.prepare(
        "SELECT request_id, command_id, conversation_id, source_kind, provider_instance_id,
                model, effort, options_json, target_repos_json, anchors_json, prompt,
                wake_depth, status, created_at_ms, updated_at_ms, COALESCE(owner_attempt_id,'')
         FROM work_requests
         WHERE conversation_id = ?1
         ORDER BY created_at_ms ASC, rowid ASC",
    )?;
    let mut work_requests = Vec::new();
    let mut rows = wr_stmt.query(params![conversation_id])?;
    while let Some(row) = rows.next()? {
        let source_str: String = row.get(3)?;
        let target_repos_json: String = row.get(8)?;
        let status_str: String = row.get(12)?;
        work_requests.push(WorkRequestRecord {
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
        });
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
            native_request_id: row.get(3)?,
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

    Ok(ConversationSnapshot {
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
    let summary = conn
        .query_row(
            "SELECT c.conversation_id, c.profile_id, c.title, c.provider_instance_id,
                    c.revision, c.created_at_ms, c.updated_at_ms,
                    (SELECT a.status
                     FROM general_attempts a
                     JOIN general_work_requests wr ON wr.request_id = a.request_id
                     WHERE wr.conversation_id = c.conversation_id
                     ORDER BY a.created_at_ms DESC LIMIT 1),
                    (SELECT COUNT(*) FROM general_work_requests wr
                     WHERE wr.conversation_id = c.conversation_id AND wr.status = 'queued'),
                    (SELECT COUNT(*) FROM general_runtime_requests rr
                     WHERE rr.conversation_id = c.conversation_id AND rr.status = 'pending')
             FROM general_conversations c
             WHERE c.conversation_id = ?1",
            params![conversation_id],
            |row| {
                let attempt_status_str: Option<String> = row.get(7)?;
                Ok(ConversationSummary {
                    active_background_task_count: conn.query_row(
                        "SELECT COUNT(*) FROM background_tasks WHERE conversation_id=?1",
                        [row.get::<_, String>(0)?],
                        |r| r.get(0),
                    )?,
                    conversation_id: row.get(0)?,
                    workspace_id: String::new(),
                    profile_id: row.get(1)?,
                    session_id: String::new(),
                    parent_conversation_id: String::new(),
                    pull_request_id: String::new(),
                    kind: ConversationKind::General as i32,
                    title: row.get(2)?,
                    provider_instance_id: row.get(3)?,
                    pinned_refs_json: "{}".to_owned(),
                    active_attempt_status: attempt_status_str
                        .as_deref()
                        .map(attempt_status_from_db)
                        .unwrap_or(AttemptStatus::Unspecified)
                        as i32,
                    queued_count: row.get(8)?,
                    pending_request_count: row.get(9)?,
                    blocked: false,
                    revision: row.get(4)?,
                    created_at_ms: row.get(5)?,
                    updated_at_ms: row.get(6)?,
                })
            },
        )
        .optional()?
        .ok_or_else(|| {
            HostError::NotFound(format!(
                "general conversation '{conversation_id}' was not found"
            ))
        })?;

    let high_water_seq: i64 =
        conn.query_row("SELECT COALESCE(MAX(seq), 0) FROM stream_events", [], |r| {
            r.get(0)
        })?;

    let mut items_stmt = if before_item_seq > 0 {
        conn.prepare(
            "SELECT item_id, conversation_id, item_seq, role, kind, content,
                    anchors_json, COALESCE(attempt_id, ''), metadata_json, created_at_ms
             FROM general_timeline_items
             WHERE conversation_id = ?1 AND item_seq < ?2
             ORDER BY item_seq DESC LIMIT ?3",
        )?
    } else {
        conn.prepare(
            "SELECT item_id, conversation_id, item_seq, role, kind, content,
                    anchors_json, COALESCE(attempt_id, ''), metadata_json, created_at_ms
             FROM general_timeline_items
             WHERE conversation_id = ?1
             ORDER BY item_seq DESC LIMIT ?2",
        )?
    };
    let mut items = Vec::new();
    if before_item_seq > 0 {
        let mut rows = items_stmt.query(params![conversation_id, before_item_seq, limit])?;
        while let Some(row) = rows.next()? {
            items.push(row_to_timeline_item(row)?);
        }
    } else {
        let mut rows = items_stmt.query(params![conversation_id, limit])?;
        while let Some(row) = rows.next()? {
            items.push(row_to_timeline_item(row)?);
        }
    }
    items.reverse();

    let work_requests = load_general_work_requests_for_conversation(conn, conversation_id)?;
    let attempts = load_general_attempts_for_conversation(conn, conversation_id)?;
    let pending_requests = load_pending_general_runtime_requests(conn, conversation_id)?;

    Ok(ConversationSnapshot {
        background_tasks: load_background_tasks(conn, conversation_id)?,
        summary: Some(summary),
        high_water_seq,
        items,
        work_requests,
        attempts,
        pending_requests,
        pending_child_request_ids: Vec::new(),
        delegations: Vec::new(),
        artifact_publications: Vec::new(),
        live_trace_json: String::new(),
    })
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

pub fn load_work_request_record(
    conn: &Connection,
    request_id: &str,
) -> Result<WorkRequestRecord, HostError> {
    conn.query_row(
        "SELECT request_id, command_id, conversation_id, source_kind, provider_instance_id,
                model, effort, options_json, target_repos_json, anchors_json, prompt,
                wake_depth, status, created_at_ms, updated_at_ms, COALESCE(owner_attempt_id,'')
         FROM work_requests
         WHERE request_id = ?1",
        params![request_id],
        |row| {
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
            })
        },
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
        native_conversation_id: row.get(8)?,
        native_turn_id: row.get(9)?,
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
                native_request_id: row.get(3)?,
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

#[allow(dead_code)]
fn _assert_workspace_db_type(_db: &WorkspaceDb) {}

pub(crate) fn load_background_tasks(
    conn: &Connection,
    id: &str,
) -> rusqlite::Result<Vec<devcroft_next_protocol::v1::BackgroundTaskRecord>> {
    conn.prepare("SELECT task_id,kind,title,detail,started_at_ms FROM background_tasks WHERE conversation_id=?1 ORDER BY started_at_ms,task_id")?.query_map([id],|r|Ok(devcroft_next_protocol::v1::BackgroundTaskRecord{
        task_id:r.get(0)?,kind:r.get(1)?,title:r.get(2)?,status:"running".into(),detail:r.get(3)?,started_at_ms:r.get(4)?
    }))?.collect()
}
