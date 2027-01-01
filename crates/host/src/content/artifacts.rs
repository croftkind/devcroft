use std::{
    collections::HashSet,
    fs,
    io::{Read, Write},
};

use devcroft_protocol::v1::{
    ArchiveArtifactRequest, ArtifactRecord, ArtifactRevisionAuthor, ArtifactRevisionRecord,
    ArtifactRevisionSummary, CleanupArtifact, GetArtifactRequest, GetArtifactResponse,
    ListArtifactRevisionsRequest, ListArtifactRevisionsResponse, ListArtifactsRequest,
    ListArtifactsResponse, RestoreArtifactRevisionRequest, UpsertArtifactRequest,
};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::json;
use uuid::Uuid;

use super::{
    ContentManager, ensure_root_dir_safe, open_regular_file_nofollow, parse_safe_rel_path,
    resolve_existing_file_path,
};
use crate::{
    db::{WorkspaceDb, append_stream_event},
    error::{HostError, now_ms, require_text},
};

mod anchors;
mod assets;
mod topics;
pub(crate) use anchors::{
    MessageAnchor, extract_prompt_attachments, materialize_file_attachments, parse_message_anchors,
    prompt_with_artifact_anchors, validate_artifact_anchor, validate_provider_attachments,
};
use assets::{UploadedAsset, load_manifest};
pub(crate) use assets::{prepare_artifact_assets, receive_artifact_upload};

use devcroft_protocol::artifact_limits::MAX_FILE_BYTES as MAX_BODY_BYTES;
use prost::Message;
const MAX_METADATA_BYTES: usize = 4096;
const STAGING_PREFIX: &str = ".stage-";
const ARTIFACT_COLUMNS: &str = "artifact_id, title, mime_type, latest_rev,
    created_by_conversation_id, created_at_ms, updated_at_ms, archived_at_ms, topic";

#[derive(Clone, Copy)]
pub(crate) enum SessionArtifactRelation {
    Produced,
    Consumed,
}

