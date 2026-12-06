use std::{
    collections::HashSet,
    fs,
    io::{Read, Write},
};

use devcroft_next_protocol::v1::{
    ArchiveArtifactRequest, ArtifactRecord, ArtifactRevisionAuthor, ArtifactRevisionRecord,
    ArtifactRevisionSummary, CleanupArtifact, GetArtifactRequest, GetArtifactResponse,
    LinkTaskArtifactRequest, LinkTaskArtifactResponse, ListArtifactRevisionsRequest,
    ListArtifactRevisionsResponse, ListArtifactsRequest, ListArtifactsResponse,
    UpsertArtifactRequest,
};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use super::{
    ContentManager, ensure_root_dir_safe, open_regular_file_nofollow, parse_safe_rel_path,
    resolve_existing_file_path, sha256_hex,
};
use crate::{
    db::{WorkspaceDb, append_stream_event, insert_receipt, lookup_receipt},
    error::{HostError, hash_payload, now_ms, require_text},
};

mod anchors;
mod assets;
pub(crate) use anchors::{
    MessageAnchor, extract_prompt_attachments, materialize_file_attachments, parse_message_anchors,
    prompt_with_artifact_anchors, validate_artifact_anchor, validate_provider_attachments,
};
use assets::{UploadedAsset, load_manifest};
pub(crate) use assets::{prepare_artifact_assets, receive_artifact_upload};

const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;
const MAX_METADATA_BYTES: usize = 4096;
const STAGING_PREFIX: &str = ".stage-";
const ARTIFACT_COLUMNS: &str = "artifact_id, title, mime_type, latest_rev,
    created_by_conversation_id, created_at_ms, updated_at_ms, archived_at_ms";

#[derive(Deserialize, Serialize)]
struct PublicationReceipt {
    artifact_id: String,
    rev: i32,
}

#[derive(Clone, Copy)]
pub(crate) enum TaskArtifactRelation {
    Produced,
    Consumed,
}

impl TaskArtifactRelation {
    fn as_str(self) -> &'static str {
        match self {
            Self::Produced => "produced",
            Self::Consumed => "consumed",
        }
    }
}

impl ContentManager {
    pub fn list_artifacts(
        &self,
        req: &ListArtifactsRequest,
    ) -> Result<ListArtifactsResponse, HostError> {
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let task_id = req.task_id.trim();
        let ws = self.registry.open(workspace_id)?;
        ws.with_conn(|conn| {
            let mut statement = conn.prepare(&format!(
                "SELECT {ARTIFACT_COLUMNS} FROM artifacts
                 WHERE (?2 OR archived_at_ms IS NULL)
                   AND (?1 = '' OR EXISTS (
                    SELECT 1 FROM task_artifacts
                    WHERE task_artifacts.artifact_id = artifacts.artifact_id AND task_id = ?1
                 ))
                 ORDER BY updated_at_ms DESC, artifact_id"
            ))?;
            let artifacts = statement
                .query_map(params![task_id, req.include_archived], |row| {
                    map_artifact(row, workspace_id)
                })?
                .collect::<Result<_, _>>()?;
            Ok(ListArtifactsResponse { artifacts })
        })
    }

    pub fn get_artifact(&self, req: &GetArtifactRequest) -> Result<GetArtifactResponse, HostError> {
        self.get_scoped_artifact(req, None)
    }

    pub(crate) fn get_scoped_artifact(
        &self,
        req: &GetArtifactRequest,
        task_id: Option<&str>,
    ) -> Result<GetArtifactResponse, HostError> {
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let artifact_id = require_text(&req.artifact_id, "artifact_id is required")?;
        if req.rev < 0 {
            return Err(HostError::InvalidArgument(
                "rev must be nonnegative".to_owned(),
            ));
        }
        let ws = self.registry.open(workspace_id)?;
        ws.with_conn(|conn| {
            if let Some(task_id) = task_id {
                require_task_artifact(conn, task_id, artifact_id, None)?;
            }
            read_artifact(&ws, conn, artifact_id, req.rev)
        })
    }

