use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use devcroft_protocol::v1::{GetTaskImageRequest, PutTaskImageRequest};

#[derive(JsObject)]
pub struct TaskListInput {
    pub workspace_id: String,
    pub include_archived: Option<bool>,
}

#[derive(JsObject)]
pub struct TaskCreateInput {
    pub workspace_id: String,
    pub title: String,
    pub description: String,
    pub session_ids: Vec<String>,
    pub parent_task_id: Option<String>,
}

#[derive(JsObject)]
pub struct TaskGetInput {
    pub workspace_id: String,
    pub task_id: String,
}

#[derive(JsObject)]
pub struct TaskUpdateInput {
    pub workspace_id: String,
    pub task_id: String,
    pub changes: TaskUpdateDto,
}

#[derive(JsObject)]
pub struct TaskArchiveInput {
    pub workspace_id: String,
    pub task_id: String,
    pub archived: bool,
}

#[derive(JsObject)]
pub struct TaskDeleteInput {
    pub workspace_id: String,
    pub task_id: String,
}

#[derive(JsObject)]
pub struct TaskAddCommentInput {
    pub workspace_id: String,
    pub task_id: String,
    pub body: String,
}

#[derive(JsObject)]
pub struct TaskLinkArtifactInput {
    pub workspace_id: String,
    pub task_id: String,
    pub artifact_id: String,
}

#[derive(JsObject)]
pub struct TaskUnlinkArtifactInput {
    pub workspace_id: String,
    pub task_id: String,
    pub artifact_id: String,
    pub relation: String,
}

#[derive(JsObject)]
pub struct TaskLinkPullRequestInput {
    pub workspace_id: String,
    pub task_id: String,
    pub pull_request_id: String,
}

#[derive(JsObject)]
pub struct TaskUnlinkPullRequestInput {
    pub workspace_id: String,
    pub task_id: String,
    pub pull_request_id: String,
}

#[derive(JsObject)]
pub struct TaskSetChecklistItemInput {
    pub description: String,
    pub index: u32,
    pub checked: bool,
}

#[derive(JsObject)]
pub struct TaskLinkSessionInput {
    pub workspace_id: String,
    pub session_id: String,
    pub task_id: String,
}

#[derive(JsObject)]
pub struct TaskUnlinkSessionInput {
    pub workspace_id: String,
    pub session_id: String,
    pub task_id: String,
}

/// Manages the tasks and links for a workspace.
#[module]
pub struct TaskHost;

#[module]
impl TaskHost {
    /// Stores a screenshot separately from the task Markdown.
    pub async fn put_image(workspace_id: String, data: String) -> Result<String, String> {
        call_host(move |client| async move {
            let content = STANDARD.decode(data).map_err(|e| e.to_string())?;
            client
                .task_service()
                .put_task_image(PutTaskImageRequest {
                    workspace_id,
                    content,
                })
                .await
                .map(|r| r.into_inner().name)
                .map_err(|e| e.message().to_owned())
        })
        .await
    }

    /// Loads a workspace screenshot for inline display.
    pub async fn image(workspace_id: String, name: String) -> Result<String, String> {
        call_host(move |client| async move {
            let image = client
                .task_service()
                .get_task_image(GetTaskImageRequest { workspace_id, name })
                .await
                .map_err(|e| e.message().to_owned())?
                .into_inner();
            Ok(format!(
                "data:{};base64,{}",
                image.mime_type,
                STANDARD.encode(image.content)
            ))
        })
        .await
    }

