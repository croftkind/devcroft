use super::*;

#[derive(JsObject)]
pub struct ThreadListConversationsInput {
    pub workspace_id: String,
    pub profile_id: String,
    pub session_id: String,
    pub kind: String,
}

#[derive(JsObject)]
pub struct ThreadGetConversationInput {
    pub workspace_id: String,
    pub profile_id: String,
    pub conversation_id: String,
    pub limit: Option<i32>,
    pub before_item_seq: Option<i64>,
}

#[derive(JsObject)]
pub struct ThreadCreateConversationInput {
    pub workspace_id: String,
    pub profile_id: String,
    pub session_id: String,
    pub parent_conversation_id: String,
    pub pull_request_id: String,
    pub kind: String,
    pub title: String,
    pub provider_instance_id: String,
}

#[derive(JsObject)]
pub struct ThreadDeleteGeneralChatInput {
    pub profile_id: String,
    pub conversation_id: String,
}

#[derive(JsObject)]
pub struct ThreadRolloverInput {
    pub workspace_id: String,
    pub conversation_id: String,
}

#[derive(JsObject)]
pub struct ThreadRenameConversationInput {
    pub workspace_id: String,
    pub profile_id: String,
    pub conversation_id: String,
    pub title: String,
}

#[derive(JsObject)]
pub struct ThreadEnqueueWorkInput {
    pub command_id: String,
    pub workspace_id: String,
    pub profile_id: String,
    pub conversation_id: String,
    pub provider_instance_id: String,
    pub model: String,
    pub effort: String,
    pub options_json: String,
    pub prompt: String,
    pub target_repos: Vec<String>,
    pub anchors_json: String,
    pub expected_revision: Option<i64>,
}

#[derive(JsObject)]
pub struct ThreadCancelAttemptInput {
    pub workspace_id: String,
    pub profile_id: String,
    pub attempt_id: String,
}

#[derive(JsObject)]
pub struct ThreadCancelQueuedWorkInput {
    pub workspace_id: String,
    pub profile_id: String,
    pub request_id: String,
}

#[derive(JsObject)]
pub struct ThreadStopBackgroundWorkInput {
    pub workspace_id: String,
    pub profile_id: String,
    pub owner_attempt_id: String,
}

#[derive(JsObject)]
pub struct ThreadRetryAttemptInput {
    pub workspace_id: String,
    pub profile_id: String,
    pub request_id: String,
}

#[derive(JsObject)]
pub struct ThreadResolveUncertainAttemptInput {
    pub workspace_id: String,
    pub profile_id: String,
    pub attempt_id: String,
    pub resolution: String,
    pub note: String,
}

#[derive(JsObject)]
pub struct ThreadDelegateChildInput {
    pub command_id: String,
    pub workspace_id: String,
    pub session_id: String,
    pub title: String,
    pub prompt: String,
    pub provider_instance_id: String,
    pub model: String,
    pub effort: String,
    pub options_json: String,
    pub target_repos: Vec<String>,
}

#[derive(JsObject)]
pub struct ThreadStartReviewInput {
    pub command_id: String,
    pub workspace_id: String,
    pub session_id: String,
    pub prompt: String,
    pub provider_instance_id: String,
    pub model: String,
    pub effort: String,
    pub target_repos: Vec<String>,
}

#[derive(JsObject)]
pub struct ThreadAnswerRequestInput {
    pub workspace_id: String,
    pub profile_id: String,
    pub runtime_request_id: String,
    pub decision: String,
    pub answer_json: String,
}

#[derive(JsObject)]
pub struct ThreadSubscribeEventsInput {
    pub workspace_id: String,
    pub profile_id: String,
    pub scope: String,
    pub after_seq: i64,
}

/// Conversation, execution, approval, and live event stream operations.
#[module]
pub struct ThreadHost;

