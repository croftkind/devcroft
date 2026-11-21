use std::{
    collections::HashSet,
    fs, io,
    path::{Component, Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
};

use anyhow::{Context, ensure};
use devcroft_next_protocol::v1::{
    CreateTaskRequest, CreateWorkspaceRequest, GetTaskRequest, Task, Workspace, WorkspaceSummary,
};
use uuid::Uuid;

use crate::{
    checkouts::{CheckoutManager, DEFAULT_CHECKOUT_STRATEGY_ID, RepoSelection, strategy_by_id},
    store::{PreparedRepository, Store, StoreError, hash_payload},
};

const CREATION_MARKER: &str = ".devcroft-workspace-creation";

pub(crate) struct WorkspaceManager {
    store: Arc<Store>,
    root: PathBuf,
    checkout_preparation: Mutex<()>,
}

impl WorkspaceManager {
    pub fn new(store: Arc<Store>, root: PathBuf) -> Self {
        Self {
            store,
            root,
            checkout_preparation: Mutex::new(()),
        }
    }

    pub fn list(&self) -> Result<Vec<WorkspaceSummary>, StoreError> {
        self.store.list_workspaces()
    }

    pub fn recover_interrupted_creations(&self) -> anyhow::Result<()> {
        let workspaces_root = self.root.join("workspaces");
        let metadata = match fs::symlink_metadata(&workspaces_root) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error).context("inspect workspaces directory"),
        };
        ensure!(metadata.is_dir(), "Expected a workspaces directory");
        let published: HashSet<_> = self
            .list()?
            .into_iter()
            .map(|item| item.workspace_id)
            .collect();
        for entry in fs::read_dir(&workspaces_root)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(id) = name.to_str().filter(|name| name.starts_with("ws-")) else {
                continue;
            };
            if published.contains(id) || !entry.file_type()?.is_dir() {
                continue;
            }
            let marker = entry.path().join(CREATION_MARKER);
            if fs::symlink_metadata(&marker).is_ok_and(|metadata| metadata.is_file())
                && fs::read_to_string(&marker).is_ok_and(|contents| contents == id)
            {
                fs::remove_dir_all(entry.path())
                    .context("remove interrupted workspace creation")?;
            }
        }
        Ok(())
    }

    pub fn get(&self, id: &str) -> Result<Workspace, StoreError> {
        self.store.get_workspace(id)
    }

    pub fn create(&self, req: CreateWorkspaceRequest) -> Result<Workspace, StoreError> {
        require_text(&req.command_id, "A command ID is required")?;
        let name = require_text(&req.name, "Enter a workspace name")?;
        if !(3..=10).contains(&req.clone_urls.len()) {
            return Err(invalid("Enter 3 to 10 repository URLs"));
        }
        let urls: Vec<_> = req.clone_urls.iter().map(|url| url.trim()).collect();
        let mut names = HashSet::new();
        let mut repos = Vec::new();
        for url in &urls {
            let name = repository_name(url)?;
            if !names.insert(name.to_lowercase()) {
                return Err(invalid(format!(
                    "Repository name {name} is used more than once"
                )));
            }
            repos.push((url, name));
        }
        let payload_hash = hash_payload(&serde_json::json!({ "name": name, "clone_urls": urls }));
        if let Some(id) = self
            .store
            .workspace_creation_receipt(&req.command_id, &payload_hash)?
        {
            return self.get(&id);
        }

        let workspaces = self.root.join("workspaces");
        validate_directory_prefix(&self.root, &workspaces)?;
        fs::create_dir_all(&workspaces).context("create workspaces directory")?;
        let directory = tempfile::Builder::new()
            .prefix("ws-")
            .rand_bytes(20)
            .tempdir_in(&workspaces)
            .context("allocate workspace directory")?;
        let workspace_root = directory.path();
        let workspace_id = workspace_root
            .file_name()
            .and_then(|name| name.to_str())
            .context("invalid generated workspace ID")?;
        fs::write(workspace_root.join(CREATION_MARKER), workspace_id)
            .context("mark unpublished workspace directory")?;
        let repos_root = workspace_root.join("repos");
        fs::create_dir(&repos_root).context("create workspace repositories directory")?;
        let mut prepared = Vec::new();
        for (url, name) in repos {
            let default_branch = clone_repository(url, name, &repos_root.join(name))?;
            prepared.push(PreparedRepository {
                id: format!("repo-{}", Uuid::new_v4()),
                name: name.to_owned(),
                clone_url: url.to_string(),
                default_branch,
            });
        }
        let id = self.store.publish_workspace(
            &req.command_id,
            &payload_hash,
            workspace_id,
            name,
            workspace_root,
            &prepared,
        )?;
        if id == workspace_id {
            let root = directory.keep();
            // The committed workspace record protects this directory if the marker survives.
            let _ = fs::remove_file(root.join(CREATION_MARKER));
        }
        self.get(&id)
    }

    pub fn create_task(&self, mut req: CreateTaskRequest) -> Result<Task, StoreError> {
        require_text(&req.command_id, "A command ID is required")?;
        req.title = require_text(&req.title, "Enter a task title")?.to_owned();
        if req.repository_ids.is_empty() {
            return Err(invalid("Select at least one repository"));
        }
        req.repository_ids.sort_unstable();
        if req.repository_ids.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(invalid("Select each repository once"));
        }
        let task_id = self
            .store
            .reserve_task(&req, &self.root, DEFAULT_CHECKOUT_STRATEGY_ID)?;
        self.prepare_task(&GetTaskRequest {
            workspace_id: req.workspace_id,
            task_id,
        })
    }

    pub fn get_task(&self, req: &GetTaskRequest) -> Result<Task, StoreError> {
        self.store
            .get_workspace_task(&req.workspace_id, &req.task_id)
    }

    pub fn prepare_task(&self, req: &GetTaskRequest) -> Result<Task, StoreError> {
        // Fetches and checkout preparation mutate workspace Git state. Serialize them
        // across create and retry while allowing snapshots to read the store independently.
        let _guard = self
            .checkout_preparation
            .lock()
            .expect("checkout preparation lock");
        let task = self.get_task(req)?;
        if task
            .summary
            .as_ref()
            .is_some_and(|summary| summary.preparation_phase == "ready")
        {
            return Ok(task);
        }
        let task_root = self
            .root
            .join("workspaces")
            .join(&req.workspace_id)
            .join("tasks")
            .join(&req.task_id);
        let prepared = self.prepare_checkouts(req, &task_root);
        if prepared.is_err() {
            self.store.set_task_prep_phase(&req.task_id, "failed")?;
        }
        prepared?;
        self.get_task(req)
    }

    fn prepare_checkouts(&self, req: &GetTaskRequest, task_root: &Path) -> Result<(), StoreError> {
        let repos_root = task_root.join("repos");
        validate_directory_prefix(&self.root, &repos_root)?;
        let rows = self.store.list_task_checkouts(&req.task_id)?;
        if rows.is_empty() {
            return Err(invalid("This task has no selected repositories"));
        }
        let mut selections = Vec::new();
        for row in rows {
            validate_directory_prefix(&repos_root, &repos_root.join(&row.repo_name))?;
            let discovery_path = self
                .root
                .join("workspaces")
                .join(&req.workspace_id)
                .join("repos")
                .join(&row.repo_name);
            validate_directory_prefix(&self.root, &discovery_path)?;
            selections.push(RepoSelection {
                workspace_repo_id: row.workspace_repo_id,
                repo_name: row.repo_name,
                discovery_path,
                default_branch: row.default_branch,
                requested_base_ref: None,
            });
        }
        let strategy = strategy_by_id(DEFAULT_CHECKOUT_STRATEGY_ID);
        CheckoutManager::new(&self.store).prepare_task_checkouts(
            &req.task_id,
            task_root,
            &selections,
            strategy.as_ref(),
            None,
        )?;
        Ok(())
    }
}

