use super::*;
use crate::content::media::IMAGE_JOBS;
use devcroft_protocol::v1::{
    GetConversationMediaRequest, GetConversationMediaResponse, GetLegacyAttachmentImageRequest,
    GetLegacyAttachmentImageResponse, media_service_server::MediaService,
};

#[tonic::async_trait]
impl MediaService for ContentServices {
    async fn get_conversation_media(
        &self,
        request: Request<GetConversationMediaRequest>,
    ) -> Result<Response<GetConversationMediaResponse>, Status> {
        let permit = IMAGE_JOBS.acquire().await.unwrap();
        self.execute(move |manager| {
            let _permit = permit;
            manager.conversation_media(request.into_inner())
        })
        .await
    }
    async fn get_legacy_attachment_image(
        &self,
        request: Request<GetLegacyAttachmentImageRequest>,
    ) -> Result<Response<GetLegacyAttachmentImageResponse>, Status> {
        let permit = IMAGE_JOBS.acquire().await.unwrap();
        self.execute(move |manager| {
            let _permit = permit;
            manager.legacy_attachment(request.into_inner())
        })
        .await
    }
}