    pub fn list_artifact_revisions(
        &self,
        req: &ListArtifactRevisionsRequest,
    ) -> Result<ListArtifactRevisionsResponse, HostError> {
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let artifact_id = require_text(&req.artifact_id, "artifact_id is required")?;
        let ws = self.registry.open(workspace_id)?;
        ws.with_conn(|conn| {
            load_artifact(conn, workspace_id, artifact_id)?;
            let mut statement = conn.prepare(
                "SELECT rev, summary, created_at_ms, author_kind, author_conversation_id,
                        author_attempt_id FROM artifact_revisions
                 WHERE artifact_id = ?1 ORDER BY rev DESC",
            )?;
            let revisions = statement
                .query_map([artifact_id], |row| {
                    Ok(ArtifactRevisionSummary {
                        rev: row.get(0)?,
                        summary: row.get(1)?,
                        created_at_ms: row.get(2)?,
                        author: Some(map_author(row, 3)?),
                    })
                })?
                .collect::<Result<_, _>>()?;
            Ok(ListArtifactRevisionsResponse { revisions })
        })
    }

    pub fn upsert_artifact(
        &self,
        req: UpsertArtifactRequest,
    ) -> Result<GetArtifactResponse, HostError> {
        self.upsert_artifact_with_assets(req, Vec::new())
    }

    pub(crate) fn upsert_artifact_with_assets(
        &self,
        req: UpsertArtifactRequest,
        assets: Vec<UploadedAsset>,
    ) -> Result<GetArtifactResponse, HostError> {
        self.publish_artifact(
            req,
            assets,
            ArtifactRevisionAuthor {
                kind: "user".to_owned(),
                ..Default::default()
            },
            None,
        )
    }

    pub(crate) fn upsert_agent_artifact(
        &self,
        mut req: UpsertArtifactRequest,
        assets: Vec<UploadedAsset>,
        conversation_id: &str,
        attempt_id: &str,
        task_id: Option<&str>,
    ) -> Result<GetArtifactResponse, HostError> {
        req.created_by_conversation_id = if req.artifact_id.trim().is_empty() {
            conversation_id.to_owned()
        } else {
            String::new()
        };
        self.publish_artifact(
            req,
            assets,
            ArtifactRevisionAuthor {
                kind: "agent".to_owned(),
                conversation_id: conversation_id.to_owned(),
                attempt_id: attempt_id.to_owned(),
            },
            task_id,
        )
    }

