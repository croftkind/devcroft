use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Component, Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
};

use anyhow::{Context, ensure};
use devcroft_protocol::v1::{
    AddWorkspaceRepoRequest, BulkCleanupAction, BulkCleanupWorkspaceRequest,
    BulkCleanupWorkspaceResponse, CheckoutRepoSpec, CheckoutSessionReposRequest,
    CleanupDirtyRepoWarning, CleanupSessionRequest, CleanupSessionResponse, CreateWorkspaceRequest,
    DeleteWorkspaceRequest, DeleteWorkspaceResponse, DiscardSessionChangesRequest,
    DiscardSessionChangesResponse, EventEnvelope, GetSessionDiffRequest, GetSessionDiffResponse,
    GetSessionRequest, InspectWorkspaceStorageRequest, RefreshRepoIndexRequest,
    RemoveWorkspaceRepoRequest, RenameSessionRequest, RepoDiff, Session, SessionDiffMode,
    SessionRepo, SessionStorageEntry, SessionSummary, SetSessionPinnedRequest,
    UpdateSessionRepoBaseRequest, UpdateWorkspaceCleanupPolicyRequest, UpdateWorkspaceRequest,
    Workspace, WorkspaceCleanupPolicy, WorkspaceRepo, WorkspaceStorageReport, WorkspaceSummary,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::{
    checkouts::{
        CheckoutIoLocks, CheckoutManager, RepoBranchState, RepoIndexEntry, RepoSelection,
        compute_repo_diff_against_base, compute_repo_diff_commits, compute_repo_diff_uncommitted,
        compute_repo_diff_worktree_against_oid, compute_repo_stat_against_base,
        discard_file_changes, discard_hunk_changes, fetch_branch_ref_from_local_repo,
        fetch_discovery_repo, inspect_repo_cleanup_warnings, inspect_repo_current_branch,
        inspect_repo_head, inspect_repo_index_entry, list_linked_worktrees, list_local_branches,
        repo_has_commit_object, repo_has_uncommitted_changes, repo_head_oid,
        resolve_base_branch_ref, resolve_effective_base_oid, resolve_explicit_base_ref,
    },
    content::{cleanup_artifacts, delete_artifacts_in_tx, remove_deleted_artifact_storage},
    db::{
        EventBus, HostDb, WORKSPACE_CREATION_MARKER, WorkspaceDb, WorkspaceRegistry,
        append_stream_event,
    },
    error::{HostError, now_ms, require_text},
    inbox::{resolve_for_session_in_tx, resolve_for_workspace_in_tx},
    profiles::{ProfileGitIdentity, ProfileManager},
    terminal::TerminalManager,
    threads::load_workspace_conversation_summaries,
};

struct WorkspaceDirGuard {
    path: Option<PathBuf>,
}

impl WorkspaceDirGuard {
    fn path(&self) -> &Path {
        self.path.as_deref().expect("workspace dir still active")
    }

    fn keep(mut self) -> PathBuf {
        self.path.take().expect("workspace dir still active")
    }
}

impl Drop for WorkspaceDirGuard {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = fs::remove_dir_all(path);
        }
    }
}

pub(crate) fn directory_slug(name: &str, fallback: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !slug.is_empty() && !prev_dash {
            slug.push('-');
            prev_dash = true;
        }
        if slug.len() >= 48 {
            break;
        }
    }
    let trimmed = slug.trim_matches('-').to_owned();
    if trimmed.is_empty() {
        fallback.to_owned()
    } else {
        trimmed
    }
}

