use super::*;

#[tonic::async_trait]
impl ArtifactService for ContentServices {
    async fn change_artifact_topic(
        &self,
        request: Request<devcroft_protocol::v1::ChangeArtifactTopicRequest>,
    ) -> Result<Response<devcroft_protocol::v1::ChangeArtifactTopicResponse>, Status> {
        self.execute(move |manager| manager.change_artifact_topic(request.into_inner()))
            .await
    }

    async fn list_artifacts(
        &self,
        request: Request<ListArtifactsRequest>,
    ) -> Result<Response<ListArtifactsResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.list_artifacts(&req))
            .await
    }

    async fn get_artifact(
        &self,
        request: Request<GetArtifactRequest>,
    ) -> Result<Response<GetArtifactResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.get_artifact(&req))
            .await
    }

    async fn list_artifact_revisions(
        &self,
        request: Request<ListArtifactRevisionsRequest>,
    ) -> Result<Response<ListArtifactRevisionsResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.list_artifact_revisions(&req))
            .await
    }

    async fn upsert_artifact(
        &self,
        request: Request<UpsertArtifactRequest>,
    ) -> Result<Response<GetArtifactResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.upsert_artifact(req))
            .await
    }

    async fn upsert_artifact_with_assets(
        &self,
        request: Request<tonic::Streaming<ArtifactUploadPart>>,
    ) -> Result<Response<GetArtifactResponse>, Status> {
        let (req, assets) = receive_artifact_upload(request.into_inner()).await?;
        self.execute(move |manager| manager.upsert_artifact_with_assets(req, assets))
            .await
    }

    async fn get_artifact_asset(
        &self,
        request: Request<GetArtifactAssetRequest>,
    ) -> Result<Response<GetArtifactAssetResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.get_artifact_asset(&req))
            .await
    }

    async fn restore_artifact_revision(
        &self,
        request: Request<devcroft_protocol::v1::RestoreArtifactRevisionRequest>,
    ) -> Result<Response<GetArtifactResponse>, Status> {
        self.execute(move |manager| manager.restore_artifact_revision(request.into_inner(), None))
            .await
    }

    async fn archive_artifact(
        &self,
        request: Request<ArchiveArtifactRequest>,
    ) -> Result<Response<ArtifactRecord>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.archive_artifact(req))
            .await
    }
}