    fn publish_artifact(
        &self,
        req: UpsertArtifactRequest,
        assets: Vec<UploadedAsset>,
        author: ArtifactRevisionAuthor,
        task_id: Option<&str>,
    ) -> Result<GetArtifactResponse, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?;
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let title = require_text(&req.title, "title is required")?;
        let mime_type = req.mime_type.trim();
        let artifact_id = req.artifact_id.trim();
        let producer_id = req.created_by_conversation_id.trim();
        let creating = artifact_id.is_empty();
        if !matches!(mime_type, "text/markdown" | "text/html") {
            return Err(HostError::InvalidArgument(
                "artifact MIME type must be text/markdown or text/html".to_owned(),
            ));
        }
        if title.len() > MAX_METADATA_BYTES || req.summary.len() > MAX_METADATA_BYTES {
            return Err(HostError::InvalidArgument(
                "artifact title and summary must fit in 4096 bytes each".to_owned(),
            ));
        }
        if req.content.len() > MAX_BODY_BYTES || std::str::from_utf8(&req.content).is_err() {
            return Err(HostError::InvalidArgument(
                "artifact body must be UTF-8 and fit in 2 MiB".to_owned(),
            ));
        }
        if (creating && req.expected_rev != 0) || (!creating && req.expected_rev < 1) {
            return Err(HostError::InvalidArgument(
                "expected_rev must be zero to create an artifact and positive to update it"
                    .to_owned(),
            ));
        }
        let mut payload = json!({
            "artifact_id": artifact_id,
            "expected_rev": req.expected_rev,
            "title": title,
            "mime_type": mime_type,
            "summary": req.summary,
            "content_sha256": sha256_hex(&req.content),
            "created_by_conversation_id": producer_id,
        });
        if !assets.is_empty() {
            payload["assets"] = json!(
                assets
                    .iter()
                    .map(UploadedAsset::receipt_payload)
                    .collect::<Vec<_>>()
            );
        }
        if author.kind == "agent" {
            payload["author"] = json!({
                "conversation_id": author.conversation_id,
                "attempt_id": author.attempt_id,
                "task_id": task_id,
            });
        }
        let payload_hash = hash_payload(&payload);
        let ws = self.registry.open(workspace_id)?;
        let (response, _) = self.workspaces.with_command_lock(workspace_id, command_id, || ws.with_tx_post_commit(
            |tx| {
                if let Some(receipt) = lookup_receipt(tx, command_id, "upsert_artifact", &payload_hash)? {
                    let receipt: PublicationReceipt = serde_json::from_str(&receipt)?;
                    let response = read_artifact(&ws, tx, &receipt.artifact_id, receipt.rev)?;
                    return Ok((response, None));
                }

                let now = now_ms();
                let mut artifact = if creating {
                    if !producer_id.is_empty() {
                        let producer_exists = tx
                            .query_row(
                                "SELECT 1 FROM conversations WHERE conversation_id = ?1",
                                [producer_id],
                                |_| Ok(()),
                            )
                            .optional()?
                            .is_some();
                        if !producer_exists {
                            return Err(HostError::NotFound(format!(
                                "conversation '{producer_id}' was not found in workspace '{workspace_id}'"
                            )));
                        }
                    }
                    ArtifactRecord {
                        artifact_id: format!("art-{}", Uuid::new_v4().simple()),
                        workspace_id: workspace_id.to_owned(),
                        mime_type: mime_type.to_owned(),
                        created_by_conversation_id: producer_id.to_owned(),
                        created_at_ms: now,
                        ..Default::default()
                    }
                } else {
                    if let Some(task_id) = task_id {
                        require_task_artifact(tx, task_id, artifact_id, Some(TaskArtifactRelation::Produced))?;
                    }
                    let existing = load_artifact(tx, workspace_id, artifact_id)?;
                    if existing.latest_rev != req.expected_rev {
                        return Err(HostError::FailedPrecondition(format!(
                            "expected artifact revision {} but latest is {}",
                            req.expected_rev, existing.latest_rev
                        )));
                    }
                    if existing.mime_type != mime_type {
                        return Err(HostError::InvalidArgument(
                            "artifact MIME type is fixed at creation".to_owned(),
                        ));
                    }
                    if !producer_id.is_empty() && existing.created_by_conversation_id != producer_id {
                        return Err(HostError::InvalidArgument(
                            "artifact producer is fixed at creation".to_owned(),
                        ));
                    }
                    existing
                };
                let rev = artifact.latest_rev.checked_add(1).ok_or_else(|| {
                    HostError::FailedPrecondition("artifact revision limit reached".to_owned())
                })?;
                let storage_rel_path =
                    publish_revision(&ws, &artifact.artifact_id, creating, &req.content, &assets)?;
                artifact.latest_rev = rev;
                artifact.title = title.to_owned();
                artifact.updated_at_ms = now;
                if creating {
                    tx.execute(
                        "INSERT INTO artifacts
                            (artifact_id, title, mime_type, latest_rev, created_by_conversation_id,
                             created_at_ms, updated_at_ms)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
                        params![
                            artifact.artifact_id,
                            artifact.title,
                            artifact.mime_type,
                            rev,
                            (!producer_id.is_empty()).then_some(producer_id),
                            now,
                        ],
                    )?;
                } else {
                    tx.execute(
                        "UPDATE artifacts SET title = ?2, latest_rev = ?3, updated_at_ms = ?4
                         WHERE artifact_id = ?1",
                        params![artifact.artifact_id, artifact.title, rev, now],
                    )?;
                }
                tx.execute(
                    "INSERT INTO artifact_revisions (artifact_id, rev, storage_rel_path, summary,
                         created_at_ms, author_kind, author_conversation_id, author_attempt_id)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![artifact.artifact_id, rev, storage_rel_path, req.summary, now,
                        author.kind, author.conversation_id, author.attempt_id],
                )?;
                for (slot, asset) in assets.iter().enumerate() {
                    asset.insert_manifest_entry(tx, &artifact.artifact_id, rev, slot as u32)?;
                }
                if let Some(task_id) = task_id {
                    link_task_artifact_in_tx(tx, task_id, &artifact.artifact_id, TaskArtifactRelation::Produced, now)?;
                }
                let receipt = PublicationReceipt {
                    artifact_id: artifact.artifact_id.clone(),
                    rev,
                };
                insert_receipt(
                    tx,
                    command_id,
                    "upsert_artifact",
                    &payload_hash,
                    &serde_json::to_string(&receipt)?,
                )?;
                let event = append_stream_event(
                    tx,
                    &format!("workspace:{workspace_id}"),
                    "artifact_published",
                    &json!({"workspace_id": workspace_id, "artifact_id": artifact.artifact_id, "rev": rev, "task_id": task_id}),
                )?;
                let revision = ArtifactRevisionRecord {
                    artifact_id: artifact.artifact_id.clone(),
                    rev,
                    storage_rel_path,
                    summary: req.summary,
                    content: req.content,
                    created_at_ms: now,
                    author: Some(author),
                    assets: assets.into_iter().map(|asset| asset.metadata).collect(),
                };
                Ok((
                    GetArtifactResponse {
                        artifact: Some(artifact),
                        revision: Some(revision),
                    },
                    Some(event),
                ))
            },
            |(_, event)| {
                if let Some(event) = event {
                    self.events.publish_workspace(workspace_id, event.clone());
                }
                Ok(())
            },
        ))?;
        Ok(response)
    }

    pub fn link_task_artifact(
        &self,
        req: LinkTaskArtifactRequest,
    ) -> Result<LinkTaskArtifactResponse, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?;
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let task_id = require_text(&req.task_id, "task_id is required")?;
        let artifact_id = require_text(&req.artifact_id, "artifact_id is required")?;
        let relation = match req.relation.as_str() {
            "produced" => TaskArtifactRelation::Produced,
            "consumed" => TaskArtifactRelation::Consumed,
            _ => {
                return Err(HostError::InvalidArgument(
                    "relation must be produced or consumed".to_owned(),
                ));
            }
        };
        let payload =
            json!({"task_id": task_id, "artifact_id": artifact_id, "relation": relation.as_str()});
        let payload_hash = hash_payload(&payload);
        let ws = self.registry.open(workspace_id)?;
        ws.with_tx_post_commit(
            |tx| {
                if lookup_receipt(tx, command_id, "link_task_artifact", &payload_hash)?.is_some() {
                    return Ok(None);
                }
                let inserted =
                    link_task_artifact_in_tx(tx, task_id, artifact_id, relation, now_ms())?;
                insert_receipt(tx, command_id, "link_task_artifact", &payload_hash, "{}")?;
                if inserted {
                    let event = append_stream_event(
                        tx,
                        &format!("workspace:{workspace_id}"),
                        "artifact_linked",
                        &payload,
                    )?;
                    Ok(Some(event))
                } else {
                    Ok(None)
                }
            },
            |event| {
                if let Some(event) = event {
                    self.events.publish_workspace(workspace_id, event.clone());
                }
                Ok(())
            },
        )?;
        Ok(LinkTaskArtifactResponse { linked: true })
    }

    pub fn archive_artifact(
        &self,
        req: ArchiveArtifactRequest,
    ) -> Result<ArtifactRecord, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?;
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let artifact_id = require_text(&req.artifact_id, "artifact_id is required")?;
        let payload_hash = hash_payload(&json!({"artifact_id": artifact_id}));
        let ws = self.registry.open(workspace_id)?;
        let (artifact, _) = ws.with_tx_post_commit(
            |tx| {
                let replayed =
                    lookup_receipt(tx, command_id, "archive_artifact", &payload_hash)?.is_some();
                let mut artifact = load_artifact(tx, workspace_id, artifact_id)?;
                if replayed {
                    return Ok((artifact, None));
                }

                let event = if artifact.archived_at_ms.is_none() {
                    let archived_at_ms = now_ms();
                    tx.execute(
                        "UPDATE artifacts SET archived_at_ms = ?2, updated_at_ms = ?2
                         WHERE artifact_id = ?1",
                        params![artifact_id, archived_at_ms],
                    )?;
                    artifact.archived_at_ms = Some(archived_at_ms);
                    artifact.updated_at_ms = archived_at_ms;
                    Some(append_stream_event(
                        tx,
                        &format!("workspace:{workspace_id}"),
                        "artifact_archived",
                        &json!({
                            "workspace_id": workspace_id,
                            "artifact_id": artifact_id,
                            "archived_at_ms": archived_at_ms,
                        }),
                    )?)
                } else {
                    None
                };
                insert_receipt(tx, command_id, "archive_artifact", &payload_hash, "{}")?;
                Ok((artifact, event))
            },
            |(_, event)| {
                if let Some(event) = event {
                    self.events.publish_workspace(workspace_id, event.clone());
                }
                Ok(())
            },
        )?;
        Ok(artifact)
    }

    pub(crate) fn recover_artifact_storage(&self) -> Result<(), HostError> {
        for ws in self.registry.scan_workspaces()?.opened {
            if let Err(error) = remove_unpublished_revisions(&ws) {
                eprintln!(
                    "Recover artifacts for workspace '{}': {error}",
                    ws.workspace_id()
                );
            }
        }
        Ok(())
    }
}

