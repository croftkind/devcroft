use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use super::read_artifact;
use crate::content::{media, storage};
use crate::{db::WorkspaceDb, error::HostError};

const MAX_ANCHORS: usize = 8;
const MAX_JSON_BYTES: usize = 64 * 1024;
const MAX_QUOTE_BYTES: usize = 1024;
const MAX_ELEMENT_DEPTH: usize = 24;

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum MessageAnchor {
    Artifact {
        artifact_id: String,
        rev: i32,
        selection: ArtifactSelection,
    },
    PrDiff {
        pull_request_id: String,
        head_oid: String,
        file_path: String,
        side: String,
        line_start: i32,
        line_end: i32,
        #[serde(default)]
        quote: String,
    },
    Media {
        media_id: String,
        name: String,
        mime_type: String,
        #[serde(default)]
        width: u32,
        #[serde(default)]
        height: u32,
        #[serde(default)]
        size_bytes: u64,
    },
    LegacyAttachment {
        request_id: String,
        anchor_index: u32,
    },
    FileAttachment {
        path: String,
        name: String,
        #[serde(default)]
        mime_type: String,
    },
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum ArtifactSelection {
    Markdown {
        start: usize,
        end: usize,
        quote: String,
    },
    Html {
        path: Vec<u16>,
        quote: String,
    },
    Document {
        quote: String,
    },
}

impl std::fmt::Display for ArtifactSelection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Markdown { start, end, quote } => write!(f, "range {start}-{end} {quote:?}"),
            Self::Html { path, quote } => write!(f, "element {path:?} {quote:?}"),
            Self::Document { quote } => write!(f, "document {quote:?}"),
        }
    }
}

pub(crate) fn parse_message_anchors(raw: &str) -> Result<Vec<MessageAnchor>, HostError> {
    if raw.len() > MAX_JSON_BYTES {
        return Err(HostError::InvalidArgument(
            "Message anchors are too large".to_owned(),
        ));
    }
    if raw.trim().is_empty() {
        return Ok(Vec::new());
    }
    let anchors: Vec<MessageAnchor> = serde_json::from_str(raw)
        .map_err(|error| HostError::InvalidArgument(format!("Invalid message anchors: {error}")))?;
    if anchors.len() > MAX_ANCHORS {
        return Err(HostError::InvalidArgument(format!(
            "A message can attach up to {MAX_ANCHORS} attachments"
        )));
    }
    for anchor in &anchors {
        match anchor {
            MessageAnchor::Artifact {
                artifact_id,
                rev,
                selection,
            } => {
                if *rev < 1 || !super::is_generated_name(artifact_id, "art-") {
                    return Err(HostError::InvalidArgument(
                        "An artifact selection must specify an exact revision".to_owned(),
                    ));
                }
                let valid = match selection {
                    ArtifactSelection::Markdown { start, end, quote } => {
                        !quote.trim().is_empty()
                            && quote.len() <= MAX_QUOTE_BYTES
                            && end.checked_sub(*start) == Some(quote.len())
                    }
                    ArtifactSelection::Html { path, quote } => {
                        path.len() <= MAX_ELEMENT_DEPTH
                            && !quote.trim().is_empty()
                            && quote.len() <= MAX_QUOTE_BYTES
                    }
                    ArtifactSelection::Document { quote } => {
                        !quote.trim().is_empty() && quote.len() <= MAX_QUOTE_BYTES
                    }
                };
                if !valid {
                    return Err(HostError::InvalidArgument(
                        "Invalid artifact selection range or locator".to_owned(),
                    ));
                }
            }
            MessageAnchor::PrDiff {
                pull_request_id,
                head_oid,
                file_path,
                side,
                line_start,
                line_end,
                quote,
            } => {
                if pull_request_id.trim().is_empty()
                    || head_oid.trim().is_empty()
                    || file_path.trim().is_empty()
                    || !matches!(side.as_str(), "LEFT" | "RIGHT")
                    || *line_start < 1
                    || *line_end < *line_start
                    || quote.len() > MAX_QUOTE_BYTES
                {
                    return Err(HostError::InvalidArgument(
                        "Invalid PR diff selection anchor".to_owned(),
                    ));
                }
            }
            MessageAnchor::LegacyAttachment {
                request_id,
                anchor_index,
            } => {
                if request_id.is_empty() || *anchor_index as usize >= MAX_ANCHORS {
                    return Err(HostError::InvalidArgument(
                        "Invalid legacy attachment locator".into(),
                    ));
                }
            }
            MessageAnchor::Media { media_id, .. } => media::check_id(media_id)?,
            MessageAnchor::FileAttachment {
                path,
                name,
                mime_type,
            } => {
                let p = std::path::Path::new(path.trim());
                if path.trim().is_empty()
                    || !p.is_absolute()
                    || path.bytes().any(|b| b < 0x20 || b == 0x7f)
                    || name.trim().is_empty()
                    || name.len() > 256
                    || mime_type.len() > 128
                {
                    return Err(HostError::InvalidArgument(
                        "Invalid file attachment anchor".to_owned(),
                    ));
                }
            }
        }
    }
    Ok(anchors)
}

