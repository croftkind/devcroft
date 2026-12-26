use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use super::read_artifact;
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

pub(crate) fn parse_message_anchors(raw: &str) -> Result<Vec<MessageAnchor>, HostError> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    if raw.len() > MAX_JSON_BYTES {
        return Err(HostError::InvalidArgument(
            "Message anchors are too large".to_owned(),
        ));
    }
    let anchors: Vec<MessageAnchor> = serde_json::from_str(raw)
        .map_err(|error| HostError::InvalidArgument(format!("Invalid message anchors: {error}")))?;
    if anchors.len() > MAX_ANCHORS {
        return Err(HostError::InvalidArgument(format!(
            "A message can attach up to {MAX_ANCHORS} artifact selections"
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
        MessageAnchor::FileAttachment { path, .. } => {
            if !std::path::Path::new(path.trim()).is_file() {
                return Err(HostError::NotFound(format!(
                    "Attached file '{}' does not exist",
                    path.trim()
                )));
            }
            Ok(())
        }
    }
}

pub(crate) const MAX_FILE_ATTACHMENT_BYTES: u64 = 25 * 1024 * 1024;
/// Reserve 256 KiB from Antigravity's 4 MiB ACP frame limit for JSON-RPC framing,
/// launch instructions, and JSON string escaping overhead.
pub(crate) const MAX_ANTIGRAVITY_PROMPT_PAYLOAD_BYTES: u64 =
    (devcroft_agent_runtime::ANTIGRAVITY_MAX_ACP_FRAME_BYTES - 256 * 1024) as u64;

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
}

/// RAII guard for newly copied attachment files. If the enclosing enqueue fails or is
/// deduplicated, dropping without `commit()` deletes all staged copies.
pub(crate) struct StagedAttachments {
    created_paths: Vec<std::path::PathBuf>,
    committed: bool,
}

impl StagedAttachments {
    pub(crate) fn commit(mut self) {
        self.committed = true;
    }
}

impl Drop for StagedAttachments {
    fn drop(&mut self) {
        if !self.committed {
            for path in &self.created_paths {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

/// Validates that attached files fit within provider-specific transport limits before enqueue.
pub(crate) fn validate_provider_attachments(
    driver: devcroft_agent_runtime::ProviderDriver,
    prompt: &str,
    anchors: &[MessageAnchor],
) -> Result<(), HostError> {
    if !matches!(
        driver,
        devcroft_agent_runtime::ProviderDriver::Antigravity
            | devcroft_agent_runtime::ProviderDriver::OpenCode
    ) {
        return Ok(());
    }
    let has_files = anchors
        .iter()
        .any(|a| matches!(a, MessageAnchor::FileAttachment { .. }));
    if !has_files {
        return Ok(());
    }
    let prompt_attachments: Vec<devcroft_agent_runtime::PromptAttachment> = anchors
        .iter()
        .filter_map(|anchor| match anchor {
            MessageAnchor::FileAttachment {
                path,
                name,
                mime_type,
            } => Some(devcroft_agent_runtime::PromptAttachment {
                path: std::path::PathBuf::from(path.trim()),
                name: name.trim().to_owned(),
                mime_type: mime_type.trim().to_owned(),
            }),
            _ => None,
        })
        .collect();
    // Measure exact JSON-serialized size of the text block (including prompt, inlined UTF-8
    // text attachments, and JSON string escaping such as `\n` -> `\\n`).
    let formatted_text = devcroft_agent_runtime::format_non_image_attachments_for_prompt(
        prompt,
        &prompt_attachments,
    );
    let text_block_bytes = serde_json::to_vec(&serde_json::json!({
        "type": "text",
        "text": formatted_text,
    }))
    .map(|v| v.len() as u64)
    .unwrap_or(formatted_text.len() as u64);

    let mut estimated_bytes = text_block_bytes;
    for anchor in anchors {
        let MessageAnchor::FileAttachment {
            path, mime_type, ..
        } = anchor
        else {
            continue;
        };
        if is_image_attachment(path, mime_type) {
            let file_len = std::fs::metadata(path.trim()).map(|m| m.len()).unwrap_or(0);
            let b64_len = file_len.div_ceil(3).saturating_mul(4);
            estimated_bytes = estimated_bytes.saturating_add(b64_len).saturating_add(128);
        }
    }
    if estimated_bytes > MAX_ANTIGRAVITY_PROMPT_PAYLOAD_BYTES {
        return Err(HostError::InvalidArgument(format!(
            "Attached files exceed Antigravity's 4 MiB ACP request limit (encoded payload ~{:.1} MiB); attach smaller images or use Codex/Claude",
            estimated_bytes as f64 / (1024.0 * 1024.0)
        )));
    }
    Ok(())
}

/// Copies any `FileAttachment` anchors into `storage_dir` so queued/retried turns remain
/// self-contained even if the original file is moved, modified, or deleted after enqueue.
/// Returns a [`StagedAttachments`] guard that cleans up all copied files unless `.commit()` is called.
pub(crate) fn materialize_file_attachments(
    storage_dir: &std::path::Path,
    anchors: &mut [MessageAnchor],
) -> Result<StagedAttachments, HostError> {
    let mut staged = StagedAttachments {
        created_paths: Vec::new(),
        committed: false,
    };
    let has_files = anchors
        .iter()
        .any(|a| matches!(a, MessageAnchor::FileAttachment { .. }));
    if !has_files {
        return Ok(staged);
    }
    std::fs::create_dir_all(storage_dir).map_err(|err| {
        HostError::Internal(anyhow::anyhow!(
            "create attachment storage dir {}: {err}",
            storage_dir.display()
        ))
    })?;
    let canonical_storage = storage_dir
        .canonicalize()
        .unwrap_or_else(|_| storage_dir.to_path_buf());

    for anchor in anchors.iter_mut() {
        let MessageAnchor::FileAttachment { path, name, .. } = anchor else {
            continue;
        };
        let src = std::path::Path::new(path.trim());
        let meta = std::fs::metadata(src).map_err(|_| {
            HostError::NotFound(format!("Attached file '{}' does not exist", path.trim()))
        })?;
        if !meta.is_file() {
            return Err(HostError::InvalidArgument(format!(
                "Attached path '{}' must be a regular file",
                path.trim()
            )));
        }
        if meta.len() > MAX_FILE_ATTACHMENT_BYTES {
            return Err(HostError::InvalidArgument(format!(
                "Attached file '{}' exceeds the 25 MiB limit",
                name.trim()
            )));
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
        let dest = canonical_storage.join(format!("{}-{safe_name}", uuid::Uuid::new_v4()));
        std::fs::copy(src, &dest).map_err(|err| {
            HostError::Internal(anyhow::anyhow!(
                "copy attachment '{}' to {}: {err}",
                src.display(),
                dest.display()
            ))
        })?;
        staged.created_paths.push(dest.clone());
        *path = dest.to_string_lossy().into_owned();
    }
    Ok(staged)
}

pub(crate) fn extract_prompt_attachments(
    anchors_json: &str,
) -> Vec<devcroft_agent_runtime::PromptAttachment> {
    let Ok(anchors) = parse_message_anchors(anchors_json) else {
        return Vec::new();
    };
    anchors
        .into_iter()
        .filter_map(|anchor| match anchor {
            MessageAnchor::FileAttachment {
                path,
                name,
                mime_type,
            } => Some(devcroft_agent_runtime::PromptAttachment {
                path: std::path::PathBuf::from(path),
                name,
                mime_type,
            }),
            _ => None,
        })
        .collect()
}

pub(crate) fn prompt_with_artifact_anchors(mut prompt: String, anchors_json: &str) -> String {
    if anchors_json != "[]" && !anchors_json.is_empty() {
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
    fn materialize_file_attachments_copies_into_owned_storage_and_survives_source_deletion() {
        let temp = tempfile::tempdir().unwrap();
        let src = temp.path().join("ephemeral-shot.png");
        std::fs::write(&src, b"png-bytes").unwrap();
        let storage = temp.path().join("owned-attachments");

        let mut anchors = parse_message_anchors(
            &serde_json::json!([{
                "kind": "file_attachment",
                "path": src.to_string_lossy(),
                "name": "ephemeral-shot.png",
                "mime_type": "image/png"
            }])
            .to_string(),
        )
        .unwrap();

        let staged = materialize_file_attachments(&storage, &mut anchors).unwrap();
        staged.commit();
        std::fs::remove_file(&src).unwrap();

        let serialized = serde_json::to_string(&anchors).unwrap();
        let extracted = extract_prompt_attachments(&serialized);
        assert_eq!(extracted.len(), 1);
        assert!(
            extracted[0]
                .path
                .starts_with(storage.canonicalize().unwrap())
        );
        assert_eq!(std::fs::read(&extracted[0].path).unwrap(), b"png-bytes");

        // Re-materializing an existing snapshot creates an independent copy, and dropping
        // without commit removes the staged copy.
        let first_path = extracted[0].path.clone();
        let uncommitted = materialize_file_attachments(&storage, &mut anchors).unwrap();
        let second = extract_prompt_attachments(&serde_json::to_string(&anchors).unwrap());
        assert_ne!(second[0].path, first_path);
        assert!(second[0].path.exists());
        drop(uncommitted);
        assert!(!second[0].path.exists());
        assert!(first_path.exists());
    }

    #[test]
    fn validate_provider_attachments_enforces_antigravity_acp_limit() {
        let temp = tempfile::tempdir().unwrap();
        let large_png = temp.path().join("large.png");
        std::fs::write(&large_png, vec![0u8; 4 * 1024 * 1024]).unwrap();
        let medium_png = temp.path().join("medium.png");
        std::fs::write(&medium_png, vec![0u8; 2 * 1024 * 1024]).unwrap();

        let single_large = parse_message_anchors(
            &serde_json::json!([{
                "kind": "file_attachment",
                "path": large_png.to_string_lossy(),
                "name": "large.png",
                "mime_type": "image/png"
            }])
            .to_string(),
        )
        .unwrap();
        assert!(
            validate_provider_attachments(
                devcroft_agent_runtime::ProviderDriver::Antigravity,
                "check image",
                &single_large,
            )
            .is_err()
        );
        assert!(
            validate_provider_attachments(
                devcroft_agent_runtime::ProviderDriver::Codex,
                "check image",
                &single_large,
            )
            .is_ok()
        );

        let two_medium = parse_message_anchors(
            &serde_json::json!([
                {
                    "kind": "file_attachment",
                    "path": medium_png.to_string_lossy(),
                    "name": "m1.png",
                    "mime_type": "image/png"
                },
                {
                    "kind": "file_attachment",
                    "path": medium_png.to_string_lossy(),
                    "name": "m2.png",
                    "mime_type": "image/png"
                }
            ])
            .to_string(),
        )
        .unwrap();
        assert!(
            validate_provider_attachments(
                devcroft_agent_runtime::ProviderDriver::Antigravity,
                "check both",
                &two_medium,
            )
            .is_err()
        );

        assert!(
            validate_provider_attachments(
                devcroft_agent_runtime::ProviderDriver::Antigravity,
                "check one",
                &two_medium[..1],
            )
            .is_ok()
        );

        // JSON escaping expansion: a ~2.4 MiB image + seven 64 KiB newline files exceeds 4 MiB
        // once serialized to JSON even though raw byte sizes sum to < 3.7 MiB.
        let img = temp.path().join("combo.png");
        std::fs::write(&img, vec![0u8; 2_516_582]).unwrap();
        let nl_file = temp.path().join("newlines.txt");
        std::fs::write(&nl_file, "\n".repeat(65_536)).unwrap();
        let mut combo_json = vec![serde_json::json!({
            "kind": "file_attachment",
            "path": img.to_string_lossy(),
            "name": "combo.png",
            "mime_type": "image/png"
        })];
        for i in 0..7 {
            combo_json.push(serde_json::json!({
                "kind": "file_attachment",
                "path": nl_file.to_string_lossy(),
                "name": format!("nl-{i}.txt"),
                "mime_type": "text/plain"
            }));
        }
        let combo_anchors =
            parse_message_anchors(&serde_json::Value::Array(combo_json).to_string()).unwrap();
        assert!(
            validate_provider_attachments(
                devcroft_agent_runtime::ProviderDriver::Antigravity,
                "check json escaping",
                &combo_anchors,
            )
            .is_err()
        );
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
}
