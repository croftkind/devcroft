use std::fmt::Write;
use std::sync::Arc;

use devcroft_checklist::checklist_items;
use devcroft_protocol::v1::{
    AddTaskCommentRequest, ArchiveTaskRequest, CreateTaskRequest, DeleteTaskCommentRequest,
    DeleteTaskCommentResponse, DeleteTaskRequest, DeleteTaskResponse, GetTaskImageRequest,
    GetTaskRequest, LinkSessionTaskRequest, LinkSessionTaskResponse, LinkTaskArtifactRequest,
    LinkTaskArtifactResponse, LinkTaskPullRequestRequest, LinkTaskPullRequestResponse,
    ListTasksRequest, ListTasksResponse, PutTaskImageRequest, SessionLinkedTask, Subtask,
    TaskArtifactLink, TaskComment, TaskDetail, TaskImage, TaskProgress, TaskPullRequestLink,
    TaskSessionLink, TaskSummary, UnlinkSessionTaskRequest, UnlinkSessionTaskResponse,
    UnlinkTaskArtifactRequest, UnlinkTaskArtifactResponse, UnlinkTaskPullRequestRequest,
    UnlinkTaskPullRequestResponse, UpdateTaskCommentRequest, UpdateTaskRequest,
};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    db::{EventBus, WorkspaceRegistry, append_stream_event},
    error::{HostError, now_ms, require_text},
};

const SUMMARY_COLUMNS: &str = "
    task_id, task_number, COALESCE(parent_task_id, ''), title, status, sort_order,
    COALESCE(archived_at_ms, 0), created_at_ms,
    updated_at_ms, description,
    (SELECT COUNT(*) FROM tasks child WHERE child.parent_task_id = tasks.task_id AND child.archived_at_ms IS NULL),
    (SELECT COUNT(*) FROM tasks child WHERE child.parent_task_id = tasks.task_id AND child.archived_at_ms IS NULL AND child.status = 'done'),
    (SELECT COUNT(*) FROM task_pull_requests l WHERE l.task_id = tasks.task_id),
    (SELECT COUNT(*) FROM task_pull_requests l JOIN pull_requests USING (pull_request_id)
     WHERE l.task_id = tasks.task_id AND state = 'merged'),
    (SELECT COUNT(*) FROM session_tasks st WHERE st.task_id = tasks.task_id),
    (SELECT COUNT(*) FROM session_tasks st JOIN sessions USING (session_id)
     WHERE st.task_id = tasks.task_id AND cleanup_phase = 'active')";

const PR_COLUMNS: &str = "
    p.pull_request_id, p.workspace_repo_id, r.repo_name, p.pr_number, p.title, p.author,
    p.state, p.base_ref, p.head_ref, p.watched, p.checks_json, p.url, p.synced_at_ms, p.is_draft,
    p.additions, p.deletions, p.base_oid";

pub struct TaskManager {
    registry: Arc<WorkspaceRegistry>,
    events: Arc<EventBus>,
}

impl TaskManager {
    pub fn new(registry: Arc<WorkspaceRegistry>, events: Arc<EventBus>) -> Self {
        Self { registry, events }
    }

    pub fn put_task_image(&self, req: PutTaskImageRequest) -> Result<TaskImage, HostError> {
        let db = self.registry.open(&req.workspace_id)?;
        let (extension, mime) = crate::images::image_format(&req.content)?;
        let name = format!("{}.{extension}", hex::encode(Sha256::digest(&req.content)));
        db.with_tx(|tx| {
            tx.execute(
                "INSERT INTO main.task_images (name, mime_type, content) VALUES (?1, ?2, ?3)
                 ON CONFLICT (workspace_id, name) DO NOTHING",
                params![name, mime, req.content],
            )?;
            Ok(TaskImage {
                name,
                mime_type: mime.into(),
                content: vec![],
            })
        })
    }

    pub fn get_task_image(&self, req: GetTaskImageRequest) -> Result<TaskImage, HostError> {
        let db = self.registry.open(&req.workspace_id)?;
        db.with_conn(|conn| {
            conn.query_row(
                "SELECT name, mime_type, content FROM task_images WHERE name = ?1",
                [req.name],
                |row| {
                    Ok(TaskImage {
                        name: row.get(0)?,
                        mime_type: row.get(1)?,
                        content: row.get(2)?,
                    })
                },
            )
            .optional()?
            .ok_or_else(|| HostError::NotFound("Task image not found.".into()))
        })
    }