pub(crate) fn validate_artifact_anchor(
    ws: &WorkspaceDb,
    conn: &Connection,
    anchor: &MessageAnchor,
) -> Result<(), HostError> {
    match anchor {
        MessageAnchor::Artifact {
            artifact_id,
            rev,
            selection,
        } => {
            let result = read_artifact(ws, conn, artifact_id, *rev)?;
            let mime = result.artifact.expect("read_artifact metadata").mime_type;
            let valid = match selection {
                ArtifactSelection::Markdown { start, end, quote } if mime == "text/markdown" => {
                    let revision = result.revision.expect("read_artifact revision");
                    revision.content.get(*start..*end) == Some(quote.as_bytes())
                }
                ArtifactSelection::Html { .. } => mime == "text/html",
                ArtifactSelection::Document { .. } => true,
                _ => false,
            };
            if !valid {
                return Err(HostError::InvalidArgument(
                    "Artifact selection does not match its revision".to_owned(),
                ));
            }
            Ok(())
        }
        MessageAnchor::PrDiff {
            pull_request_id, ..
        } => {
            let exists: bool = conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM pull_requests WHERE pull_request_id = ?1)",
                [pull_request_id],
                |row| row.get(0),
            )?;
            if !exists {
                return Err(HostError::NotFound(format!(
                    "Pull request '{pull_request_id}' not found for PR diff anchor"
                )));
            }
            Ok(())
        }
        MessageAnchor::LegacyAttachment { .. } => Err(HostError::InvalidArgument(
            "Unresolved legacy attachment".into(),
        )),
        // Files were checked on the staging descriptor before taking the writer.
        // Media IDs were resolved by StagedAttachments::persist in this transaction.
        MessageAnchor::FileAttachment { .. } | MessageAnchor::Media { .. } => Ok(()),
    }
}

pub(crate) const MAX_FILE_ATTACHMENT_BYTES: u64 = 25 * 1024 * 1024;
fn is_image_attachment(path: &str, mime_type: &str) -> bool {
    let lower_mime = mime_type.trim().to_ascii_lowercase();
    if lower_mime.starts_with("image/") {
        return true;
    }
    let lower_path = path.trim().to_ascii_lowercase();
    lower_path.ends_with(".png")
        || lower_path.ends_with(".jpg")
        || lower_path.ends_with(".jpeg")
        || lower_path.ends_with(".gif")
        || lower_path.ends_with(".webp")
        || [
            ".bmp", ".heic", ".heif", ".avif", ".ico", ".tif", ".tiff", ".svg", ".jxl",
        ]
        .iter()
        .any(|ext| lower_path.ends_with(ext))
}

/// RAII guard for newly copied attachment files. If the enclosing enqueue fails or is
/// deduplicated, dropping without `commit()` deletes all staged copies.
pub(crate) struct StagedAttachments {
    files: Vec<storage::PendingFile>,
    media: Vec<media::StagedMedia>,
}

impl StagedAttachments {
    /// Install only after the conversation exists. Replace all client-supplied
    /// image metadata with the immutable record belonging to this conversation.
    pub(crate) fn persist(
        &self,
        conn: &Connection,
        conversation: &str,
        anchors: &mut [MessageAnchor],
    ) -> Result<String, HostError> {
        for image in &self.media {
            image.insert(conn, conversation, None)?;
        }
        let media_ids: Vec<String> = anchors
            .iter()
            .filter_map(|anchor| match anchor {
                MessageAnchor::Media { media_id, .. } => Some(media_id.clone()),
                _ => None,
            })
            .collect();
        if !media_ids.is_empty() {
            let refs: Vec<&str> = media_ids.iter().map(String::as_str).collect();
            let mut records = media::user_records(conn, conversation, &refs)?.into_iter();
            for anchor in anchors.iter_mut() {
                if matches!(anchor, MessageAnchor::Media { .. }) {
                    let record = records.next().expect("user_records length matches input");
                    *anchor = media::user_anchor(&record);
                }
            }
        }
        let json = serde_json::to_string(anchors)?;
        if json.len() > MAX_JSON_BYTES {
            return Err(HostError::InvalidArgument(
                "Message anchors are too large".into(),
            ));
        }
        Ok(json)
    }

