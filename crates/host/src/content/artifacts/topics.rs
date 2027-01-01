use devcroft_protocol::v1::{ChangeArtifactTopicRequest, ChangeArtifactTopicResponse};
use rusqlite::{Connection, params};
use serde_json::json;

use super::{ContentManager, HostError, append_stream_event, require_text};

fn normalize(input: &str) -> Result<String, HostError> {
    let name = input.split_whitespace().collect::<Vec<_>>().join(" ");
    if !input.is_empty() && name.is_empty() {
        return Err(HostError::InvalidArgument(
            "Topic name cannot be only whitespace".into(),
        ));
    }
    if name.chars().count() > 80 || name.chars().any(char::is_control) {
        return Err(HostError::InvalidArgument(
            "Use a topic of at most 80 characters without control characters".into(),
        ));
    }
    if name.eq_ignore_ascii_case("Uncategorized") {
        return Err(HostError::InvalidArgument(
            "Uncategorized is reserved. Use an empty topic instead".into(),
        ));
    }
    Ok(name)
}

// Workspace reads use the scoped artifacts view. SQLite NOCASE only folds ASCII.
pub(super) fn resolve(conn: &Connection, input: &str) -> Result<String, HostError> {
    let name = normalize(input)?;
    if !name.is_empty() {
        let key = name.to_lowercase();
        let mut stmt = conn.prepare("SELECT DISTINCT topic FROM artifacts WHERE topic <> ''")?;
        for row in stmt.query_map([], |r| r.get::<_, String>(0))? {
            let existing = row?;
            if existing.to_lowercase() == key {
                return Ok(existing);
            }
        }
    }
    Ok(name)
}

fn change_group(
    tx: &Connection,
    workspace_id: &str,
    req: &ChangeArtifactTopicRequest,
    mut destination: String,
) -> Result<String, HostError> {
    let source = resolve(tx, &req.source_topic)?;
    let exists = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM artifacts WHERE topic = ?1 AND archived_at_ms IS NULL)",
        [&destination],
        |r| r.get::<_, bool>(0),
    )?;
    if req.merge {
        if destination.is_empty() || destination == source || !exists {
            return Err(HostError::FailedPrecondition(
                "Choose another existing topic".into(),
            ));
        }
    } else if destination == source {
        // Renaming is the only operation that changes a topic's display casing.
        destination = normalize(&req.topic)?;
    } else if !destination.is_empty() && exists {
        return Err(HostError::FailedPrecondition(
            "Topic already exists. Use Merge instead".into(),
        ));
    }
    let changed = tx.execute(
        "UPDATE main.artifacts SET topic = ?1 WHERE workspace_id = ?2 AND topic = ?3",
        params![destination, workspace_id, source],
    )?;
    if changed == 0 {
        return Err(HostError::NotFound("Source topic no longer exists".into()));
    }
    Ok(destination)
}

impl ContentManager {
    pub(crate) fn list_artifact_topics(
        &self,
        workspace_id: &str,
    ) -> Result<Vec<(String, i64)>, HostError> {
        self.registry.open(workspace_id)?.with_conn(|conn| {
            let mut stmt = conn.prepare("SELECT topic, COUNT(*) FROM artifacts
                WHERE archived_at_ms IS NULL AND topic <> '' GROUP BY topic ORDER BY topic COLLATE NOCASE")?;
            Ok(stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?.collect::<Result<_, _>>()?)
        })
    }

    pub fn change_artifact_topic(
        &self,
        req: ChangeArtifactTopicRequest,
    ) -> Result<ChangeArtifactTopicResponse, HostError> {
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let source = req.source_topic.as_str();
        if source.is_empty() == req.artifact_ids.is_empty() || (req.merge && source.is_empty()) {
            return Err(HostError::InvalidArgument(
                "Specify either artifact IDs or a source topic".into(),
            ));
        }
        let ws = self.registry.open(workspace_id)?;
        let (topic, _) = ws.with_tx_post_commit(
            |tx| {
                let mut topic = resolve(tx, &req.topic)?;
                if source.is_empty() {
                    let mut update = tx.prepare(
                        "UPDATE main.artifacts SET topic = ?1 WHERE workspace_id = ?2 AND artifact_id = ?3",
                    )?;
                    for id in &req.artifact_ids {
                        if update.execute(params![topic, workspace_id, id])? == 0 {
                            return Err(HostError::NotFound(format!("Artifact '{id}' not found")));
                        }
                    }
                } else {
                    topic = change_group(tx, workspace_id, &req, topic)?;
                }
                let event = append_stream_event(
                    tx,
                    &format!("workspace:{workspace_id}"),
                    "artifact_topics_changed",
                    &json!({"workspace_id": workspace_id}),
                )?;
                Ok((topic, event))
            },
            |(_, event)| {
                self.events.publish_workspace(workspace_id, event.clone());
                Ok(())
            },
        )?;
        Ok(ChangeArtifactTopicResponse { topic })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canonicalizes_topic_names_and_reserves_the_fallback() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE artifacts(topic TEXT); INSERT INTO artifacts VALUES ('Café UI')",
        )
        .unwrap();
        assert_eq!(resolve(&db, " CAFÉ   ui ").unwrap(), "Café UI");
        assert_eq!(resolve(&db, " New   work ").unwrap(), "New work");
        assert_eq!(resolve(&db, "").unwrap(), "");
        assert!(resolve(&db, "    ").is_err());
        assert!(resolve(&db, "uncategorized").is_err());
        assert!(resolve(&db, &"a".repeat(81)).is_err());
    }
}