pub(crate) fn cleanup_artifacts(
    conn: &Connection,
    task_id: Option<&str>,
    conversation_id: Option<&str>,
) -> Result<Vec<CleanupArtifact>, HostError> {
    let mut statement = conn.prepare(
        "SELECT a.artifact_id, a.title
         FROM artifacts a
         JOIN conversations c ON a.created_by_conversation_id = c.conversation_id
         WHERE (c.task_id = ?1 OR c.conversation_id = ?2)
           AND NOT EXISTS (
               SELECT 1 FROM task_artifacts ta WHERE ta.artifact_id = a.artifact_id
               AND (?1 IS NULL OR ta.task_id != ?1)
           )
         ORDER BY a.title, a.artifact_id",
    )?;
    Ok(statement
        .query_map(params![task_id, conversation_id], |row| {
            Ok(CleanupArtifact {
                artifact_id: row.get(0)?,
                title: row.get(1)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?)
}

pub(crate) fn delete_artifacts_in_tx(
    conn: &Connection,
    artifacts: &[CleanupArtifact],
) -> Result<(), HostError> {
    for artifact in artifacts {
        conn.execute(
            "DELETE FROM artifacts WHERE artifact_id = ?1",
            params![artifact.artifact_id],
        )?;
    }
    Ok(())
}

pub(crate) fn remove_deleted_artifact_storage(ws: &WorkspaceDb, artifacts: &[CleanupArtifact]) {
    let root = ws.workspace_dir().join("artifacts");
    if artifacts.is_empty() || ensure_root_dir_safe(ws, &root).is_err() {
        return;
    }
    for artifact in artifacts {
        if !is_generated_name(&artifact.artifact_id, "art-") {
            continue;
        }
        // Host-generated artifact IDs cannot be reused. Recovery sweeps any unreferenced
        // revisions left behind if the host exits or file removal fails after commit.
        if let Err(error) = fs::remove_dir_all(root.join(&artifact.artifact_id))
            && error.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!(
                "Remove deleted artifact '{}': {error}",
                artifact.artifact_id
            );
        }
    }
}

pub(crate) fn link_task_artifact_in_tx(
    tx: &Connection,
    task_id: &str,
    artifact_id: &str,
    relation: TaskArtifactRelation,
    created_at_ms: i64,
) -> Result<bool, HostError> {
    let (task_exists, artifact_exists): (bool, bool) = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM tasks WHERE task_id = ?1),
                EXISTS (SELECT 1 FROM artifacts WHERE artifact_id = ?2)",
        params![task_id, artifact_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if !task_exists {
        return Err(HostError::NotFound(format!(
            "task '{task_id}' was not found in the workspace"
        )));
    }
    if !artifact_exists {
        return Err(HostError::NotFound(format!(
            "artifact '{artifact_id}' was not found in the workspace"
        )));
    }
    Ok(tx.execute(
        "INSERT INTO task_artifacts (task_id, artifact_id, relation, created_at_ms)
         VALUES (?1, ?2, ?3, ?4) ON CONFLICT (task_id, artifact_id, relation) DO NOTHING",
        params![task_id, artifact_id, relation.as_str(), created_at_ms],
    )? > 0)
}

fn require_task_artifact(
    conn: &Connection,
    task_id: &str,
    artifact_id: &str,
    relation: Option<TaskArtifactRelation>,
) -> Result<(), HostError> {
    let linked: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM task_artifacts WHERE task_id = ?1 AND artifact_id = ?2
                        AND (?3 IS NULL OR relation = ?3))",
        params![
            task_id,
            artifact_id,
            relation.map(TaskArtifactRelation::as_str)
        ],
        |row| row.get(0),
    )?;
    if !linked {
        return Err(HostError::NotFound(format!(
            "artifact '{artifact_id}' was not found in this task's scope"
        )));
    }
    Ok(())
}

fn map_author(row: &Row<'_>, start: usize) -> rusqlite::Result<ArtifactRevisionAuthor> {
    Ok(ArtifactRevisionAuthor {
        kind: row.get(start)?,
        conversation_id: row.get(start + 1)?,
        attempt_id: row.get(start + 2)?,
    })
}

fn map_artifact(row: &Row<'_>, workspace_id: &str) -> rusqlite::Result<ArtifactRecord> {
    Ok(ArtifactRecord {
        artifact_id: row.get(0)?,
        workspace_id: workspace_id.to_owned(),
        title: row.get(1)?,
        mime_type: row.get(2)?,
        latest_rev: row.get(3)?,
        created_by_conversation_id: row.get::<_, Option<String>>(4)?.unwrap_or_default(),
        created_at_ms: row.get(5)?,
        updated_at_ms: row.get(6)?,
        archived_at_ms: row.get(7)?,
    })
}

fn load_artifact(
    conn: &Connection,
    workspace_id: &str,
    artifact_id: &str,
) -> Result<ArtifactRecord, HostError> {
    conn.query_row(
        &format!("SELECT {ARTIFACT_COLUMNS} FROM artifacts WHERE artifact_id = ?1"),
        [artifact_id],
        |row| map_artifact(row, workspace_id),
    )
    .optional()?
    .ok_or_else(|| HostError::NotFound(format!("artifact '{artifact_id}' was not found")))
}

fn read_artifact(
    ws: &WorkspaceDb,
    conn: &Connection,
    artifact_id: &str,
    rev: i32,
) -> Result<GetArtifactResponse, HostError> {
    let artifact = load_artifact(conn, ws.workspace_id(), artifact_id)?;
    let rev = if rev == 0 { artifact.latest_rev } else { rev };
    let (storage_rel_path, summary, created_at_ms, author): (String, String, i64, _) = conn
        .query_row(
            "SELECT storage_rel_path, summary, created_at_ms, author_kind, author_conversation_id,
                    author_attempt_id FROM artifact_revisions
             WHERE artifact_id = ?1 AND rev = ?2",
            params![artifact_id, rev],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, map_author(row, 3)?)),
        )
        .optional()?
        .ok_or_else(|| {
            HostError::NotFound(format!(
                "revision {rev} of artifact '{artifact_id}' was not found"
            ))
        })?;
    let components = revision_path_components(&storage_rel_path, artifact_id)?;
    let path = resolve_existing_file_path(ws, ws.workspace_dir(), &components)?;
    let mut content = Vec::new();
    open_regular_file_nofollow(&path)?
        .take((MAX_BODY_BYTES + 1) as u64)
        .read_to_end(&mut content)?;
    if content.len() > MAX_BODY_BYTES || std::str::from_utf8(&content).is_err() {
        return Err(HostError::FailedPrecondition(
            "stored artifact body is oversized or invalid UTF-8".to_owned(),
        ));
    }
    Ok(GetArtifactResponse {
        artifact: Some(artifact),
        revision: Some(ArtifactRevisionRecord {
            artifact_id: artifact_id.to_owned(),
            rev,
            storage_rel_path,
            summary,
            content,
            created_at_ms,
            author: Some(author),
            assets: load_manifest(conn, artifact_id, rev)?,
        }),
    })
}

