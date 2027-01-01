use crate::bridge::{call_host, call_host_retryable};
use devcroft_protocol::v1::{
    AddTaskCommentRequest, ArchiveTaskRequest, CreateTaskRequest, DeleteTaskRequest,
    GetTaskImageRequest, GetTaskRequest, LinkSessionTaskRequest, LinkTaskArtifactRequest,
    LinkTaskPullRequestRequest, ListTasksRequest, PutTaskImageRequest, Subtask, TaskArtifactLink,
    TaskComment, TaskDetail, TaskProgress, TaskPullRequestLink, TaskSessionLink, TaskSummary,
    UnlinkSessionTaskRequest, UnlinkTaskArtifactRequest, UnlinkTaskPullRequestRequest,
    UpdateTaskRequest,
};
use nsh_core::prelude::*;

#[derive(JsObject)]
pub struct TaskPullRequestLinkDto {
    pub pull_request_id: String,
    pub workspace_repo_id: String,
    pub repo_name: String,
    pub pr_number: i64,
    pub additions: i64,
    pub deletions: i64,
    pub title: String,
    pub author: String,
    pub state: String,
    pub base_ref: String,
    pub head_ref: String,
    pub watched: bool,
    pub is_draft: bool,
    pub checks_json: String,
    pub synced_at_ms: i64,
    pub url: String,
}

impl From<TaskPullRequestLink> for TaskPullRequestLinkDto {
    fn from(pr: TaskPullRequestLink) -> Self {
        Self {
            pull_request_id: pr.pull_request_id,
            workspace_repo_id: pr.workspace_repo_id,
            repo_name: pr.repo_name,
            pr_number: pr.pr_number,
            additions: pr.additions,
            deletions: pr.deletions,
            title: pr.title,
            author: pr.author,
            state: pr.state,
            base_ref: pr.base_ref,
            head_ref: pr.head_ref,
            watched: pr.watched,
            is_draft: pr.is_draft,
            checks_json: pr.checks_json,
            synced_at_ms: pr.synced_at_ms,
            url: pr.url,
        }
    }
}

#[derive(JsObject)]
pub struct TaskSummaryDto {
    pub task_id: String,
    pub task_number: i64,
    pub title: String,
    pub status: String,
    pub parent_task_id: String,
    pub archived_at_ms: i64,
    pub updated_at_ms: i64,
    pub progress: TaskProgressDto,
}

impl From<TaskSummary> for TaskSummaryDto {
    fn from(task: TaskSummary) -> Self {
        Self {
            task_id: task.task_id,
            task_number: task.task_number,
            title: task.title,
            status: task.status,
            parent_task_id: task.parent_task_id,
            archived_at_ms: task.archived_at_ms,
            updated_at_ms: task.updated_at_ms,
            progress: task.progress.unwrap_or_default().into(),
        }
    }
}

#[derive(JsObject)]
pub struct TaskProgressDto {
    pub subtask_done: i32,
    pub subtask_total: i32,
    pub checklist_done: i32,
    pub checklist_total: i32,
    pub pr_merged: i32,
    pub pr_total: i32,
    pub active_session_count: i32,
    pub session_count: i32,
}

impl From<TaskProgress> for TaskProgressDto {
    fn from(progress: TaskProgress) -> Self {
        Self {
            subtask_done: progress.subtask_done,
            subtask_total: progress.subtask_total,
            checklist_done: progress.checklist_done,
            checklist_total: progress.checklist_total,
            pr_merged: progress.pr_merged,
            pr_total: progress.pr_total,
            active_session_count: progress.active_session_count,
            session_count: progress.session_count,
        }
    }
}

#[derive(JsObject)]
pub struct TaskCommentDto {
    pub comment_id: String,
    pub author_kind: String,
    pub author_label: String,
    pub session_id: String,
    pub conversation_id: String,
    pub body: String,
    pub created_at_ms: i64,
}

impl From<TaskComment> for TaskCommentDto {
    fn from(comment: TaskComment) -> Self {
        Self {
            comment_id: comment.comment_id,
            author_kind: comment.author_kind,
            author_label: comment.author_label,
            session_id: comment.session_id,
            conversation_id: comment.conversation_id,
            body: comment.body,
            created_at_ms: comment.created_at_ms,
        }
    }
}

#[derive(JsObject)]
pub struct TaskArtifactLinkDto {
    pub artifact_id: String,
    pub title: String,
    pub mime_type: String,
    pub latest_rev: i32,
    pub relation: String,
}

impl From<TaskArtifactLink> for TaskArtifactLinkDto {
    fn from(artifact: TaskArtifactLink) -> Self {
        Self {
            artifact_id: artifact.artifact_id,
            title: artifact.title,
            mime_type: artifact.mime_type,
            latest_rev: artifact.latest_rev,
            relation: artifact.relation,
        }
    }
}