    pub fn list_tasks(&self, req: ListTasksRequest) -> Result<ListTasksResponse, HostError> {
        let db = self.registry.open(&req.workspace_id)?;
        if !req.status.trim().is_empty() {
            validate_status(req.status.trim())?;
        }
        db.with_conn(|conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT {SUMMARY_COLUMNS} FROM tasks
                 WHERE (?1 OR archived_at_ms IS NULL)
                   AND (?2 = '' OR status = ?2)
                   AND (?3 = '' OR parent_task_id = ?3)
                   AND (NOT ?4 OR parent_task_id IS NULL)
                   AND (?5 = '' OR instr(lower(title), lower(?5)) > 0
                        OR instr(lower(description), lower(?5)) > 0
                        OR '#' || task_number = ?5 OR CAST(task_number AS TEXT) = ?5)
                 ORDER BY completed_at_ms DESC NULLS FIRST, sort_order, task_number"
            ))?;
            let rows = stmt.query_map(
                params![
                    req.include_archived,
                    req.status.trim(),
                    req.parent_task_id.trim(),
                    req.top_level_only,
                    req.query.trim()
                ],
                |row| summary_row(row, db.workspace_id()),
            )?;
            let tasks = rows
                .map(|row| row.map(|(summary, _)| summary))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(ListTasksResponse { tasks })
        })
    }

    pub fn get_task(&self, req: GetTaskRequest) -> Result<TaskDetail, HostError> {
        let db = self.registry.open(&req.workspace_id)?;
        db.with_conn(|conn| load_task(conn, db.workspace_id(), &req.task_id))
    }

    pub fn create_task(&self, req: CreateTaskRequest) -> Result<TaskDetail, HostError> {
        let title = require_text(&req.title, "title is required")?;
        let status = if req.status.trim().is_empty() {
            "todo"
        } else {
            req.status.trim()
        };
        validate_status(status)?;
        let task_id = self.change(&req.workspace_id, "task_created", "", |tx| {
            let parent = validate_parent(tx, "", &req.parent_task_id)?;
            let number: i64 = tx.query_row("SELECT next_task_number FROM workspace_meta", [], |r| r.get(0))?;
            tx.execute("UPDATE main.workspaces SET next_task_number = next_task_number + 1 WHERE workspace_id=current_workspace()", [])?;
            let task_id = format!("tsk-{}", Uuid::new_v4());
            let now = now_ms();
            tx.execute(
                "INSERT INTO main.tasks (task_id, task_number, parent_task_id, title, description, status,
                                    sort_order, created_at_ms, updated_at_ms, completed_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8, CASE WHEN ?6 = 'done' THEN ?8 END)",
                params![task_id, number, parent, title, req.description, status, req.sort_order, now],
            )?;
            for session_id in &req.session_ids {
                link_session_task_in_tx(tx, session_id, &task_id, now, SessionTaskLink::Context)?;
            }
            for artifact_id in &req.artifact_ids {
                link_artifact(tx, &task_id, artifact_id, "reference", now)?;
            }
            Ok(task_id)
        })?;
        self.get_task(GetTaskRequest {
            workspace_id: req.workspace_id,
            task_id,
        })
    }

    pub fn update_task(&self, req: UpdateTaskRequest) -> Result<TaskDetail, HostError> {
        let title = req
            .title
            .as_deref()
            .map(|value| require_text(value, "title cannot be empty"))
            .transpose()?;
        let status = req.status.as_deref().map(str::trim);
        if let Some(status) = status {
            validate_status(status)?;
        }
        self.change(&req.workspace_id, "task_updated", &req.task_id, |tx| {
            require_entity(tx, "tasks", "task_id", &req.task_id)?;
            let parent = req.parent_task_id.as_deref().map(|parent| validate_parent(tx, &req.task_id, parent)).transpose()?;
            tx.execute(
                "UPDATE main.tasks SET title = COALESCE(?2, title), description = COALESCE(?3, description),
                                  status = COALESCE(?4, status), sort_order = COALESCE(?5, sort_order),
                                  parent_task_id = CASE WHEN ?6 THEN ?7 ELSE parent_task_id END,
                                  completed_at_ms = CASE
                                      WHEN ?4 IS NULL OR ?4 = status THEN completed_at_ms
                                      WHEN ?4 = 'done' THEN ?8
                                  END,
                                  updated_at_ms = ?8 WHERE task_id = ?1",
                params![req.task_id, title, req.description, status, req.sort_order, parent.is_some(), parent.flatten(), now_ms()],
            )?;
            Ok(())
        })?;
        self.get_task(GetTaskRequest {
            workspace_id: req.workspace_id,
            task_id: req.task_id,
        })
    }

    pub fn archive_task(&self, req: ArchiveTaskRequest) -> Result<TaskDetail, HostError> {
        self.change(&req.workspace_id, "task_archived", &req.task_id, |tx| {
            require_entity(tx, "tasks", "task_id", &req.task_id)?;
            let now = now_ms();
            tx.execute(
                "UPDATE main.tasks SET archived_at_ms = CASE WHEN ?2 THEN COALESCE(archived_at_ms, ?3) END,
                                  updated_at_ms = ?3 WHERE task_id = ?1",
                params![req.task_id, req.archived, now],
            )?;
            Ok(())
        })?;
        self.get_task(GetTaskRequest {
            workspace_id: req.workspace_id,
            task_id: req.task_id,
        })
    }

    pub fn delete_task(&self, req: DeleteTaskRequest) -> Result<DeleteTaskResponse, HostError> {
        let deleted = self.change(&req.workspace_id, "task_deleted", &req.task_id, |tx| {
            Ok(tx.execute("DELETE FROM main.tasks WHERE task_id = ?1", [&req.task_id])? > 0)
        })?;
        Ok(DeleteTaskResponse { deleted })
    }

    pub fn add_task_comment(&self, req: AddTaskCommentRequest) -> Result<TaskComment, HostError> {
        require_text(&req.body, "body is required")?;
        let author = match req.author_kind.as_str() {
            "" | "user" => "user",
            "agent" => "agent",
            "system" => "system",
            _ => {
                return Err(HostError::InvalidArgument(
                    "unknown task comment author kind".to_owned(),
                ));
            }
        };
        let comment_id = self.change(&req.workspace_id, "task_comment_added", &req.task_id, |tx| {
            require_entity(tx, "tasks", "task_id", &req.task_id)?;
            let session_id = non_empty(&req.session_id);
            let conversation_id = non_empty(&req.conversation_id);
            if let Some(session_id) = session_id {
                require_entity(tx, "sessions", "session_id", session_id)?;
            }
            if let Some(conversation_id) = conversation_id {
                let (kind, conversation_session, pull_request_id): (String, Option<String>, Option<String>) = tx.query_row(
                    "SELECT kind, session_id, pull_request_id FROM conversations WHERE conversation_id = ?1",
                    [conversation_id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                ).optional()?.ok_or_else(|| HostError::NotFound(format!("conversation '{conversation_id}' was not found")))?;
                if conversation_session.as_deref() != session_id {
                    return Err(HostError::InvalidArgument("comment conversation does not belong to the session".to_owned()));
                }
                if author == "agent" && matches!(kind.as_str(), "session_review" | "pr_review") {
                    let linked: bool = tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM session_tasks WHERE task_id = ?1 AND session_id = ?2
                                       UNION ALL
                                       SELECT 1 FROM task_pull_requests WHERE task_id = ?1 AND pull_request_id = ?3)",
                        params![req.task_id, session_id, pull_request_id], |row| row.get(0),
                    )?;
                    if !linked {
                        return Err(HostError::FailedPrecondition(
                            "review comments require a task linked to the review's session or pull request".to_owned(),
                        ));
                    }
                }
            }
            let comment_id = format!("comment-{}", Uuid::new_v4());
            let now = now_ms();
            tx.execute(
                "INSERT INTO main.task_comments (comment_id, task_id, author_kind, author_label, session_id,
                                            conversation_id, body, created_at_ms, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
                params![comment_id, req.task_id, author, req.author_label, session_id, conversation_id, req.body, now],
            )?;
            Ok(comment_id)
        })?;
        self.get_comment(&req.workspace_id, &req.task_id, &comment_id)
    }

    pub fn update_task_comment(
        &self,
        req: UpdateTaskCommentRequest,
    ) -> Result<TaskComment, HostError> {
        self.update_comment(req, None)
    }

    pub(crate) fn update_comment(
        &self,
        req: UpdateTaskCommentRequest,
        agent_conversation: Option<&str>,
    ) -> Result<TaskComment, HostError> {
        require_text(&req.body, "body is required")?;
        self.change(&req.workspace_id, "task_comment_updated", &req.task_id, |tx| {
            let old = load_comment(tx, &req.task_id, &req.comment_id)?;
            if let Some(conversation_id) = agent_conversation
                && (old.author_kind != "agent" || old.conversation_id != conversation_id)
            {
                return Err(HostError::FailedPrecondition("agents can edit comments from their own conversation".to_owned()));
            }
            tx.execute(
                "UPDATE main.task_comments SET body = ?3, updated_at_ms = ?4 WHERE task_id = ?1 AND comment_id = ?2",
                params![req.task_id, req.comment_id, req.body, now_ms()],
            )?;
            Ok(())
        })?;
        self.get_comment(&req.workspace_id, &req.task_id, &req.comment_id)
    }

    fn get_comment(
        &self,
        workspace_id: &str,
        task_id: &str,
        comment_id: &str,
    ) -> Result<TaskComment, HostError> {
        self.registry
            .open(workspace_id)?
            .with_conn(|conn| load_comment(conn, task_id, comment_id))
    }

    pub fn delete_task_comment(
        &self,
        req: DeleteTaskCommentRequest,
    ) -> Result<DeleteTaskCommentResponse, HostError> {
        let deleted = self.change(
            &req.workspace_id,
            "task_comment_deleted",
            &req.task_id,
            |tx| {
                Ok(tx.execute(
                    "DELETE FROM main.task_comments WHERE task_id = ?1 AND comment_id = ?2",
                    params![req.task_id, req.comment_id],
                )? > 0)
            },
        )?;
        Ok(DeleteTaskCommentResponse { deleted })
    }

    pub fn link_session_task(
        &self,
        req: LinkSessionTaskRequest,
    ) -> Result<LinkSessionTaskResponse, HostError> {
        self.change(
            &req.workspace_id,
            "session_task_linked",
            &req.task_id,
            |tx| {
                link_session_task_in_tx(
                    tx,
                    &req.session_id,
                    &req.task_id,
                    now_ms(),
                    SessionTaskLink::Context,
                )
            },
        )?;
        Ok(LinkSessionTaskResponse { linked: true })
    }

    pub fn unlink_session_task(
        &self,
        req: UnlinkSessionTaskRequest,
    ) -> Result<UnlinkSessionTaskResponse, HostError> {
        let unlinked = self.change(
            &req.workspace_id,
            "session_task_unlinked",
            &req.task_id,
            |tx| {
                Ok(tx.execute(
                    "DELETE FROM main.session_tasks WHERE task_id = ?1 AND session_id = ?2",
                    params![req.task_id, req.session_id],
                )? > 0)
            },
        )?;
        Ok(UnlinkSessionTaskResponse { unlinked })
    }

    pub fn link_task_artifact(
        &self,
        req: LinkTaskArtifactRequest,
    ) -> Result<LinkTaskArtifactResponse, HostError> {
        let relation = non_empty(&req.relation).unwrap_or("reference");
        self.change(
            &req.workspace_id,
            "task_artifact_linked",
            &req.task_id,
            |tx| {
                require_entity(tx, "tasks", "task_id", &req.task_id)?;
                link_artifact(tx, &req.task_id, &req.artifact_id, relation, now_ms())
            },
        )?;
        Ok(LinkTaskArtifactResponse { linked: true })
    }

    pub fn unlink_task_artifact(
        &self,
        req: UnlinkTaskArtifactRequest,
    ) -> Result<UnlinkTaskArtifactResponse, HostError> {
        let unlinked = self.change(&req.workspace_id, "task_artifact_unlinked", &req.task_id, |tx| {
            Ok(tx.execute(
                "DELETE FROM main.task_artifacts WHERE task_id = ?1 AND artifact_id = ?2 AND (?3 = '' OR relation = ?3)",
                params![req.task_id, req.artifact_id, req.relation.trim()],
            )? > 0)
        })?;
        Ok(UnlinkTaskArtifactResponse { unlinked })
    }

    pub fn link_task_pull_request(
        &self,
        req: LinkTaskPullRequestRequest,
    ) -> Result<LinkTaskPullRequestResponse, HostError> {
        let pull_request_id = self.change(&req.workspace_id, "task_pull_request_linked", &req.task_id, |tx| {
            let id = if let Some(id) = non_empty(&req.pull_request_id) {
                require_entity(tx, "pull_requests", "pull_request_id", id)?;
                id.to_owned()
            } else {
                let repo_id = require_text(&req.workspace_repo_id, "workspace_repo_id is required")?;
                let number: i64 = req.pull_request.trim().trim_end_matches('/').rsplit(['/', '#']).next()
                    .and_then(|value| value.parse().ok()).filter(|n| *n > 0)
                    .ok_or_else(|| HostError::InvalidArgument("pull_request must specify a PR number or URL".to_owned()))?;
                tx.query_row(
                    "SELECT pull_request_id FROM pull_requests WHERE workspace_repo_id = ?1 AND pr_number = ?2",
                    params![repo_id, number], |row| row.get(0),
                ).optional()?.ok_or_else(|| HostError::NotFound(format!("pull request #{number} is not in the workspace")))?
            };
            link_task_pull_request_in_tx(tx, &req.task_id, &id)?;
            Ok(id)
        })?;
        Ok(LinkTaskPullRequestResponse { pull_request_id })
    }

    pub fn unlink_task_pull_request(
        &self,
        req: UnlinkTaskPullRequestRequest,
    ) -> Result<UnlinkTaskPullRequestResponse, HostError> {
        let unlinked = self.change(
            &req.workspace_id,
            "task_pull_request_unlinked",
            &req.task_id,
            |tx| {
                Ok(tx.execute(
                    "DELETE FROM main.task_pull_requests WHERE task_id = ?1 AND pull_request_id = ?2",
                    params![req.task_id, req.pull_request_id],
                )? > 0)
            },
        )?;
        Ok(UnlinkTaskPullRequestResponse { unlinked })
    }

    fn change<T: Serialize>(
        &self,
        workspace_id: &str,
        event_kind: &str,
        task_id: &str,
        action: impl FnOnce(&Connection) -> Result<T, HostError>,
    ) -> Result<T, HostError> {
        let db = self.registry.open(workspace_id)?;
        let (result, _) = db.with_tx_post_commit(
            |tx| {
                let result = action(tx)?;
                let receipt = serde_json::to_value(&result)?;
                let event_task_id = if task_id.is_empty() {
                    receipt.as_str().unwrap_or_default()
                } else {
                    task_id
                };
                let event = append_stream_event(
                    tx,
                    &format!("workspace:{workspace_id}"),
                    event_kind,
                    &json!({ "task_id": event_task_id }),
                )?;

                Ok((result, Some(event)))
            },
            |(_, event)| {
                if let Some(event) = event {
                    self.events.publish_workspace(workspace_id, event.clone());
                }
                Ok(())
            },
        )?;
        Ok(result)
    }
}

