use std::io::Read;

use devcroft_next_protocol::v1::{
    ArtifactAsset, ArtifactUploadPart, GetArtifactAssetRequest, GetArtifactAssetResponse,
    UpsertArtifactRequest, artifact_upload_part::Part,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use tonic::{Status, Streaming};

use super::{require_session_artifact, revision_path_components};
use crate::{
    content::{
        ContentManager, open_regular_file_nofollow, parse_safe_rel_path,
        resolve_existing_file_path, sha256_hex,
    },
    error::{HostError, require_text},
};

const MAX_ASSETS: usize = 16;
const MAX_ASSET_BYTES: u32 = 2 * 1024 * 1024;
const MAX_TOTAL_ASSET_BYTES: u64 = 8 * 1024 * 1024;
const MAX_CHUNK_BYTES: usize = 256 * 1024;

pub(crate) struct UploadedAsset {
    pub(super) metadata: ArtifactAsset,
    pub(super) content: Vec<u8>,
    sha256: String,
}

pub(crate) async fn receive_artifact_upload(
    mut stream: Streaming<ArtifactUploadPart>,
) -> Result<(UpsertArtifactRequest, Vec<UploadedAsset>), Status> {
    let Some(Part::Header(header)) = stream.message().await?.and_then(|part| part.part) else {
        return Err(Status::invalid_argument(
            "artifact upload must begin with a header",
        ));
    };
    let request = header.artifact.ok_or_else(|| {
        Status::invalid_argument("artifact upload is missing publication metadata")
    })?;
    validate_manifest(&header.assets)?;
    let mut assets = Vec::with_capacity(header.assets.len());
    for metadata in header.assets {
        let mut content = Vec::with_capacity(metadata.size_bytes as usize);
        while content.len() < metadata.size_bytes as usize {
            let Some(Part::Chunk(chunk)) = stream.message().await?.and_then(|part| part.part)
            else {
                return Err(Status::invalid_argument(
                    "artifact upload ended before an asset was complete",
                ));
            };
            if chunk.is_empty()
                || chunk.len() > MAX_CHUNK_BYTES
                || content.len() + chunk.len() > metadata.size_bytes as usize
            {
                return Err(Status::invalid_argument(
                    "invalid artifact asset chunk size",
                ));
            }
            content.extend_from_slice(&chunk);
        }
        assets.push(UploadedAsset::new(metadata, content));
    }
    if stream.message().await?.is_some() {
        return Err(Status::invalid_argument(
            "unexpected data after the artifact asset manifest",
        ));
    }
    assets.sort_unstable_by(|left, right| {
        left.metadata.logical_path.cmp(&right.metadata.logical_path)
    });
    Ok((request, assets))
}

pub(crate) fn prepare_artifact_assets(
    assets: Vec<(ArtifactAsset, Vec<u8>)>,
) -> Result<Vec<UploadedAsset>, HostError> {
    let (manifest, contents): (Vec<_>, Vec<_>) = assets.into_iter().unzip();
    validate_manifest(&manifest)?;
    let mut prepared = manifest
        .into_iter()
        .zip(contents)
        .map(|(asset, content)| UploadedAsset::new(asset, content))
        .collect::<Vec<_>>();
    prepared.sort_unstable_by(|left, right| {
        left.metadata.logical_path.cmp(&right.metadata.logical_path)
    });
    Ok(prepared)
}

fn validate_manifest(assets: &[ArtifactAsset]) -> Result<(), HostError> {
    if assets.len() > MAX_ASSETS
        || assets
            .iter()
            .map(|asset| u64::from(asset.size_bytes))
            .sum::<u64>()
            > MAX_TOTAL_ASSET_BYTES
    {
        return Err(HostError::InvalidArgument(
            "artifact assets must fit within 16 files and 8 MiB total".to_owned(),
        ));
    }
    let mut paths = std::collections::HashSet::new();
    for asset in assets {
        validate_logical_path(&asset.logical_path)?;
        if !paths.insert(asset.logical_path.to_ascii_lowercase()) {
            return Err(HostError::InvalidArgument(
                "duplicate artifact asset path".to_owned(),
            ));
        }
        if asset.size_bytes > MAX_ASSET_BYTES {
            return Err(HostError::InvalidArgument(
                "each artifact asset must fit in 2 MiB".to_owned(),
            ));
        }
        let extension = asset
            .logical_path
            .rsplit_once('.')
            .map(|(_, suffix)| suffix.to_ascii_lowercase());
        if !matches!(
            (extension.as_deref(), asset.mime_type.as_str()),
            (Some("png"), "image/png")
                | (Some("jpg" | "jpeg"), "image/jpeg")
                | (Some("gif"), "image/gif")
                | (Some("webp"), "image/webp")
                | (Some("avif"), "image/avif")
                | (Some("svg"), "image/svg+xml")
                | (Some("css"), "text/css")
                | (Some("js" | "mjs"), "text/javascript")
                | (Some("json"), "application/json")
                | (Some("woff"), "font/woff")
                | (Some("woff2"), "font/woff2")
        ) {
            return Err(HostError::InvalidArgument(format!(
                "unsupported MIME type or extension for artifact asset '{}'",
                asset.logical_path
            )));
        }
    }
    Ok(())
}

fn validate_logical_path(path: &str) -> Result<(), HostError> {
    if path.len() > 240
        || !path
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"/-_.".contains(&byte))
        || parse_safe_rel_path(path)?.join("/") != path
    {
        return Err(HostError::InvalidArgument(
            "artifact asset path must be a canonical relative path of up to 240 ASCII characters"
                .to_owned(),
        ));
    }
    Ok(())
}

