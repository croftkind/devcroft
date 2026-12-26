use super::*;

#[tonic::async_trait]
impl PullRequestService for ContentServices {
    async fn list_pull_requests(
        &self,
        request: Request<ListPullRequestsRequest>,
    ) -> Result<Response<ListPullRequestsResponse>, Status> {
        let prs = Arc::clone(&self.pull_requests);
        let req = request.into_inner();
        run_blocking("Pull request worker", move || prs.list(req)).await
    }

    async fn get_pull_request(
        &self,
        request: Request<GetPullRequestRequest>,
    ) -> Result<Response<PullRequestRecord>, Status> {
        let prs = Arc::clone(&self.pull_requests);
        let req = request.into_inner();
        run_blocking("Pull request worker", move || prs.get(req)).await
    }

    async fn get_pull_request_diff(
        &self,
        request: Request<GetPullRequestDiffRequest>,
    ) -> Result<Response<GetPullRequestDiffResponse>, Status> {
        self.pull_requests
            .get_diff(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn list_pull_request_comments(
        &self,
        request: Request<ListPullRequestCommentsRequest>,
    ) -> Result<Response<ListPullRequestCommentsResponse>, Status> {
        self.pull_requests
            .list_comments(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn sync_pull_requests(
        &self,
        request: Request<SyncPullRequestsRequest>,
    ) -> Result<Response<SyncPullRequestsResponse>, Status> {
        self.pull_requests
            .sync(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn set_pull_request_watched(
        &self,
        request: Request<SetPullRequestWatchedRequest>,
    ) -> Result<Response<PullRequestRecord>, Status> {
        let prs = Arc::clone(&self.pull_requests);
        let req = request.into_inner();
        run_blocking("Pull request worker", move || prs.set_watched(req)).await
    }

    async fn add_pull_request(
        &self,
        request: Request<AddPullRequestRequest>,
    ) -> Result<Response<PullRequestRecord>, Status> {
        self.pull_requests
            .add_pull_request(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn discover_open_pull_requests(
        &self,
        request: Request<DiscoverOpenPullRequestsRequest>,
    ) -> Result<Response<DiscoverOpenPullRequestsResponse>, Status> {
        self.pull_requests
            .discover_open_pull_requests(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn list_pr_watch_rules(
        &self,
        request: Request<ListPrWatchRulesRequest>,
    ) -> Result<Response<ListPrWatchRulesResponse>, Status> {
        let prs = Arc::clone(&self.pull_requests);
        let req = request.into_inner();
        run_blocking("Pull request worker", move || prs.list_watch_rules(req)).await
    }

    async fn upsert_pr_watch_rule(
        &self,
        request: Request<UpsertPrWatchRuleRequest>,
    ) -> Result<Response<PrWatchRuleRecord>, Status> {
        let prs = Arc::clone(&self.pull_requests);
        let req = request.into_inner();
        run_blocking("Pull request worker", move || prs.upsert_watch_rule(req)).await
    }

    async fn delete_pr_watch_rule(
        &self,
        request: Request<DeletePrWatchRuleRequest>,
    ) -> Result<Response<DeletePrWatchRuleResponse>, Status> {
        let prs = Arc::clone(&self.pull_requests);
        let req = request.into_inner();
        run_blocking("Pull request worker", move || prs.delete_watch_rule(req)).await
    }

    async fn sync_pr_watch_rules(
        &self,
        request: Request<SyncPrWatchRulesRequest>,
    ) -> Result<Response<SyncPrWatchRulesResponse>, Status> {
        self.pull_requests
            .sync_watch_rules(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn list_pr_draft_comments(
        &self,
        request: Request<ListPrDraftCommentsRequest>,
    ) -> Result<Response<ListPrDraftCommentsResponse>, Status> {
        let prs = Arc::clone(&self.pull_requests);
        let req = request.into_inner();
        run_blocking("Pull request worker", move || prs.list_draft_comments(req)).await
    }

    async fn upsert_pr_draft_comment(
        &self,
        request: Request<UpsertPrDraftCommentRequest>,
    ) -> Result<Response<PrDraftCommentRecord>, Status> {
        let prs = Arc::clone(&self.pull_requests);
        let req = request.into_inner();
        run_blocking("Pull request worker", move || prs.upsert_draft_comment(req)).await
    }

    async fn discard_pr_draft_comment(
        &self,
        request: Request<DiscardPrDraftCommentRequest>,
    ) -> Result<Response<PrDraftCommentRecord>, Status> {
        let prs = Arc::clone(&self.pull_requests);
        let req = request.into_inner();
        run_blocking("Pull request worker", move || {
            prs.discard_draft_comment(req)
        })
        .await
    }

    async fn materialize_pr_checkout(
        &self,
        request: Request<MaterializePrCheckoutRequest>,
    ) -> Result<Response<MaterializePrCheckoutResponse>, Status> {
        self.pull_requests
            .materialize_checkout(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn submit_pr_review(
        &self,
        request: Request<SubmitPrReviewRequest>,
    ) -> Result<Response<SubmitPrReviewResponse>, Status> {
        self.pull_requests
            .submit_review(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn reply_to_pr_comment(
        &self,
        request: Request<ReplyToPrCommentRequest>,
    ) -> Result<Response<ReplyToPrCommentResponse>, Status> {
        self.pull_requests
            .reply_to_comment(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn set_pr_thread_resolved(
        &self,
        request: Request<SetPrThreadResolvedRequest>,
    ) -> Result<Response<SetPrThreadResolvedResponse>, Status> {
        self.pull_requests
            .set_thread_resolved(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn create_pull_request(
        &self,
        request: Request<CreatePullRequestRequest>,
    ) -> Result<Response<PullRequestRecord>, Status> {
        self.pull_requests
            .create_pull_request(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn merge_pull_request(
        &self,
        request: Request<MergePullRequestRequest>,
    ) -> Result<Response<PullRequestRecord>, Status> {
        self.pull_requests
            .merge_pull_request(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn rerun_pr_checks(
        &self,
        request: Request<RerunPrChecksRequest>,
    ) -> Result<Response<RerunPrChecksResponse>, Status> {
        self.pull_requests
            .rerun_pr_checks(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }
}
