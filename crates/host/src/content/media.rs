use super::artifacts::is_generated_name;
use super::*;
use devcroft_agent_runtime::image_codec::{self, MAX_MEDIA_IMAGE_BYTES};
use devcroft_protocol::v1::{
    ConversationMediaRecord as Record, GetConversationMediaRequest, GetConversationMediaResponse,
    GetLegacyAttachmentImageRequest, GetLegacyAttachmentImageResponse,
    get_legacy_attachment_image_request::Container,
};
use rusqlite::Connection;

pub(crate) static IMAGE_JOBS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
const DIR: &str = ".devcroft-media";

fn invalid(msg: impl ToString) -> HostError {
    HostError::InvalidArgument(msg.to_string())
}
fn unavailable() -> HostError {
    HostError::NotFound("Image unavailable in this conversation".into())
}
pub(crate) fn check_id(id: &str) -> Result<(), HostError> {
    if !is_generated_name(id, "med-") {
        return Err(invalid("Invalid media ID"));
    }
    Ok(())
}

fn blob_name(record: &Record) -> Result<String, HostError> {
    check_id(&record.media_id)?;
    let ext = match record.mime_type.as_str() {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        _ => return Err(unavailable()),
    };
    Ok(format!("{}.{ext}", record.media_id))
}

pub(crate) struct StagedMedia {
    pub record: Record,
    pending: storage::PendingFile,
}
impl StagedMedia {
    pub fn stage(
        ws: &WorkspaceDb,
        bytes: &[u8],
        filename: &str,
        caption: &str,
    ) -> Result<Self, HostError> {
        let image = image_codec::decode(bytes).map_err(invalid)?;
        let (width, height) = image.dimensions();
        let record = Record {
            media_id: format!("med-{}", uuid::Uuid::new_v4().simple()),
            filename: if filename.trim().is_empty() {
                format!("screenshot.{}", image.ext)
            } else {
                filename.trim().into()
            },
            alt_text: caption.into(),
            mime_type: image.mime.into(),
            width,
            height,
            size_bytes: bytes.len() as u64,
            content_sha256: hex::encode(Sha256::digest(bytes)),
            created_at_ms: crate::error::now_ms(),
            ..Default::default()
        };
        let dir = storage::directory(ws, Path::new(DIR), true)?;
        let pending = storage::PendingFile::write(dir, blob_name(&record)?, bytes)?;
        Ok(Self { record, pending })
    }
    pub fn commit(self) {
        self.pending.commit();
    }
    pub fn insert(
        &self,
        conn: &Connection,
        conversation: &str,
        agent: Option<(&str, &str, &str)>,
    ) -> Result<(), HostError> {
        let r = &self.record;
        let count = conn.execute(
            "INSERT INTO main.conversation_media (
                workspace_id, conversation_id, media_id, attempt_id, source_kind,
                filename, alt_text, mime_type, width, height, size_bytes, content_sha256,
                storage_rel_path, tool_call_id, tool_call_fingerprint, created_at_ms
             )
             SELECT c.workspace_id, c.conversation_id, ?2, ?3,
                    CASE WHEN ?3 IS NULL THEN 'user' ELSE 'agent' END,
                    ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14
             FROM conversations c WHERE c.conversation_id=?1 AND (?3 IS NULL OR EXISTS(
                SELECT 1 FROM attempts a JOIN work_requests w USING(request_id)
                WHERE a.attempt_id=?3 AND w.conversation_id=c.conversation_id
             ))",
            params![
                conversation,
                r.media_id,
                agent.map(|a| a.0),
                r.filename,
                r.alt_text,
                r.mime_type,
                r.width,
                r.height,
                r.size_bytes as i64,
                r.content_sha256,
                format!("{DIR}/{}", blob_name(r)?),
                agent.map(|a| a.1),
                agent.map(|a| a.2),
                r.created_at_ms,
            ],
        )?;
        if count != 1 {
            return Err(unavailable());
        }
        Ok(())
    }
}

