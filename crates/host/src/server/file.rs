use super::*;

#[tonic::async_trait]
impl FileService for ContentServices {
    async fn read_file(
        &self,
        request: Request<ReadFileRequest>,
    ) -> Result<Response<ReadFileResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.read_file(&req)).await
    }

    async fn save_file(
        &self,
        request: Request<SaveFileRequest>,
    ) -> Result<Response<SaveFileResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.save_file(req)).await
    }

    async fn list_files(
        &self,
        request: Request<ListFilesRequest>,
    ) -> Result<Response<ListFilesResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.list_files(&req)).await
    }

    async fn search_files(
        &self,
        request: Request<SearchFilesRequest>,
    ) -> Result<Response<SearchFilesResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.search_files(&req))
            .await
    }

    async fn create_entry(
        &self,
        request: Request<CreateEntryRequest>,
    ) -> Result<Response<CreateEntryResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.create_entry(req)).await
    }

    async fn rename_entry(
        &self,
        request: Request<RenameEntryRequest>,
    ) -> Result<Response<RenameEntryResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.rename_entry(req)).await
    }

    async fn delete_entry(
        &self,
        request: Request<DeleteEntryRequest>,
    ) -> Result<Response<DeleteEntryResponse>, Status> {
        let req = request.into_inner();
        self.execute(move |manager| manager.delete_entry(req)).await
    }
}
