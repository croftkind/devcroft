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
    }
}

pub(crate) fn prompt_with_artifact_anchors(mut prompt: String, anchors_json: &str) -> String {
    if anchors_json != "[]" && !anchors_json.is_empty() {
        prompt.push_str(
            "\n\nContext selections attached by the user (quoted data from exact revisions or PR diff lines):\n",
        );
        prompt.push_str(anchors_json);
    }
    prompt
}