pub(crate) fn require_task(conn: &Connection, task_id: &str) -> Result<(), HostError> {
    require_entity(conn, "tasks", "task_id", task_id)
}

/// The caller resolves the PR in this workspace before linking it.
pub(crate) fn link_task_pull_request_in_tx(
    conn: &Connection,
    task_id: &str,
    pull_request_id: &str,
) -> Result<bool, HostError> {
    require_task(conn, task_id)?;
    Ok(conn.execute(
        "INSERT INTO main.task_pull_requests (task_id, pull_request_id, created_at_ms)
         VALUES (?1, ?2, ?3) ON CONFLICT DO NOTHING",
        params![task_id, pull_request_id, now_ms()],
    )? > 0)
}

pub(crate) enum SessionTaskLink {
    Context,
    Implementation,
}

pub(crate) fn link_session_task_in_tx(
    conn: &Connection,
    session_id: &str,
    task_id: &str,
    now: i64,
    link: SessionTaskLink,
) -> Result<(), HostError> {
    require_entity(conn, "sessions", "session_id", session_id)?;
    require_entity(conn, "tasks", "task_id", task_id)?;
    conn.execute(
        "INSERT INTO main.session_tasks (session_id, task_id, created_at_ms, implementation) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT DO NOTHING",
        params![session_id, task_id, now, matches!(link, SessionTaskLink::Implementation)],
    )?;
    Ok(())
}