#[module]
impl ThreadHost {
    /// Lists conversations in a workspace or profile scope.
    pub async fn list_conversations(
        input: ThreadListConversationsInput,
    ) -> Result<Vec<ConversationSummaryDto>, String> {
        let ThreadListConversationsInput {
            workspace_id,
            profile_id,
            session_id,
            kind,
        } = input;
        let kind_val = parse_conversation_kind(&kind);
        let resp = call_host(move |client| async move {
            client
                .thread_service()
                .list_conversations(ListConversationsRequest {
                    workspace_id,
                    profile_id,
                    session_id,
                    kind: kind_val,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(resp
            .conversations
            .into_iter()
            .map(conversation_summary_to_dto)
            .collect())
    }

    /// Fetches a conversation snapshot including timeline items, work requests, attempts, and pending approvals.
    pub async fn get_conversation(
        input: ThreadGetConversationInput,
    ) -> Result<ConversationSnapshotDto, String> {
        let ThreadGetConversationInput {
            workspace_id,
            profile_id,
            conversation_id,
            limit,
            before_item_seq,
        } = input;
        let snap = call_host(move |client| async move {
            client
                .thread_service()
                .get_conversation(GetConversationRequest {
                    workspace_id,
                    profile_id,
                    conversation_id,
                    limit: limit.unwrap_or(100),
                    before_item_seq: before_item_seq.unwrap_or(0),
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        conversation_snapshot_to_dto(snap)
    }

    /// Creates a new conversation (such as a general chat or PR review).
    pub async fn create_conversation(
        input: ThreadCreateConversationInput,
    ) -> Result<ConversationSnapshotDto, String> {
        let ThreadCreateConversationInput {
            workspace_id,
            profile_id,
            session_id,
            parent_conversation_id,
            pull_request_id,
            kind,
            title,
            provider_instance_id,
        } = input;
        let kind_val = parse_conversation_kind(&kind);
        let snap = call_host(move |client| async move {
            client
                .thread_service()
                .create_conversation(CreateConversationRequest {
                    workspace_id,
                    profile_id,
                    session_id,
                    parent_conversation_id,
                    pull_request_id,
                    kind: kind_val,
                    title,
                    provider_instance_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        conversation_snapshot_to_dto(snap)
    }

    /// Permanently deletes a standalone general chat when no attempt is active or uncertain.
    pub async fn delete_general_chat(input: ThreadDeleteGeneralChatInput) -> Result<bool, String> {
        let ThreadDeleteGeneralChatInput {
            profile_id,
            conversation_id,
        } = input;
        let response = call_host(move |client| async move {
            client
                .thread_service()
                .delete_general_chat(DeleteGeneralChatRequest {
                    profile_id,
                    conversation_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| {
                    let message = e.message().trim();
                    if message.is_empty() {
                        e.code().description().to_owned()
                    } else {
                        message.to_owned()
                    }
                })
        })
        .await?;
        Ok(response.deleted)
    }

    /// Saves a handoff and starts the next turn in a fresh provider session.
    pub async fn rollover_conversation_context(input: ThreadRolloverInput) -> Result<(), String> {
        call_host(move |client| async move {
            client
                .rollover_conversation_context(
                    devcroft_protocol::v1::RolloverConversationContextRequest {
                        workspace_id: input.workspace_id,
                        conversation_id: input.conversation_id,
                    },
                )
                .await
                .map(|_| ())
                .map_err(|err| err.to_string())
        })
        .await
    }

    /// Renames a conversation (general chat when `workspace_id` is empty).
    pub async fn rename_conversation(
        input: ThreadRenameConversationInput,
    ) -> Result<ConversationSummaryDto, String> {
        let ThreadRenameConversationInput {
            workspace_id,
            profile_id,
            conversation_id,
            title,
        } = input;
        let summary = call_host(move |client| async move {
            client
                .thread_service()
                .rename_conversation(RenameConversationRequest {
                    workspace_id,
                    profile_id,
                    conversation_id,
                    title,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| {
                    let message = e.message().trim();
                    if message.is_empty() {
                        e.code().description().to_owned()
                    } else {
                        message.to_owned()
                    }
                })
        })
        .await?;
        Ok(conversation_summary_to_dto(summary))
    }

    /// Enqueues a user prompt on a conversation and dispatches a provider turn.
    pub async fn enqueue_work(
        input: ThreadEnqueueWorkInput,
    ) -> Result<EnqueueWorkResultDto, String> {
        let ThreadEnqueueWorkInput {
            command_id,
            workspace_id,
            profile_id,
            conversation_id,
            provider_instance_id,
            model,
            effort,
            options_json,
            prompt,
            target_repos,
            anchors_json,
            expected_revision,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .thread_service()
                .enqueue_work(EnqueueWorkRequest {
                    command_id,
                    workspace_id,
                    profile_id,
                    conversation_id,
                    provider_instance_id,
                    model,
                    effort,
                    options_json,
                    prompt,
                    target_repos,
                    anchors_json,
                    expected_revision: expected_revision.unwrap_or(0),
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(EnqueueWorkResultDto {
            work_request: resp.work_request.map(work_request_to_dto),
            attempt: resp.attempt.map(attempt_to_dto),
            user_item: resp.user_item.map(timeline_to_dto),
            conversation_revision: resp.conversation_revision,
            deduplicated: resp.deduplicated,
        })
    }

    /// Cancels an attempt in a workspace or general conversation.
    pub async fn cancel_attempt(
        input: ThreadCancelAttemptInput,
    ) -> Result<CancelAttemptResultDto, String> {
        let ThreadCancelAttemptInput {
            workspace_id,
            profile_id,
            attempt_id,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .thread_service()
                .cancel_attempt(CancelAttemptRequest {
                    workspace_id,
                    profile_id,
                    attempt_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(CancelAttemptResultDto {
            attempt: resp.attempt.map(attempt_to_dto),
            deduplicated: resp.deduplicated,
        })
    }

    /// Cancels a queued work request before it starts running and removes its pending user item.
    pub async fn cancel_queued_work(
        input: ThreadCancelQueuedWorkInput,
    ) -> Result<CancelQueuedWorkResultDto, String> {
        let ThreadCancelQueuedWorkInput {
            workspace_id,
            profile_id,
            request_id,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .thread_service()
                .cancel_queued_work(devcroft_protocol::v1::CancelQueuedWorkRequest {
                    workspace_id,
                    profile_id,
                    request_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(CancelQueuedWorkResultDto {
            work_request: resp.work_request.map(work_request_to_dto),
            deduplicated: resp.deduplicated,
        })
    }

    /// Stops all work sharing this execution owner.
    pub async fn stop_background_work(
        input: ThreadStopBackgroundWorkInput,
    ) -> Result<CancelAttemptResultDto, String> {
        let ThreadStopBackgroundWorkInput {
            workspace_id,
            profile_id,
            owner_attempt_id,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .thread_service()
                .stop_background_work(StopBackgroundWorkRequest {
                    workspace_id,
                    profile_id,
                    owner_attempt_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(CancelAttemptResultDto {
            attempt: resp.attempt.map(attempt_to_dto),
            deduplicated: resp.deduplicated,
        })
    }

    /// Retries a failed, interrupted, or cancelled work request.
    pub async fn retry_attempt(
        input: ThreadRetryAttemptInput,
    ) -> Result<RetryAttemptResultDto, String> {
        let ThreadRetryAttemptInput {
            workspace_id,
            profile_id,
            request_id,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .thread_service()
                .retry_attempt(RetryAttemptRequest {
                    workspace_id,
                    profile_id,
                    request_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(RetryAttemptResultDto {
            work_request: resp.work_request.map(work_request_to_dto),
            attempt: resp.attempt.map(attempt_to_dto),
            deduplicated: resp.deduplicated,
        })
    }

    /// Resolves an uncertain write attempt and releases its retained repository write locks.
    pub async fn resolve_uncertain_attempt(
        input: ThreadResolveUncertainAttemptInput,
    ) -> Result<ResolveUncertainResultDto, String> {
        let ThreadResolveUncertainAttemptInput {
            workspace_id,
            profile_id,
            attempt_id,
            resolution,
            note,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .thread_service()
                .resolve_uncertain_attempt(ResolveUncertainAttemptRequest {
                    workspace_id,
                    profile_id,
                    attempt_id,
                    resolution,
                    note,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(ResolveUncertainResultDto {
            attempt: resp.attempt.map(attempt_to_dto),
            released_repos: resp.released_repos,
            deduplicated: resp.deduplicated,
        })
    }

    /// Atomically creates a developer-initiated child thread, records a delegation with
    /// `wake_parent = false`, posts its coordination card to Main, and admits the initial request.
    pub async fn delegate_child(
        input: ThreadDelegateChildInput,
    ) -> Result<DelegateChildResultDto, String> {
        let ThreadDelegateChildInput {
            command_id,
            workspace_id,
            session_id,
            title,
            prompt,
            provider_instance_id,
            model,
            effort,
            options_json,
            target_repos,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .thread_service()
                .delegate_child(DelegateChildRequest {
                    command_id,
                    workspace_id,
                    session_id,
                    title,
                    prompt,
                    provider_instance_id,
                    model,
                    effort,
                    options_json,
                    target_repos,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        let conversation = resp
            .conversation
            .map(conversation_snapshot_to_dto)
            .transpose()?;
        Ok(DelegateChildResultDto {
            conversation,
            work_request: resp.work_request.map(work_request_to_dto),
            delegation: resp.delegation.map(delegation_to_dto),
            deduplicated: resp.deduplicated,
        })
    }

    /// Starts an independent fresh-context code review in a disposable snapshot.
    pub async fn start_review(
        input: ThreadStartReviewInput,
    ) -> Result<StartReviewResultDto, String> {
        let ThreadStartReviewInput {
            command_id,
            workspace_id,
            session_id,
            prompt,
            provider_instance_id,
            model,
            effort,
            target_repos,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .thread_service()
                .start_review(StartReviewRequest {
                    command_id,
                    workspace_id,
                    session_id,
                    prompt,
                    provider_instance_id,
                    model,
                    effort,
                    target_repos,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        let conversation = resp
            .conversation
            .map(conversation_snapshot_to_dto)
            .transpose()?;
        Ok(StartReviewResultDto {
            conversation,
            work_request: resp.work_request.map(work_request_to_dto),
            deduplicated: resp.deduplicated,
        })
    }

    /// Answers a pending runtime permission or question request from a provider turn.
    pub async fn answer_request(
        input: ThreadAnswerRequestInput,
    ) -> Result<RuntimeRequestDto, String> {
        let ThreadAnswerRequestInput {
            workspace_id,
            profile_id,
            runtime_request_id,
            decision,
            answer_json,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .thread_service()
                .answer_request(AnswerRequestRequest {
                    workspace_id,
                    profile_id,
                    runtime_request_id,
                    decision,
                    answer_json,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        resp.request
            .map(runtime_request_to_dto)
            .ok_or_else(|| "host omitted runtime request record".to_owned())
    }

    /// Subscribes to live host events for a workspace or conversation scope.
    pub async fn subscribe_events(
        input: ThreadSubscribeEventsInput,
        on_event: Callback<EventEnvelopeDto>,
        on_error: Callback<String>,
    ) -> Result<EventSubscription, String> {
        let ThreadSubscribeEventsInput {
            workspace_id,
            profile_id,
            scope,
            after_seq,
        } = input;
        let stream = background(async move {
            let (client, generation) = client_with_generation_async().await?;
            match client
                .thread_service()
                .subscribe_events(SubscribeEventsRequest {
                    workspace_id,
                    profile_id,
                    scope,
                    after_seq,
                })
                .await
            {
                Ok(response) => Ok(response.into_inner()),
                Err(error) => {
                    invalidate_cached_client_if_generation(generation).await;
                    Err(error.message().to_owned())
                }
            }
        })
        .await
        .map_err(|e| format!("worker: {e}"))??;

        Ok(EventSubscription::from_stream(
            stream.map(|event| event.map_err(|e| e.message().to_owned())),
            on_event,
            on_error,
        ))
    }
}