pub(crate) fn authorize_media_read(
    conn: &Connection,
    requester: &str,
    id: &str,
) -> Result<Record, HostError> {
    check_id(id)?;
    authorized_records(conn, requester, &[id])?
        .pop()
        .ok_or_else(unavailable)
}

pub(crate) const MAX_REFERENCES: usize = 64;

const AUTHORIZED_RECORDS_SQL: &str = "SELECT m.media_id, coalesce(m.workspace_id,''), m.conversation_id,
                coalesce(m.attempt_id,''), m.source_kind, m.filename, m.alt_text,
                m.mime_type, m.width, m.height, m.size_bytes, m.content_sha256, m.created_at_ms
         FROM conversations r
         CROSS JOIN json_each(?2) ids
         CROSS JOIN conversation_media m ON m.media_id = ids.value
         CROSS JOIN conversations owner ON owner.conversation_id = m.conversation_id
         WHERE r.conversation_id = ?1
           AND (
            r.conversation_id = owner.conversation_id OR
            (r.session_id IS NOT NULL AND r.session_id = owner.session_id AND
                (r.kind IN ('session_main','session_child') OR
                 (r.kind = 'session_review' AND EXISTS(
                    SELECT 1 FROM review_media s WHERE s.conversation_id = ?1 AND s.media_id = m.media_id
                 )))
            )
         )
         ORDER BY ids.key";

const USER_RECORDS_SQL: &str = "SELECT m.media_id, coalesce(m.workspace_id,''), m.conversation_id,
                coalesce(m.attempt_id,''), m.source_kind, m.filename, m.alt_text,
                m.mime_type, m.width, m.height, m.size_bytes, m.content_sha256, m.created_at_ms
         FROM json_each(?2) ids
         CROSS JOIN conversation_media m ON m.media_id = ids.value
         WHERE m.conversation_id = ?1 AND m.source_kind = 'user'
         ORDER BY ids.key";

fn record_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Record> {
    Ok(Record {
        media_id: row.get(0)?,
        workspace_id: row.get(1)?,
        conversation_id: row.get(2)?,
        attempt_id: row.get(3)?,
        source_kind: row.get(4)?,
        filename: row.get(5)?,
        alt_text: row.get(6)?,
        mime_type: row.get(7)?,
        width: row.get(8)?,
        height: row.get(9)?,
        size_bytes: row.get::<_, i64>(10)? as u64,
        content_sha256: row.get(11)?,
        created_at_ms: row.get(12)?,
    })
}

pub(crate) fn authorized_records(
    conn: &Connection,
    requester: &str,
    ids: &[&str],
) -> Result<Vec<Record>, HostError> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let mut stmt = conn.prepare(AUTHORIZED_RECORDS_SQL)?;
    Ok(stmt
        .query_map(
            params![requester, serde_json::to_string(ids)?],
            record_from_row,
        )?
        .collect::<Result<_, _>>()?)
}

pub(crate) fn user_records(
    conn: &Connection,
    conversation: &str,
    ids: &[&str],
) -> Result<Vec<Record>, HostError> {
    if ids.is_empty() {
        return Ok(vec![]);
    }
    for id in ids {
        check_id(id)?;
    }
    let mut stmt = conn.prepare(USER_RECORDS_SQL)?;
    let records = stmt
        .query_map(
            params![conversation, serde_json::to_string(ids)?],
            record_from_row,
        )?
        .collect::<Result<Vec<_>, _>>()?;
    if records.len() != ids.len() {
        return Err(unavailable());
    }
    Ok(records)
}

#[cfg(test)]
pub(crate) fn user_record(
    conn: &Connection,
    conversation: &str,
    id: &str,
) -> Result<Record, HostError> {
    user_records(conn, conversation, &[id])?
        .pop()
        .ok_or_else(unavailable)
}
pub(crate) fn user_anchor(r: &Record) -> MessageAnchor {
    MessageAnchor::Media {
        media_id: r.media_id.clone(),
        name: r.filename.clone(),
        mime_type: r.mime_type.clone(),
        width: r.width,
        height: r.height,
        size_bytes: r.size_bytes,
    }
}
pub(crate) fn original(ws: &WorkspaceDb, r: &Record) -> Result<(PathBuf, Vec<u8>), HostError> {
    let rel = Path::new(DIR).join(blob_name(r)?);
    let bytes = storage::read(ws, &rel, MAX_MEDIA_IMAGE_BYTES).map_err(|_| unavailable())?;
    if hex::encode(Sha256::digest(&bytes)) != r.content_sha256 {
        return Err(unavailable());
    }
    Ok((ws.workspace_dir().join(rel), bytes))
}