fn revision_path_components(
    storage_rel_path: &str,
    artifact_id: &str,
) -> Result<Vec<String>, HostError> {
    let components = parse_safe_rel_path(storage_rel_path)?;
    if !matches!(components.as_slice(), [root, id, version, body]
        if root == "artifacts" && id == artifact_id && is_generated_name(id, "art-")
            && is_generated_name(version, "rev-") && body == "body")
    {
        return Err(HostError::FailedPrecondition(
            "artifact revision has an invalid storage path".to_owned(),
        ));
    }
    Ok(components)
}

fn publish_revision(
    ws: &WorkspaceDb,
    artifact_id: &str,
    creating: bool,
    content: &[u8],
    assets: &[UploadedAsset],
) -> Result<String, HostError> {
    let root = ws.workspace_dir().join("artifacts");
    ensure_root_dir_safe(ws, &root)?;
    if !is_generated_name(artifact_id, "art-") {
        return Err(HostError::FailedPrecondition(
            "artifact has an invalid storage ID".to_owned(),
        ));
    }
    let parent = root.join(artifact_id);
    if creating {
        fs::create_dir(&parent)?;
    } else {
        ensure_root_dir_safe(ws, &parent)?;
    }
    let staging = tempfile::Builder::new()
        .prefix(STAGING_PREFIX)
        .tempdir_in(&parent)?;
    let mut body = fs::File::create_new(staging.path().join("body"))?;
    body.write_all(content)?;
    body.sync_all()?;
    for (slot, asset) in assets.iter().enumerate() {
        let mut file = fs::File::create_new(staging.path().join(format!("asset-{slot}")))?;
        file.write_all(&asset.content)?;
        file.sync_all()?;
    }
    fs::File::open(staging.path())?.sync_all()?;
    let revision_dir = format!("rev-{}", Uuid::new_v4().simple());
    fs::rename(staging.path(), parent.join(&revision_dir))?;
    fs::File::open(&parent)?.sync_all()?;
    if creating {
        fs::File::open(&root)?.sync_all()?;
    }
    Ok(format!("artifacts/{artifact_id}/{revision_dir}/body"))
}

