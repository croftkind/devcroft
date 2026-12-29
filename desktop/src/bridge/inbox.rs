use crate::bridge::{EventEnvelopeDto, EventSubscription, call_host, call_host_retryable};
use devcroft_protocol::v1::{
    AgentSession, InboxItem, InboxPageCursor, ListAgentSessionsRequest, ListInboxRequest,
    MarkInboxReadRequest, SubscribeInboxRequest,
};
use nsh_core::prelude::*;

#[derive(JsObject)]
pub struct InboxItemDto {
    pub inbox_item_id: String,
    pub workspace_id: String,
    pub session_id: String,
    pub conversation_id: String,
    pub source_kind: String,
    pub source_id: String,
    pub severity: String,
    pub title: String,
    pub body: String,
    pub read_at_ms: i64,
    pub resolved_at_ms: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl From<InboxItem> for InboxItemDto {
    fn from(item: InboxItem) -> Self {
        Self {
            inbox_item_id: item.inbox_item_id,
            workspace_id: item.workspace_id,
            session_id: item.session_id,
            conversation_id: item.conversation_id,
            source_kind: item.source_kind,
            source_id: item.source_id,
            severity: item.severity,
            title: item.title,
            body: item.body,
            read_at_ms: item.read_at_ms,
            resolved_at_ms: item.resolved_at_ms,
            created_at_ms: item.created_at_ms,
            updated_at_ms: item.updated_at_ms,
        }
    }
}

#[derive(Clone, JsObject)]
pub struct InboxCursorDto {
    pub created_at_ms: i64,
    pub inbox_item_id: String,
}

impl From<InboxPageCursor> for InboxCursorDto {
    fn from(cursor: InboxPageCursor) -> Self {
        Self {
            created_at_ms: cursor.created_at_ms,
            inbox_item_id: cursor.inbox_item_id,
        }
    }
}

#[derive(JsObject)]
pub struct InboxPageDto {
    pub latest_completions: Vec<InboxItemDto>,
    pub items: Vec<InboxItemDto>,
    pub unread_count: i64,
    pub high_water_seq: i64,
    pub next_page: Option<InboxCursorDto>,
}

#[derive(JsObject)]
pub struct AgentSessionDto {
    pub workspace_id: String,
    pub session_id: String,
    pub conversation_id: String,
    pub title: String,
    pub attempt_id: String,
    pub status: String,
    pub provider_instance_id: String,
    pub model: String,
    pub locked_repos: Vec<String>,
    pub created_at_ms: i64,
}

impl From<AgentSession> for AgentSessionDto {
    fn from(session: AgentSession) -> Self {
        Self {
            workspace_id: session.workspace_id,
            session_id: session.session_id,
            conversation_id: session.conversation_id,
            title: session.title,
            attempt_id: session.attempt_id,
            status: session.status,
            provider_instance_id: session.provider_instance_id,
            model: session.model,
            locked_repos: session.locked_repos,
            created_at_ms: session.created_at_ms,
        }
    }
}

#[derive(JsObject)]
pub struct AgentSessionsDto {
    pub sessions: Vec<AgentSessionDto>,
    pub attention: Vec<InboxItemDto>,
}

#[derive(JsObject)]
pub struct InboxListInput {
    pub global_notifications: bool,
    pub before: Option<InboxCursorDto>,
}

#[derive(JsObject)]
pub struct InboxMarkReadInput {
    pub inbox_item_id: String,
    pub read: bool,
}

#[derive(JsObject)]
pub struct InboxSubscribeInput {
    pub global_notifications: bool,
    pub after_seq: i64,
}

/// Global notifications and workspace-independent agent activity.
#[module]
pub struct InboxHost;

#[module]
impl InboxHost {
    /// Reads a page of Inbox history together with the unread count and replay cursor.
    pub async fn list(input: InboxListInput) -> Result<InboxPageDto, String> {
        let InboxListInput {
            global_notifications,
            before,
        } = input;
        let response = call_host_retryable(move |client| async move {
            client
                .inbox_service()
                .list_inbox_feed(ListInboxRequest {
                    include_resolved: false,
                    limit: 40,
                    global_notifications,
                    before: before.map(|cursor| InboxPageCursor {
                        created_at_ms: cursor.created_at_ms,
                        inbox_item_id: cursor.inbox_item_id,
                    }),
                    ..Default::default()
                })
                .await
        })
        .await?;
        Ok(InboxPageDto {
            latest_completions: response
                .latest_completions
                .into_iter()
                .map(Into::into)
                .collect(),
            items: response.items.into_iter().map(InboxItemDto::from).collect(),
            unread_count: response.unread_count,
            high_water_seq: response.high_water_seq,
            next_page: response.next_page.map(InboxCursorDto::from),
        })
    }

    /// Loads in-flight attempts and unresolved attention across all workspaces.
    pub async fn list_agent_sessions() -> Result<AgentSessionsDto, String> {
        let response = call_host_retryable(move |client| async move {
            client
                .inbox_service()
                .list_agent_sessions(ListAgentSessionsRequest {})
                .await
        })
        .await?;
        Ok(AgentSessionsDto {
            sessions: response
                .sessions
                .into_iter()
                .map(AgentSessionDto::from)
                .collect(),
            attention: response
                .attention
                .into_iter()
                .map(InboxItemDto::from)
                .collect(),
        })
    }

    /// Persists the read flag independently of the item's resolution state.
    pub async fn mark_read(input: InboxMarkReadInput) -> Result<InboxItemDto, String> {
        let InboxMarkReadInput {
            inbox_item_id,
            read,
        } = input;
        call_host(move |client| async move {
            client
                .inbox_service()
                .mark_inbox_read(MarkInboxReadRequest {
                    inbox_item_id,
                    read,
                })
                .await
        })
        .await
        .map(|r| r.into())
    }

    /// Replays changes after the snapshot cursor and continues streaming live updates.
    pub async fn subscribe(
        input: InboxSubscribeInput,
        on_event: Callback<EventEnvelopeDto>,
        on_error: Callback<String>,
    ) -> Result<EventSubscription, String> {
        let InboxSubscribeInput {
            global_notifications,
            after_seq,
        } = input;
        EventSubscription::subscribe(
            move |client| async move {
                client
                    .inbox_service()
                    .subscribe_inbox_feed(SubscribeInboxRequest {
                        global_notifications,
                        after_seq,
                    })
                    .await
            },
            on_event,
            on_error,
        )
        .await
    }
}