fn rendition(bytes: Vec<u8>, edge: u32) -> Result<(Vec<u8>, String, u32, u32), HostError> {
    let image = image_codec::decode(&bytes).map_err(invalid)?;
    if edge == 0 {
        let (w, h) = image.dimensions();
        return Ok((bytes, image.mime.into(), w, h));
    }
    let mut edge = edge.clamp(64, 4096);
    loop {
        let (data, mime, w, h) = image.render(edge, 0)?;
        if data.len() <= MAX_MEDIA_IMAGE_BYTES {
            return Ok((data, mime.into(), w, h));
        }
        edge /= 2;
    }
}

pub(super) fn legacy_file(
    ws: &WorkspaceDb,
    conversation: &str,
    container: Container,
    index: u32,
    limit: usize,
) -> Result<(String, String, Vec<u8>), HostError> {
    let raw = ws.with_conn(|c| {
        let row = match container {
            Container::TimelineItemSeq(seq) => c.query_row(
                "SELECT anchors_json FROM timeline_items WHERE conversation_id=?1 AND item_seq=?2 AND role='user'",
                params![conversation,seq], |r| r.get::<_,String>(0)),
            Container::WorkRequestId(id) => c.query_row(
                "SELECT anchors_json FROM work_requests WHERE conversation_id=?1 AND request_id=?2 AND source_kind='user'",
                params![conversation,id], |r| r.get::<_,String>(0)),
        };
        row.optional()?.ok_or_else(unavailable)
    })?;
    let Some(MessageAnchor::FileAttachment {
        path,
        name,
        mime_type,
    }) = parse_message_anchors(&raw)?.into_iter().nth(index as usize)
    else {
        return Err(unavailable());
    };
    let bytes = read_attachment(ws, Path::new(&path), limit)?;
    Ok((name, mime_type, bytes))
}

pub(super) fn read_attachment(
    ws: &WorkspaceDb,
    file: &Path,
    limit: usize,
) -> Result<Vec<u8>, HostError> {
    let dir = Path::new("attachments");
    if file.parent() != Some(storage::absolute(ws, dir)?.as_path()) {
        return Err(unavailable());
    }
    storage::read(
        ws,
        &dir.join(file.file_name().ok_or_else(unavailable)?),
        limit,
    )
}

impl ContentManager {
    pub(crate) fn media_db(&self, workspace: &str) -> Result<Arc<WorkspaceDb>, HostError> {
        self.registry.conversation_db(workspace)
    }
    pub(crate) fn conversation_media(
        &self,
        req: GetConversationMediaRequest,
    ) -> Result<GetConversationMediaResponse, HostError> {
        let ws = self.media_db(&req.workspace_id)?;
        let record = ws.with_conn(|c| {
            authorize_media_read(c, &req.requesting_conversation_id, &req.media_id)
        })?;
        let (_, bytes) = original(&ws, &record)?;
        let (content, content_mime_type, content_width, content_height) =
            rendition(bytes, req.max_edge_px)?;
        Ok(GetConversationMediaResponse {
            media: Some(record),
            content,
            content_mime_type,
            content_width,
            content_height,
        })
    }
    pub(crate) fn legacy_attachment(
        &self,
        req: GetLegacyAttachmentImageRequest,
    ) -> Result<GetLegacyAttachmentImageResponse, HostError> {
        let ws = self.media_db(&req.workspace_id)?;
        let (name, _, bytes) = legacy_file(
            &ws,
            &req.conversation_id,
            req.container.ok_or_else(unavailable)?,
            req.anchor_index,
            MAX_MEDIA_IMAGE_BYTES,
        )?;
        let (content, content_mime_type, width, height) = rendition(bytes, req.max_edge_px)?;
        Ok(GetLegacyAttachmentImageResponse {
            filename: name,
            content_mime_type,
            width,
            height,
            content,
        })
    }
    pub(crate) fn recover_media_storage(&self) -> Result<(), HostError> {
        recover(&self.registry)
    }
}