fn remove_unpublished_revisions(ws: &WorkspaceDb) -> Result<(), HostError> {
    let root = ws.workspace_dir().join("artifacts");
    match ensure_root_dir_safe(ws, &root) {
        Err(HostError::NotFound(_)) => return Ok(()),
        result => result?,
    }
    let published: HashSet<String> = ws.with_conn(|conn| {
        let mut statement = conn.prepare("SELECT storage_rel_path FROM artifact_revisions")?;
        Ok(statement
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?)
    })?;
    for artifact in fs::read_dir(root)? {
        let artifact = artifact?;
        let name = artifact.file_name();
        let Some(artifact_id) = name.to_str().filter(|name| is_generated_name(name, "art-")) else {
            continue;
        };
        if !artifact.file_type()?.is_dir() {
            continue;
        }
        for entry in fs::read_dir(artifact.path())? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let unreferenced = is_generated_name(name, "rev-")
                && !published.contains(&format!("artifacts/{artifact_id}/{name}/body"));
            if name.starts_with(STAGING_PREFIX) || unreferenced {
                fs::remove_dir_all(entry.path())?;
            }
        }
        if fs::read_dir(artifact.path())?.next().is_none() {
            fs::remove_dir(artifact.path())?;
        }
    }
    Ok(())
}

fn is_generated_name(name: &str, prefix: &str) -> bool {
    name.strip_prefix(prefix).is_some_and(|value| {
        value.len() == 32
            && value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}
