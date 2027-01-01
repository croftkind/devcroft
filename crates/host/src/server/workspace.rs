use super::*;

#[tonic::async_trait]
impl WorkspaceService for WorkspaceServiceImpl {
    async fn list_workspaces(
        &self,
        request: Request<ListWorkspacesRequest>,
    ) -> Result<Response<ListWorkspacesResponse>, Status> {
        let profile_id = request.into_inner().profile_id;
        self.execute(move |manager| {
            Ok(ListWorkspacesResponse {
                workspaces: manager.list(&profile_id)?,
            })
        })
        .await
    }

    async fn get_workspace(
        &self,
        request: Request<GetWorkspaceRequest>,
    ) -> Result<Response<Workspace>, Status> {
        let workspace_id = request.into_inner().workspace_id;
        self.execute(move |manager| manager.get(&workspace_id))
            .await
    }

    async fn list_dirty_sessions(
        &self,
        request: Request<GetWorkspaceRequest>,
    ) -> Result<Response<ListDirtySessionsResponse>, Status> {
        let workspace_id = request.into_inner().workspace_id;
        self.execute(move |manager| {
            Ok(ListDirtySessionsResponse {
                session_ids: manager.list_dirty_sessions(&workspace_id)?,
            })
        })
        .await
    }

    async fn create_workspace(
        &self,
        request: Request<CreateWorkspaceRequest>,
    ) -> Result<Response<Workspace>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.create(req)).await
    }

    async fn update_workspace(
        &self,
        request: Request<UpdateWorkspaceRequest>,
    ) -> Result<Response<Workspace>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.update(req)).await
    }

    async fn delete_workspace(
        &self,
        request: Request<DeleteWorkspaceRequest>,
    ) -> Result<Response<DeleteWorkspaceResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.delete(req)).await
    }

    async fn add_workspace_repo(
        &self,
        request: Request<AddWorkspaceRepoRequest>,
    ) -> Result<Response<Workspace>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.add_repo(req)).await
    }

    async fn get_workspace_repo_usage(
        &self,
        request: Request<GetWorkspaceRequest>,
    ) -> Result<Response<devcroft_protocol::v1::WorkspaceRepoUsage>, Status> {
        let workspace_id = request.into_inner().workspace_id;
        self.execute(move |manager| manager.repo_usage(&workspace_id))
            .await
    }

    async fn remove_workspace_repo(
        &self,
        request: Request<RemoveWorkspaceRepoRequest>,
    ) -> Result<Response<Workspace>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.remove_repo(req)).await
    }

    async fn refresh_repo_index(
        &self,
        request: Request<RefreshRepoIndexRequest>,
    ) -> Result<Response<Workspace>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.refresh_repo_index(req))
            .await
    }

    async fn create_session(
        &self,
        request: Request<CreateSessionRequest>,
    ) -> Result<Response<Session>, Status> {
        self.orchestrator
            .create_session(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn get_session(
        &self,
        request: Request<GetSessionRequest>,
    ) -> Result<Response<Session>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.get_session(&req)).await
    }

    async fn checkout_session_repos(
        &self,
        request: Request<devcroft_protocol::v1::CheckoutSessionReposRequest>,
    ) -> Result<Response<Session>, Status> {
        self.execute(move |manager| manager.checkout_session_repos(request.into_inner()))
            .await
    }

    async fn switch_session_pr_branch(
        &self,
        request: Request<devcroft_protocol::v1::SwitchSessionPrBranchRequest>,
    ) -> Result<Response<Session>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.switch_session_pr_branch(&req))
            .await
    }

    async fn update_session_repo_base(
        &self,
        request: Request<devcroft_protocol::v1::UpdateSessionRepoBaseRequest>,
    ) -> Result<Response<Session>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.update_session_repo_base(&req))
            .await
    }

    async fn retry_session_checkouts(
        &self,
        request: Request<GetSessionRequest>,
    ) -> Result<Response<Session>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.retry_session_checkouts(&req))
            .await
    }

    async fn set_session_pinned(
        &self,
        request: Request<SetSessionPinnedRequest>,
    ) -> Result<Response<SessionSummary>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.set_session_pinned(req))
            .await
    }

    async fn rename_session(
        &self,
        request: Request<RenameSessionRequest>,
    ) -> Result<Response<Session>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.rename_session(req))
            .await
    }

    async fn archive_session(
        &self,
        request: Request<CleanupSessionRequest>,
    ) -> Result<Response<CleanupSessionResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.archive_session(req))
            .await
    }

    async fn delete_session(
        &self,
        request: Request<CleanupSessionRequest>,
    ) -> Result<Response<CleanupSessionResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.delete_session(req))
            .await
    }

    async fn inspect_session_cleanup(
        &self,
        request: Request<GetSessionRequest>,
    ) -> Result<Response<CleanupSessionResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.inspect_session_cleanup(req))
            .await
    }

    async fn inspect_workspace_storage(
        &self,
        request: Request<devcroft_protocol::v1::InspectWorkspaceStorageRequest>,
    ) -> Result<Response<devcroft_protocol::v1::WorkspaceStorageReport>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.inspect_workspace_storage(req))
            .await
    }

    async fn update_workspace_cleanup_policy(
        &self,
        request: Request<devcroft_protocol::v1::UpdateWorkspaceCleanupPolicyRequest>,
    ) -> Result<Response<devcroft_protocol::v1::WorkspaceCleanupPolicy>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.update_cleanup_policy(req))
            .await
    }

    async fn bulk_cleanup_workspace(
        &self,
        request: Request<devcroft_protocol::v1::BulkCleanupWorkspaceRequest>,
    ) -> Result<Response<devcroft_protocol::v1::BulkCleanupWorkspaceResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.bulk_cleanup_workspace(req))
            .await
    }

    async fn get_session_diff(
        &self,
        request: Request<GetSessionDiffRequest>,
    ) -> Result<Response<GetSessionDiffResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.get_session_diff(&req))
            .await
    }

    async fn discard_session_changes(
        &self,
        request: Request<DiscardSessionChangesRequest>,
    ) -> Result<Response<DiscardSessionChangesResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.discard_session_changes(&req))
            .await
    }
}
