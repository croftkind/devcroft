use crate::bridge::{call_host, call_host_retryable};
use base64::{Engine, engine::general_purpose::STANDARD};
use devcroft_protocol::v1::{
    ArtifactRecord, ArtifactRevisionSummary, GetArtifactAssetRequest, GetArtifactRequest,
    ListArtifactRevisionsRequest, ListArtifactsRequest,
};
use futures_util::{StreamExt, TryStreamExt, stream};
use nsh_core::prelude::*;
use tonic::{Response, Status};

#[derive(JsObject)]
pub struct ArtifactSummaryDto {
    pub artifact_id: String,
    pub title: String,
    pub mime_type: String,
    pub latest_rev: i32,
    pub updated_at_ms: i64,
    pub created_by_conversation_id: String,
    pub archived: bool,
    pub topic: Option<String>,
}

impl From<ArtifactRecord> for ArtifactSummaryDto {
    fn from(artifact: ArtifactRecord) -> Self {
        Self {
            artifact_id: artifact.artifact_id,
            title: artifact.title,
            mime_type: artifact.mime_type,
            latest_rev: artifact.latest_rev,
            updated_at_ms: artifact.updated_at_ms,
            created_by_conversation_id: artifact.created_by_conversation_id,
            archived: artifact.archived_at_ms.is_some(),
            topic: (!artifact.topic.is_empty()).then_some(artifact.topic),
        }
    }
}

#[derive(JsObject)]
pub struct ArtifactBodyDto {
    pub artifact: ArtifactSummaryDto,
    pub rev: i32,
    pub content: String,
    pub assets: Vec<ArtifactManifestEntryDto>,
    pub size_bytes: u32,
    pub title: String,
}

#[derive(JsObject)]
pub struct ArtifactManifestEntryDto {
    pub path: String,
    pub mime_type: String,
    pub size_bytes: u32,
    pub sha256: String,
}

#[derive(JsObject)]
pub struct ArtifactPreviewAssetDto {
    pub path: String,
    pub mime_type: String,
    pub content_base64: String,
}

#[derive(JsObject)]
pub struct ArtifactRevisionDto {
    pub rev: i32,
    pub summary: String,
    pub created_at_ms: i64,
    pub author_kind: String,
}

impl From<ArtifactRevisionSummary> for ArtifactRevisionDto {
    fn from(revision: ArtifactRevisionSummary) -> Self {
        Self {
            rev: revision.rev,
            summary: revision.summary,
            created_at_ms: revision.created_at_ms,
            author_kind: revision.author.map_or_else(|| "unknown".into(), |a| a.kind),
        }
    }
}

#[derive(JsObject)]
pub struct ContentListArtifactsInput {
    pub workspace_id: String,
    pub session_id: Option<String>,
}

#[derive(JsObject)]
pub struct ContentChangeArtifactTopicInput {
    pub workspace_id: String,
    pub artifact_ids: Vec<String>,
    pub source_topic: String,
    pub topic: String,
    pub merge: bool,
}

pub(super) async fn change_artifact_topic(
    input: ContentChangeArtifactTopicInput,
) -> Result<String, String> {
    let result = call_host(move |client| async move {
        client
            .artifact_service()
            .change_artifact_topic(devcroft_protocol::v1::ChangeArtifactTopicRequest {
                workspace_id: input.workspace_id,
                artifact_ids: input.artifact_ids,
                source_topic: input.source_topic,
                topic: input.topic,
                merge: input.merge,
            })
            .await
    })
    .await?;
    Ok(result.topic)
}

#[derive(JsObject)]
pub struct ContentRestoreArtifactInput {
    pub workspace_id: String,
    pub artifact_id: String,
    pub rev: i32,
    pub expected_rev: i32,
    pub command_id: String,
}

#[derive(JsObject)]
pub struct ContentGetArtifactInput {
    pub workspace_id: String,
    pub artifact_id: String,
    pub rev: i32,
}

#[derive(JsObject)]
pub struct ContentGetArtifactAssetsInput {
    pub rasterize_svg: bool,
    pub workspace_id: String,
    pub artifact_id: String,
    pub rev: i32,
    pub paths: Vec<String>,
}

#[derive(JsObject)]
pub struct ContentListArtifactRevisionsInput {
    pub workspace_id: String,
    pub artifact_id: String,
}

pub(super) async fn list_artifacts(
    input: ContentListArtifactsInput,
) -> Result<Vec<ArtifactSummaryDto>, String> {
    let ContentListArtifactsInput {
        workspace_id,
        session_id,
    } = input;
    let resp = call_host_retryable(move |client| async move {
        client
            .artifact_service()
            .list_artifacts(ListArtifactsRequest {
                workspace_id,
                session_id: session_id.unwrap_or_default(),
                include_archived: true,
            })
            .await
    })
    .await?;
    Ok(resp.artifacts.into_iter().map(Into::into).collect())
}

