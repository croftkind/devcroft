use devcroft_next_protocol::v1::{
    AddTaskCommentRequest, CreateTaskRequest, GetTaskRequest, LinkSessionTaskRequest,
    LinkTaskArtifactRequest, LinkTaskPullRequestRequest, ListTasksRequest,
    UnlinkSessionTaskRequest, UnlinkTaskArtifactRequest, UnlinkTaskPullRequestRequest,
    UpdateTaskCommentRequest, UpdateTaskRequest,
};
use serde_json::{Value, json};

use super::{
    McpAttemptContext, optional_string_arg, optional_string_array_arg, require_string_arg,
};
use crate::{error::HostError, tasks::TaskManager};

pub(super) fn schema(name: &str) -> Option<Value> {
    let (description, required, fields): (&str, &[&str], &[(&str, &str)]) = match name {
        "list_tasks" => (
            "Find workspace tasks and inspect their progress.",
            &[],
            &[
                ("query", "string"),
                ("status", "string"),
                ("parent_task_id", "string"),
                ("include_archived", "boolean"),
                ("top_level_only", "boolean"),
            ],
        ),
        "get_task" => (
            "Read a task, its subtasks, links, and comment history.",
            &["task_id"],
            &[("task_id", "string")],
        ),
        "create_task" => (
            "Create a task or a subtask and link it to this session.",
            &["title"],
            &[
                ("title", "string"),
                ("description", "string"),
                ("status", "string"),
                ("parent_task_id", "string"),
                ("sort_order", "integer"),
                ("artifact_ids", "array"),
            ],
        ),
        "update_task" => (
            "Update a task. Pass an empty parent_task_id to make it top level.",
            &["task_id"],
            &[
                ("task_id", "string"),
                ("title", "string"),
                ("description", "string"),
                ("status", "string"),
                ("parent_task_id", "string"),
                ("sort_order", "integer"),
            ],
        ),
        "add_task_comment" => (
            "Add a Markdown progress, review, or handoff comment.",
            &["task_id", "body"],
            &[("task_id", "string"), ("body", "string")],
        ),
        "update_task_comment" => (
            "Edit a Markdown comment written by this conversation.",
            &["task_id", "comment_id", "body"],
            &[
                ("task_id", "string"),
                ("comment_id", "string"),
                ("body", "string"),
            ],
        ),
        "link_session_task" | "unlink_session_task" => (
            "Change a task's session links. Defaults to this session.",
            &["task_id"],
            &[("task_id", "string"), ("session_id", "string")],
        ),
        "link_task_artifact" | "unlink_task_artifact" => (
            "Change a task's artifact links.",
            &["task_id", "artifact_id"],
            &[
                ("task_id", "string"),
                ("artifact_id", "string"),
                ("relation", "string"),
            ],
        ),
        "link_task_pull_request" | "unlink_task_pull_request" => (
            "Change a task's pull request links.",
            &["task_id", "pull_request_id"],
            &[("task_id", "string"), ("pull_request_id", "string")],
        ),
        _ => return None,
    };
    let mut properties = serde_json::Map::new();
    for (field, field_type) in fields {
        let property = if *field_type == "array" {
            json!({ "type": "array", "items": {"type": "string"} })
        } else {
            json!({ "type": field_type })
        };
        properties.insert((*field).to_owned(), property);
    }
    Some(json!({
        "name": name,
        "description": description,
        "inputSchema": {
            "type": "object", "properties": properties, "required": required,
            "additionalProperties": false,
        },
    }))
}