fn recover(registry: &WorkspaceRegistry) -> Result<(), HostError> {
    let mut workspaces = registry.list()?;
    workspaces.push(registry.general());
    for ws in workspaces {
        if let Err(err) = sweep(&ws) {
            eprintln!("Recover media for {}: {err}", ws.workspace_id());
        }
    }
    Ok(())
}

pub(crate) fn collect_media(
    conn: &Connection,
    session: Option<&str>,
    conversation: Option<&str>,
) -> Result<Vec<String>, HostError> {
    let mut stmt=conn.prepare("SELECT m.media_id FROM conversation_media m JOIN conversations c USING(conversation_id) WHERE c.session_id=?1 OR c.conversation_id=?2")?;
    Ok(stmt
        .query_map(params![session, conversation], |r| r.get(0))?
        .collect::<Result<_, _>>()?)
}
pub(crate) fn unlink(ws: &WorkspaceDb, ids: Vec<String>) {
    let Ok(dir) = storage::directory(ws, Path::new(DIR), false) else {
        return;
    };
    for id in ids.iter().filter(|id| is_generated_name(id, "med-")) {
        for ext in ["png", "jpg", "gif", "webp"] {
            let _ = storage::remove(&dir, &format!("{id}.{ext}"));
        }
    }
}
fn sweep(ws: &WorkspaceDb) -> Result<(), HostError> {
    let dir = match storage::directory(ws, Path::new(DIR), false) {
        Ok(dir) => dir,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err.into()),
    };
    let live = ws.with_conn(|conn| {
        let mut stmt = conn.prepare("SELECT storage_rel_path FROM conversation_media")?;
        Ok(stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<Result<std::collections::HashSet<_>, _>>()?)
    })?;
    for entry in rustix::fs::Dir::read_from(&dir).map_err(io::Error::from)? {
        let entry = entry.map_err(io::Error::from)?;
        let Ok(name) = entry.file_name().to_str() else {
            continue;
        };
        if let Some((id, "png" | "jpg" | "gif" | "webp")) =
            name.strip_suffix(".tmp").unwrap_or(name).split_once('.')
            && is_generated_name(id, "med-")
            && !live.contains(&format!("{DIR}/{name}"))
        {
            storage::remove(&dir, name)?
        }
    }
    Ok(())
}

pub(crate) fn references(text: &str) -> impl Iterator<Item = &str> {
    text.split("devcroft:media/").skip(1).filter_map(|suffix| {
        let id = suffix
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
            .next()?;
        is_generated_name(id, "med-").then_some(id)
    })
}
pub(crate) fn review_references(prompt: &str) -> Vec<&str> {
    let mut seen = std::collections::HashSet::new();
    references(prompt)
        .filter(|id| seen.insert(*id))
        .take(MAX_REFERENCES)
        .collect()
}

const SHARE_REVIEW_SQL: &str =
    "INSERT OR IGNORE INTO main.review_media(workspace_id,conversation_id,media_id)
          SELECT r.workspace_id,r.conversation_id,m.media_id
          FROM conversations r
          CROSS JOIN json_each(?2) ids
          CROSS JOIN conversation_media m ON m.media_id = ids.value
          CROSS JOIN conversations owner ON owner.conversation_id = m.conversation_id
          WHERE r.conversation_id = ?1
            AND r.kind = 'session_review'
            AND owner.session_id = r.session_id";