    /// Lists workspace tasks, optionally including archived tasks.
    pub async fn list(input: TaskListInput) -> Result<Vec<TaskSummaryDto>, String> {
        let TaskListInput {
            workspace_id,
            include_archived,
        } = input;
        let response = call_host(move |client| async move {
            client
                .task_service()
                .list_tasks(ListTasksRequest {
                    workspace_id,
                    include_archived: include_archived.unwrap_or_default(),
                    ..Default::default()
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(response.tasks.into_iter().map(task_summary_dto).collect())
    }

    /// Creates a task and links it to the supplied sessions.
    pub async fn create(input: TaskCreateInput) -> Result<TaskSummaryDto, String> {
        let TaskCreateInput {
            workspace_id,
            title,
            description,
            session_ids,
            parent_task_id,
        } = input;
        let task = call_host(move |client| async move {
            client
                .task_service()
                .create_task(CreateTaskRequest {
                    workspace_id,
                    title,
                    description,
                    session_ids,
                    parent_task_id: parent_task_id.unwrap_or_default(),
                    ..Default::default()
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(task_summary_dto(
            task.summary.ok_or("Missing task summary")?,
        ))
    }

    /// Gets the task and its linked work.
    pub async fn get(input: TaskGetInput) -> Result<TaskDetailDto, String> {
        let TaskGetInput {
            workspace_id,
            task_id,
        } = input;
        let response = call_host(move |client| async move {
            client
                .task_service()
                .get_task(GetTaskRequest {
                    workspace_id,
                    task_id,
                })
                .await
                .map(|response| response.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        task_detail_dto(response)
    }

    /// Updates the supplied task fields.
    pub async fn update(input: TaskUpdateInput) -> Result<TaskDetailDto, String> {
        let TaskUpdateInput {
            workspace_id,
            task_id,
            changes,
        } = input;
        let response = call_host(move |client| async move {
            client
                .task_service()
                .update_task(UpdateTaskRequest {
                    workspace_id,
                    task_id,
                    title: changes.title,
                    description: changes.description,
                    status: changes.status,
                    ..Default::default()
                })
                .await
                .map(|response| response.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        task_detail_dto(response)
    }

    /// Archives or restores a task.
    pub async fn archive(input: TaskArchiveInput) -> Result<TaskDetailDto, String> {
        let TaskArchiveInput {
            workspace_id,
            task_id,
            archived,
        } = input;
        let response = call_host(move |client| async move {
            client
                .task_service()
                .archive_task(ArchiveTaskRequest {
                    workspace_id,
                    task_id,
                    archived,
                })
                .await
                .map(|response| response.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        task_detail_dto(response)
    }

    /// Deletes a task.
    pub async fn delete(input: TaskDeleteInput) -> Result<bool, String> {
        let TaskDeleteInput {
            workspace_id,
            task_id,
        } = input;
        let response = call_host(move |client| async move {
            client
                .task_service()
                .delete_task(DeleteTaskRequest {
                    workspace_id,
                    task_id,
                })
                .await
                .map(|response| response.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(response.deleted)
    }

    /// Adds a comment from the desktop user.
    pub async fn add_comment(input: TaskAddCommentInput) -> Result<TaskCommentDto, String> {
        let TaskAddCommentInput {
            workspace_id,
            task_id,
            body,
        } = input;
        let response = call_host(move |client| async move {
            client
                .task_service()
                .add_task_comment(AddTaskCommentRequest {
                    workspace_id,
                    task_id,
                    body,
                    author_kind: "user".into(),
                    ..Default::default()
                })
                .await
                .map(|response| response.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(response.into())
    }

    /// Links an artifact to the task as a reference.
    pub async fn link_artifact(input: TaskLinkArtifactInput) -> Result<bool, String> {
        let TaskLinkArtifactInput {
            workspace_id,
            task_id,
            artifact_id,
        } = input;
        let response = call_host(move |client| async move {
            client
                .task_service()
                .link_task_artifact(LinkTaskArtifactRequest {
                    workspace_id,
                    task_id,
                    artifact_id,
                    ..Default::default()
                })
                .await
                .map(|response| response.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(response.linked)
    }

    /// Removes a task's artifact reference.
    pub async fn unlink_artifact(input: TaskUnlinkArtifactInput) -> Result<bool, String> {
        let TaskUnlinkArtifactInput {
            workspace_id,
            task_id,
            artifact_id,
            relation,
        } = input;
        let response = call_host(move |client| async move {
            client
                .task_service()
                .unlink_task_artifact(UnlinkTaskArtifactRequest {
                    workspace_id,
                    task_id,
                    artifact_id,
                    relation,
                })
                .await
                .map(|response| response.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(response.unlinked)
    }

    /// Links a tracked pull request to a task.
    pub async fn link_pull_request(input: TaskLinkPullRequestInput) -> Result<String, String> {
        let TaskLinkPullRequestInput {
            workspace_id,
            task_id,
            pull_request_id,
        } = input;
        let response = call_host(move |client| async move {
            client
                .task_service()
                .link_task_pull_request(LinkTaskPullRequestRequest {
                    workspace_id,
                    task_id,
                    pull_request_id,
                    ..Default::default()
                })
                .await
                .map(|response| response.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(response.pull_request_id)
    }

    /// Removes a task's pull request link.
    pub async fn unlink_pull_request(input: TaskUnlinkPullRequestInput) -> Result<bool, String> {
        let TaskUnlinkPullRequestInput {
            workspace_id,
            task_id,
            pull_request_id,
        } = input;
        let response = call_host(move |client| async move {
            client
                .task_service()
                .unlink_task_pull_request(UnlinkTaskPullRequestRequest {
                    workspace_id,
                    task_id,
                    pull_request_id,
                })
                .await
                .map(|response| response.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(response.unlinked)
    }

    /// Returns Markdown with one rendered task-list marker changed.
    pub fn set_checklist_item(input: TaskSetChecklistItemInput) -> String {
        let TaskSetChecklistItemInput {
            description,
            index,
            checked,
        } = input;
        let marker = devcroft_checklist::checklist_items(&description)
            .into_iter()
            .nth(index as usize)
            .map(|(range, _)| range);
        let mut description = description;
        if let Some(range) = marker {
            description.replace_range(range, if checked { "[x]" } else { "[ ]" });
        }
        description
    }

    /// Links an existing task to a session in the same workspace.
    pub async fn link_session(input: TaskLinkSessionInput) -> Result<(), String> {
        let TaskLinkSessionInput {
            workspace_id,
            session_id,
            task_id,
        } = input;
        call_host(move |client| async move {
            client
                .task_service()
                .link_session_task(LinkSessionTaskRequest {
                    workspace_id,
                    session_id,
                    task_id,
                })
                .await
                .map(|_| ())
                .map_err(|error| error.message().to_owned())
        })
        .await
    }

    /// Removes a task's link to a session.
    pub async fn unlink_session(input: TaskUnlinkSessionInput) -> Result<(), String> {
        let TaskUnlinkSessionInput {
            workspace_id,
            session_id,
            task_id,
        } = input;
        call_host(move |client| async move {
            client
                .task_service()
                .unlink_session_task(UnlinkSessionTaskRequest {
                    workspace_id,
                    session_id,
                    task_id,
                })
                .await
                .map(|_| ())
                .map_err(|error| error.message().to_owned())
        })
        .await
    }
}
