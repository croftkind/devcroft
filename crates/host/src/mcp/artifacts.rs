use base64::{Engine, engine::general_purpose::STANDARD};
use devcroft_next_protocol::v1::{
    ArtifactAsset, ArtifactRecord, GetArtifactAssetRequest, GetArtifactRequest,
    GetArtifactResponse, ListArtifactsRequest, UpsertArtifactRequest,
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};

use super::McpAttemptContext;
use crate::{
    content::{ContentManager, prepare_artifact_assets},
    error::HostError,
};

pub(super) fn tool_schema(name: &str) -> Value {
    let string = json!({"type": "string"});
    let (description, properties, required) = match name {
        "list_artifacts" => (
            "List current workspace artifacts, restricted to linked artifacts in a session.",
            json!({"include_archived": {"type": "boolean", "default": false}}),
            json!([]),
        ),
        "read_artifact" => (
            "Read a Markdown or HTML artifact revision and its asset manifest. Omit rev for the latest revision.",
            json!({"artifact_id": string, "rev": {"type": "integer", "minimum": 0}}),
            json!(["artifact_id"]),
        ),
        "read_artifact_asset" => (
            "Read an exact revision's asset by logical path. Returns its MIME type and base64 content.",
            json!({"artifact_id": string, "rev": {"type": "integer", "minimum": 1}, "logical_path": string}),
            json!(["artifact_id", "rev", "logical_path"]),
        ),
        "create_artifact" | "update_artifact" => {
            let mut properties = json!({
                "title": string,
                "mime_type": {"enum": ["text/markdown", "text/html"]},
                "summary": string,
                "content": string,
                "assets": {"type": "array", "maxItems": 16, "items": {
                    "type": "object",
                    "properties": {"logical_path": string, "mime_type": string, "content_base64": string},
                    "required": ["logical_path", "mime_type", "content_base64"],
                    "additionalProperties": false
                }},
                "tool_call_id": {"type": "string", "description": "Reuse this ID to retry the same publication."}
            });
            let mut required = vec!["title", "mime_type", "content"];
            let description = if name == "update_artifact" {
                properties["artifact_id"] = string;
                properties["expected_rev"] = json!({"type": "integer", "minimum": 1});
                required.extend(["artifact_id", "expected_rev"]);
                "Revise an artifact produced by this session. Send the complete body and asset manifest. Use the returned chat_markdown for screenshots in replies."
            } else {
                "Create a Markdown or HTML artifact in this session. To share a screenshot, include a PNG, JPEG, GIF or WebP asset (up to 2 MiB) and paste its returned chat_markdown into your reply."
            };
            (description, properties, json!(required))
        }
        _ => unreachable!("unknown artifact tool"),
    };
    json!({"name": name, "description": description, "inputSchema": {
        "type": "object", "properties": properties, "required": required, "additionalProperties": false,
    }})
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListInput {
    #[serde(default)]
    include_archived: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadInput {
    artifact_id: String,
    #[serde(default)]
    rev: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadAssetInput {
    artifact_id: String,
    rev: i32,
    logical_path: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PublishInput {
    #[serde(default)]
    artifact_id: String,
    #[serde(default)]
    expected_rev: i32,
    title: String,
    mime_type: String,
    #[serde(default)]
    summary: String,
    content: String,
    #[serde(default)]
    assets: Vec<PublishAssetInput>,
    #[serde(rename = "tool_call_id")]
    _tool_call_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PublishAssetInput {
    logical_path: String,
    mime_type: String,
    content_base64: String,
}

fn parse_input<T: DeserializeOwned>(args: &Value) -> Result<T, HostError> {
    T::deserialize(args).map_err(|err| HostError::InvalidArgument(err.to_string()))
}

pub(super) fn execute(
    content: &ContentManager,
    ctx: &McpAttemptContext,
    tool_name: &str,
    args: &Value,
    command_id: String,
) -> Result<Value, HostError> {
    let session_id = if matches!(ctx.conversation_kind.as_str(), "pr_review") {
        None
    } else {
        Some(
            ctx.session_id
                .as_deref()
                .filter(|id| !id.is_empty())
                .ok_or_else(|| {
                    HostError::FailedPrecondition(
                        "artifact tool requires a session-scoped attempt".to_owned(),
                    )
                })?,
        )
    };
    match tool_name {
        "list_artifacts" => {
            let input: ListInput = parse_input(args)?;
            let result = content.list_artifacts(&ListArtifactsRequest {
                workspace_id: ctx.workspace_id.clone(),
                session_id: session_id.unwrap_or_default().to_owned(),
                include_archived: input.include_archived,
            })?;
            Ok(
                json!({"artifacts": result.artifacts.iter().map(artifact_json).collect::<Vec<_>>() }),
            )
        }
        "read_artifact" => {
            let input: ReadInput = parse_input(args)?;
            let response = content.get_scoped_artifact(
                &GetArtifactRequest {
                    workspace_id: ctx.workspace_id.clone(),
                    artifact_id: input.artifact_id,
                    rev: input.rev,
                },
                session_id,
            )?;
            Ok(revision_json(response, true))
        }
        "read_artifact_asset" => {
            let input: ReadAssetInput = parse_input(args)?;
            let response = content.get_scoped_artifact_asset(
                &GetArtifactAssetRequest {
                    workspace_id: ctx.workspace_id.clone(),
                    artifact_id: input.artifact_id,
                    rev: input.rev,
                    logical_path: input.logical_path,
                },
                session_id,
            )?;
            let asset = response
                .asset
                .expect("asset read returns its manifest entry");
            Ok(
                json!({"asset": asset_json(&asset), "content_base64": STANDARD.encode(response.content)}),
            )
        }
        "create_artifact" | "update_artifact" => {
            let input: PublishInput = parse_input(args)?;
            if tool_name == "create_artifact"
                && (args.get("artifact_id").is_some() || args.get("expected_rev").is_some())
            {
                return Err(HostError::InvalidArgument(
                    "artifact_id and expected_rev belong to update_artifact".to_owned(),
                ));
            }
            if tool_name == "update_artifact"
                && (input.artifact_id.trim().is_empty() || input.expected_rev < 1)
            {
                return Err(HostError::InvalidArgument(
                    "artifact_id and a positive expected_rev are required".to_owned(),
                ));
            }
            let assets = input
                .assets
                .into_iter()
                .map(|asset| {
                    let bytes = STANDARD.decode(asset.content_base64).map_err(|_| {
                        HostError::InvalidArgument(format!(
                            "asset '{}' must contain valid base64",
                            asset.logical_path
                        ))
                    })?;
                    let metadata = ArtifactAsset {
                        logical_path: asset.logical_path,
                        mime_type: asset.mime_type,
                        size_bytes: bytes.len() as u32,
                    };
                    Ok((metadata, bytes))
                })
                .collect::<Result<_, HostError>>()?;
            let response = content.upsert_agent_artifact(
                UpsertArtifactRequest {
                    command_id,
                    workspace_id: ctx.workspace_id.clone(),
                    artifact_id: input.artifact_id,
                    title: input.title,
                    mime_type: input.mime_type,
                    summary: input.summary,
                    content: input.content.into_bytes(),
                    expected_rev: input.expected_rev,
                    ..Default::default()
                },
                prepare_artifact_assets(assets)?,
                &ctx.conversation_id,
                &ctx.attempt_id,
                session_id,
            )?;
            Ok(revision_json(response, false))
        }
        _ => unreachable!("unknown artifact tool"),
    }
}

fn artifact_json(artifact: &ArtifactRecord) -> Value {
    json!({
        "artifact_id": artifact.artifact_id, "workspace_id": artifact.workspace_id,
        "title": artifact.title, "mime_type": artifact.mime_type, "latest_rev": artifact.latest_rev,
        "created_by_conversation_id": artifact.created_by_conversation_id,
        "created_at_ms": artifact.created_at_ms, "updated_at_ms": artifact.updated_at_ms,
        "archived_at_ms": artifact.archived_at_ms,
    })
}

fn asset_json(asset: &ArtifactAsset) -> Value {
    json!({"logical_path": asset.logical_path, "mime_type": asset.mime_type, "size_bytes": asset.size_bytes})
}

fn revision_json(response: GetArtifactResponse, include_body: bool) -> Value {
    let artifact = response.artifact.expect("publication returns the artifact");
    let revision = response.revision.expect("publication returns the revision");
    let author = revision.author.expect("revision resolves its author");
    let mut entry = json!({
        "rev": revision.rev, "summary": revision.summary, "created_at_ms": revision.created_at_ms,
        "author": {"kind": author.kind, "conversation_id": author.conversation_id, "attempt_id": author.attempt_id},
        "assets": revision.assets.iter().map(|asset| {
            let mut value = asset_json(asset);
            if matches!(asset.mime_type.as_str(), "image/png" | "image/jpeg" | "image/gif" | "image/webp") {
                value["chat_markdown"] = json!(format!(
                    "![{}](devcroft:artifact/{}/{}/{})",
                    asset.logical_path.rsplit('/').next().unwrap_or_default(),
                    artifact.artifact_id, revision.rev, asset.logical_path
                ));
            }
            value
        }).collect::<Vec<_>>(),
    });
    if include_body {
        entry["content"] =
            json!(String::from_utf8(revision.content).expect("validated artifact body"));
    }
    json!({"artifact": artifact_json(&artifact), "revision": entry})
}
