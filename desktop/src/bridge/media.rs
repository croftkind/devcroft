use crate::bridge::call_host_retryable;
use devcroft_protocol::v1::{
    GetConversationMediaRequest, GetLegacyAttachmentImageRequest,
    get_legacy_attachment_image_request::Container,
};
use nsh_core::prelude::*;

#[derive(JsObject)]
pub struct ConversationMediaInput {
    pub workspace_id: String,
    pub requesting_conversation_id: String,
    pub media_id: String,
    pub max_edge_px: u32,
}
#[derive(JsObject)]
pub struct LegacyImageInput {
    pub workspace_id: String,
    pub conversation_id: String,
    pub timeline_item_seq: Option<i64>,
    pub work_request_id: Option<String>,
    pub anchor_index: u32,
    pub max_edge_px: u32,
}
#[derive(JsObject)]
pub struct MediaImageDto {
    pub src: String,
    pub filename: String,
    pub width: u32,
    pub height: u32,
}

pub async fn get(input: ConversationMediaInput) -> Result<MediaImageDto, String> {
    let ConversationMediaInput {
        workspace_id,
        requesting_conversation_id,
        media_id,
        max_edge_px,
    } = input;
    let response = call_host_retryable(move |client| async move {
        client
            .media_service()
            .get_conversation_media(GetConversationMediaRequest {
                workspace_id,
                requesting_conversation_id,
                media_id,
                max_edge_px,
            })
            .await
    })
    .await?;
    let record = response.media.ok_or("Missing media metadata")?;
    Ok(MediaImageDto {
        src: crate::media::image_url(response.content_mime_type, response.content).await?,
        filename: record.filename,
        width: record.width,
        height: record.height,
    })
}

pub async fn legacy(input: LegacyImageInput) -> Result<MediaImageDto, String> {
    let LegacyImageInput {
        workspace_id,
        conversation_id,
        timeline_item_seq,
        work_request_id,
        anchor_index,
        max_edge_px,
    } = input;
    let container = Some(match (timeline_item_seq, work_request_id) {
        (Some(seq), None) => Container::TimelineItemSeq(seq),
        (None, Some(id)) => Container::WorkRequestId(id),
        _ => return Err("Expected one attachment container".into()),
    });
    let response = call_host_retryable(move |client| async move {
        client
            .media_service()
            .get_legacy_attachment_image(GetLegacyAttachmentImageRequest {
                workspace_id,
                conversation_id,
                container,
                anchor_index,
                max_edge_px,
            })
            .await
    })
    .await?;
    Ok(MediaImageDto {
        src: crate::media::image_url(response.content_mime_type, response.content).await?,
        filename: response.filename,
        width: response.width,
        height: response.height,
    })
}