fn link_artifact(
    conn: &Connection,
    task_id: &str,
    artifact_id: &str,
    relation: &str,
    now: i64,
) -> Result<(), HostError> {
    require_entity(conn, "artifacts", "artifact_id", artifact_id)?;
    conn.execute(
        "INSERT INTO main.task_artifacts (task_id, artifact_id, relation, created_at_ms) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT DO NOTHING",
        params![task_id, artifact_id, relation, now],
    )?;
    Ok(())
}

fn require_entity(conn: &Connection, table: &str, key: &str, value: &str) -> Result<(), HostError> {
    require_text(value, &format!("{key} is required"))?;
    let found: bool = conn.query_row(
        &format!("SELECT EXISTS (SELECT 1 FROM {table} WHERE {key} = ?1)"),
        [value],
        |row| row.get(0),
    )?;
    if !found {
        return Err(HostError::NotFound(format!(
            "{key} '{value}' was not found"
        )));
    }
    Ok(())
}

fn validate_parent<'a>(
    conn: &Connection,
    task_id: &str,
    parent_id: &'a str,
) -> Result<Option<&'a str>, HostError> {
    let Some(parent_id) = non_empty(parent_id) else {
        return Ok(None);
    };
    require_entity(conn, "tasks", "task_id", parent_id)?;
    let cycle: bool = conn.query_row(
        "WITH RECURSIVE ancestors(task_id, parent_task_id) AS (
            SELECT task_id, parent_task_id FROM tasks WHERE task_id = ?1
            UNION
            SELECT t.task_id, t.parent_task_id FROM tasks t JOIN ancestors a ON a.parent_task_id = t.task_id
         )
         SELECT EXISTS (SELECT 1 FROM ancestors WHERE task_id = ?2)",
        params![parent_id, task_id], |row| row.get(0),
    )?;
    if cycle {
        return Err(HostError::InvalidArgument(
            "a task cannot be its own ancestor".to_owned(),
        ));
    }
    Ok(Some(parent_id))
}