impl UploadedAsset {
    fn new(metadata: ArtifactAsset, content: Vec<u8>) -> Self {
        Self {
            sha256: sha256_hex(&content),
            metadata,
            content,
        }
    }

    pub(super) fn receipt_payload(&self) -> Value {
        json!({
            "logical_path": self.metadata.logical_path,
            "mime_type": self.metadata.mime_type,
            "sha256": self.sha256,
        })
    }

    pub(super) fn insert_manifest_entry(
        &self,
        conn: &Connection,
        artifact_id: &str,
        rev: i32,
        slot: u32,
    ) -> Result<(), HostError> {
        conn.execute(
            "INSERT INTO artifact_revision_assets
                (artifact_id, rev, logical_path, mime_type, size_bytes, content_sha256, storage_slot)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![artifact_id, rev, self.metadata.logical_path, self.metadata.mime_type,
                self.metadata.size_bytes, self.sha256, slot],
        )?;
        Ok(())
    }
}

pub(super) fn load_manifest(
    conn: &Connection,
    artifact_id: &str,
    rev: i32,
) -> Result<Vec<ArtifactAsset>, HostError> {
    let mut statement = conn.prepare(
        "SELECT logical_path, mime_type, size_bytes FROM artifact_revision_assets
         WHERE artifact_id = ?1 AND rev = ?2 ORDER BY logical_path",
    )?;
    Ok(statement
        .query_map(params![artifact_id, rev], |row| {
            Ok(ArtifactAsset {
                logical_path: row.get(0)?,
                mime_type: row.get(1)?,
                size_bytes: row.get(2)?,
            })
        })?
        .collect::<Result<_, _>>()?)
}

impl ContentManager {
    pub fn get_artifact_asset(
        &self,
        req: &GetArtifactAssetRequest,
    ) -> Result<GetArtifactAssetResponse, HostError> {
        self.get_scoped_artifact_asset(req, None)
    }

    pub(crate) fn get_scoped_artifact_asset(
        &self,
        req: &GetArtifactAssetRequest,
        session_id: Option<&str>,
    ) -> Result<GetArtifactAssetResponse, HostError> {
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let artifact_id = require_text(&req.artifact_id, "artifact_id is required")?;
        if req.rev <= 0 {
            return Err(HostError::InvalidArgument(
                "asset reads require a positive revision".to_owned(),
            ));
        }
        validate_logical_path(&req.logical_path)?;
        let ws = self.registry.open(workspace_id)?;
        ws.with_conn(|conn| {
            if let Some(session_id) = session_id {
                require_session_artifact(conn, session_id, artifact_id, None)?;
            }
            let (body_path, asset, sha256, slot): (String, ArtifactAsset, String, u32) = conn
                .query_row(
                    "SELECT storage_rel_path, mime_type, size_bytes, content_sha256, storage_slot
                 FROM artifact_revision_assets JOIN artifact_revisions USING (artifact_id, rev)
                 WHERE artifact_id = ?1 AND rev = ?2 AND logical_path = ?3",
                    params![artifact_id, req.rev, req.logical_path],
                    |row| {
                        Ok((
                            row.get(0)?,
                            ArtifactAsset {
                                logical_path: req.logical_path.clone(),
                                mime_type: row.get(1)?,
                                size_bytes: row.get(2)?,
                            },
                            row.get(3)?,
                            row.get(4)?,
                        ))
                    },
                )
                .optional()?
                .ok_or_else(|| {
                    HostError::NotFound(format!(
                        "asset '{}' was not found in revision {} of artifact '{artifact_id}'",
                        req.logical_path, req.rev
                    ))
                })?;
            if asset.size_bytes > MAX_ASSET_BYTES || slot >= MAX_ASSETS as u32 {
                return Err(HostError::FailedPrecondition(
                    "artifact asset manifest is invalid".to_owned(),
                ));
            }
            let mut components = revision_path_components(&body_path, artifact_id)?;
            components[3] = format!("asset-{slot}");
            let path = resolve_existing_file_path(&ws, ws.workspace_dir(), &components)?;
            let mut content = Vec::new();
            open_regular_file_nofollow(&path)?
                .take(u64::from(asset.size_bytes) + 1)
                .read_to_end(&mut content)?;
            if content.len() != asset.size_bytes as usize || sha256_hex(&content) != sha256 {
                return Err(HostError::FailedPrecondition(
                    "stored artifact asset differs from its manifest".to_owned(),
                ));
            }
            Ok(GetArtifactAssetResponse {
                asset: Some(asset),
                content,
            })
        })
    }
}
