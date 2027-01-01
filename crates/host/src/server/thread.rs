use super::*;

#[tonic::async_trait]
impl ThreadService for ThreadServiceImpl {
    type SubscribeEventsStream =
        Pin<Box<dyn Stream<Item = Result<EventEnvelope, Status>> + Send + 'static>>;

    async fn list_conversations(
        &self,
        request: Request<ListConversationsRequest>,
    ) -> Result<Response<ListConversationsResponse>, Status> {
        let manager = Arc::clone(&self.manager);
        let req = request.into_inner();
        run_blocking("Thread worker", move || manager.list_conversations(&req)).await
    }

    async fn rollover_conversation_context(
        &self,
        request: Request<devcroft_protocol::v1::RolloverConversationContextRequest>,
    ) -> Result<Response<devcroft_protocol::v1::TimelineItem>, Status> {
        let manager = Arc::clone(&self.manager);
        manager
            .rollover_conversation_context(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn get_conversation(
        &self,
        request: Request<GetConversationRequest>,
    ) -> Result<Response<ConversationSnapshot>, Status> {
        let manager = Arc::clone(&self.manager);
        let req = request.into_inner();
        run_blocking("Thread worker", move || manager.get_conversation(&req)).await
    }

    async fn create_conversation(
        &self,
        request: Request<CreateConversationRequest>,
    ) -> Result<Response<ConversationSnapshot>, Status> {
        let manager = Arc::clone(&self.manager);
        let req = request.into_inner();
        run_blocking("Thread worker", move || manager.create_conversation(req)).await
    }

    async fn delete_general_chat(
        &self,
        request: Request<DeleteGeneralChatRequest>,
    ) -> Result<Response<DeleteGeneralChatResponse>, Status> {
        let manager = Arc::clone(&self.manager);
        let req = request.into_inner();
        run_blocking("Thread worker", move || manager.delete_general_chat(req)).await
    }

    async fn rename_conversation(
        &self,
        request: Request<RenameConversationRequest>,
    ) -> Result<Response<devcroft_protocol::v1::ConversationSummary>, Status> {
        let manager = Arc::clone(&self.manager);
        let req = request.into_inner();
        run_blocking("Thread worker", move || manager.rename_conversation(req)).await
    }

    async fn enqueue_work(
        &self,
        request: Request<EnqueueWorkRequest>,
    ) -> Result<Response<EnqueueWorkResponse>, Status> {
        self.orchestrator
            .enqueue_work(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn stop_background_work(
        &self,
        request: Request<devcroft_protocol::v1::StopBackgroundWorkRequest>,
    ) -> Result<Response<devcroft_protocol::v1::StopBackgroundWorkResponse>, Status> {
        let req = request.into_inner();
        let result = self
            .orchestrator
            .cancel_attempt(CancelAttemptRequest {
                workspace_id: req.workspace_id,
                profile_id: req.profile_id,
                attempt_id: req.owner_attempt_id,
            })
            .await
            .map_err(Status::from)?;
        Ok(Response::new(
            devcroft_protocol::v1::StopBackgroundWorkResponse {
                attempt: result.attempt,
                deduplicated: result.deduplicated,
            },
        ))
    }

    async fn cancel_attempt(
        &self,
        request: Request<CancelAttemptRequest>,
    ) -> Result<Response<CancelAttemptResponse>, Status> {
        self.orchestrator
            .cancel_attempt(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn cancel_queued_work(
        &self,
        request: Request<devcroft_protocol::v1::CancelQueuedWorkRequest>,
    ) -> Result<Response<devcroft_protocol::v1::CancelQueuedWorkResponse>, Status> {
        self.orchestrator
            .cancel_queued_work(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn retry_attempt(
        &self,
        request: Request<RetryAttemptRequest>,
    ) -> Result<Response<RetryAttemptResponse>, Status> {
        self.orchestrator
            .retry_attempt(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn resolve_uncertain_attempt(
        &self,
        request: Request<ResolveUncertainAttemptRequest>,
    ) -> Result<Response<ResolveUncertainAttemptResponse>, Status> {
        self.orchestrator
            .resolve_uncertain_attempt(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn list_brief_sources(
        &self,
        request: Request<devcroft_protocol::v1::ListBriefSourcesRequest>,
    ) -> Result<Response<devcroft_protocol::v1::ListBriefSourcesResponse>, Status> {
        let orch = self.orchestrator.clone();
        run_blocking("Child brief", move || {
            orch.list_brief_sources(request.into_inner())
        })
        .await
    }

    async fn delegate_child(
        &self,
        request: Request<DelegateChildRequest>,
    ) -> Result<Response<DelegateChildResponse>, Status> {
        self.orchestrator
            .delegate_child(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn start_review(
        &self,
        request: Request<StartReviewRequest>,
    ) -> Result<Response<StartReviewResponse>, Status> {
        self.orchestrator
            .start_review(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn answer_request(
        &self,
        request: Request<AnswerRequestRequest>,
    ) -> Result<Response<AnswerRequestResponse>, Status> {
        self.orchestrator
            .answer_request(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn subscribe_events(
        &self,
        request: Request<SubscribeEventsRequest>,
    ) -> Result<Response<Self::SubscribeEventsStream>, Status> {
        let manager = Arc::clone(&self.manager);
        let req = request.into_inner();
        let stream = tokio::task::spawn_blocking(move || manager.subscribe_events(req))
            .await
            .map_err(|error| Status::internal(format!("Event subscribe worker: {error}")))?
            .map_err(Status::from)?;
        Ok(Response::new(Box::pin(stream)))
    }
}
