use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Component, Path},
    process::Command,
    sync::{Arc, Mutex},
};

use anyhow::{Context, ensure};
use devcroft_next_protocol::v1::{
    AddWorkspaceRepoRequest, CreateTaskRequest, CreateWorkspaceRequest, DeleteWorkspaceRequest,
    DeleteWorkspaceResponse, GetTaskRequest, RemoveWorkspaceRepoRequest, RepoBasePin, Task,
    TaskArtifactLink, TaskPullRequestSummary, TaskRepo, TaskSummary, UpdateTaskStateRequest,
    Workspace, WorkspaceRepo, WorkspaceSummary,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::{
    checkouts::{CheckoutManager, DEFAULT_CHECKOUT_STRATEGY_ID, RepoSelection, strategy_by_id},
    db::{
        EventBus, HostDb, WORKSPACE_CREATION_MARKER, WORKSPACE_DB_FILE, WorkspaceDb,
        WorkspaceRegistry, append_stream_event, insert_receipt, lookup_receipt,
    },
    error::{HostError, hash_payload, now_ms, require_text},
    inbox::resolve_for_workspace_in_tx,
    profiles::ProfileManager,
    terminal::TerminalManager,
    threads::load_workspace_conversation_summaries,
};

#[derive(Debug, Serialize, Deserialize)]
struct CreationMarker {
    workspace_id: String,
    command_id: String,
}

pub struct WorkspaceManager {
    host_db: Arc<HostDb>,
    registry: Arc<WorkspaceRegistry>,
    profiles: Arc<ProfileManager>,
    terminals: Arc<TerminalManager>,
    events: Arc<EventBus>,
    checkout_preparation: Mutex<()>,
}

impl WorkspaceManager {
    pub fn new(
        host_db: Arc<HostDb>,
        registry: Arc<WorkspaceRegistry>,
        profiles: Arc<ProfileManager>,
        terminals: Arc<TerminalManager>,
        events: Arc<EventBus>,
    ) -> Self {
        Self {
            host_db,
            registry,
            profiles,
            terminals,
            events,
            checkout_preparation: Mutex::new(()),
        }
    }

    /// Recovers interrupted workspace deletions (persisted in `host.db.workspace_deletions`,
    /// outside the directory being removed) and interrupted workspace creations (reconciled
    /// strictly against `host.db.command_receipts` so publication and receipt never diverge).
    ///
    /// Continues recovering independent workspaces even if one workspace encounters a filesystem
    /// or database error, reporting any accumulated recovery errors at the end.
    pub fn recover_interrupted_operations(&self) -> anyhow::Result<()> {
        let mut errors: Vec<String> = Vec::new();

        // 1. Complete any pending workspace deletions recorded in `host.db`.
        match self.host_db.list_pending_workspace_deletions() {
            Ok(pending_deletions) => {
                for pending in pending_deletions {
                    if let Err(error) = self.recover_single_deletion(&pending) {
                        errors.push(format!(
                            "resume deletion of workspace '{}': {error:#}",
                            pending.workspace_id
                        ));
                    }
                }
            }
            Err(error) => {
                errors.push(format!("list pending workspace deletions: {error:#}"));
            }
        }

        // 2. Reconcile workspace directories carrying `.devcroft-workspace-creation`.
        let workspaces_root = self.registry.workspaces_root();
        let metadata = match fs::symlink_metadata(&workspaces_root) {
            Ok(metadata) => Some(metadata),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => {
                errors.push(format!("inspect workspaces directory: {error}"));
                None
            }
        };

        if let Some(metadata) = metadata {
            if !metadata.is_dir() {
                errors.push(format!(
                    "expected workspaces directory at {}",
                    workspaces_root.display()
                ));
            } else {
                match fs::read_dir(&workspaces_root) {
                    Ok(entries) => {
                        for entry in entries {
                            let entry = match entry {
                                Ok(entry) => entry,
                                Err(error) => {
                                    errors.push(format!("read workspaces entry: {error}"));
                                    continue;
                                }
                            };
                            let name = entry.file_name();
                            let Some(id) = name.to_str().filter(|name| name.starts_with("ws-"))
                            else {
                                continue;
                            };
                            let is_dir = match entry.file_type() {
                                Ok(ft) => ft.is_dir(),
                                Err(error) => {
                                    errors.push(format!("inspect workspace '{id}': {error}"));
                                    continue;
                                }
                            };
                            if !is_dir {
                                continue;
                            }
                            if let Err(error) =
                                self.recover_single_creation_marker(id, &entry.path())
                            {
                                errors
                                    .push(format!("recover workspace creation '{id}': {error:#}"));
                            }
                        }
                    }
                    Err(error) => errors.push(format!("list workspaces directory: {error}")),
                }
            }
        }

        if !errors.is_empty() {
            anyhow::bail!("{}", errors.join("; "));
        }
        Ok(())
    }

    fn recover_single_deletion(
        &self,
        pending: &crate::db::host_db::PendingWorkspaceDeletion,
    ) -> anyhow::Result<()> {
        self.registry.evict(&pending.workspace_id);
        self.events.remove_workspace(&pending.workspace_id);
        let ws_dir = self.registry.workspace_dir(&pending.workspace_id)?;
        validate_directory_prefix(self.registry.data_root(), &ws_dir)?;
        if fs::symlink_metadata(&ws_dir).is_ok() {
            fs::remove_dir_all(&ws_dir)
                .with_context(|| format!("remove workspace directory {}", ws_dir.display()))?;
        }
        self.host_db.with_tx_post_commit(
            |tx| {
                let mut evts = Vec::new();
                if let Some(inbox_evt) = resolve_for_workspace_in_tx(tx, &pending.workspace_id)? {
                    evts.push(inbox_evt);
                }
                if !pending.command_id.is_empty()
                    && lookup_receipt(
                        tx,
                        &pending.command_id,
                        "delete_workspace",
                        &pending.payload_hash,
                    )?
                    .is_none()
                {
                    insert_receipt(
                        tx,
                        &pending.command_id,
                        "delete_workspace",
                        &pending.payload_hash,
                        &json!({ "deleted": true, "workspace_id": pending.workspace_id })
                            .to_string(),
                    )?;
                    evts.push(append_stream_event(
                        tx,
                        "host:workspaces",
                        "workspace_deleted",
                        &json!({ "workspace_id": pending.workspace_id }),
                    )?);
                }
                tx.execute(
                    "DELETE FROM workspace_deletions WHERE workspace_id = ?1",
                    params![pending.workspace_id],
                )?;
                Ok(evts)
            },
            |evts| {
                for evt in evts {
                    self.events.publish_host(evt.clone());
                }
                Ok(())
            },
        )?;
        Ok(())
    }

    fn recover_single_creation_marker(&self, id: &str, dir: &Path) -> anyhow::Result<()> {
        let create_marker = dir.join(WORKSPACE_CREATION_MARKER);
        if !fs::symlink_metadata(&create_marker).is_ok_and(|m| m.is_file()) {
            return Ok(());
        }
        let raw_marker = fs::read_to_string(&create_marker)
            .with_context(|| format!("read {}", create_marker.display()))?;
        let Some((marker_ws_id, marker_command_id)) = parse_creation_marker(&raw_marker) else {
            return Ok(());
        };
        if marker_ws_id != id {
            return Ok(());
        }

        let has_host_receipt = self.host_has_creation_receipt(id, marker_command_id.as_deref())?;

        if !has_host_receipt {
            // Publication never committed in host.db; clean up so retry will not duplicate.
            self.registry.evict(id);
            fs::remove_dir_all(dir).context("remove unpublished workspace creation")?;
            return Ok(());
        }

        // Publication ALREADY committed in host.db: NEVER delete this workspace's data!
        // Verify its workspace.db is readable and contains workspace_meta before stripping the
        // crash-left marker; otherwise preserve all files and surface the recovery error.
        let db_file = dir.join(WORKSPACE_DB_FILE);
        ensure!(
            fs::symlink_metadata(&db_file).is_ok_and(|m| m.is_file()),
            "committed workspace '{id}' is missing workspace.db; preserving directory"
        );
        let db = WorkspaceDb::open(id, dir.to_path_buf()).with_context(|| {
            format!("open committed workspace '{id}' database; preserving directory")
        })?;
        let has_meta = db.has_workspace_meta().with_context(|| {
            format!("inspect committed workspace '{id}' metadata; preserving directory")
        })?;
        ensure!(
            has_meta,
            "committed workspace '{id}' database is missing workspace_meta; preserving directory"
        );
        fs::remove_file(&create_marker)
            .with_context(|| format!("remove stale creation marker {}", create_marker.display()))?;
        Ok(())
    }

    fn host_has_creation_receipt(
        &self,
        workspace_id: &str,
        command_id: Option<&str>,
    ) -> Result<bool, HostError> {
        self.host_db.with_conn(|conn| {
            if let Some(cmd_id) = command_id {
                let response: Option<String> = conn
                    .query_row(
                        "SELECT response_json
                         FROM command_receipts
                         WHERE command_id = ?1 AND command_kind = 'create_workspace'",
                        params![cmd_id],
                        |row| row.get(0),
                    )
                    .optional()?;
                return Ok(response.is_some_and(|json| {
                    serde_json::from_str::<serde_json::Value>(&json)
                        .ok()
                        .and_then(|v| {
                            v.get("workspace_id")
                                .and_then(|id| id.as_str())
                                .map(str::to_owned)
                        })
                        .as_deref()
                        == Some(workspace_id)
                }));
            }

            let mut stmt = conn.prepare(
                "SELECT response_json
                 FROM command_receipts
                 WHERE command_kind = 'create_workspace'",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let json: String = row.get(0)?;
                if serde_json::from_str::<serde_json::Value>(&json)
                    .ok()
                    .and_then(|v| {
                        v.get("workspace_id")
                            .and_then(|id| id.as_str())
                            .map(str::to_owned)
                    })
                    .as_deref()
                    == Some(workspace_id)
                {
                    return Ok(true);
                }
            }
            Ok(false)
        })
    }

    pub fn list(&self, profile_id_filter: &str) -> Result<Vec<WorkspaceSummary>, HostError> {
        let profile_filter = profile_id_filter.trim();
        let scan = self.registry.scan_workspaces()?;
        for (workspace_id, error) in &scan.failed {
            eprintln!("ListWorkspaces skipped unreadable workspace '{workspace_id}': {error}");
        }
        let mut summaries = Vec::new();
        for db in scan.opened {
            let summary = db.with_conn(load_workspace_summary)?;
            if !profile_filter.is_empty() && summary.profile_id != profile_filter {
                continue;
            }
            summaries.push(summary);
        }
        summaries.sort_by(|a, b| {
            a.created_at_ms
                .cmp(&b.created_at_ms)
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(summaries)
    }

    pub fn get(&self, workspace_id: &str) -> Result<Workspace, HostError> {
        let db = self.registry.open(workspace_id)?;
        db.with_conn(load_workspace)
    }

    pub fn create(&self, req: CreateWorkspaceRequest) -> Result<Workspace, HostError> {
        let command_id = require_text(&req.command_id, "A command ID is required")?;
        let profile_id = require_text(&req.profile_id, "A profile_id is required")?;
        let name = require_text(&req.name, "Enter a workspace name")?;
        let routing_rules_json =
            validate_json_object(&req.routing_rules_json, "routing_rules_json")?;
        if !(3..=10).contains(&req.clone_urls.len()) {
            return Err(invalid("Enter 3 to 10 repository URLs"));
        }

        let urls: Vec<_> = req.clone_urls.iter().map(|url| url.trim()).collect();
        let mut names = HashSet::new();
        let mut repos = Vec::new();
        for url in &urls {
            let repo_name = repository_name(url)?;
            if !names.insert(repo_name.to_lowercase()) {
                return Err(invalid(format!(
                    "Repository name {repo_name} is used more than once"
                )));
            }
            repos.push((*url, repo_name.to_owned()));
        }

        let payload_hash = hash_payload(&json!({
            "profile_id": profile_id,
            "name": name,
            "clone_urls": urls,
            "routing_rules_json": routing_rules_json,
        }));

        if let Some(receipt_json) =
            self.host_db
                .lookup_receipt(command_id, "create_workspace", &payload_hash)?
        {
            let receipt: serde_json::Value = serde_json::from_str(&receipt_json)?;
            if let Some(existing_id) = receipt.get("workspace_id").and_then(|v| v.as_str()) {
                return self.get(existing_id);
            }
        }

        // Fast fail before cloning if the profile does not exist.
        if !self.profiles.exists(profile_id)? {
            return Err(HostError::NotFound(format!(
                "profile '{profile_id}' was not found"
            )));
        }

        let workspaces_root = self.registry.workspaces_root();
        validate_directory_prefix(self.registry.data_root(), &workspaces_root)?;
        fs::create_dir_all(&workspaces_root).context("create workspaces directory")?;

        let directory = tempfile::Builder::new()
            .prefix("ws-")
            .rand_bytes(16)
            .tempdir_in(&workspaces_root)
            .context("allocate workspace directory")?;
        let workspace_root = directory.path().to_path_buf();
        let workspace_id = workspace_root
            .file_name()
            .and_then(|n| n.to_str())
            .context("invalid generated workspace ID")?
            .to_owned();
        let marker = CreationMarker {
            workspace_id: workspace_id.clone(),
            command_id: command_id.to_owned(),
        };
        fs::write(
            workspace_root.join(WORKSPACE_CREATION_MARKER),
            serde_json::to_vec(&marker)?,
        )
        .context("mark unpublished workspace directory")?;

        let repos_root = workspace_root.join("repos");
        fs::create_dir(&repos_root).context("create workspace repositories directory")?;
        fs::create_dir(workspace_root.join("artifacts")).context("create artifacts directory")?;
        fs::create_dir(workspace_root.join("skills")).context("create skills directory")?;

        let mut prepared = Vec::with_capacity(repos.len());
        for (url, repo_name) in repos {
            let default_branch = clone_repository(url, &repo_name, &repos_root.join(&repo_name))?;
            prepared.push((
                format!("repo-{}", Uuid::new_v4()),
                repo_name,
                url.to_owned(),
                default_branch,
            ));
        }

        let db = Arc::new(WorkspaceDb::open(&workspace_id, workspace_root.clone())?);
        let now = now_ms();
        let ws_evt = db.with_tx(|tx| {
            tx.execute(
                "INSERT INTO workspace_meta (
                     workspace_id, profile_id, name, routing_rules_json,
                     repo_index_md, repo_index_updated_at_ms, created_at_ms, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, '', NULL, ?5, ?5)",
                params![workspace_id, profile_id, name, routing_rules_json, now],
            )?;
            for (repo_id, repo_name, clone_url, default_branch) in &prepared {
                tx.execute(
                    "INSERT INTO workspace_repos (
                         workspace_repo_id, repo_name, clone_url, discovery_rel_path,
                         default_branch, indexed_commit_sha, removed_at_ms, created_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, NULL, NULL, ?6)",
                    params![
                        repo_id,
                        repo_name,
                        clone_url,
                        format!("repos/{repo_name}"),
                        default_branch,
                        now
                    ],
                )?;
            }
            append_stream_event(
                tx,
                &format!("workspace:{workspace_id}"),
                "workspace_created",
                &json!({ "workspace_id": workspace_id, "profile_id": profile_id, "name": name }),
            )
        })?;

        // Atomic publication boundary coordinated with `DeleteProfile` under the `host.db` lock:
        // re-verify the profile exists, commit the receipt, then remove the creation marker and
        // register the workspace before releasing the `host.db` lock.
        let mut temp_dir = Some(directory);
        let mut ws_db_holder = Some(db);
        let (winner_id, _) = self.host_db.with_tx_post_commit(
            |tx| {
                if let Some(receipt_json) =
                    lookup_receipt(tx, command_id, "create_workspace", &payload_hash)?
                {
                    let receipt: serde_json::Value = serde_json::from_str(&receipt_json)?;
                    if let Some(existing_id) = receipt.get("workspace_id").and_then(|v| v.as_str())
                    {
                        return Ok((existing_id.to_owned(), None));
                    }
                }
                let profile_exists: Option<i64> = tx
                    .query_row(
                        "SELECT 1 FROM profiles WHERE profile_id = ?1",
                        params![profile_id],
                        |row| row.get(0),
                    )
                    .optional()?;
                if profile_exists.is_none() {
                    return Err(HostError::NotFound(format!(
                        "profile '{profile_id}' was not found"
                    )));
                }
                insert_receipt(
                    tx,
                    command_id,
                    "create_workspace",
                    &payload_hash,
                    &json!({ "workspace_id": workspace_id }).to_string(),
                )?;
                let host_evt = append_stream_event(
                    tx,
                    "host:workspaces",
                    "workspace_created",
                    &json!({ "workspace_id": workspace_id, "profile_id": profile_id, "name": name }),
                )?;
                Ok((workspace_id.clone(), Some(host_evt)))
            },
            |(winner_id, host_evt)| {
                if winner_id == &workspace_id {
                    if let Some(dir) = temp_dir.take() {
                        let persisted = dir.keep();
                        let _ = fs::remove_file(persisted.join(WORKSPACE_CREATION_MARKER));
                    }
                    if let Some(db) = ws_db_holder.take() {
                        self.registry.register(workspace_id.clone(), db);
                    }
                    self.events
                        .publish_workspace(&workspace_id, ws_evt.clone());
                    if let Some(evt) = host_evt {
                        self.events.publish_host(evt.clone());
                    }
                }
                Ok(())
            },
        )?;

        drop(ws_db_holder);
        drop(temp_dir);
        self.get(&winner_id)
    }

    pub fn delete(
        &self,
        req: DeleteWorkspaceRequest,
    ) -> Result<DeleteWorkspaceResponse, HostError> {
        let command_id = require_text(&req.command_id, "A command ID is required")?;
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let payload_hash = hash_payload(&json!({ "workspace_id": workspace_id }));

        if let Some(receipt_json) =
            self.host_db
                .lookup_receipt(command_id, "delete_workspace", &payload_hash)?
        {
            if self.host_db.is_workspace_deleting(workspace_id)? {
                self.finish_workspace_deletion(workspace_id)?;
            }
            let receipt: serde_json::Value = serde_json::from_str(&receipt_json)?;
            return Ok(DeleteWorkspaceResponse {
                deleted: receipt
                    .get("deleted")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true),
            });
        }

        let ws_db = self.registry.open(workspace_id)?;
        if ws_db.has_active_attempts()? {
            return Err(HostError::FailedPrecondition(format!(
                "cannot delete workspace '{workspace_id}' while active attempts are running or uncertain"
            )));
        }

        let ws_dir = ws_db.workspace_dir().to_path_buf();
        validate_directory_prefix(self.registry.data_root(), &ws_dir)?;

        // Close active terminals, then durably record deletion intent + command receipt + inbox
        // resolution in `host.db` BEFORE removing files so a crash mid-`remove_dir_all` always
        // hides the workspace and resumes cleanly without losing the retry receipt.
        self.terminals.close_for_workspace(workspace_id);

        self.host_db.with_tx_post_commit(
            |tx| {
                if lookup_receipt(tx, command_id, "delete_workspace", &payload_hash)?.is_some() {
                    return Ok(Vec::new());
                }
                if ws_db.has_active_attempts()? {
                    return Err(HostError::FailedPrecondition(format!(
                        "cannot delete workspace '{workspace_id}' while active attempts are running or uncertain"
                    )));
                }
                tx.execute(
                    "INSERT OR REPLACE INTO workspace_deletions (
                         workspace_id, command_id, payload_hash, created_at_ms
                     ) VALUES (?1, ?2, ?3, ?4)",
                    params![workspace_id, command_id, payload_hash, now_ms()],
                )?;
                let mut evts = Vec::new();
                if let Some(inbox_evt) = resolve_for_workspace_in_tx(tx, workspace_id)? {
                    evts.push(inbox_evt);
                }
                insert_receipt(
                    tx,
                    command_id,
                    "delete_workspace",
                    &payload_hash,
                    &json!({ "deleted": true, "workspace_id": workspace_id }).to_string(),
                )?;
                evts.push(append_stream_event(
                    tx,
                    "host:workspaces",
                    "workspace_deleted",
                    &json!({ "workspace_id": workspace_id }),
                )?);
                Ok(evts)
            },
            |evts| {
                for evt in evts {
                    self.events.publish_host(evt.clone());
                }
                Ok(())
            },
        )?;

        drop(ws_db);
        self.finish_workspace_deletion(workspace_id)?;

        Ok(DeleteWorkspaceResponse { deleted: true })
    }

    fn finish_workspace_deletion(&self, workspace_id: &str) -> Result<(), HostError> {
        let ws_dir = self.registry.workspace_dir(workspace_id)?;
        validate_directory_prefix(self.registry.data_root(), &ws_dir)?;
        let evicted = self.registry.evict(workspace_id);
        drop(evicted);
        self.events.remove_workspace(workspace_id);

        if fs::symlink_metadata(&ws_dir).is_ok() {
            fs::remove_dir_all(&ws_dir).context("remove workspace directory")?;
        }
        self.host_db
            .clear_pending_workspace_deletion(workspace_id)?;
        Ok(())
    }

    pub fn add_repo(&self, req: AddWorkspaceRepoRequest) -> Result<Workspace, HostError> {
        let command_id = require_text(&req.command_id, "A command ID is required")?;
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let url = require_text(&req.clone_url, "Enter a repository URL")?;
        let repo_name = repository_name(url)?.to_owned();

        let ws_db = self.registry.open(workspace_id)?;
        let payload_hash = hash_payload(&json!({
            "workspace_id": workspace_id,
            "clone_url": url,
            "repo_name": repo_name,
        }));

        if ws_db
            .with_conn(|conn| {
                lookup_receipt(conn, command_id, "add_workspace_repo", &payload_hash)
            })?
            .is_some()
        {
            return self.get(workspace_id);
        }

        ws_db.with_conn(|conn| {
            let active_count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM workspace_repos WHERE removed_at_ms IS NULL",
                [],
                |row| row.get(0),
            )?;
            if active_count >= 10 {
                return Err(HostError::FailedPrecondition(
                    "a workspace can contain at most 10 active repositories".to_owned(),
                ));
            }
            let conflict: Option<String> = conn
                .query_row(
                    "SELECT repo_name FROM workspace_repos
                     WHERE removed_at_ms IS NULL AND repo_name = ?1 COLLATE NOCASE",
                    params![repo_name],
                    |row| row.get(0),
                )
                .optional()?;
            if conflict.is_some() {
                return Err(HostError::InvalidArgument(format!(
                    "repository '{repo_name}' is already active in workspace '{workspace_id}'"
                )));
            }
            Ok(())
        })?;

        let repos_root = ws_db.workspace_dir().join("repos");
        validate_directory_prefix(self.registry.data_root(), &repos_root)?;
        fs::create_dir_all(&repos_root)?;
        let destination = repos_root.join(&repo_name);
        if fs::symlink_metadata(&destination).is_ok() {
            return Err(HostError::FailedPrecondition(format!(
                "directory {} already exists on disk",
                destination.display()
            )));
        }

        let staging = tempfile::Builder::new()
            .prefix(".add-repo-")
            .tempdir_in(&repos_root)
            .context("create repo clone staging directory")?;
        let staged_dest = staging.path().join(&repo_name);
        let default_branch = clone_repository(url, &repo_name, &staged_dest)?;
        fs::rename(&staged_dest, &destination).context("publish added repository clone")?;

        let repo_id = format!("repo-{}", Uuid::new_v4());
        let discovery_rel_path = format!("repos/{repo_name}");
        let insert_res = ws_db.with_tx_post_commit(
            |tx| {
                if lookup_receipt(tx, command_id, "add_workspace_repo", &payload_hash)?.is_some() {
                    return Ok(None);
                }
                let now = now_ms();
                tx.execute(
                    "INSERT INTO workspace_repos (
                         workspace_repo_id, repo_name, clone_url, discovery_rel_path,
                         default_branch, indexed_commit_sha, removed_at_ms, created_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, NULL, NULL, ?6)",
                    params![
                        repo_id,
                        repo_name,
                        url,
                        discovery_rel_path,
                        default_branch,
                        now
                    ],
                )?;
                tx.execute("UPDATE workspace_meta SET updated_at_ms = ?1", params![now])?;
                let evt = append_stream_event(
                    tx,
                    &format!("workspace:{workspace_id}"),
                    "workspace_repo_added",
                    &json!({ "workspace_repo_id": repo_id, "repo_name": repo_name }),
                )?;
                insert_receipt(
                    tx,
                    command_id,
                    "add_workspace_repo",
                    &payload_hash,
                    &json!({ "workspace_repo_id": repo_id }).to_string(),
                )?;
                Ok(Some(evt))
            },
            |evt| {
                if let Some(evt) = evt {
                    self.events.publish_workspace(workspace_id, evt.clone());
                }
                Ok(())
            },
        );
        if insert_res.is_err() {
            let _ = fs::remove_dir_all(&destination);
        }
        insert_res?;
        self.get(workspace_id)
    }

    pub fn remove_repo(&self, req: RemoveWorkspaceRepoRequest) -> Result<Workspace, HostError> {
        let command_id = require_text(&req.command_id, "A command ID is required")?;
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let workspace_repo_id =
            require_text(&req.workspace_repo_id, "workspace_repo_id is required")?;

        let ws_db = self.registry.open(workspace_id)?;
        let payload_hash = hash_payload(&json!({
            "workspace_id": workspace_id,
            "workspace_repo_id": workspace_repo_id,
        }));

        if ws_db
            .with_conn(|conn| {
                lookup_receipt(conn, command_id, "remove_workspace_repo", &payload_hash)
            })?
            .is_some()
        {
            return self.get(workspace_id);
        }

        let (repo_name, discovery_rel_path) = ws_db.with_conn(|conn| {
            conn.query_row(
                "SELECT repo_name, discovery_rel_path
                 FROM workspace_repos
                 WHERE workspace_repo_id = ?1 AND removed_at_ms IS NULL",
                params![workspace_repo_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?
            .ok_or_else(|| {
                HostError::NotFound(format!(
                    "active workspace repository '{workspace_repo_id}' was not found"
                ))
            })
        })?;

        if ws_db.has_active_attempts_for_repo(workspace_repo_id, &repo_name)? {
            return Err(HostError::FailedPrecondition(format!(
                "cannot remove repository '{repo_name}' while an active attempt references it"
            )));
        }
        if self.terminals.has_active_for_repo(workspace_id, &repo_name) {
            return Err(HostError::FailedPrecondition(format!(
                "cannot remove repository '{repo_name}' while an active terminal references it"
            )));
        }

        let discovery_path = ws_db.workspace_dir().join(&discovery_rel_path);
        validate_directory_prefix(ws_db.workspace_dir(), &discovery_path)?;
        if fs::symlink_metadata(&discovery_path).is_ok() {
            fs::remove_dir_all(&discovery_path)
                .context("remove workspace repository discovery clone")?;
        }

        ws_db.with_tx_post_commit(
            |tx| {
                if lookup_receipt(tx, command_id, "remove_workspace_repo", &payload_hash)?.is_some()
                {
                    return Ok(None);
                }
                let now = now_ms();
                tx.execute(
                    "UPDATE workspace_repos
                     SET removed_at_ms = ?1
                     WHERE workspace_repo_id = ?2",
                    params![now, workspace_repo_id],
                )?;
                tx.execute("UPDATE workspace_meta SET updated_at_ms = ?1", params![now])?;
                let evt = append_stream_event(
                    tx,
                    &format!("workspace:{workspace_id}"),
                    "workspace_repo_removed",
                    &json!({ "workspace_repo_id": workspace_repo_id, "repo_name": repo_name }),
                )?;
                insert_receipt(
                    tx,
                    command_id,
                    "remove_workspace_repo",
                    &payload_hash,
                    &json!({ "workspace_repo_id": workspace_repo_id, "removed_at_ms": now })
                        .to_string(),
                )?;
                Ok(Some(evt))
            },
            |evt| {
                if let Some(evt) = evt {
                    self.events.publish_workspace(workspace_id, evt.clone());
                }
                Ok(())
            },
        )?;

        self.get(workspace_id)
    }

    pub fn create_task(&self, req: CreateTaskRequest) -> Result<Task, HostError> {
        let command_id = require_text(&req.command_id, "A command ID is required")?;
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let title = require_text(&req.title, "Enter a task title")?;
        let ws_db = self.registry.open(workspace_id)?;

        let source_chat_id = non_empty(req.source_chat_id.trim()).map(str::to_owned);
        let payload_hash = hash_payload(&json!({
            "workspace_id": workspace_id,
            "title": title,
            "source_chat_id": source_chat_id,
            "source_attempt_id": req.source_attempt_id.trim(),
            "base_pins": req.base_pins.iter().map(|p| json!({
                "workspace_repo_id": p.workspace_repo_id,
                "base_ref": p.base_ref,
            })).collect::<Vec<_>>(),
            "artifact_ids": req.artifact_ids,
            "initial_prompt": req.initial_prompt,
        }));

        let (task_id, deduplicated, _) = ws_db.with_tx_post_commit(
            |tx| {
                if let Some(receipt_json) =
                    lookup_receipt(tx, command_id, "create_task", &payload_hash)?
                {
                    let receipt: serde_json::Value = serde_json::from_str(&receipt_json)?;
                    if let Some(id) = receipt.get("task_id").and_then(|v| v.as_str()) {
                        return Ok((id.to_owned(), true, None));
                    }
                }

                if let Some(chat_id) = &source_chat_id {
                    let valid_chat: Option<String> = tx
                        .query_row(
                            "SELECT kind FROM conversations WHERE conversation_id = ?1",
                            params![chat_id],
                            |row| row.get(0),
                        )
                        .optional()?;
                    if valid_chat.as_deref() != Some("workspace_chat") {
                        return Err(HostError::InvalidArgument(format!(
                            "source_chat_id '{chat_id}' is not a valid workspace_chat"
                        )));
                    }
                }

                let mut active_repos_stmt = tx.prepare(
                    "SELECT workspace_repo_id, repo_name
                     FROM workspace_repos
                     WHERE removed_at_ms IS NULL
                     ORDER BY repo_name ASC",
                )?;
                let active_repos: Vec<(String, String)> = active_repos_stmt
                    .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                    .collect::<Result<Vec<_>, _>>()?;
                drop(active_repos_stmt);
                if active_repos.is_empty() {
                    return Err(HostError::FailedPrecondition(
                        "workspace has no active repositories".to_owned(),
                    ));
                }

                let task_id = format!("task-{}", Uuid::new_v4());
                let task_rel_path = format!("tasks/{task_id}");
                let main_conv_id = format!("conv-{}", Uuid::new_v4());
                let now = now_ms();

                tx.execute(
                    "INSERT INTO tasks (
                         task_id, title, user_state, source_chat_id, task_rel_path,
                         cleanup_op, cleanup_phase, created_at_ms, updated_at_ms
                     ) VALUES (?1, ?2, 'todo', ?3, ?4, NULL, 'active', ?5, ?5)",
                    params![task_id, title, source_chat_id, task_rel_path, now],
                )?;

                tx.execute(
                    "INSERT INTO conversations (
                         conversation_id, kind, task_id, parent_conversation_id, pull_request_id,
                         title, provider_instance_id, pinned_refs_json, snapshot_rel_path,
                         revision, created_at_ms, updated_at_ms
                     ) VALUES (?1, 'task_main', ?2, NULL, NULL, ?3, '', '{}', NULL, 0, ?4, ?4)",
                    params![main_conv_id, task_id, title, now],
                )?;

                for (repo_id, repo_name) in &active_repos {
                    tx.execute(
                        "INSERT INTO task_repos (
                             task_id, workspace_repo_id, strategy, canonical_rel_path, branch_name,
                             base_ref, base_oid, checkout_phase, checkout_error, write_lock_attempt_id,
                             updated_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, '', '', 'pending', NULL, NULL, ?6)",
                        params![
                            task_id,
                            repo_id,
                            DEFAULT_CHECKOUT_STRATEGY_ID,
                            format!("tasks/{task_id}/repos/{repo_name}"),
                            format!("devcroft-next/{task_id}"),
                            now
                        ],
                    )?;
                }

                for artifact_id in &req.artifact_ids {
                    let artifact_id = artifact_id.trim();
                    if artifact_id.is_empty() {
                        continue;
                    }
                    tx.execute(
                        "INSERT OR IGNORE INTO task_artifacts (task_id, artifact_id, relation, created_at_ms)
                         VALUES (?1, ?2, 'consumed', ?3)",
                        params![task_id, artifact_id, now],
                    )?;
                }

                let evt = append_stream_event(
                    tx,
                    &format!("workspace:{workspace_id}"),
                    "task_created",
                    &json!({ "task_id": task_id, "title": title, "main_conversation_id": main_conv_id }),
                )?;
                insert_receipt(
                    tx,
                    command_id,
                    "create_task",
                    &payload_hash,
                    &json!({ "task_id": task_id }).to_string(),
                )?;

                Ok((task_id, false, Some(evt)))
            },
            |(_, _, evt)| {
                if let Some(evt) = evt {
                    self.events.publish_workspace(workspace_id, evt.clone());
                }
                Ok(())
            },
        )?;

        let get_req = GetTaskRequest {
            workspace_id: workspace_id.to_owned(),
            task_id,
        };
        if deduplicated {
            return self.get_task(&get_req);
        }
        self.prepare_task(&get_req, &req.base_pins)
    }

    pub fn get_task(&self, req: &GetTaskRequest) -> Result<Task, HostError> {
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let task_id = require_text(&req.task_id, "task_id is required")?;
        let ws_db = self.registry.open(workspace_id)?;
        ws_db.with_conn(|conn| load_task(conn, workspace_id, task_id))
    }

    pub fn prepare_task(
        &self,
        req: &GetTaskRequest,
        base_pins: &[RepoBasePin],
    ) -> Result<Task, HostError> {
        let _guard = self
            .checkout_preparation
            .lock()
            .expect("checkout preparation lock");
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let task_id = require_text(&req.task_id, "task_id is required")?;
        let ws_db = self.registry.open(workspace_id)?;
        let task = ws_db.with_conn(|conn| load_task(conn, workspace_id, task_id))?;

        let all_ready =
            !task.repos.is_empty() && task.repos.iter().all(|repo| repo.checkout_phase == "ready");
        if all_ready {
            return Ok(task);
        }

        let task_root = ws_db.workspace_dir().join(&task.task_rel_path);
        let repos_root = task_root.join("repos");
        validate_directory_prefix(self.registry.data_root(), &repos_root)?;

        let pin_map: HashMap<&str, &str> = base_pins
            .iter()
            .filter(|pin| !pin.base_ref.trim().is_empty())
            .map(|pin| (pin.workspace_repo_id.as_str(), pin.base_ref.trim()))
            .collect();

        let rows = ws_db.list_task_repos(task_id)?;
        if rows.is_empty() {
            return Err(invalid("This task has no repositories"));
        }

        let mut selections = Vec::with_capacity(rows.len());
        for row in rows {
            validate_directory_prefix(&repos_root, &repos_root.join(&row.repo_name))?;
            let discovery_path = ws_db.workspace_dir().join(&row.discovery_rel_path);
            validate_directory_prefix(self.registry.data_root(), &discovery_path)?;
            let requested_base_ref = pin_map
                .get(row.workspace_repo_id.as_str())
                .map(|r| (*r).to_owned());
            selections.push(RepoSelection {
                workspace_repo_id: row.workspace_repo_id,
                repo_name: row.repo_name,
                discovery_path,
                default_branch: row.default_branch,
                requested_base_ref,
            });
        }

        let strategy = strategy_by_id(DEFAULT_CHECKOUT_STRATEGY_ID);
        CheckoutManager::new(&ws_db).prepare_task_checkouts(
            task_id,
            &task_root,
            &selections,
            strategy.as_ref(),
            None,
        )?;
        self.get_task(req)
    }

    pub fn update_task_state(&self, req: UpdateTaskStateRequest) -> Result<Task, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?;
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let task_id = require_text(&req.task_id, "task_id is required")?;
        let user_state = require_text(&req.user_state, "user_state is required")?;
        if !matches!(user_state, "todo" | "in_progress" | "done") {
            return Err(invalid(
                "user_state must be 'todo', 'in_progress', or 'done'",
            ));
        }

        let ws_db = self.registry.open(workspace_id)?;
        let payload_hash = hash_payload(&json!({
            "workspace_id": workspace_id,
            "task_id": task_id,
            "user_state": user_state,
        }));

        ws_db.with_tx_post_commit(
            |tx| {
                if lookup_receipt(tx, command_id, "update_task_state", &payload_hash)?.is_some() {
                    return Ok(None);
                }
                let cleanup_phase: Option<String> = tx
                    .query_row(
                        "SELECT cleanup_phase FROM tasks WHERE task_id = ?1",
                        params![task_id],
                        |row| row.get(0),
                    )
                    .optional()?;
                let Some(phase) = cleanup_phase else {
                    return Err(HostError::NotFound(format!(
                        "task '{task_id}' was not found"
                    )));
                };
                if phase != "active" {
                    return Err(HostError::FailedPrecondition(format!(
                        "cannot update task '{task_id}' while cleanup_phase is '{phase}'"
                    )));
                }
                let now = now_ms();
                tx.execute(
                    "UPDATE tasks SET user_state = ?1, updated_at_ms = ?2 WHERE task_id = ?3",
                    params![user_state, now, task_id],
                )?;
                let evt = append_stream_event(
                    tx,
                    &format!("workspace:{workspace_id}"),
                    "task_state_updated",
                    &json!({ "task_id": task_id, "user_state": user_state }),
                )?;
                insert_receipt(
                    tx,
                    command_id,
                    "update_task_state",
                    &payload_hash,
                    &json!({ "task_id": task_id, "user_state": user_state }).to_string(),
                )?;
                Ok(Some(evt))
            },
            |evt| {
                if let Some(evt) = evt {
                    self.events.publish_workspace(workspace_id, evt.clone());
                }
                Ok(())
            },
        )?;

        self.get_task(&GetTaskRequest {
            workspace_id: workspace_id.to_owned(),
            task_id: task_id.to_owned(),
        })
    }
}