pub(super) async fn restore_artifact_revision(
    input: ContentRestoreArtifactInput,
) -> Result<ArtifactSummaryDto, String> {
    let result = call_host(move |client| async move {
        client
            .artifact_service()
            .restore_artifact_revision(devcroft_protocol::v1::RestoreArtifactRevisionRequest {
                workspace_id: input.workspace_id,
                artifact_id: input.artifact_id,
                rev: input.rev,
                expected_rev: input.expected_rev,
                command_id: input.command_id,
            })
            .await
    })
    .await?;
    Ok(result.artifact.ok_or("missing restored artifact")?.into())
}

pub(super) async fn get_artifact(
    input: ContentGetArtifactInput,
) -> Result<ArtifactBodyDto, String> {
    let ContentGetArtifactInput {
        workspace_id,
        artifact_id,
        rev,
    } = input;
    let resp = call_host_retryable(move |client| async move {
        client
            .artifact_service()
            .get_artifact(GetArtifactRequest {
                workspace_id,
                artifact_id,
                rev,
            })
            .await
    })
    .await?;
    let artifact = resp.artifact.ok_or("missing artifact metadata")?;
    let revision = resp.revision.ok_or("missing artifact revision")?;
    let size_bytes = revision.content.len() as u32;
    let content = if artifact.mime_type == "image/svg+xml" {
        crate::media::convert(move || {
            let png = crate::mermaid::rasterize_svg(&revision.content)?;
            Ok(format!("data:image/png;base64,{png}"))
        })
        .await?
    } else if artifact.mime_type.starts_with("image/") {
        crate::media::image_url(artifact.mime_type.clone(), revision.content).await?
    } else {
        String::from_utf8(revision.content)
            .map_err(|_| "artifact contains non-UTF-8 content".to_owned())?
    };
    Ok(ArtifactBodyDto {
        artifact: artifact.into(),
        rev: revision.rev,
        content,
        size_bytes,
        title: revision.title,
        assets: revision
            .assets
            .into_iter()
            .map(|asset| ArtifactManifestEntryDto {
                sha256: revision
                    .asset_sha256
                    .get(&asset.logical_path)
                    .cloned()
                    .unwrap_or_default(),
                path: asset.logical_path,
                mime_type: asset.mime_type,
                size_bytes: asset.size_bytes,
            })
            .collect(),
    })
}

pub(super) async fn get_artifact_assets(
    input: ContentGetArtifactAssetsInput,
) -> Result<Vec<ArtifactPreviewAssetDto>, String> {
    let ContentGetArtifactAssetsInput {
        workspace_id,
        artifact_id,
        rev,
        paths,
        rasterize_svg,
    } = input;
    if paths.len() > devcroft_protocol::artifact_limits::MAX_ASSETS || rev < 1 {
        return Err("Artifact assets require a bounded list and an exact revision".to_owned());
    }
    call_host_retryable(move |client| async move {
        // These futures are owned by the stream. An error or timeout drops all
        // outstanding RPCs and queued conversions, without detached Tokio tasks.
        let jobs = paths.into_iter().enumerate().map(|(index, logical_path)| {
            let mut service = client.artifact_service();
            let request = GetArtifactAssetRequest {
                workspace_id: workspace_id.clone(),
                artifact_id: artifact_id.clone(),
                rev,
                logical_path,
            };
            async move {
                let response = service.get_artifact_asset(request).await?.into_inner();
                let asset = response
                    .asset
                    .ok_or_else(|| Status::internal("Missing artifact asset metadata"))?;
                let preview = crate::media::convert(move || {
                    let (mime_type, content_base64) =
                        if rasterize_svg && asset.mime_type == "image/svg+xml" {
                            (
                                "image/png".into(),
                                crate::mermaid::rasterize_svg(&response.content)?,
                            )
                        } else {
                            (asset.mime_type, STANDARD.encode(response.content))
                        };
                    Ok(ArtifactPreviewAssetDto {
                        path: asset.logical_path,
                        mime_type,
                        content_base64,
                    })
                })
                .await
                .map_err(Status::internal)?;
                Ok::<_, Status>((index, preview))
            }
        });
        let mut assets: Vec<_> = stream::iter(jobs).buffer_unordered(4).try_collect().await?;
        assets.sort_unstable_by_key(|(index, _)| *index);
        Ok(Response::new(
            assets.into_iter().map(|(_, asset)| asset).collect(),
        ))
    })
    .await
}

pub(super) async fn list_artifact_revisions(
    input: ContentListArtifactRevisionsInput,
) -> Result<Vec<ArtifactRevisionDto>, String> {
    let ContentListArtifactRevisionsInput {
        workspace_id,
        artifact_id,
    } = input;
    let resp = call_host_retryable(move |client| async move {
        client
            .artifact_service()
            .list_artifact_revisions(ListArtifactRevisionsRequest {
                workspace_id,
                artifact_id,
            })
            .await
    })
    .await?;
    Ok(resp
        .revisions
        .into_iter()
        .map(ArtifactRevisionDto::from)
        .collect())
}