impl SessionArtifactRelation {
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
        let session_id = req.session_id.trim();
        let ws = self.registry.open(workspace_id)?;
        ws.with_conn(|conn| {
            let mut statement = conn.prepare(&format!(
                "SELECT {ARTIFACT_COLUMNS} FROM artifacts
                 WHERE (?2 OR archived_at_ms IS NULL)
                   AND (?1 = '' OR EXISTS (
                    SELECT 1 FROM session_artifacts
                    WHERE session_artifacts.artifact_id = artifacts.artifact_id AND session_id = ?1
                 ) OR EXISTS (
                    SELECT 1 FROM session_tasks st JOIN task_artifacts ta USING (task_id)
                    WHERE st.session_id = ?1 AND ta.artifact_id = artifacts.artifact_id
                 ))
                 ORDER BY updated_at_ms DESC, artifact_id"
            ))?;
            let artifacts = statement
                .query_map(params![session_id, req.include_archived], |row| {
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
        session_id: Option<&str>,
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
            if let Some(session_id) = session_id {
                require_session_artifact(conn, session_id, artifact_id, None)?;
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
            None,
        )
    }

    pub(crate) fn upsert_agent_artifact(
        &self,
        mut req: UpsertArtifactRequest,
        assets: Vec<UploadedAsset>,
        conversation_id: &str,
        attempt_id: &str,
        session_id: Option<&str>,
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
            session_id,
            None,
        )
    }

    pub(crate) fn restore_artifact_revision(
        &self,
        req: RestoreArtifactRevisionRequest,
        agent: Option<(&str, &str, &str)>,
    ) -> Result<GetArtifactResponse, HostError> {
        let command = require_text(&req.command_id, "command_id is required")?;
        if req.rev < 1 || req.expected_rev <= req.rev || command.len() > 512 {
            return Err(HostError::InvalidArgument(
                "restore requires an older positive revision and a bounded command ID".into(),
            ));
        }
        let session = agent.map(|(session, _, _)| session);
        let fingerprint =
            crate::error::hash_payload(&json!([req.artifact_id, req.rev, req.expected_rev, agent]));
        let ws = self.registry.open(&req.workspace_id)?;
        let (source, replay) = ws.with_conn(|conn| {
            if let Some(session) = session {
                require_session_artifact(
                    conn,
                    session,
                    &req.artifact_id,
                    Some(SessionArtifactRelation::Produced),
                )?;
            }
            if let Some(result) = replay_restore(&ws, conn, command, &fingerprint)? {
                return Ok((result, true));
            }
            Ok((read_artifact(&ws, conn, &req.artifact_id, req.rev)?, false))
        })?;
        if replay {
            return Ok(source);
        }
        let revision = source.revision.unwrap();
        let mut assets = Vec::new();
        for asset in revision.assets {
            let bytes = self
                .get_scoped_artifact_asset(
                    &devcroft_protocol::v1::GetArtifactAssetRequest {
                        workspace_id: req.workspace_id.clone(),
                        artifact_id: req.artifact_id.clone(),
                        rev: req.rev,
                        logical_path: asset.logical_path.clone(),
                    },
                    session,
                )?
                .content;
            assets.push((asset, bytes));
        }
        let author = match agent {
            Some((_, conversation, attempt)) => ArtifactRevisionAuthor {
                kind: "agent".into(),
                conversation_id: conversation.into(),
                attempt_id: attempt.into(),
            },
            None => ArtifactRevisionAuthor {
                kind: "user".into(),
                ..Default::default()
            },
        };
        self.publish_artifact(
            UpsertArtifactRequest {
                workspace_id: req.workspace_id,
                artifact_id: req.artifact_id,
                expected_rev: req.expected_rev,
                title: revision.title,
                mime_type: source.artifact.unwrap().mime_type,
                content: revision.content,
                summary: format!("Restored from revision {}", req.rev),
                ..Default::default()
            },
            prepare_artifact_assets(assets)?,
            author,
            session,
            Some((command, &fingerprint)),
        )
    }

    fn publish_artifact(
        &self,
        req: UpsertArtifactRequest,
        assets: Vec<UploadedAsset>,
        author: ArtifactRevisionAuthor,
        session_id: Option<&str>,
        receipt: Option<(&str, &str)>,
    ) -> Result<GetArtifactResponse, HostError> {
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let title = require_text(&req.title, "title is required")?;
        let mime_type = req.mime_type.trim();
        let artifact_id = req.artifact_id.trim();
        let producer_id = req.created_by_conversation_id.trim();
        let creating = artifact_id.is_empty();
        if !matches!(
            mime_type,
            "text/markdown"
                | "text/html"
                | "image/png"
                | "image/jpeg"
                | "image/webp"
                | "image/gif"
                | "image/svg+xml"
        ) {
            return Err(HostError::InvalidArgument(
                "unsupported artifact MIME type".to_owned(),
            ));
        }
        if title.len() > MAX_METADATA_BYTES || req.summary.len() > MAX_METADATA_BYTES {
            return Err(HostError::InvalidArgument(
                "artifact title and summary must fit in 4096 bytes each".to_owned(),
            ));
        }
        if req.content.len() > MAX_BODY_BYTES
            || (mime_type.starts_with("text/") && std::str::from_utf8(&req.content).is_err())
        {
            return Err(HostError::InvalidArgument(
                "artifact bodies must fit in 2 MiB and text must be UTF-8".to_owned(),
            ));
        }
        if (creating && req.expected_rev != 0) || (!creating && req.expected_rev < 1) {
            return Err(HostError::InvalidArgument(
                "expected_rev must be zero to create an artifact and positive to update it"
                    .to_owned(),
            ));
        }
        let ws = self.registry.open(workspace_id)?;
        let (response, _) = ws.with_tx_post_commit(
            |tx| {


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
                    if let Some(session_id) = session_id {
                        require_session_artifact(tx, session_id, artifact_id, Some(SessionArtifactRelation::Produced))?;
                    }
                    if let Some((command, fingerprint)) = receipt
                        && let Some(result) = replay_restore(&ws, tx, command, fingerprint)? {
                        return Ok((result, None));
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
                if let Some(topic) = &req.topic {
                    artifact.topic = topics::resolve(tx, topic)?;
                }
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
                        "INSERT INTO main.artifacts
                            (artifact_id, title, mime_type, latest_rev, created_by_conversation_id,
                             created_at_ms, updated_at_ms, topic)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?7)",
                        params![
                            artifact.artifact_id,
                            artifact.title,
                            artifact.mime_type,
                            rev,
                            (!producer_id.is_empty()).then_some(producer_id),
                            now, artifact.topic,
                        ],
                    )?;
                } else {
                    tx.execute(
                        "UPDATE main.artifacts SET title = ?2, latest_rev = ?3, updated_at_ms = ?4, topic = ?5
                         WHERE artifact_id = ?1",
                        params![artifact.artifact_id, artifact.title, rev, now, artifact.topic],
                    )?;
                }
                tx.execute(
                    "INSERT INTO main.artifact_revisions (artifact_id, rev, storage_rel_path, summary,
                         created_at_ms, author_kind, author_conversation_id, author_attempt_id, title)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![artifact.artifact_id, rev, storage_rel_path, req.summary, now,
                        author.kind, author.conversation_id, author.attempt_id, title],
                )?;
                if let Some((command, fingerprint)) = receipt {
                    tx.execute("INSERT INTO main.command_receipts (command_id, fingerprint, artifact_id, rev, artifact_snapshot)
                                VALUES (?1, ?2, ?3, ?4, ?5)",
                        params![command, fingerprint, artifact_id, rev, artifact.encode_to_vec()])?;
                }
                for (slot, asset) in assets.iter().enumerate() {
                    asset.insert_manifest_entry(tx, &artifact.artifact_id, rev, slot as u32)?;
                }
                if let Some(session_id) = session_id {
                    link_session_artifact_in_tx(tx, session_id, &artifact.artifact_id, SessionArtifactRelation::Produced, now)?;
                }


                let event = append_stream_event(
                    tx,
                    &format!("workspace:{workspace_id}"),
                    "artifact_published",
                    &json!({"workspace_id": workspace_id, "artifact_id": artifact.artifact_id, "rev": rev, "session_id": session_id}),
                )?;
                let revision = ArtifactRevisionRecord {
                    artifact_id: artifact.artifact_id.clone(),
                    rev,
                    storage_rel_path,
                    summary: req.summary,
                    content: req.content,
                    created_at_ms: now,
                    author: Some(author),
                    title: title.to_owned(),
                    asset_sha256: assets.iter().map(|a| (a.metadata.logical_path.clone(), a.sha256.clone())).collect(),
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
        )?;
        Ok(response)
    }

    pub fn archive_artifact(
        &self,
        req: ArchiveArtifactRequest,
    ) -> Result<ArtifactRecord, HostError> {
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let artifact_id = require_text(&req.artifact_id, "artifact_id is required")?;

        let ws = self.registry.open(workspace_id)?;
        let (artifact, _) = ws.with_tx_post_commit(
            |tx| {
                let mut artifact = load_artifact(tx, workspace_id, artifact_id)?;
                let event = if artifact.archived_at_ms.is_none() {
                    let archived_at_ms = now_ms();
                    tx.execute(
                        "UPDATE main.artifacts SET archived_at_ms = ?2, updated_at_ms = ?2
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
        for ws in self.registry.list()? {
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
    session_id: Option<&str>,
    conversation_id: Option<&str>,
) -> Result<Vec<CleanupArtifact>, HostError> {
    let mut statement = conn.prepare(
        "SELECT a.artifact_id, a.title
         FROM artifacts a
         JOIN conversations c ON a.created_by_conversation_id = c.conversation_id
         WHERE (c.session_id = ?1 OR c.conversation_id = ?2)
           AND NOT EXISTS (SELECT 1 FROM task_artifacts l WHERE l.artifact_id = a.artifact_id)
           AND NOT EXISTS (
               SELECT 1 FROM session_artifacts ta WHERE ta.artifact_id = a.artifact_id
               AND (?1 IS NULL OR ta.session_id != ?1)
           )
         ORDER BY a.title, a.artifact_id",
    )?;
    Ok(statement
        .query_map(params![session_id, conversation_id], |row| {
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
            "DELETE FROM main.artifacts WHERE artifact_id = ?1",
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

pub(crate) fn link_session_artifact_in_tx(
    tx: &Connection,
    session_id: &str,
    artifact_id: &str,
    relation: SessionArtifactRelation,
    created_at_ms: i64,
) -> Result<bool, HostError> {
    let (session_exists, artifact_exists): (bool, bool) = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM sessions WHERE session_id = ?1),
                EXISTS (SELECT 1 FROM artifacts WHERE artifact_id = ?2)",
        params![session_id, artifact_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if !session_exists {
        return Err(HostError::NotFound(format!(
            "session '{session_id}' was not found in the workspace"
        )));
    }
    if !artifact_exists {
        return Err(HostError::NotFound(format!(
            "artifact '{artifact_id}' was not found in the workspace"
        )));
    }
    Ok(tx.execute(
        "INSERT INTO main.session_artifacts (session_id, artifact_id, relation, created_at_ms)
         VALUES (?1, ?2, ?3, ?4) ON CONFLICT (session_id, artifact_id, relation) DO NOTHING",
        params![session_id, artifact_id, relation.as_str(), created_at_ms],
    )? > 0)
}

fn require_session_artifact(
    conn: &Connection,
    session_id: &str,
    artifact_id: &str,
    relation: Option<SessionArtifactRelation>,
) -> Result<(), HostError> {
    let linked: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM session_artifacts WHERE session_id = ?1 AND artifact_id = ?2
                        AND (?3 IS NULL OR relation = ?3))
                OR (?3 IS NULL AND EXISTS (
                    SELECT 1 FROM session_tasks st JOIN task_artifacts ta USING (task_id)
                    WHERE st.session_id = ?1 AND ta.artifact_id = ?2
                ))",
        params![
            session_id,
            artifact_id,
            relation.map(SessionArtifactRelation::as_str)
        ],
        |row| row.get(0),
    )?;
    if !linked {
        return Err(HostError::NotFound(format!(
            "artifact '{artifact_id}' was not found in this session's scope"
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
        topic: row.get(8)?,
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

// Store only the small, mutable metadata snapshot. The revision itself is immutable.
fn replay_restore(
    ws: &WorkspaceDb,
    conn: &Connection,
    command: &str,
    fingerprint: &str,
) -> Result<Option<GetArtifactResponse>, HostError> {
    let row = conn
        .query_row(
            "SELECT fingerprint, rev, artifact_snapshot FROM command_receipts WHERE command_id=?1",
            [command],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i32>(1)?,
                    row.get::<_, Vec<u8>>(2)?,
                ))
            },
        )
        .optional()?;
    let Some((saved, rev, snapshot)) = row else {
        return Ok(None);
    };
    if saved != fingerprint {
        return Err(HostError::CommandConflict(
            "restore command_id reused with different arguments".into(),
        ));
    }
    let artifact = ArtifactRecord::decode(snapshot.as_slice())
        .map_err(|_| HostError::FailedPrecondition("invalid restore receipt".into()))?;
    let mut response = read_artifact(ws, conn, &artifact.artifact_id, rev)?;
    response.artifact = Some(artifact);
    Ok(Some(response))
}

fn read_artifact(
    ws: &WorkspaceDb,
    conn: &Connection,
    artifact_id: &str,
    rev: i32,
) -> Result<GetArtifactResponse, HostError> {
    let artifact = load_artifact(conn, ws.workspace_id(), artifact_id)?;
    let rev = if rev == 0 { artifact.latest_rev } else { rev };
    let (storage_rel_path, summary, created_at_ms, author, title): (
        String,
        String,
        i64,
        _,
        String,
    ) = conn
        .query_row(
            "SELECT storage_rel_path, summary, created_at_ms, author_kind, author_conversation_id,
                    author_attempt_id, title FROM artifact_revisions
             WHERE artifact_id = ?1 AND rev = ?2",
            params![artifact_id, rev],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    map_author(row, 3)?,
                    row.get(6)?,
                ))
            },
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
    if content.len() > MAX_BODY_BYTES
        || (artifact.mime_type.starts_with("text/") && std::str::from_utf8(&content).is_err())
    {
        return Err(HostError::FailedPrecondition(
            "stored artifact body is oversized or invalid UTF-8".to_owned(),
        ));
    }
    let (assets, asset_sha256) = load_manifest(conn, artifact_id, rev)?;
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
            assets,
            asset_sha256,
            title,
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
