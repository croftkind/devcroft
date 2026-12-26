use super::*;

#[tonic::async_trait]
impl InboxService for InboxServiceImpl {
    type SubscribeInboxFeedStream =
        Pin<Box<dyn Stream<Item = Result<EventEnvelope, Status>> + Send + 'static>>;

    async fn list_inbox_feed(
        &self,
        request: Request<ListInboxRequest>,
    ) -> Result<Response<ListInboxResponse>, Status> {
        let manager = Arc::clone(&self.manager);
        let req = request.into_inner();
        run_blocking("Inbox worker", move || manager.list(&req)).await
    }

    async fn mark_inbox_read(
        &self,
        request: Request<MarkInboxReadRequest>,
    ) -> Result<Response<InboxItem>, Status> {
        let manager = Arc::clone(&self.manager);
        let req = request.into_inner();
        run_blocking("Inbox worker", move || manager.mark_read(&req)).await
    }

    async fn list_agent_sessions(
        &self,
        _request: Request<ListAgentSessionsRequest>,
    ) -> Result<Response<ListAgentSessionsResponse>, Status> {
        let manager = Arc::clone(&self.manager);
        run_blocking("Agent sessions worker", move || {
            manager.list_agent_sessions()
        })
        .await
    }

    async fn subscribe_inbox_feed(
        &self,
        request: Request<SubscribeInboxRequest>,
    ) -> Result<Response<Self::SubscribeInboxFeedStream>, Status> {
        let manager = Arc::clone(&self.manager);
        let req = request.into_inner();
        let stream = tokio::task::spawn_blocking(move || manager.subscribe(req))
            .await
            .map_err(|error| Status::internal(format!("Inbox subscribe worker: {error}")))?
            .map_err(Status::from)?;
        Ok(Response::new(Box::pin(stream)))
    }
}