fn validate_status(value: &str) -> Result<(), HostError> {
    if matches!(value, "todo" | "in_progress" | "done") {
        Ok(())
    } else {
        Err(HostError::InvalidArgument(
            "status must be todo, in_progress, or done".to_owned(),
        ))
    }
}

fn non_empty(value: &str) -> Option<&str> {
    let value = value.trim();
    (!value.is_empty()).then_some(value)
}

fn summary_row(row: &Row<'_>, workspace_id: &str) -> rusqlite::Result<(TaskSummary, String)> {
    let description: String = row.get(9)?;
    let mut progress = TaskProgress {
        subtask_total: row.get(10)?,
        subtask_done: row.get(11)?,
        pr_total: row.get(12)?,
        pr_merged: row.get(13)?,
        session_count: row.get(14)?,
        active_session_count: row.get(15)?,
        ..Default::default()
    };
    for (_, checked) in checklist_items(&description) {
        progress.checklist_total += 1;
        progress.checklist_done += i32::from(checked);
    }
    Ok((
        TaskSummary {
            workspace_id: workspace_id.to_owned(),
            task_id: row.get(0)?,
            task_number: row.get(1)?,
            parent_task_id: row.get(2)?,
            title: row.get(3)?,
            status: row.get(4)?,
            sort_order: row.get(5)?,
            archived_at_ms: row.get(6)?,
            created_at_ms: row.get(7)?,
            updated_at_ms: row.get(8)?,
            progress: Some(progress),
        },
        description,
    ))
}