pub(super) fn execute(
    tasks: &TaskManager,
    ctx: &McpAttemptContext,
    name: &str,
    args: &Value,
    command_id: String,
) -> Result<Value, HostError> {
    let workspace_id = ctx.workspace_id.clone();
    let req = |name| require_string_arg(args, name).map(str::to_owned);
    let opt = |name| optional_string_arg(args, name);
    let value = |name| opt(name).map(Option::unwrap_or_default);
    let number = |name| {
        args.get(name)
            .map(|value| {
                value
                    .as_i64()
                    .and_then(|n| i32::try_from(n).ok())
                    .ok_or_else(|| HostError::InvalidArgument(format!("{name} must be an integer")))
            })
            .transpose()
    };
    let flag = |name| {
        args.get(name).map_or(Ok(false), |value| {
            value
                .as_bool()
                .ok_or_else(|| HostError::InvalidArgument(format!("{name} must be a boolean")))
        })
    };
    let linked_session_id = || -> Result<String, HostError> {
        opt("session_id")?
            .or_else(|| ctx.session_id.clone())
            .ok_or_else(|| HostError::InvalidArgument("session_id is required".to_owned()))
    };
    let result = match name {
        "list_tasks" => json!(tasks.list_tasks(ListTasksRequest {
            workspace_id,
            status: value("status")?,
            parent_task_id: value("parent_task_id")?,
            top_level_only: flag("top_level_only")?,
            include_archived: flag("include_archived")?,
            query: value("query")?,
        })?),
        "get_task" => json!(tasks.get_task(GetTaskRequest {
            workspace_id,
            task_id: req("task_id")?
        })?),
        "create_task" => json!(tasks.create_task(CreateTaskRequest {
            workspace_id,
            command_id,
            title: req("title")?,
            description: value("description")?,
            status: value("status")?,
            parent_task_id: value("parent_task_id")?,
            sort_order: number("sort_order")?.unwrap_or_default(),
            session_ids: ctx.session_id.clone().into_iter().collect(),
            artifact_ids: optional_string_array_arg(args, "artifact_ids")?,
        })?),
        "update_task" => json!(tasks.update_task(UpdateTaskRequest {
            workspace_id,
            command_id,
            task_id: req("task_id")?,
            title: opt("title")?,
            description: opt("description")?,
            status: opt("status")?,
            parent_task_id: opt("parent_task_id")?,
            sort_order: number("sort_order")?,
        })?),
        "add_task_comment" => json!(tasks.add_task_comment(AddTaskCommentRequest {
            workspace_id,
            command_id,
            task_id: req("task_id")?,
            body: req("body")?,
            author_kind: "agent".to_owned(),
            author_label: ctx.provider.clone(),
            session_id: ctx.session_id.clone().unwrap_or_default(),
            conversation_id: ctx.conversation_id.clone(),
        })?),
        "update_task_comment" => json!(tasks.update_comment(
            UpdateTaskCommentRequest {
                workspace_id,
                command_id,
                task_id: req("task_id")?,
                comment_id: req("comment_id")?,
                body: req("body")?,
            },
            Some(&ctx.conversation_id)
        )?),
        "link_session_task" => json!(tasks.link_session_task(LinkSessionTaskRequest {
            workspace_id,
            command_id,
            task_id: req("task_id")?,
            session_id: linked_session_id()?,
        })?),
        "unlink_session_task" => json!(tasks.unlink_session_task(UnlinkSessionTaskRequest {
            workspace_id,
            command_id,
            task_id: req("task_id")?,
            session_id: linked_session_id()?,
        })?),
        "link_task_artifact" => json!(tasks.link_task_artifact(LinkTaskArtifactRequest {
            workspace_id,
            command_id,
            task_id: req("task_id")?,
            artifact_id: req("artifact_id")?,
            relation: value("relation")?,
        })?),
        "unlink_task_artifact" => json!(tasks.unlink_task_artifact(UnlinkTaskArtifactRequest {
            workspace_id,
            command_id,
            task_id: req("task_id")?,
            artifact_id: req("artifact_id")?,
            relation: value("relation")?,
        })?),
        "link_task_pull_request" => {
            json!(tasks.link_task_pull_request(LinkTaskPullRequestRequest {
                workspace_id,
                command_id,
                task_id: req("task_id")?,
                pull_request_id: req("pull_request_id")?,
                ..Default::default()
            })?)
        }
        "unlink_task_pull_request" => json!(tasks.unlink_task_pull_request(
            UnlinkTaskPullRequestRequest {
                workspace_id,
                command_id,
                task_id: req("task_id")?,
                pull_request_id: req("pull_request_id")?,
            }
        )?),
        _ => {
            return Err(HostError::InvalidArgument(format!(
                "unknown task tool '{name}'"
            )));
        }
    };
    Ok(result)
}
