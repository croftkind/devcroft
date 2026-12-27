use super::*;

#[tonic::async_trait]
impl devcroft_protocol::v1::task_service_server::TaskService for TaskServiceImpl {
    async fn put_task_image(
        &self,
        request: Request<devcroft_protocol::v1::PutTaskImageRequest>,
    ) -> Result<Response<devcroft_protocol::v1::TaskImage>, Status> {
        self.execute(move |manager| manager.put_task_image(request.into_inner()))
            .await
    }

    async fn get_task_image(
        &self,
        request: Request<devcroft_protocol::v1::GetTaskImageRequest>,
    ) -> Result<Response<devcroft_protocol::v1::TaskImage>, Status> {
        self.execute(move |manager| manager.get_task_image(request.into_inner()))
            .await
    }

    async fn list_tasks(
        &self,
        request: Request<devcroft_protocol::v1::ListTasksRequest>,
    ) -> Result<Response<devcroft_protocol::v1::ListTasksResponse>, Status> {
        self.execute(move |manager| manager.list_tasks(request.into_inner()))
            .await
    }

    async fn get_task(
        &self,
        request: Request<devcroft_protocol::v1::GetTaskRequest>,
    ) -> Result<Response<devcroft_protocol::v1::TaskDetail>, Status> {
        self.execute(move |manager| manager.get_task(request.into_inner()))
            .await
    }

    async fn create_task(
        &self,
        request: Request<devcroft_protocol::v1::CreateTaskRequest>,
    ) -> Result<Response<devcroft_protocol::v1::TaskDetail>, Status> {
        self.execute(move |manager| manager.create_task(request.into_inner()))
            .await
    }

    async fn update_task(
        &self,
        request: Request<devcroft_protocol::v1::UpdateTaskRequest>,
    ) -> Result<Response<devcroft_protocol::v1::TaskDetail>, Status> {
        self.execute(move |manager| manager.update_task(request.into_inner()))
            .await
    }

    async fn archive_task(
        &self,
        request: Request<devcroft_protocol::v1::ArchiveTaskRequest>,
    ) -> Result<Response<devcroft_protocol::v1::TaskDetail>, Status> {
        self.execute(move |manager| manager.archive_task(request.into_inner()))
            .await
    }

    async fn delete_task(
        &self,
        request: Request<devcroft_protocol::v1::DeleteTaskRequest>,
    ) -> Result<Response<devcroft_protocol::v1::DeleteTaskResponse>, Status> {
        self.execute(move |manager| manager.delete_task(request.into_inner()))
            .await
    }

    async fn add_task_comment(
        &self,
        request: Request<devcroft_protocol::v1::AddTaskCommentRequest>,
    ) -> Result<Response<devcroft_protocol::v1::TaskComment>, Status> {
        self.execute(move |manager| manager.add_task_comment(request.into_inner()))
            .await
    }

    async fn update_task_comment(
        &self,
        request: Request<devcroft_protocol::v1::UpdateTaskCommentRequest>,
    ) -> Result<Response<devcroft_protocol::v1::TaskComment>, Status> {
        self.execute(move |manager| manager.update_task_comment(request.into_inner()))
            .await
    }

    async fn delete_task_comment(
        &self,
        request: Request<devcroft_protocol::v1::DeleteTaskCommentRequest>,
    ) -> Result<Response<devcroft_protocol::v1::DeleteTaskCommentResponse>, Status> {
        self.execute(move |manager| manager.delete_task_comment(request.into_inner()))
            .await
    }

    async fn link_session_task(
        &self,
        request: Request<devcroft_protocol::v1::LinkSessionTaskRequest>,
    ) -> Result<Response<devcroft_protocol::v1::LinkSessionTaskResponse>, Status> {
        self.execute(move |manager| manager.link_session_task(request.into_inner()))
            .await
    }

    async fn unlink_session_task(
        &self,
        request: Request<devcroft_protocol::v1::UnlinkSessionTaskRequest>,
    ) -> Result<Response<devcroft_protocol::v1::UnlinkSessionTaskResponse>, Status> {
        self.execute(move |manager| manager.unlink_session_task(request.into_inner()))
            .await
    }

    async fn link_task_artifact(
        &self,
        request: Request<devcroft_protocol::v1::LinkTaskArtifactRequest>,
    ) -> Result<Response<devcroft_protocol::v1::LinkTaskArtifactResponse>, Status> {
        self.execute(move |manager| manager.link_task_artifact(request.into_inner()))
            .await
    }

    async fn unlink_task_artifact(
        &self,
        request: Request<devcroft_protocol::v1::UnlinkTaskArtifactRequest>,
    ) -> Result<Response<devcroft_protocol::v1::UnlinkTaskArtifactResponse>, Status> {
        self.execute(move |manager| manager.unlink_task_artifact(request.into_inner()))
            .await
    }

    async fn link_task_pull_request(
        &self,
        request: Request<devcroft_protocol::v1::LinkTaskPullRequestRequest>,
    ) -> Result<Response<devcroft_protocol::v1::LinkTaskPullRequestResponse>, Status> {
        self.execute(move |manager| manager.link_task_pull_request(request.into_inner()))
            .await
    }

    async fn unlink_task_pull_request(
        &self,
        request: Request<devcroft_protocol::v1::UnlinkTaskPullRequestRequest>,
    ) -> Result<Response<devcroft_protocol::v1::UnlinkTaskPullRequestResponse>, Status> {
        self.execute(move |manager| manager.unlink_task_pull_request(request.into_inner()))
            .await
    }
}