fn allocate_workspace_directory(
    workspaces_root: &Path,
    name: &str,
) -> anyhow::Result<(WorkspaceDirGuard, String)> {
    let base = directory_slug(name, "workspace");
    for attempt in 0..100u32 {
        let candidate_id = if attempt == 0 {
            base.clone()
        } else {
            format!("{base}-{}", attempt + 1)
        };
        let path = workspaces_root.join(&candidate_id);
        match fs::create_dir(&path) {
            Ok(()) => {
                return Ok((WorkspaceDirGuard { path: Some(path) }, candidate_id));
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(err)
                    .with_context(|| format!("allocate workspace directory {}", path.display()));
            }
        }
    }
    let suffix = &Uuid::new_v4().simple().to_string()[..8];
    let candidate_id = format!("{base}-{suffix}");
    let path = workspaces_root.join(&candidate_id);
    fs::create_dir(&path)
        .with_context(|| format!("allocate workspace directory {}", path.display()))?;
    Ok((WorkspaceDirGuard { path: Some(path) }, candidate_id))
}

#[derive(Debug, Serialize, Deserialize)]
struct CreationMarker {
    workspace_id: String,
    command_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceRepoSelectorMatch {
    pub workspace_repo_id: String,
    pub repo_name: String,
    pub discovery_rel_path: String,
    pub default_branch: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoIndexRepoSummary {
    pub workspace_repo_id: String,
    pub repo_name: String,
    pub default_branch: String,
    pub indexed_commit_sha: String,
    pub live_ref_name: String,
    pub live_oid: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoIndexQueryResult {
    pub workspace_id: String,
    pub repo_index_md: String,
    pub repo_index_updated_at_ms: i64,
    pub stale: bool,
    pub repos: Vec<RepoIndexRepoSummary>,
}

pub struct WorkspaceManager {
    host_db: Arc<HostDb>,
    registry: Arc<WorkspaceRegistry>,
    profiles: Arc<ProfileManager>,
    terminals: Arc<TerminalManager>,
    events: Arc<EventBus>,
    checkout_io_locks: Arc<CheckoutIoLocks>,
    repo_locks: Mutex<HashMap<(String, String), Arc<Mutex<()>>>>,
}

impl WorkspaceManager {
    pub fn new(
        host_db: Arc<HostDb>,
        registry: Arc<WorkspaceRegistry>,
        profiles: Arc<ProfileManager>,
        terminals: Arc<TerminalManager>,
        events: Arc<EventBus>,
        checkout_io_locks: Arc<CheckoutIoLocks>,
    ) -> Self {
        Self {
            host_db,
            registry,
            profiles,
            terminals,
            events,
            checkout_io_locks,
            repo_locks: Mutex::new(HashMap::new()),
        }
    }

    fn workspace_git_identity(&self, ws_db: &WorkspaceDb) -> Result<ProfileGitIdentity, HostError> {
        let profile_id: String = ws_db.with_conn(|conn| {
            conn.query_row("SELECT profile_id FROM workspace_meta LIMIT 1", [], |row| {
                row.get(0)
            })
            .map_err(Into::into)
        })?;
        let profile = self.profiles.get(&profile_id)?;
        Ok(ProfileGitIdentity::from_profile(&profile))
    }

    pub(crate) fn with_repo_locks<R>(
        &self,
        workspace_id: &str,
        repo_ids: &[String],
        f: impl FnOnce() -> R,
    ) -> R {
        let mut unique: Vec<String> = repo_ids.to_vec();
        unique.sort();
        unique.dedup();

        let mutexes: Vec<Arc<Mutex<()>>> = {
            let mut map = self.repo_locks.lock().expect("workspace_repo_locks map");
            unique
                .into_iter()
                .map(|repo_id| {
                    map.entry((workspace_id.to_owned(), repo_id))
                        .or_insert_with(|| Arc::new(Mutex::new(())))
                        .clone()
                })
                .collect()
        };

        let _guards: Vec<_> = mutexes
            .iter()
            .map(|m| m.lock().expect("workspace repo lock"))
            .collect();
        f()
    }

    #[doc(hidden)]
    pub fn hold_repo_lock_for_test<R>(
        &self,
        workspace_id: &str,
        repo_id: &str,
        f: impl FnOnce() -> R,
    ) -> R {
        self.with_repo_locks(workspace_id, &[repo_id.to_owned()], f)
    }

    pub fn list(&self, profile_id_filter: &str) -> Result<Vec<WorkspaceSummary>, HostError> {
        let profile_filter = profile_id_filter.trim();
        let scan = self.registry.list()?;
        let mut summaries = Vec::new();
        for db in scan {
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

    pub(crate) fn workspace_dir(&self, workspace_id: &str) -> Result<PathBuf, HostError> {
        Ok(self
            .registry
            .open(workspace_id)?
            .workspace_dir()
            .to_path_buf())
    }

    pub fn get(&self, workspace_id: &str) -> Result<Workspace, HostError> {
        let db = self.registry.open(workspace_id)?;
        db.with_conn(load_workspace)
    }

    pub fn list_dirty_sessions(&self, workspace_id: &str) -> Result<Vec<String>, HostError> {
        let db = self.registry.open(workspace_id)?;
        let repos = db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT r.session_id, r.canonical_rel_path
                 FROM session_repos r JOIN sessions s USING (session_id)
                 WHERE r.checkout_phase = 'ready' AND s.cleanup_phase = 'active'
                 ORDER BY r.session_id, r.workspace_repo_id",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })?;

        let mut dirty = Vec::new();
        for (session_id, rel_path) in repos {
            if dirty.last() == Some(&session_id) {
                continue;
            }
            let path = db.workspace_dir().join(rel_path);
            if fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_dir())
                && path.join(".git").exists()
                && repo_has_uncommitted_changes(&path).unwrap_or(false)
            {
                dirty.push(session_id);
            }
        }
        Ok(dirty)
    }

    pub fn create(&self, req: CreateWorkspaceRequest) -> Result<Workspace, HostError> {
        let command_id = require_text(&req.command_id, "A command ID is required")?;
        let profile_id = require_text(&req.profile_id, "A profile_id is required")?;
        let name = require_text(&req.name, "Enter a workspace name")?;
        let accent_color = req.accent_color.trim().to_owned();
        if req.clone_urls.is_empty() {
            return Err(invalid("Enter at least one repository URL"));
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

        let profile = self.profiles.get(profile_id)?;
        let git_identity = ProfileGitIdentity::from_profile(&profile);

        let workspaces_root = self.registry.workspaces_root();
        validate_directory_prefix(self.registry.data_root(), &workspaces_root)?;
        fs::create_dir_all(&workspaces_root).context("create workspaces directory")?;

        let (directory, workspace_id) = allocate_workspace_directory(&workspaces_root, name)?;
        let workspace_root = directory.path().to_path_buf();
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

        let total_repos = repos.len();
        let mut prepared = Vec::with_capacity(total_repos);
        for (index, (url, repo_name)) in repos.into_iter().enumerate() {
            self.events.publish_host(EventEnvelope {
                seq: 0,
                scope: "host:workspace_clone".to_owned(),
                kind: "workspace_repo_clone_progress".to_owned(),
                payload_json: json!({
                    "command_id": command_id,
                    "clone_url": url,
                    "repo_name": repo_name,
                    "index": index,
                    "total": total_repos,
                    "phase": "cloning",
                })
                .to_string(),
                resnapshot_required: false,
            });
            let default_branch = match clone_repository(
                url,
                &repo_name,
                &repos_root.join(&repo_name),
                &git_identity,
            ) {
                Ok(branch) => {
                    self.events.publish_host(EventEnvelope {
                        seq: 0,
                        scope: "host:workspace_clone".to_owned(),
                        kind: "workspace_repo_clone_progress".to_owned(),
                        payload_json: json!({
                            "command_id": command_id,
                            "clone_url": url,
                            "repo_name": repo_name,
                            "index": index,
                            "total": total_repos,
                            "phase": "completed",
                        })
                        .to_string(),
                        resnapshot_required: false,
                    });
                    branch
                }
                Err(err) => {
                    self.events.publish_host(EventEnvelope {
                        seq: 0,
                        scope: "host:workspace_clone".to_owned(),
                        kind: "workspace_repo_clone_progress".to_owned(),
                        payload_json: json!({
                            "command_id": command_id,
                            "clone_url": url,
                            "repo_name": repo_name,
                            "index": index,
                            "total": total_repos,
                            "phase": "failed",
                            "error": err.to_string(),
                        })
                        .to_string(),
                        resnapshot_required: false,
                    });
                    return Err(err);
                }
            };
            prepared.push((
                format!("repo-{}", Uuid::new_v4()),
                repo_name,
                url.to_owned(),
                default_branch,
            ));
        }

        let db = Arc::new(WorkspaceDb::new(
            self.host_db.clone(),
            workspace_id.clone(),
            workspace_root.clone(),
        ));
        let now = now_ms();
        let (ws_evt, host_evt) = db.with_tx(|tx| {
            if !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM profiles WHERE profile_id=?1)",
                [profile_id],
                |r| r.get::<_, bool>(0),
            )? {
                return Err(HostError::NotFound(format!(
                    "profile '{profile_id}' was not found"
                )));
            }
            tx.execute(
                "INSERT INTO main.workspaces (
                     workspace_id, profile_id, name, accent_color,
                     repo_index_md, repo_index_updated_at_ms, created_at_ms, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, '', NULL, ?5, ?5)",
                params![workspace_id, profile_id, name, accent_color, now],
            )?;
            for (repo_id, repo_name, clone_url, default_branch) in &prepared {
                tx.execute(
                    "INSERT INTO main.workspace_repos (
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
            let ws_evt = append_stream_event(
                tx,
                &format!("workspace:{workspace_id}"),
                "workspace_created",
                &json!({"workspace_id":workspace_id,"profile_id":profile_id,"name":name}),
            )?;
            let host_evt = append_stream_event(
                tx,
                "host:workspaces",
                "workspace_created",
                &json!({"workspace_id":workspace_id,"profile_id":profile_id,"name":name}),
            )?;
            Ok((ws_evt, host_evt))
        })?;
        let persisted = directory.keep();
        let _ = fs::remove_file(persisted.join(WORKSPACE_CREATION_MARKER));
        self.events.publish_workspace(&workspace_id, ws_evt);
        self.events.publish_host(host_evt);
        self.get(&workspace_id)
    }

    pub fn update(&self, req: UpdateWorkspaceRequest) -> Result<Workspace, HostError> {
        if req
            .warm_compaction_tokens
            .is_some_and(|tokens| tokens < 60_000)
        {
            return Err(HostError::InvalidArgument(
                "Warm compaction requires at least 60,000 tokens".into(),
            ));
        }
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?.to_owned();
        let name = require_text(&req.name, "Workspace name is required")?.to_owned();
        let profile_id = require_text(&req.profile_id, "A profile is required")?.to_owned();
        let accent_color = req.accent_color.trim().to_owned();

        let new_profile = self.profiles.get(&profile_id)?;
        let ws_db = self.registry.open(&workspace_id)?;
        let now = now_ms();

        let previous_profile_id: String = ws_db.with_conn(|conn| {
            conn.query_row("SELECT profile_id FROM workspace_meta LIMIT 1", [], |row| {
                row.get(0)
            })
            .optional()?
            .ok_or_else(|| {
                HostError::NotFound(format!("workspace '{workspace_id}' metadata missing"))
            })
        })?;

        // Build provider-instance remapping when reassigning to a different profile so
        // existing conversations and queued/retryable work remain valid on the new profile.
        let mut pi_remap: HashMap<String, String> = HashMap::new();
        let new_pi_ids: HashSet<String> = new_profile
            .provider_instances
            .iter()
            .map(|inst| inst.provider_instance_id.clone())
            .collect();
        let fallback_pi_id: Option<String> = new_profile
            .provider_instances
            .first()
            .map(|inst| inst.provider_instance_id.clone());
        if previous_profile_id != profile_id
            && let Ok(old_profile) = self.profiles.get(&previous_profile_id)
        {
            for old_inst in &old_profile.provider_instances {
                let mapped = new_profile
                    .provider_instances
                    .iter()
                    .find(|new_inst| new_inst.provider == old_inst.provider)
                    .map(|new_inst| new_inst.provider_instance_id.clone())
                    .or_else(|| fallback_pi_id.clone())
                    .unwrap_or_default();
                pi_remap.insert(old_inst.provider_instance_id.clone(), mapped);
            }
        }

        let ws_evt = ws_db.with_tx(|tx| {
            if previous_profile_id != profile_id {
                let pending_work_rows: Vec<(String, String)> = {
                    let mut stmt = tx.prepare(
                        "SELECT request_id, provider_instance_id
                         FROM work_requests
                         WHERE status IN ('queued', 'failed', 'cancelled', 'interrupted', 'uncertain')
                           AND provider_instance_id != ''",
                    )?;
                    stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                        .collect::<Result<Vec<_>, _>>()?
                };
                for (req_id, old_pi_id) in pending_work_rows {
                    if !new_pi_ids.contains(&old_pi_id) {
                        let mapped_pi_id = pi_remap
                            .get(&old_pi_id)
                            .filter(|id| !id.is_empty())
                            .cloned()
                            .or_else(|| fallback_pi_id.clone())
                            .ok_or_else(|| {
                                HostError::FailedPrecondition(format!(
                                    "cannot reassign workspace to profile '{}' because it has no provider instances for existing queued or retryable work",
                                    new_profile.name
                                ))
                            })?;
                        tx.execute(
                            "UPDATE main.work_requests
                             SET provider_instance_id = ?1, updated_at_ms = ?2
                             WHERE request_id = ?3",
                            params![mapped_pi_id, now, req_id],
                        )?;
                    }
                }
                let conv_rows: Vec<(String, String)> = {
                    let mut stmt = tx.prepare(
                        "SELECT conversation_id, provider_instance_id
                         FROM conversations
                         WHERE provider_instance_id != ''",
                    )?;
                    stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                        .collect::<Result<Vec<_>, _>>()?
                };
                for (conv_id, old_pi_id) in conv_rows {
                    if !new_pi_ids.contains(&old_pi_id) {
                        let mapped_pi_id = pi_remap
                            .get(&old_pi_id)
                            .filter(|id| !id.is_empty())
                            .cloned()
                            .or_else(|| fallback_pi_id.clone())
                            .unwrap_or_default();
                        tx.execute(
                            "UPDATE main.conversations
                             SET provider_instance_id = ?1, updated_at_ms = ?2
                             WHERE conversation_id = ?3",
                            params![mapped_pi_id, now, conv_id],
                        )?;
                    }
                }
            }
            tx.execute(
                "UPDATE main.workspaces
                 SET name = ?1, profile_id = ?2, accent_color = ?3, updated_at_ms = ?4,
                     idle_compaction = COALESCE(?5, idle_compaction),
                     warm_compaction_tokens = COALESCE(?6, warm_compaction_tokens)
                 WHERE workspace_id=current_workspace()",
                params![name, profile_id, accent_color, now, req.idle_compaction, req.warm_compaction_tokens],
            )?;
            let evt = append_stream_event(
                tx,
                "workspace",
                "workspace_updated",
                &json!({
                    "workspace_id": workspace_id,
                    "profile_id": profile_id,
                    "name": name,
                }),
            )?;
            Ok(evt)
        })?;

        let host_evt = self.host_db.with_tx(|tx| {
            let evt = append_stream_event(
                tx,
                "host:workspaces",
                "workspace_updated",
                &json!({
                    "workspace_id": workspace_id,
                    "profile_id": profile_id,
                    "name": name,
                }),
            )?;
            Ok(evt)
        })?;

        self.events.publish_workspace(&workspace_id, ws_evt);
        self.events.publish_host(host_evt);

        if previous_profile_id != profile_id {
            if let Err(err) = self.profiles.sync_profile_git_configs(&new_profile) {
                eprintln!(
                    "warn: failed to re-sync git config after workspace '{workspace_id}' profile reassignment to '{profile_id}': {err}"
                );
            }
        }

        self.get(&workspace_id)
    }

    pub fn delete(
        &self,
        req: DeleteWorkspaceRequest,
    ) -> Result<DeleteWorkspaceResponse, HostError> {
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        if self.host_db.is_workspace_deleting(workspace_id)? {
            self.finish_workspace_deletion(workspace_id)?;
            return Ok(DeleteWorkspaceResponse { deleted: true });
        }

        let _cleanup = self.registry.admission.write().unwrap();
        let ws_db = self.registry.open(workspace_id)?;
        if ws_db.has_active_attempts()? {
            return Err(HostError::FailedPrecondition(format!(
                "cannot delete workspace '{workspace_id}' while active attempts are running or uncertain"
            )));
        }

        let ws_dir = ws_db.workspace_dir().to_path_buf();
        validate_directory_prefix(self.registry.data_root(), &ws_dir)?;

        self.terminals.close_for_workspace(workspace_id);

        self.host_db.with_tx_post_commit(
            |tx| {

                if ws_db.has_active_attempts()? {
                    return Err(HostError::FailedPrecondition(format!(
                        "cannot delete workspace '{workspace_id}' while active attempts are running or uncertain"
                    )));
                }
                tx.execute(
                    "INSERT OR REPLACE INTO workspace_deletions (
                         workspace_id, created_at_ms
                     ) VALUES (?1, ?2)",
                    params![workspace_id, now_ms()],
                )?;
                tx.execute("DELETE FROM workspaces WHERE workspace_id=?1",[workspace_id])?;
                let mut evts = resolve_for_workspace_in_tx(tx, workspace_id)?;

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
        self.events.remove_workspace(workspace_id);

        if fs::symlink_metadata(&ws_dir).is_ok() {
            fs::remove_dir_all(&ws_dir).context("remove workspace directory")?;
        }
        self.host_db
            .clear_pending_workspace_deletion(workspace_id)?;
        Ok(())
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
    let (workspace_id, profile_id, name, accent_color, created_at_ms, updated_at_ms, idle_compaction, warm_compaction_tokens): (
        String,
        String,
        String,
        String,
        i64,
        i64,
        bool,
        i32,
    ) = conn
        .query_row(
            "SELECT workspace_id, profile_id, name, accent_color, created_at_ms, updated_at_ms, idle_compaction, warm_compaction_tokens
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
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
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
    let active_session_count: i32 = conn.query_row(
        "SELECT COUNT(*) FROM sessions WHERE cleanup_phase != 'archived'",
        [],
        |row| row.get(0),
    )?;
    let open_task_count = conn.query_row(
        "SELECT COUNT(*) FROM tasks WHERE archived_at_ms IS NULL AND status != 'done'",
        [],
        |row| row.get(0),
    )?;
    let running_thread_count: i32 = conn.query_row(
        "SELECT COUNT(*) FROM attempts
         WHERE status IN ('dispatching', 'running', 'background_running', 'waiting_for_input', 'cancelling')",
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
        idle_compaction,
        warm_compaction_tokens,
        workspace_id,
        profile_id,
        name,
        accent_color,
        repo_count,
        active_session_count,
        open_task_count,
        attention_count: pending_reqs + blocked_dels + uncertain_attempts,
        running_thread_count,
        created_at_ms,
        updated_at_ms,
    })
}

fn load_workspace(conn: &Connection) -> Result<Workspace, HostError> {
    let summary = load_workspace_summary(conn)?;
    let (repo_index_md, repo_index_updated_at_ms): (String, Option<i64>) = conn.query_row(
        "SELECT repo_index_md, repo_index_updated_at_ms
         FROM workspace_meta
         LIMIT 1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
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

    let mut session_ids_stmt =
        conn.prepare("SELECT session_id FROM sessions ORDER BY updated_at_ms DESC, session_id")?;
    let session_ids: Vec<String> = session_ids_stmt
        .query_map([], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()?;
    drop(session_ids_stmt);

    let mut sessions = Vec::with_capacity(session_ids.len());
    for session_id in session_ids {
        sessions.push(load_session_summary(
            conn,
            &summary.workspace_id,
            &session_id,
        )?);
    }

    Ok(Workspace {
        summary: Some(summary),
        repo_index_md,
        repo_index_updated_at_ms: repo_index_updated_at_ms.unwrap_or(0),
        repos,
        sessions,
    })
}

fn invalid(message: impl Into<String>) -> HostError {
    HostError::InvalidArgument(message.into())
}

fn non_empty(value: &str) -> Option<&str> {
    if value.is_empty() { None } else { Some(value) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_titles_respect_manual_renames() {
        let dir = tempfile::tempdir().unwrap();
        let host = HostDb::open(dir.path()).unwrap();
        host.with_tx(|tx| {
            tx.execute("INSERT INTO profiles(profile_id,name,created_at_ms,updated_at_ms) VALUES ('p','P',1,1)",[])?;
            tx.execute("INSERT INTO workspaces(workspace_id,profile_id,name,created_at_ms,updated_at_ms) VALUES ('ws','p','W',1,1)",[])?;
            Ok(())
        }).unwrap();
        let db = WorkspaceDb::new(
            Arc::new(host),
            "ws".into(),
            dir.path().join("workspaces/ws"),
        );
        db.with_tx(|tx| {
            tx.execute("INSERT INTO main.sessions (session_id, session_rel_path, created_at_ms, updated_at_ms, title_manually_set)
                        VALUES ('s', 'sessions/s', 1, 1, 0)", [])?;
            let update = |title, manual| sessions::update_session_title(tx, "ws", "s", title, manual);
            assert_eq!(update("Generated", false)?.unwrap().kind, "session_title_updated");
            assert!(update("Generated", false)?.is_none());
            assert!(update("Mine", true)?.is_some());
            assert!(update("Replacement", false)?.is_none());
            let title: String = tx.query_row("SELECT title FROM sessions", [], |row| row.get(0))?;
            assert_eq!(title, "Mine");
            Ok(())
        }).unwrap();
    }

    #[test]
    fn workspace_slug_and_collision_allocation_are_readable_and_atomic() {
        assert_eq!(directory_slug("Hugo Themes", "workspace"), "hugo-themes");
        assert_eq!(directory_slug("  My App (v2)!  ", "workspace"), "my-app-v2");
        assert_eq!(directory_slug("___", "workspace"), "workspace");

        let temp = tempfile::tempdir().unwrap();
        let (first, first_id) = allocate_workspace_directory(temp.path(), "Hugo Themes").unwrap();
        assert_eq!(first_id, "hugo-themes");
        assert!(temp.path().join("hugo-themes").is_dir());

        let (second, second_id) = allocate_workspace_directory(temp.path(), "Hugo Themes").unwrap();
        assert_eq!(second_id, "hugo-themes-2");
        assert!(temp.path().join("hugo-themes-2").is_dir());

        // Dropping unkept guard cleans up automatically; keeping persists it.
        drop(second);
        assert!(!temp.path().join("hugo-themes-2").exists());
        let kept = first.keep();
        assert!(kept.is_dir());
    }
}

mod recovery;
mod repositories;
use repositories::{clone_repository, repository_name, validate_directory_prefix};
mod continuation;
pub(crate) use continuation::StagedContinuation;
mod sessions;
use sessions::load_session_summary;
mod cleanup;
mod diff;
mod storage;
pub(crate) use storage::measure_dir_bytes;