pub(crate) fn share_review(
    conn: &Connection,
    conversation: &str,
    ids_json: &str,
) -> Result<(), HostError> {
    conn.execute(SHARE_REVIEW_SQL, params![conversation, ids_json])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::HostDb;
    use base64::{Engine, engine::general_purpose::STANDARD};

    pub(super) fn sample(ws: &WorkspaceDb) -> StagedMedia {
        let png=STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=").unwrap();
        StagedMedia::stage(ws, &png, "shot.png", "").unwrap()
    }

    #[test]
    fn reference_budget_is_applied_to_unique_candidates_before_authorization() {
        let input = (0..100)
            .map(|i| format!("devcroft:media/med-{i:032x} ").repeat(3))
            .collect::<String>();
        let ids = review_references(&input);
        assert_eq!(ids.len(), MAX_REFERENCES);
        assert_eq!(ids[1], format!("med-{:032x}", 1));
    }

    #[test]
    fn scoped_writes_reads_and_review_grants() {
        let dir = tempfile::tempdir().unwrap();
        let host = Arc::new(HostDb::open(dir.path()).unwrap());
        let ws = WorkspaceDb::new(host.clone(), "w".into(), dir.path().join("w"));
        let other = WorkspaceDb::new(host.clone(), "other".into(), dir.path().join("other"));
        let chat = WorkspaceDb::new(host, String::new(), dir.path().join("general-scratch"));
        ws.with_tx(|tx|{
            tx.execute_batch("INSERT INTO profiles(profile_id,name,created_at_ms,updated_at_ms) VALUES ('p','P',1,1);
            INSERT INTO workspaces(workspace_id,profile_id,name,created_at_ms,updated_at_ms) VALUES ('w','p','W',1,1),('other','p','Other',1,1);
            INSERT INTO main.workspace_repos(workspace_repo_id,repo_name,clone_url,discovery_rel_path,default_branch,created_at_ms) VALUES ('repo','r','url','r','main',1);
            INSERT INTO main.pull_requests(pull_request_id,workspace_repo_id,pr_number,title,author,state,base_ref,head_ref,base_oid,head_oid,synced_at_ms) VALUES ('pr','repo',1,'T','a','open','main','head','a','b',1);
            INSERT INTO main.sessions(session_id,session_rel_path,created_at_ms,updated_at_ms) VALUES ('s','sessions/s',1,1),('t','sessions/t',1,1);
            INSERT INTO main.conversations(conversation_id,kind,session_id,pull_request_id,created_at_ms,updated_at_ms) VALUES
            ('c','session_main','s',NULL,1,1), ('child','session_child','s',NULL,1,1),
            ('review','session_review','s',NULL,1,1),('other-session','session_main','t',NULL,1,1),
            ('pr-chat','pr_review',NULL,'pr',1,1);
            INSERT INTO main.work_requests(request_id,command_id,conversation_id,provider_instance_id,model,prompt,status,created_at_ms,updated_at_ms)
              VALUES ('r','cmd','c','pi','m','work','completed',10,20);
            INSERT INTO main.attempts(attempt_id,request_id,attempt_no,status,cwd,created_at_ms)
              VALUES ('a','r',1,'completed','/tmp',10);")?;
            Ok(())
        }).unwrap();
        let media = sample(&ws);
        let saved_id = media.record.media_id.clone();
        let id = &saved_id;
        assert!(other.with_tx(|tx| media.insert(tx, "c", None)).is_err());
        assert!(
            ws.with_tx(|tx| media.insert(tx, "child", Some(("a", "tool", "hash"))))
                .is_err()
        );
        ws.with_tx(|tx| {
            media.insert(tx, "c", None)?;
            for allowed in ["c", "child"] {
                authorize_media_read(tx, allowed, id)?;
            }
            for denied in ["other-session", "pr-chat", "review", "unknown"] {
                assert!(authorize_media_read(tx, denied, id).is_err());
            }
            assert!(user_record(tx, "child", id).is_err());
            share_review(tx, "review", &json!([id]).to_string())?;
            authorize_media_read(tx, "review", id)?;
            let pr = sample(&ws);
            pr.insert(tx, "pr-chat", None)?;
            authorize_media_read(tx, "pr-chat", &pr.record.media_id)?;
            assert!(authorize_media_read(tx, "c", &pr.record.media_id).is_err());
            let private = sample(&ws);
            private.insert(tx, "review", None)?;
            authorize_media_read(tx, "review", &private.record.media_id)?;
            authorize_media_read(tx, "c", &private.record.media_id)?;
            Ok(())
        })
        .unwrap();
        assert!(
            other
                .with_conn(|c| authorize_media_read(c, "c", id))
                .is_err()
        );
        chat.with_tx(|tx|{
            tx.execute_batch("INSERT INTO main.conversations(conversation_id,profile_id,created_at_ms,updated_at_ms) VALUES ('g1','p',1,1),('g2','p',1,1)")?;
            let private=sample(&chat);
            private.insert(tx,"g1",None)?;
            authorize_media_read(tx,"g1",&private.record.media_id)?;
            assert!(authorize_media_read(tx,"g2",&private.record.media_id).is_err());
            assert!(authorize_media_read(tx,"g1",id).is_err());
            Ok(())
        }).unwrap();
        media.commit();
        for db in [&ws, &chat] {
            let orphan = sample(db);
            let path = db
                .workspace_dir()
                .join(DIR)
                .join(blob_name(&orphan.record).unwrap());
            orphan.commit();
            let tmp = path.with_extension("png.tmp");
            fs::write(&tmp, b"partial").unwrap();
            let keep = path.with_file_name("unrelated.png");
            fs::write(&keep, b"keep").unwrap();
            sweep(db).unwrap();
            assert!(!tmp.exists() && !path.exists() && keep.exists());
        }
        let record = ws.with_conn(|c| user_record(c, "c", id)).unwrap();
        assert!(original(&ws, &record).is_ok());
    }

    #[test]
    fn authorization_and_review_queries_avoid_workspace_wide_media_scans() {
        let dir = tempfile::tempdir().unwrap();
        let host = Arc::new(HostDb::open(dir.path()).unwrap());
        let ws = WorkspaceDb::new(host, "w".into(), dir.path().join("w"));
        ws.with_tx(|tx| {
            tx.execute_batch(
                "INSERT INTO profiles(profile_id,name,created_at_ms,updated_at_ms) VALUES ('p','P',1,1);
                 INSERT INTO workspaces(workspace_id,profile_id,name,created_at_ms,updated_at_ms) VALUES ('w','p','W',1,1);
                 INSERT INTO main.sessions(session_id,session_rel_path,created_at_ms,updated_at_ms) VALUES ('s','sessions/s',1,1);
                 INSERT INTO main.conversations(conversation_id,kind,session_id,created_at_ms,updated_at_ms) VALUES
                   ('c','session_main','s',1,1),
                   ('other','session_child','s',1,1),
                   ('review','session_review','s',1,1);",
            )?;
            // Populate high-cardinality media rows across the workspace so the planner
            // would pay for a workspace-wide index scan if join order drifted.
            for i in 0..500u32 {
                let conv = if i < 2 { "c" } else { "other" };
                let mid = format!("med-{i:032x}");
                tx.execute(
                    "INSERT INTO main.conversation_media (
                        workspace_id, conversation_id, media_id, source_kind,
                        filename, alt_text, mime_type, width, height, size_bytes,
                        content_sha256, storage_rel_path, created_at_ms
                     ) VALUES ('w', ?1, ?2, 'user', 'shot.png', '', 'image/png', 1, 1, 10, 'abc', ?3, ?4)",
                    params![conv, mid, format!("{DIR}/{mid}.png"), i64::from(i) + 1],
                )?;
            }
            tx.execute_batch("ANALYZE;")?;
            Ok(())
        })
        .unwrap();

        let id0 = format!("med-{:032x}", 0);
        let id1 = format!("med-{:032x}", 1);
        let other_id = format!("med-{:032x}", 2);
        let ids_json = json!([id1, id0]).to_string();

        ws.with_conn(|conn| {
            let plan = |sql: &str, conv: &str| -> Vec<String> {
                let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
                stmt.query_map(params![conv, ids_json], |r| r.get::<_, String>(3))
                    .unwrap()
                    .collect::<Result<Vec<_>, _>>()
                    .unwrap()
            };
            for (name, sql, conv) in [
                ("authorized_records", AUTHORIZED_RECORDS_SQL, "c"),
                ("user_records", USER_RECORDS_SQL, "c"),
                ("share_review", SHARE_REVIEW_SQL, "review"),
            ] {
                let steps = plan(sql, conv);
                let joined = steps.join("\n");
                assert!(
                    !joined.contains("idx_conversation_media_ws_conv")
                        && !joined.contains("SCAN main.conversation_media"),
                    "{name} must not scan workspace media:\n{joined}"
                );
                assert!(
                    joined.contains("sqlite_autoindex_conversation_media_1 (media_id=?)"),
                    "{name} must perform PK lookup on conversation_media:\n{joined}"
                );
            }

            // Batch user_records preserves order and rejects missing or cross-conversation IDs.
            let ordered = user_records(conn, "c", &[&id1, &id0, &id1])?;
            let got: Vec<&str> = ordered.iter().map(|r| r.media_id.as_str()).collect();
            assert_eq!(got, vec![id1.as_str(), id0.as_str(), id1.as_str()]);
            assert!(user_records(conn, "c", &[&id0, &other_id]).is_err());
            assert!(
                user_records(conn, "c", &[&id0, "med-ffffffffffffffffffffffffffffffff"]).is_err()
            );
            Ok(())
        })
        .unwrap();
    }
}