const COMMENT_COLUMNS: &str =
    "comment_id, task_id, author_kind, author_label, COALESCE(session_id, ''),
    COALESCE(conversation_id, ''), body, created_at_ms, updated_at_ms";

fn comment_row(row: &Row<'_>) -> rusqlite::Result<TaskComment> {
    Ok(TaskComment {
        comment_id: row.get(0)?,
        task_id: row.get(1)?,
        author_kind: row.get(2)?,
        author_label: row.get(3)?,
        session_id: row.get(4)?,
        conversation_id: row.get(5)?,
        body: row.get(6)?,
        created_at_ms: row.get(7)?,
        updated_at_ms: row.get(8)?,
    })
}

fn load_comment(
    conn: &Connection,
    task_id: &str,
    comment_id: &str,
) -> Result<TaskComment, HostError> {
    conn.query_row(
        &format!(
            "SELECT {COMMENT_COLUMNS} FROM task_comments WHERE task_id = ?1 AND comment_id = ?2"
        ),
        params![task_id, comment_id],
        comment_row,
    )
    .optional()?
    .ok_or_else(|| HostError::NotFound(format!("task comment '{comment_id}' was not found")))
}

fn pull_request_row(row: &Row<'_>) -> rusqlite::Result<TaskPullRequestLink> {
    Ok(TaskPullRequestLink {
        pull_request_id: row.get(0)?,
        workspace_repo_id: row.get(1)?,
        repo_name: row.get(2)?,
        pr_number: row.get(3)?,
        title: row.get(4)?,
        author: row.get(5)?,
        state: row.get(6)?,
        base_ref: row.get(7)?,
        head_ref: row.get(8)?,
        watched: row.get(9)?,
        checks_json: row.get(10)?,
        url: row.get(11)?,
        synced_at_ms: row.get(12)?,
        is_draft: row.get(13)?,
        additions: row.get(14)?,
        deletions: row.get(15)?,
        base_oid: row.get(16)?,
        created_at_ms: row.get(17)?,
    })
}