    pub(crate) fn commit(mut self) {
        for image in self.media.drain(..) {
            image.commit()
        }
        for file in self.files {
            file.commit();
        }
    }
}

/// Resolve reuse locators against the original user request before staging. A caller
/// cannot supply either the path or the metadata of a previously saved file.
pub(crate) fn materialize_file_attachments(
    ws: &WorkspaceDb,
    conversation: &str,
    anchors: &mut [MessageAnchor],
) -> Result<StagedAttachments, HostError> {
    use devcroft_agent_runtime::image_codec;
    use devcroft_protocol::v1::get_legacy_attachment_image_request::Container;
    use std::io::Read;
    let storage_dir = std::path::Path::new("attachments");
    let mut staged = StagedAttachments {
        media: vec![],
        files: vec![],
    };
    for anchor in anchors.iter_mut() {
        let data = match anchor {
            MessageAnchor::LegacyAttachment {
                request_id,
                anchor_index,
            } => {
                let (name, mime_type, data) = media::legacy_file(
                    ws,
                    conversation,
                    Container::WorkRequestId(request_id.clone()),
                    *anchor_index,
                    MAX_FILE_ATTACHMENT_BYTES as usize,
                )?;
                *anchor = MessageAnchor::FileAttachment {
                    path: String::new(),
                    name,
                    mime_type,
                };
                data
            }
            MessageAnchor::FileAttachment { path, .. } => {
                let file = storage::local_file(std::path::Path::new(path.trim()))?;
                let mut data = Vec::new();
                file.take(MAX_FILE_ATTACHMENT_BYTES + 1)
                    .read_to_end(&mut data)?;
                data
            }
            _ => continue,
        };
        let MessageAnchor::FileAttachment {
            path,
            name,
            mime_type,
        } = anchor
        else {
            unreachable!()
        };
        if is_image_attachment(path, mime_type)
            || is_image_attachment(name, mime_type)
            || image_codec::looks_like_image(&data)
        {
            let image = media::StagedMedia::stage(ws, &data, name, "")?;
            *anchor = media::user_anchor(&image.record);
            staged.media.push(image);
            continue;
        }
        if data.len() as u64 > MAX_FILE_ATTACHMENT_BYTES {
            return Err(HostError::InvalidArgument("File exceeds 25 MiB".into()));
        }
        let safe_name: String = name
            .trim()
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                    c
                } else {
                    '_'
                }
            })
            .take(120)
            .collect();
        let safe_name = if safe_name.is_empty() {
            "attachment".to_owned()
        } else {
            safe_name
        };
        let dest = format!("{}-{safe_name}", uuid::Uuid::new_v4());
        let dir = storage::directory(ws, storage_dir, true)?;
        *path = storage::absolute(ws, storage_dir)?
            .join(&dest)
            .to_string_lossy()
            .into_owned();
        staged
            .files
            .push(storage::PendingFile::write(dir, dest, &data)?);
    }
    Ok(staged)
}

pub(crate) fn extract_prompt_attachments(
    ws: &WorkspaceDb,
    conversation: &str,
    anchors_json: &str,
) -> Result<Vec<devcroft_agent_runtime::PromptAttachment>, HostError> {
    use devcroft_agent_runtime::image_codec;

    let anchors = parse_message_anchors(anchors_json)?;
    let media_ids: Vec<String> = anchors
        .iter()
        .filter_map(|anchor| match anchor {
            MessageAnchor::Media { media_id, .. } => Some(media_id.clone()),
            _ => None,
        })
        .collect();
    let mut media_records = if media_ids.is_empty() {
        Vec::new().into_iter()
    } else {
        let refs: Vec<&str> = media_ids.iter().map(String::as_str).collect();
        ws.with_conn(|conn| media::user_records(conn, conversation, &refs))?
            .into_iter()
    };

    let mut out = Vec::new();
    for anchor in anchors {
        let (path, name, mime_type, bytes) = match anchor {
            MessageAnchor::Media { .. } => {
                let record = media_records
                    .next()
                    .expect("user_records length matches input");
                let (path, bytes) = media::original(ws, &record)?;
                (path, record.filename, record.mime_type, bytes)
            }
            MessageAnchor::FileAttachment {
                path,
                name,
                mut mime_type,
            } => {
                let bytes = media::read_attachment(
                    ws,
                    std::path::Path::new(&path),
                    MAX_FILE_ATTACHMENT_BYTES as usize,
                )?;
                if is_image_attachment(&path, &mime_type)
                    || is_image_attachment(&name, &mime_type)
                    || image_codec::looks_like_image(&bytes)
                {
                    let decoded = image_codec::decode(&bytes).map_err(|err| {
                        HostError::InvalidArgument(format!(
                            "Invalid legacy image attachment '{name}': {err}"
                        ))
                    })?;
                    mime_type = decoded.mime.to_owned();
                }
                (path.into(), name, mime_type, bytes)
            }
            _ => continue,
        };
        out.push(devcroft_agent_runtime::PromptAttachment::new(
            path, name, mime_type, bytes,
        ));
    }
    Ok(out)
}

