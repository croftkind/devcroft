use super::*;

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
        let response = call_host(move |client| async move {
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
                .map(|r| r.into_inner())
                .map_err(inbox_rpc_error)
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
            next_page: response.next_page.map(|cursor| InboxCursorDto {
                created_at_ms: cursor.created_at_ms,
                inbox_item_id: cursor.inbox_item_id,
            }),
        })
    }

    /// Loads in-flight attempts and unresolved attention across all workspaces.
    pub async fn list_agent_sessions() -> Result<AgentSessionsDto, String> {
        let response = call_host(move |client| async move {
            client
                .inbox_service()
                .list_agent_sessions(ListAgentSessionsRequest {})
                .await
                .map(|r| r.into_inner())
                .map_err(inbox_rpc_error)
        })
        .await?;
        Ok(AgentSessionsDto {
            sessions: response
                .sessions
                .into_iter()
                .map(|session| AgentSessionDto {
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
                })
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
                .map(|r| r.into_inner().into())
                .map_err(inbox_rpc_error)
        })
        .await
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
        let stream = call_host(move |client| async move {
            client
                .inbox_service()
                .subscribe_inbox_feed(SubscribeInboxRequest {
                    global_notifications,
                    after_seq,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(inbox_rpc_error)
        })
        .await?;
        Ok(EventSubscription::from_stream(
            stream.map(|event| event.map_err(inbox_rpc_error)),
            on_event,
            on_error,
        ))
    }
}