#[cfg(test)]
mod recovery_tests {
    use super::*;
    use crate::db::HostDb;
    use std::os::unix::fs::symlink;
    #[test]
    fn recovery_never_sweeps_an_aliased_scope() {
        let root = tempfile::tempdir().unwrap();
        let host = Arc::new(HostDb::open(root.path()).unwrap());
        let registry = WorkspaceRegistry::new(root.path().to_owned(), host.clone());
        host.with_tx(|tx|{
            tx.execute_batch("INSERT INTO profiles(profile_id,name,created_at_ms,updated_at_ms) VALUES ('p','P',1,1);
            INSERT INTO workspaces(workspace_id,profile_id,name,created_at_ms,updated_at_ms) VALUES ('a','p','A',1,1),('b','p','B',1,1);
            INSERT INTO main.conversations(conversation_id,profile_id,created_at_ms,updated_at_ms) VALUES ('g','p',1,1)")?;
            Ok(())
        }).unwrap();
        let scopes = [
            registry.open("a").unwrap(),
            registry.open("b").unwrap(),
            registry.general(),
        ];
        let mut records = vec![];
        for ws in &scopes {
            let id = if ws.workspace_id().is_empty() {
                "g"
            } else {
                ws.workspace_id()
            };
            let staged = super::tests::sample(ws);
            ws.with_tx(|tx|{
                if id!="g"{
                    tx.execute("INSERT INTO main.sessions(session_id,session_rel_path,created_at_ms,updated_at_ms) VALUES (?1,'sessions/s',1,1)",[id])?;
                    tx.execute("INSERT INTO main.conversations(conversation_id,kind,session_id,created_at_ms,updated_at_ms) VALUES (?1,'session_main',?1,1,1)",[id])?;
                }
                staged.insert(tx,id,None)
            }).unwrap();
            records.push(staged.record.clone());
            staged.commit();
        }
        for (from, to) in [(0, 1), (2, 1), (0, 2)] {
            let dir = scopes[from].workspace_dir();
            let saved = root.path().join("saved");
            fs::rename(dir, &saved).unwrap();
            symlink(scopes[to].workspace_dir(), dir).unwrap();
            recover(&registry).unwrap();
            unlink(&scopes[from], vec![records[to].media_id.clone()]);
            assert!(storage::directory(&scopes[from], Path::new(DIR), true).is_err());
            fs::remove_file(dir).unwrap();
            fs::rename(&saved, dir).unwrap();
            for (ws, record) in scopes.iter().zip(&records) {
                original(ws, record).unwrap();
            }
        }
    }
}