#[derive(JsObject)]
pub struct TaskSessionLinkDto {
    pub implementation: bool,
    pub session_id: String,
    pub title: String,
    pub running_thread_count: i32,
    pub pending_approval_count: i32,
    pub blocker_count: i32,
    pub cleanup_phase: String,
}

impl From<TaskSessionLink> for TaskSessionLinkDto {
    fn from(session: TaskSessionLink) -> Self {
        Self {
            implementation: session.implementation,
            session_id: session.session_id,
            title: session.title,
            running_thread_count: session.running_thread_count,
            pending_approval_count: session.pending_approval_count,
            blocker_count: session.blocker_count,
            cleanup_phase: session.cleanup_phase,
        }
    }
}

#[derive(JsObject)]
pub struct SubtaskDto {
    pub task_id: String,
    pub task_number: i64,
    pub title: String,
    pub status: String,
    pub description: String,
}

impl From<Subtask> for SubtaskDto {
    fn from(subtask: Subtask) -> Self {
        Self {
            task_id: subtask.task_id,
            task_number: subtask.task_number,
            title: subtask.title,
            status: subtask.status,
            description: subtask.description,
        }
    }
}

#[derive(JsObject)]
pub struct TaskDetailDto {
    pub summary: TaskSummaryDto,
    pub description: String,
    pub subtasks: Vec<SubtaskDto>,
    pub comments: Vec<TaskCommentDto>,
    pub sessions: Vec<TaskSessionLinkDto>,
    pub artifacts: Vec<TaskArtifactLinkDto>,
    pub pull_requests: Vec<TaskPullRequestLinkDto>,
}

impl TryFrom<TaskDetail> for TaskDetailDto {
    type Error = String;
    fn try_from(task: TaskDetail) -> Result<Self, Self::Error> {
        Ok(Self {
            summary: TaskSummaryDto::from(task.summary.ok_or("Missing task summary")?),
            description: task.description,
            subtasks: task.subtasks.into_iter().map(SubtaskDto::from).collect(),
            comments: task.comments.into_iter().map(Into::into).collect(),
            sessions: task.sessions.into_iter().map(Into::into).collect(),
            artifacts: task.artifacts.into_iter().map(Into::into).collect(),
            pull_requests: task
                .pull_requests
                .into_iter()
                .map(TaskPullRequestLinkDto::from)
                .collect(),
        })
    }
}

#[derive(JsObject)]
pub struct TaskUpdateDto {
    pub title: Option<String>,
    pub description: Option<String>,
    pub status: Option<String>,
}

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
        let content = crate::media::decode_image(data).await?;
        call_host(move |client| async move {
            client
                .task_service()
                .put_task_image(PutTaskImageRequest {
                    workspace_id,
                    content,
                })
                .await
        })
        .await
        .map(|r| r.name)
    }

    /// Loads a workspace screenshot for inline display.
    pub async fn image(workspace_id: String, name: String) -> Result<String, String> {
        let image = call_host_retryable(move |client| async move {
            client
                .task_service()
                .get_task_image(GetTaskImageRequest { workspace_id, name })
                .await
        })
        .await?;
        crate::media::image_url(image.mime_type, image.content).await
    }

    /// Lists workspace tasks, optionally including archived tasks.
    pub async fn list(input: TaskListInput) -> Result<Vec<TaskSummaryDto>, String> {
        let TaskListInput {
            workspace_id,
            include_archived,
        } = input;
        let response = call_host_retryable(move |client| async move {
            client
                .task_service()
                .list_tasks(ListTasksRequest {
                    workspace_id,
                    include_archived: include_archived.unwrap_or_default(),
                    ..Default::default()
                })
                .await
        })
        .await?;
        Ok(response
            .tasks
            .into_iter()
            .map(TaskSummaryDto::from)
            .collect())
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
        })
        .await?;
        Ok(TaskSummaryDto::from(
            task.summary.ok_or("Missing task summary")?,
        ))
    }

    /// Gets the task and its linked work.
    pub async fn get(input: TaskGetInput) -> Result<TaskDetailDto, String> {
        let TaskGetInput {
            workspace_id,
            task_id,
        } = input;
        let response = call_host_retryable(move |client| async move {
            client
                .task_service()
                .get_task(GetTaskRequest {
                    workspace_id,
                    task_id,
                })
                .await
        })
        .await?;
        TaskDetailDto::try_from(response)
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
        })
        .await?;
        TaskDetailDto::try_from(response)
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
        })
        .await?;
        TaskDetailDto::try_from(response)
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
        })
        .await
        .map(|_| ())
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
        })
        .await
        .map(|_| ())
    }
}