fn invalid(message: impl Into<String>) -> StoreError {
    StoreError::InvalidArgument(message.into())
}

fn require_text<'a>(value: &'a str, message: &str) -> Result<&'a str, StoreError> {
    let value = value.trim();
    if value.is_empty() {
        return Err(invalid(message));
    }
    Ok(value)
}

fn repository_name(url: &str) -> Result<&str, StoreError> {
    let url = require_text(url, "Enter a repository URL")?;
    if let Some((scheme, address)) = url.split_once("://") {
        match scheme {
            "https" | "http" => {
                if address
                    .split('/')
                    .next()
                    .is_some_and(|host| host.contains('@'))
                {
                    return Err(invalid(
                        "Use a Git credential helper for HTTPS authentication",
                    ));
                }
            }
            "ssh" | "file" => {}
            _ => return Err(invalid("Use an HTTPS, SSH, or local Git repository URL")),
        }
    } else if !Path::new(url).is_absolute()
        && !url.split_once(':').is_some_and(|(host, path)| {
            !host.is_empty() && !host.contains('/') && !path.is_empty() && !path.starts_with(':')
        })
    {
        return Err(invalid("Use a Git URL or an absolute repository path"));
    }
    let url = url.trim_end_matches('/');
    let name = url.rsplit(['/', ':']).next().unwrap_or_default();
    let name = name.strip_suffix(".git").unwrap_or(name);
    if name.is_empty() || matches!(name, "." | "..") || name.chars().any(char::is_control) {
        return Err(invalid("Use a URL with a repository name"));
    }
    Ok(name)
}

fn clone_repository(url: &str, name: &str, destination: &Path) -> Result<String, StoreError> {
    let output = Command::new("git")
        .args([
            "-c",
            "protocol.allow=never",
            "-c",
            "protocol.file.allow=always",
            "-c",
            "protocol.http.allow=always",
            "-c",
            "protocol.https.allow=always",
            "-c",
            "protocol.ssh.allow=always",
            "clone",
            "--no-local",
            "--no-recurse-submodules",
            "--",
            url,
        ])
        .arg(destination)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .context("start Git clone")?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr).replace(url, name);
        return Err(StoreError::InvalidState(format!(
            "Could not clone {name}. {}",
            detail.trim()
        )));
    }
    let head = Command::new("git")
        .arg("-C")
        .arg(destination)
        .args(["symbolic-ref", "--short", "HEAD"])
        .output()
        .context("read repository default branch")?;
    let commit = Command::new("git")
        .arg("-C")
        .arg(destination)
        .args(["rev-parse", "--verify", "HEAD^{commit}"])
        .output()
        .context("read repository HEAD commit")?;
    if !head.status.success() || !commit.status.success() {
        return Err(StoreError::InvalidState(format!(
            "{name} needs a default branch with a commit"
        )));
    }
    Ok(String::from_utf8_lossy(&head.stdout).trim().to_owned())
}

fn validate_directory_prefix(root: &Path, destination: &Path) -> anyhow::Result<()> {
    let relative = destination
        .strip_prefix(root)
        .context("path is outside the data directory")?;
    let mut current = root.to_path_buf();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            anyhow::bail!("invalid path inside the data directory");
        };
        current.push(name);
        match fs::symlink_metadata(&current) {
            Ok(metadata) => ensure!(
                metadata.is_dir(),
                "Expected a directory at {}",
                current.display()
            ),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(error).with_context(|| format!("inspect {}", current.display()));
            }
        }
    }
    Ok(())
}
