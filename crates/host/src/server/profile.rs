use super::*;

#[tonic::async_trait]
impl ProfileService for ProfileServiceImpl {
    async fn list_profiles(
        &self,
        _request: Request<ListProfilesRequest>,
    ) -> Result<Response<ListProfilesResponse>, Status> {
        let manager = Arc::clone(&self.manager);
        run_blocking("Profile worker", move || {
            Ok(ListProfilesResponse {
                profiles: manager.list()?,
            })
        })
        .await
    }

    async fn get_profile(
        &self,
        request: Request<GetProfileRequest>,
    ) -> Result<Response<Profile>, Status> {
        let manager = Arc::clone(&self.manager);
        let profile_id = request.into_inner().profile_id;
        run_blocking("Profile worker", move || manager.get(&profile_id)).await
    }

    async fn upsert_profile(
        &self,
        request: Request<UpsertProfileRequest>,
    ) -> Result<Response<Profile>, Status> {
        let manager = Arc::clone(&self.manager);
        let req = request.into_inner();
        run_blocking("Profile worker", move || manager.upsert(req)).await
    }

    async fn get_git_hub_account(
        &self,
        request: Request<GetGitHubAccountRequest>,
    ) -> Result<Response<GetGitHubAccountResponse>, Status> {
        let login = self
            .manager
            .github_account(&request.into_inner().profile_id)
            .await?;
        Ok(Response::new(GetGitHubAccountResponse { login }))
    }

    async fn delete_profile(
        &self,
        request: Request<DeleteProfileRequest>,
    ) -> Result<Response<DeleteProfileResponse>, Status> {
        let manager = Arc::clone(&self.manager);
        let req = request.into_inner();
        run_blocking("Profile worker", move || manager.delete(req)).await
    }

    async fn get_usage_summary(
        &self,
        request: Request<GetUsageSummaryRequest>,
    ) -> Result<Response<UsageSummaryResponse>, Status> {
        let request = request.into_inner();
        self.manager
            .usage_summary(&request.profile_id, request.refresh_codex)
            .await
            .map(Response::new)
            .map_err(Status::from)
    }

    async fn list_provider_models(
        &self,
        request: Request<ListProviderModelsRequest>,
    ) -> Result<Response<ListProviderModelsResponse>, Status> {
        self.manager
            .list_provider_models(request.into_inner())
            .await
            .map(Response::new)
            .map_err(Status::from)
    }
}
