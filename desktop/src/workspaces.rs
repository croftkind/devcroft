use std::future::Future;

use devcroft_next_client::HostClient;
use devcroft_next_protocol::v1::{
    CreateTaskRequest, CreateWorkspaceRequest, GetTaskRequest, GetWorkspaceRequest,
    ListWorkspacesRequest, Task, TaskSummary, Workspace, WorkspaceSummary,
};
use nsh_core::prelude::*;

use crate::bridge::connect_client_async;

#[derive(JsObject)]
pub struct WorkspaceSummaryDto {
    pub workspace_id: String,
    pub name: String,
}

#[derive(JsObject)]
pub struct WorkspaceRepositoryDto {
    pub repository_id: String,
    pub name: String,
    pub default_branch: String,
}

#[derive(JsObject)]
pub struct TaskSummaryDto {
    pub task_id: String,
    pub title: String,
    pub preparation_phase: String,
}

#[derive(JsObject)]
pub struct WorkspaceDto {
    pub summary: WorkspaceSummaryDto,
    pub repositories: Vec<WorkspaceRepositoryDto>,
    pub tasks: Vec<TaskSummaryDto>,
}

#[derive(JsObject)]
pub struct TaskCheckoutDto {
    pub repository_id: String,
    pub name: String,
    pub phase: String,
    pub branch: String,
    pub base_commit: String,
    pub error: String,
}

#[derive(JsObject)]
pub struct TaskDto {
    pub summary: TaskSummaryDto,
    pub workspace_id: String,
    pub description: String,
    pub checkouts: Vec<TaskCheckoutDto>,
}

/// Workspace and task operations backed by the local host.
#[module]
pub struct WorkspaceHost;

#[module]
impl WorkspaceHost {
    /// Lists workspaces in the active data directory.
    pub async fn list() -> Result<Vec<WorkspaceSummaryDto>, String> {
        let response = call(|client| async move {
            let response = client
                .workspace_service()
                .list_workspaces(ListWorkspacesRequest {})
                .await
                .map_err(|error| error.message().to_owned())?;
            Ok(response.into_inner())
        })
        .await?;
        Ok(response
            .workspaces
            .into_iter()
            .map(workspace_summary)
            .collect())
    }

    /// Loads the workspace's repositories and tasks.
    pub async fn get(workspace_id: String) -> Result<WorkspaceDto, String> {
        let workspace = call(|client| async move {
            let response = client
                .workspace_service()
                .get_workspace(GetWorkspaceRequest { workspace_id })
                .await
                .map_err(|error| error.message().to_owned())?;
            Ok(response.into_inner())
        })
        .await?;
        workspace_dto(workspace)
    }

    /// Creates a workspace and clones its repositories.
    pub async fn create(
        command_id: String,
        name: String,
        clone_urls: Vec<String>,
    ) -> Result<WorkspaceDto, String> {
        let workspace = call(|client| async move {
            let response = client
                .workspace_service()
                .create_workspace(CreateWorkspaceRequest {
                    command_id,
                    name,
                    clone_urls,
                })
                .await
                .map_err(|error| error.message().to_owned())?;
            Ok(response.into_inner())
        })
        .await?;
        workspace_dto(workspace)
    }

    /// Creates a task and prepares its selected checkouts.
    pub async fn create_task(
        command_id: String,
        workspace_id: String,
        title: String,
        description: String,
        repository_ids: Vec<String>,
    ) -> Result<TaskDto, String> {
        let task = call(|client| async move {
            let response = client
                .workspace_service()
                .create_task(CreateTaskRequest {
                    command_id,
                    workspace_id,
                    title,
                    description,
                    repository_ids,
                })
                .await
                .map_err(|error| error.message().to_owned())?;
            Ok(response.into_inner())
        })
        .await?;
        task_dto(task)
    }

    /// Loads a task with its persisted checkout statuses.
    pub async fn get_task(workspace_id: String, task_id: String) -> Result<TaskDto, String> {
        let task = call(|client| async move {
            let response = client
                .workspace_service()
                .get_task(GetTaskRequest {
                    workspace_id,
                    task_id,
                })
                .await
                .map_err(|error| error.message().to_owned())?;
            Ok(response.into_inner())
        })
        .await?;
        task_dto(task)
    }

    /// Retries checkout preparation for an existing task.
    pub async fn retry_task_checkouts(
        workspace_id: String,
        task_id: String,
    ) -> Result<TaskDto, String> {
        let task = call(|client| async move {
            let response = client
                .workspace_service()
                .retry_task_checkouts(GetTaskRequest {
                    workspace_id,
                    task_id,
                })
                .await
                .map_err(|error| error.message().to_owned())?;
            Ok(response.into_inner())
        })
        .await?;
        task_dto(task)
    }
}

async fn call<T, F>(request: impl FnOnce(HostClient) -> F + Send + 'static) -> Result<T, String>
where
    T: Send + 'static,
    F: Future<Output = Result<T, String>> + Send + 'static,
{
    background(async move {
        let (client, _) = connect_client_async().await?;
        request(client).await
    })
    .await
    .map_err(|error| format!("Workspace worker: {error}"))?
}

fn workspace_summary(summary: WorkspaceSummary) -> WorkspaceSummaryDto {
    WorkspaceSummaryDto {
        workspace_id: summary.workspace_id,
        name: summary.name,
    }
}

fn task_summary(summary: TaskSummary) -> TaskSummaryDto {
    TaskSummaryDto {
        task_id: summary.task_id,
        title: summary.title,
        preparation_phase: summary.preparation_phase,
    }
}

fn workspace_dto(workspace: Workspace) -> Result<WorkspaceDto, String> {
    Ok(WorkspaceDto {
        summary: workspace_summary(workspace.summary.ok_or("Missing workspace summary")?),
        repositories: workspace
            .repositories
            .into_iter()
            .map(|repo| WorkspaceRepositoryDto {
                repository_id: repo.repository_id,
                name: repo.name,
                default_branch: repo.default_branch,
            })
            .collect(),
        tasks: workspace.tasks.into_iter().map(task_summary).collect(),
    })
}

fn task_dto(task: Task) -> Result<TaskDto, String> {
    Ok(TaskDto {
        summary: task_summary(task.summary.ok_or("Missing task summary")?),
        workspace_id: task.workspace_id,
        description: task.description,
        checkouts: task
            .checkouts
            .into_iter()
            .map(|checkout| TaskCheckoutDto {
                repository_id: checkout.repository_id,
                name: checkout.name,
                phase: checkout.phase,
                branch: checkout.branch,
                base_commit: checkout.base_commit,
                error: checkout.error,
            })
            .collect(),
    })
}