fn parse_creation_marker(raw: &str) -> Option<(String, Option<String>)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(marker) = serde_json::from_str::<CreationMarker>(trimmed) {
        if !marker.workspace_id.is_empty() {
            let cmd = if marker.command_id.is_empty() {
                None
            } else {
                Some(marker.command_id)
            };
            return Some((marker.workspace_id, cmd));
        }
    }
    Some((trimmed.to_owned(), None))
}

fn load_workspace_summary(conn: &Connection) -> Result<WorkspaceSummary, HostError> {
    let (workspace_id, profile_id, name, created_at_ms, updated_at_ms): (
        String,
        String,
        String,
        i64,
        i64,
    ) = conn
        .query_row(
            "SELECT workspace_id, profile_id, name, created_at_ms, updated_at_ms
             FROM workspace_meta
             LIMIT 1",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .optional()?
        .ok_or_else(|| HostError::NotFound("workspace metadata missing".to_owned()))?;

    let repo_count: i32 = conn.query_row(
        "SELECT COUNT(*) FROM workspace_repos WHERE removed_at_ms IS NULL",
        [],
        |row| row.get(0),
    )?;
    let active_task_count: i32 = conn.query_row(
        "SELECT COUNT(*) FROM tasks WHERE cleanup_phase != 'archived'",
        [],
        |row| row.get(0),
    )?;
    let running_thread_count: i32 = conn.query_row(
        "SELECT COUNT(*) FROM attempts
         WHERE status IN ('dispatching', 'running', 'waiting_for_input', 'cancelling')",
        [],
        |row| row.get(0),
    )?;
    let pending_reqs: i32 = conn.query_row(
        "SELECT COUNT(*) FROM runtime_requests WHERE status = 'pending'",
        [],
        |row| row.get(0),
    )?;
    let blocked_dels: i32 = conn.query_row(
        "SELECT COUNT(*) FROM delegations WHERE status = 'blocked'",
        [],
        |row| row.get(0),
    )?;
    let uncertain_attempts: i32 = conn.query_row(
        "SELECT COUNT(*) FROM attempts WHERE status = 'uncertain'",
        [],
        |row| row.get(0),
    )?;

    Ok(WorkspaceSummary {
        workspace_id,
        profile_id,
        name,
        repo_count,
        active_task_count,
        attention_count: pending_reqs + blocked_dels + uncertain_attempts,
        running_thread_count,
        created_at_ms,
        updated_at_ms,
    })
}

fn load_workspace(conn: &Connection) -> Result<Workspace, HostError> {
    let summary = load_workspace_summary(conn)?;
    let (routing_rules_json, repo_index_md, repo_index_updated_at_ms): (
        String,
        String,
        Option<i64>,
    ) = conn.query_row(
        "SELECT routing_rules_json, repo_index_md, repo_index_updated_at_ms
         FROM workspace_meta
         LIMIT 1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;

    let mut repos_stmt = conn.prepare(
        "SELECT workspace_repo_id, repo_name, clone_url, discovery_rel_path,
                default_branch, COALESCE(indexed_commit_sha, ''), COALESCE(removed_at_ms, 0),
                created_at_ms
         FROM workspace_repos
         WHERE removed_at_ms IS NULL
         ORDER BY repo_name ASC",
    )?;
    let mut repos = Vec::new();
    let mut rows = repos_stmt.query([])?;
    while let Some(row) = rows.next()? {
        repos.push(WorkspaceRepo {
            workspace_repo_id: row.get(0)?,
            repo_name: row.get(1)?,
            clone_url: row.get(2)?,
            discovery_rel_path: row.get(3)?,
            default_branch: row.get(4)?,
            indexed_commit_sha: row.get(5)?,
            removed_at_ms: row.get(6)?,
            created_at_ms: row.get(7)?,
        });
    }

    let mut task_ids_stmt =
        conn.prepare("SELECT task_id FROM tasks ORDER BY created_at_ms DESC")?;
    let task_ids: Vec<String> = task_ids_stmt
        .query_map([], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()?;
    drop(task_ids_stmt);

    let mut tasks = Vec::with_capacity(task_ids.len());
    for task_id in task_ids {
        tasks.push(load_task_summary(conn, &summary.workspace_id, &task_id)?);
    }

    let workspace_chats = load_workspace_conversation_summaries(
        conn,
        &summary.workspace_id,
        None,
        Some("workspace_chat"),
    )?;

    Ok(Workspace {
        summary: Some(summary),
        routing_rules_json,
        repo_index_md,
        repo_index_updated_at_ms: repo_index_updated_at_ms.unwrap_or(0),
        repos,
        tasks,
        workspace_chats,
    })
}

fn load_task_summary(
    conn: &Connection,
    workspace_id: &str,
    task_id: &str,
) -> Result<TaskSummary, HostError> {
    let (
        title,
        user_state,
        source_chat_id,
        cleanup_op,
        cleanup_phase,
        created_at_ms,
        updated_at_ms,
    ): (String, String, String, String, String, i64, i64) = conn
        .query_row(
            "SELECT title, user_state, COALESCE(source_chat_id, ''),
                    COALESCE(cleanup_op, ''), cleanup_phase, created_at_ms, updated_at_ms
             FROM tasks
             WHERE task_id = ?1",
            params![task_id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            },
        )
        .optional()?
        .ok_or_else(|| HostError::NotFound(format!("task '{task_id}' was not found")))?;

    let (checkout_total_count, checkout_ready_count, checkout_failed_count): (i32, i32, i32) = conn
        .query_row(
            "SELECT COUNT(*),
                    COALESCE(SUM(CASE WHEN checkout_phase = 'ready' THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN checkout_phase = 'failed' THEN 1 ELSE 0 END), 0)
             FROM task_repos
             WHERE task_id = ?1",
            params![task_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;

    let running_thread_count: i32 = conn.query_row(
        "SELECT COUNT(*)
         FROM attempts a
         JOIN work_requests wr ON wr.request_id = a.request_id
         JOIN conversations c ON c.conversation_id = wr.conversation_id
         WHERE c.task_id = ?1
           AND a.status IN ('dispatching', 'running', 'waiting_for_input', 'cancelling')",
        params![task_id],
        |row| row.get(0),
    )?;
    let pending_approval_count: i32 = conn.query_row(
        "SELECT COUNT(*)
         FROM runtime_requests rr
         JOIN conversations c ON c.conversation_id = rr.conversation_id
         WHERE c.task_id = ?1 AND rr.status = 'pending'",
        params![task_id],
        |row| row.get(0),
    )?;
    let blocker_count: i32 = conn.query_row(
        "SELECT COUNT(*) FROM delegations WHERE task_id = ?1 AND status = 'blocked'",
        params![task_id],
        |row| row.get(0),
    )?;
    let uncertain_count: i32 = conn.query_row(
        "SELECT COUNT(*)
         FROM attempts a
         JOIN work_requests wr ON wr.request_id = a.request_id
         JOIN conversations c ON c.conversation_id = wr.conversation_id
         WHERE c.task_id = ?1 AND a.status = 'uncertain'",
        params![task_id],
        |row| row.get(0),
    )?;

    Ok(TaskSummary {
        task_id: task_id.to_owned(),
        workspace_id: workspace_id.to_owned(),
        title,
        user_state,
        source_chat_id,
        cleanup_op,
        cleanup_phase,
        checkout_ready_count,
        checkout_total_count,
        checkout_failed_count,
        running_thread_count,
        pending_approval_count,
        blocker_count,
        uncertain_count,
        created_at_ms,
        updated_at_ms,
    })
}

fn load_task(conn: &Connection, workspace_id: &str, task_id: &str) -> Result<Task, HostError> {
    let summary = load_task_summary(conn, workspace_id, task_id)?;
    let task_rel_path: String = conn.query_row(
        "SELECT task_rel_path FROM tasks WHERE task_id = ?1",
        params![task_id],
        |row| row.get(0),
    )?;
    let main_conversation_id: String = conn
        .query_row(
            "SELECT conversation_id FROM conversations WHERE task_id = ?1 AND kind = 'task_main'",
            params![task_id],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or_default();

    let child_conversations = load_workspace_conversation_summaries(
        conn,
        workspace_id,
        Some(task_id),
        Some("task_child"),
    )?;
    let review_conversations = load_workspace_conversation_summaries(
        conn,
        workspace_id,
        Some(task_id),
        Some("task_review"),
    )?;

    let mut repos_stmt = conn.prepare(
        "SELECT tr.workspace_repo_id, wr.repo_name, tr.strategy, tr.canonical_rel_path,
                tr.branch_name, tr.base_ref, tr.base_oid, tr.checkout_phase,
                COALESCE(tr.checkout_error, ''), COALESCE(tr.write_lock_attempt_id, ''),
                tr.updated_at_ms,
                COALESCE((
                    SELECT ac.after_oid
                    FROM attempt_checkpoints ac
                    JOIN attempts a ON a.attempt_id = ac.attempt_id
                    JOIN work_requests req ON req.request_id = a.request_id
                    JOIN conversations c ON c.conversation_id = req.conversation_id
                    WHERE c.task_id = tr.task_id
                      AND ac.workspace_repo_id = tr.workspace_repo_id
                      AND ac.after_oid IS NOT NULL
                    ORDER BY ac.created_at_ms DESC LIMIT 1
                ), '')
         FROM task_repos tr
         JOIN workspace_repos wr ON wr.workspace_repo_id = tr.workspace_repo_id
         WHERE tr.task_id = ?1
         ORDER BY wr.repo_name ASC",
    )?;
    let mut repos = Vec::new();
    let mut rows = repos_stmt.query(params![task_id])?;
    while let Some(row) = rows.next()? {
        let latest_checkpoint_oid: String = row.get(11)?;
        let modified = !latest_checkpoint_oid.is_empty();
        repos.push(TaskRepo {
            workspace_repo_id: row.get(0)?,
            repo_name: row.get(1)?,
            strategy: row.get(2)?,
            canonical_rel_path: row.get(3)?,
            branch_name: row.get(4)?,
            base_ref: row.get(5)?,
            base_oid: row.get(6)?,
            checkout_phase: row.get(7)?,
            checkout_error: row.get(8)?,
            write_lock_attempt_id: row.get(9)?,
            latest_checkpoint_oid,
            modified,
            lines_added: 0,
            lines_deleted: 0,
            updated_at_ms: row.get(10)?,
        });
    }

    let mut art_stmt = conn.prepare(
        "SELECT a.artifact_id, a.title, a.mime_type, a.latest_rev, ta.relation
         FROM task_artifacts ta
         JOIN artifacts a ON a.artifact_id = ta.artifact_id
         WHERE ta.task_id = ?1
         ORDER BY ta.created_at_ms ASC",
    )?;
    let mut artifacts = Vec::new();
    let mut rows = art_stmt.query(params![task_id])?;
    while let Some(row) = rows.next()? {
        artifacts.push(TaskArtifactLink {
            artifact_id: row.get(0)?,
            title: row.get(1)?,
            mime_type: row.get(2)?,
            latest_rev: row.get(3)?,
            relation: row.get(4)?,
        });
    }

    let mut pr_stmt = conn.prepare(
        "SELECT pull_request_id, workspace_repo_id, pr_number, title, author, state,
                base_ref, head_ref, base_oid, head_oid, watched, checks_json, synced_at_ms
         FROM pull_requests
         WHERE task_id = ?1
         ORDER BY synced_at_ms DESC",
    )?;
    let mut pull_requests = Vec::new();
    let mut rows = pr_stmt.query(params![task_id])?;
    while let Some(row) = rows.next()? {
        pull_requests.push(TaskPullRequestSummary {
            pull_request_id: row.get(0)?,
            workspace_repo_id: row.get(1)?,
            pr_number: row.get(2)?,
            title: row.get(3)?,
            author: row.get(4)?,
            state: row.get(5)?,
            base_ref: row.get(6)?,
            head_ref: row.get(7)?,
            base_oid: row.get(8)?,
            head_oid: row.get(9)?,
            watched: row.get::<_, i64>(10)? != 0,
            checks_json: row.get(11)?,
            synced_at_ms: row.get(12)?,
        });
    }

    Ok(Task {
        summary: Some(summary),
        task_rel_path,
        main_conversation_id,
        child_conversations,
        review_conversations,
        repos,
        artifacts,
        pull_requests,
    })
}

fn invalid(message: impl Into<String>) -> HostError {
    HostError::InvalidArgument(message.into())
}

fn non_empty(value: &str) -> Option<&str> {
    if value.is_empty() { None } else { Some(value) }
}

fn validate_json_object(raw: &str, field: &str) -> Result<String, HostError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok("{}".to_owned());
    }
    let parsed: serde_json::Value = serde_json::from_str(trimmed)
        .map_err(|error| invalid(format!("invalid {field}: {error}")))?;
    if !parsed.is_object() {
        return Err(invalid(format!("{field} must be a JSON object")));
    }
    Ok(parsed.to_string())
}

fn repository_name(url: &str) -> Result<&str, HostError> {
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

fn clone_repository(url: &str, name: &str, destination: &Path) -> Result<String, HostError> {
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
        return Err(HostError::FailedPrecondition(format!(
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
        return Err(HostError::FailedPrecondition(format!(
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