fn load_task(
    conn: &Connection,
    workspace_id: &str,
    task_id: &str,
) -> Result<TaskDetail, HostError> {
    let (summary, description) = conn
        .query_row(
            &format!("SELECT {SUMMARY_COLUMNS} FROM tasks WHERE task_id = ?1"),
            [task_id],
            |row| summary_row(row, workspace_id),
        )
        .optional()?
        .ok_or_else(|| HostError::NotFound(format!("task '{task_id}' was not found")))?;

    let mut query = conn.prepare(
        "SELECT task_id, task_number, title, status, description FROM tasks
         WHERE parent_task_id = ?1 AND archived_at_ms IS NULL ORDER BY sort_order, task_number",
    )?;
    let subtasks = query
        .query_map([task_id], |row| {
            Ok(Subtask {
                task_id: row.get(0)?,
                task_number: row.get(1)?,
                title: row.get(2)?,
                status: row.get(3)?,
                description: row.get(4)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let mut query = conn.prepare(&format!(
        "SELECT {COMMENT_COLUMNS} FROM task_comments WHERE task_id = ?1 ORDER BY created_at_ms, rowid"
    ))?;
    let comments = query
        .query_map([task_id], comment_row)?
        .collect::<Result<Vec<_>, _>>()?;

    let mut query = conn.prepare(
        "SELECT s.session_id, s.title, COALESCE(c.conversation_id, ''), s.cleanup_phase, s.updated_at_ms, st.created_at_ms,
            (SELECT COUNT(*) FROM conversations c JOIN work_requests w USING (conversation_id)
             WHERE c.session_id = s.session_id AND w.status = 'running'),
            (SELECT COUNT(*) FROM conversations c JOIN runtime_requests q USING (conversation_id)
             WHERE c.session_id = s.session_id AND q.status = 'pending'),
            (SELECT COUNT(*) FROM delegations d WHERE d.session_id = s.session_id AND d.status = 'blocked'), st.implementation
         FROM session_tasks st JOIN sessions s USING (session_id)
         LEFT JOIN conversations c ON c.session_id = s.session_id AND c.kind = 'session_main'
         WHERE st.task_id = ?1 ORDER BY s.updated_at_ms DESC, s.session_id",
    )?;
    let sessions = query
        .query_map([task_id], |row| {
            Ok(TaskSessionLink {
                session_id: row.get(0)?,
                title: row.get(1)?,
                main_conversation_id: row.get(2)?,
                cleanup_phase: row.get(3)?,
                updated_at_ms: row.get(4)?,
                linked_at_ms: row.get(5)?,
                running_thread_count: row.get(6)?,
                pending_approval_count: row.get(7)?,
                blocker_count: row.get(8)?,
                implementation: row.get(9)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let mut query = conn.prepare(
        "SELECT a.artifact_id, a.title, a.mime_type, a.latest_rev, ta.relation, ta.created_at_ms
         FROM task_artifacts ta JOIN artifacts a USING (artifact_id)
         WHERE ta.task_id = ?1 ORDER BY ta.created_at_ms, a.artifact_id, ta.relation",
    )?;
    let artifacts = query
        .query_map([task_id], |row| {
            Ok(TaskArtifactLink {
                artifact_id: row.get(0)?,
                title: row.get(1)?,
                mime_type: row.get(2)?,
                latest_rev: row.get(3)?,
                relation: row.get(4)?,
                created_at_ms: row.get(5)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let mut query = conn.prepare(&format!(
        "SELECT {PR_COLUMNS}, l.created_at_ms FROM task_pull_requests l
         JOIN pull_requests p USING (pull_request_id) JOIN workspace_repos r USING (workspace_repo_id)
         WHERE l.task_id = ?1 ORDER BY l.created_at_ms, p.pull_request_id"
    ))?;
    let pull_requests = query
        .query_map([task_id], pull_request_row)?
        .collect::<Result<Vec<_>, _>>()?;

    Ok(TaskDetail {
        summary: Some(summary),
        description,
        subtasks,
        comments,
        sessions,
        artifacts,
        pull_requests,
    })
}

pub(crate) fn linked_tasks(
    conn: &Connection,
    session_id: &str,
) -> Result<Vec<SessionLinkedTask>, HostError> {
    let mut stmt = conn.prepare(
        "SELECT t.task_id, t.task_number, t.title, t.status, COALESCE(t.parent_task_id, ''), st.implementation
         FROM session_tasks st JOIN tasks t USING (task_id)
         WHERE st.session_id = ?1 ORDER BY t.task_number",
    )?;
    let rows = stmt.query_map([session_id], |r| {
        Ok(SessionLinkedTask {
            task_id: r.get(0)?,
            task_number: r.get(1)?,
            title: r.get(2)?,
            status: r.get(3)?,
            parent_task_id: r.get(4)?,
            implementation: r.get(5)?,
        })
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

pub(crate) fn session_pull_requests(
    conn: &Connection,
    session_id: &str,
) -> Result<Vec<TaskPullRequestLink>, HostError> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {PR_COLUMNS}, p.updated_at_ms FROM pull_requests p JOIN workspace_repos r USING (workspace_repo_id)
         WHERE p.session_id = ?1 ORDER BY p.updated_at_ms DESC, p.pull_request_id"
    ))?;
    Ok(stmt
        .query_map([session_id], pull_request_row)?
        .collect::<Result<Vec<_>, _>>()?)
}

pub(crate) fn launch_context(
    conn: &Connection,
    session_id: &str,
) -> Result<Option<String>, HostError> {
    // Fetch just the launch fields in a fixed number of queries. Joining all
    // relations at once would multiply the rows for each linked task.
    let mut tasks = conn.prepare(
        "SELECT t.task_id, t.task_number, t.title, t.status, t.description
         FROM session_tasks st JOIN tasks t USING(task_id)
         WHERE st.session_id = ?1 ORDER BY t.task_number",
    )?;
    let mut entries = tasks
        .query_map([session_id], |r| {
            let id: String = r.get(0)?;
            let header = format!(
                "### #{} {} ({})\nTask ID: {id}\n\n{}\n\n",
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?
            );
            Ok((id, header))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    if entries.is_empty() {
        return Ok(None);
    }
    let mut by_id: std::collections::HashMap<_, _> = entries
        .iter_mut()
        .map(|(id, text)| (id.as_str(), text))
        .collect();
    for sql in [
        "SELECT st.task_id, printf('- Subtask #%d %s (%s)', t.task_number, t.title, t.status)
         FROM session_tasks st JOIN tasks t ON t.parent_task_id = st.task_id
         WHERE st.session_id = ?1 AND t.archived_at_ms IS NULL ORDER BY t.sort_order, t.task_number",
        "SELECT st.task_id, printf('- Artifact %s (%s, %s): %s', a.title, ta.relation, a.artifact_id, rev.summary)
         FROM session_tasks st JOIN task_artifacts ta USING(task_id) JOIN artifacts a USING(artifact_id)
         LEFT JOIN artifact_revisions rev ON rev.artifact_id = a.artifact_id AND rev.rev = a.latest_rev
         WHERE st.session_id = ?1 ORDER BY ta.created_at_ms, a.artifact_id, ta.relation",
        "SELECT st.task_id, printf('- PR %s/#%d %s (%s): %s', r.repo_name, p.pr_number, p.title, p.state, p.url)
         FROM session_tasks st JOIN task_pull_requests l USING(task_id)
         JOIN pull_requests p USING(pull_request_id) JOIN workspace_repos r USING(workspace_repo_id)
         WHERE st.session_id = ?1 ORDER BY l.created_at_ms, p.pull_request_id",
        "SELECT task_id, printf('\n%s (%s):\n%s', author_label, author_kind, body) FROM (
            SELECT c.task_id, c.author_label, c.author_kind, c.body,
                   row_number() OVER (PARTITION BY c.task_id ORDER BY c.created_at_ms DESC, c.rowid DESC) AS rn
            FROM session_tasks st JOIN task_comments c USING(task_id) WHERE st.session_id = ?1
         ) WHERE rn <= 5 ORDER BY rn DESC",
    ] {
        let mut stmt = conn.prepare(sql)?;
        let mut rows = stmt.query([session_id])?;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            if let Some(entry) = by_id.get_mut(id.as_str()) {
                writeln!(entry, "{}", row.get::<_, String>(1)?).unwrap();
            }
        }
    }
    let mut output = String::from("## Linked Tasks\n\n");
    for (_, entry) in entries {
        output.push_str(&entry);
        output.push('\n');
    }
    Ok(Some(output))
}