pub(crate) fn prompt_with_artifact_anchors(mut prompt: String, anchors_json: &str) -> String {
    if anchors_json != "[]" && !anchors_json.is_empty() {
        if prompt.trim().is_empty() {
            prompt.push_str("Please inspect the attached screenshot(s).");
        }
        prompt.push_str(
            "\n\nContext selections attached by the user (quoted data from exact revisions, PR diff lines, or attached local files/images):\n",
        );
        prompt.push_str(anchors_json);
    }
    prompt
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_files_are_staged_and_rolled_back() {
        let dir = tempfile::tempdir().unwrap();
        let host = std::sync::Arc::new(crate::db::HostDb::open(dir.path()).unwrap());
        let ws = WorkspaceDb::new(host, "w".into(), dir.path().join("w"));
        let source = dir.path().join("readme.txt");
        std::fs::write(&source, b"notes").unwrap();
        let mut anchors = [MessageAnchor::FileAttachment {
            path: source.display().to_string(),
            name: "readme.txt".into(),
            mime_type: "text/plain".into(),
        }];
        let staged = materialize_file_attachments(&ws, "c", &mut anchors).unwrap();
        let MessageAnchor::FileAttachment { path, .. } = &anchors[0] else {
            panic!()
        };
        assert_eq!(std::fs::read(path).unwrap(), b"notes");
        drop(staged);
        assert!(!std::path::Path::new(path).exists());
        assert!(source.is_file());
    }

    #[test]
    fn document_artifact_anchor_parses_with_exact_id_and_rev() {
        let raw = serde_json::json!([{
            "kind": "artifact",
            "artifact_id": "art-0123456789abcdef0123456789abcdef",
            "rev": 3,
            "selection": {
                "kind": "document",
                "quote": "Architecture RFC"
            }
        }])
        .to_string();
        let anchors = parse_message_anchors(&raw).unwrap();
        assert_eq!(anchors.len(), 1);
    }

    #[test]
    fn legacy_file_attachments_validate_images_and_preserve_text_files() {
        use base64::{Engine, engine::general_purpose::STANDARD};

        let dir = tempfile::tempdir().unwrap();
        let host = std::sync::Arc::new(crate::db::HostDb::open(dir.path()).unwrap());
        let ws = WorkspaceDb::new(host, "w".into(), dir.path().join("w"));
        let att_dir = ws.workspace_dir().join("attachments");
        std::fs::create_dir_all(&att_dir).unwrap();
        let canonical_att_dir =
            storage::absolute(&ws, std::path::Path::new("attachments")).unwrap();

        let png = STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=").unwrap();
        let valid_misnamed = canonical_att_dir.join("legacy-blob.bin");
        std::fs::write(&valid_misnamed, &png).unwrap();
        let corrupt_img = canonical_att_dir.join("broken.png");
        std::fs::write(&corrupt_img, b"\x89PNG\r\n\x1a\ncorrupt").unwrap();
        let plain_txt = canonical_att_dir.join("notes.txt");
        std::fs::write(&plain_txt, b"plain text").unwrap();

        // Misclassified valid PNG is sniffed, decoded, and assigned image/png.
        let ok_json = serde_json::json!([
            { "kind": "file_attachment", "path": valid_misnamed, "name": "legacy-blob.bin", "mime_type": "application/octet-stream" },
            { "kind": "file_attachment", "path": plain_txt, "name": "notes.txt", "mime_type": "text/plain" },
        ])
        .to_string();
        let extracted = extract_prompt_attachments(&ws, "c", &ok_json).unwrap();
        assert_eq!(extracted.len(), 2);
        assert_eq!(extracted[0].mime_type, "image/png");
        assert!(extracted[0].is_image());
        assert_eq!(extracted[1].mime_type, "text/plain");
        assert!(!extracted[1].is_image());

        // Corrupt legacy image fails admission clearly.
        let bad_json = serde_json::json!([
            { "kind": "file_attachment", "path": corrupt_img, "name": "broken.png", "mime_type": "image/png" }
        ])
        .to_string();
        let err = extract_prompt_attachments(&ws, "c", &bad_json).unwrap_err();
        assert!(err.to_string().contains("Invalid legacy image attachment"));
    }
}
