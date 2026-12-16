use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Component, Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
};

use anyhow::{Context, ensure};
use devcroft_next_protocol::v1::{
    AddWorkspaceRepoRequest, CheckoutRepoSpec, CheckoutSessionReposRequest, CleanupArtifact,
    CleanupDirtyRepoWarning, CleanupSessionRequest, CleanupSessionResponse, CreateWorkspaceRequest,
    DeleteWorkspaceRequest, DeleteWorkspaceResponse, DiscardSessionChangesRequest,
    DiscardSessionChangesResponse, EventEnvelope, GetSessionDiffRequest, GetSessionDiffResponse,
    GetSessionRequest, RefreshRepoIndexRequest, RemoveWorkspaceRepoRequest, RenameSessionRequest,
    RepoDiff, Session, SessionDiffMode, SessionRepo, SessionSummary, UpdateSessionRepoBaseRequest,
    UpdateWorkspaceRequest, Workspace, WorkspaceRepo, WorkspaceSummary,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::{
    checkouts::{
        CheckoutIoLocks, CheckoutManager, DEFAULT_CHECKOUT_STRATEGY_ID, RepoBranchState,
        RepoIndexEntry, RepoSelection, compute_repo_diff_against_base, compute_repo_diff_commits,
        compute_repo_diff_uncommitted, compute_repo_diff_worktree_against_oid,
        compute_repo_stat_against_base, discard_file_changes, discard_hunk_changes,
        fetch_branch_ref_from_local_repo, fetch_discovery_repo, inspect_repo_cleanup_warnings,
        inspect_repo_current_branch, inspect_repo_head, inspect_repo_index_entry,
        list_local_branches, repo_has_commit_object, repo_has_uncommitted_changes, repo_head_oid,
        resolve_base_branch_ref, resolve_effective_base_oid, resolve_explicit_base_ref,
        strategy_by_id,
    },
    content::{cleanup_artifacts, delete_artifacts_in_tx, remove_deleted_artifact_storage},
    db::{
        EventBus, HostDb, WORKSPACE_CREATION_MARKER, WORKSPACE_DB_FILE, WorkspaceDb,
        WorkspaceRegistry, append_stream_event, insert_receipt, lookup_receipt,
        workspace_db::has_active_attempts_for_session_conn,
    },
    error::{HostError, hash_payload, now_ms, require_text},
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

#[derive(Debug, Serialize, Deserialize)]
struct StoredCleanupReceipt {
    session_id: String,
    cleanup_op: String,
    cleanup_phase: String,
    deleted: bool,
    warnings: Vec<StoredCleanupWarning>,
    artifacts: Vec<(String, String)>,
}

#[derive(Debug, Serialize, Deserialize)]
struct StoredCleanupWarning {
    workspace_repo_id: String,
    repo_name: String,
    uncommitted_file_count: i32,
    local_only_commit_count: i32,
}

impl From<&CleanupSessionResponse> for StoredCleanupReceipt {
    fn from(resp: &CleanupSessionResponse) -> Self {
        Self {
            session_id: resp.session_id.clone(),
            cleanup_op: resp.cleanup_op.clone(),
            cleanup_phase: resp.cleanup_phase.clone(),
            deleted: resp.deleted,
            warnings: resp
                .warnings
                .iter()
                .map(|w| StoredCleanupWarning {
                    workspace_repo_id: w.workspace_repo_id.clone(),
                    repo_name: w.repo_name.clone(),
                    uncommitted_file_count: w.uncommitted_file_count,
                    local_only_commit_count: w.local_only_commit_count,
                })
                .collect(),
            artifacts: resp
                .artifacts
                .iter()
                .map(|a| (a.artifact_id.clone(), a.title.clone()))
                .collect(),
        }
    }
}

impl From<StoredCleanupReceipt> for CleanupSessionResponse {
    fn from(stored: StoredCleanupReceipt) -> Self {
        Self {
            session_id: stored.session_id,
            cleanup_op: stored.cleanup_op,
            cleanup_phase: stored.cleanup_phase,
            deleted: stored.deleted,
            warnings: stored
                .warnings
                .into_iter()
                .map(|w| CleanupDirtyRepoWarning {
                    workspace_repo_id: w.workspace_repo_id,
                    repo_name: w.repo_name,
                    uncommitted_file_count: w.uncommitted_file_count,
                    local_only_commit_count: w.local_only_commit_count,
                })
                .collect(),
            artifacts: stored
                .artifacts
                .into_iter()
                .map(|(artifact_id, title)| CleanupArtifact { artifact_id, title })
                .collect(),
        }
    }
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
    command_locks: Mutex<HashMap<(String, String), Arc<Mutex<()>>>>,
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
            command_locks: Mutex::new(HashMap::new()),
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

    /// Serializes every operation sharing one `(workspace_id, command_id)` receipt key from its
    /// receipt check through its side effects and receipt commit. Mutating MCP tools share the
    /// `mcp:<attempt_id>:<tool_call_id>` namespace across repositories, so repo locks alone would
    /// let two conflicting calls both mutate Git before one loses the receipt insert. Always taken
    /// before (outside) `workspace_repo_locks`.
    pub(crate) fn with_command_lock<R>(
        &self,
        workspace_id: &str,
        command_id: &str,
        f: impl FnOnce() -> R,
    ) -> R {
        let key = (workspace_id.trim().to_owned(), command_id.trim().to_owned());
        let mutex = {
            let mut map = self.command_locks.lock().expect("command locks map");
            Arc::clone(map.entry(key.clone()).or_default())
        };
        let result = {
            let _guard = mutex.lock().expect("command lock");
            f()
        };
        let mut map = self.command_locks.lock().expect("command locks map");
        // Map + this caller hold the only references: no waiter remains, so drop the entry.
        if Arc::strong_count(&mutex) == 2 {
            map.remove(&key);
        }
        result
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

    /// Recovers interrupted workspace deletions (persisted in `host.db.workspace_deletions`,
    /// outside the directory being removed), interrupted workspace creations (reconciled
    /// strictly against `host.db.command_receipts`), and interrupted session archive/delete cleanups
    /// (rolling back `'confirming'` to `'active'` and resuming `'deleting_files'` to `'archived'`
    /// or deletion).
    ///
    /// Continues recovering independent workspaces and sessions even if one fails, reporting any
    /// accumulated recovery errors at the end.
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
                            let Some(id) = name.to_str().filter(|name| {
                                !name.starts_with('.')
                                    && crate::db::validate_workspace_id(name).is_ok()
                            }) else {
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

        // 3. Reconcile interrupted session archive/delete cleanups across all healthy workspaces.
        match self.registry.scan_workspaces() {
            Ok(scan) => {
                for (ws_id, error) in scan.failed {
                    errors.push(format!(
                        "scan workspace '{ws_id}' for session cleanup: {error}"
                    ));
                }
                for ws_db in scan.opened {
                    if let Err(error) = self.recover_workspace_session_cleanups(&ws_db) {
                        errors.push(format!(
                            "recover session cleanups in workspace '{}': {error:#}",
                            ws_db.workspace_id()
                        ));
                    }
                }
            }
            Err(error) => errors.push(format!("scan workspaces for session cleanup: {error}")),
        }

        if !errors.is_empty() {
            anyhow::bail!("{}", errors.join("; "));
        }
        Ok(())
    }

    fn recover_workspace_session_cleanups(&self, ws_db: &WorkspaceDb) -> anyhow::Result<()> {
        let workspace_id = ws_db.workspace_id().to_owned();
        let mut errors = Vec::new();

        // Roll back `'confirming'` sessions to `'active'` so user confirmation is never stuck across restart.
        let rolled_back_events = ws_db.with_tx_post_commit(
            |tx| {
                let mut stmt = tx.prepare(
                    "SELECT session_id FROM sessions WHERE cleanup_phase = 'confirming'",
                )?;
                let session_ids: Vec<String> = stmt
                    .query_map([], |row| row.get(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                drop(stmt);

                let now = now_ms();
                let mut evts = Vec::new();
                for session_id in session_ids {
                    tx.execute(
                        "UPDATE sessions
                         SET cleanup_op = NULL, cleanup_phase = 'active',
                             cleanup_command_id = NULL, cleanup_payload_hash = NULL,
                             updated_at_ms = ?1
                         WHERE session_id = ?2",
                        params![now, session_id],
                    )?;
                    // Reconcile abandoned confirmation preview receipts so retrying the same
                    // command_id after rollback re-enters confirmation accurately instead of
                    // returning a stale `confirming` response for an `active` session.
                    tx.execute(
                        "DELETE FROM command_receipts
                         WHERE command_kind IN ('archive_session', 'delete_session')
                           AND json_extract(response_json, '$.session_id') = ?1
                           AND json_extract(response_json, '$.cleanup_phase') = 'confirming'",
                        params![session_id],
                    )?;
                    evts.push(append_stream_event(
                        tx,
                        &format!("workspace:{workspace_id}"),
                        "session_cleanup_rolled_back",
                        &json!({ "session_id": session_id }),
                    )?);
                }
                Ok(evts)
            },
            |evts| {
                for evt in evts {
                    self.events.publish_workspace(&workspace_id, evt.clone());
                }
                Ok(())
            },
        )?;
        let _ = rolled_back_events;

        // Resume `'deleting_files'` sessions cleanly to `'archived'` or deleted.
        let pending_cleanups: Vec<(String, String, Option<String>, Option<String>)> = ws_db
            .with_conn(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT session_id, cleanup_op, cleanup_command_id, cleanup_payload_hash
                     FROM sessions
                     WHERE cleanup_phase = 'deleting_files'",
                )?;
                let rows = stmt
                    .query_map([], |row| {
                        Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(rows)
            })?;

        for (session_id, cleanup_op, cmd_id, payload_hash) in pending_cleanups {
            let receipt_meta = match (cmd_id.as_deref(), payload_hash.as_deref()) {
                (Some(c), Some(h)) if !c.is_empty() && !h.is_empty() => Some((c, h)),
                _ => None,
            };
            if let Err(error) = self.finish_session_cleanup(
                ws_db,
                &workspace_id,
                &session_id,
                &cleanup_op,
                receipt_meta,
            ) {
                errors.push(format!(
                    "resume {cleanup_op} for session '{session_id}': {error}"
                ));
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
                let mut evts = resolve_for_workspace_in_tx(tx, &pending.workspace_id)?;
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
                 WHERE r.checkout_phase = 'ready' AND s.cleanup_phase IN ('active', 'confirming')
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
        let routing_rules_json =
            validate_json_object(&req.routing_rules_json, "routing_rules_json")?;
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

    pub fn update(&self, req: UpdateWorkspaceRequest) -> Result<Workspace, HostError> {
        let _command_id = require_text(&req.command_id, "A command ID is required")?;
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?.to_owned();
        let name = require_text(&req.name, "Workspace name is required")?.to_owned();
        let profile_id = require_text(&req.profile_id, "A profile is required")?.to_owned();
        let routing_rules_json = if req.routing_rules_json.trim().is_empty() {
            "{}".to_owned()
        } else {
            let parsed: serde_json::Value =
                serde_json::from_str(&req.routing_rules_json).map_err(|err| {
                    HostError::InvalidArgument(format!(
                        "routing_rules_json must be valid JSON: {err}"
                    ))
                })?;
            if !parsed.is_object() {
                return Err(HostError::InvalidArgument(
                    "routing_rules_json must be a JSON object".to_owned(),
                ));
            }
            req.routing_rules_json.trim().to_owned()
        };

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
                            "UPDATE work_requests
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
                            "UPDATE conversations
                             SET provider_instance_id = ?1, updated_at_ms = ?2
                             WHERE conversation_id = ?3",
                            params![mapped_pi_id, now, conv_id],
                        )?;
                    }
                }
            }
            tx.execute(
                "UPDATE workspace_meta
                 SET name = ?1, profile_id = ?2, routing_rules_json = ?3, updated_at_ms = ?4",
                params![name, profile_id, routing_rules_json, now],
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
                let mut evts = resolve_for_workspace_in_tx(tx, workspace_id)?;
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

        let git_identity = self.workspace_git_identity(&ws_db)?;
        let staging = tempfile::Builder::new()
            .prefix(".add-repo-")
            .tempdir_in(&repos_root)
            .context("create repo clone staging directory")?;
        let staged_dest = staging.path().join(&repo_name);
        let default_branch = clone_repository(url, &repo_name, &staged_dest, &git_identity)?;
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

        if let Err(error) = insert_res {
            let _ = fs::remove_dir_all(destination);
            return Err(error);
        }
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

        self.with_repo_locks(workspace_id, &[workspace_repo_id.to_owned()], || {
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
            let _term_repo_fence = self.terminals.lock_repo_removal_fence();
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
            let pr_checkouts_repo_dir = ws_db.workspace_dir().join("pr-checkouts").join(&repo_name);
            if fs::symlink_metadata(&pr_checkouts_repo_dir).is_ok() {
                let _ = fs::remove_dir_all(&pr_checkouts_repo_dir);
            }

            ws_db.with_tx_post_commit(
                |tx| {
                    if lookup_receipt(tx, command_id, "remove_workspace_repo", &payload_hash)?
                        .is_some()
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

            Ok(())
        })?;

        self.get(workspace_id)
    }

    pub fn refresh_repo_index(&self, req: RefreshRepoIndexRequest) -> Result<Workspace, HostError> {
        self.refresh_repo_index_with_meta(req).map(|(ws, _)| ws)
    }

    pub fn refresh_repo_index_with_meta(
        &self,
        req: RefreshRepoIndexRequest,
    ) -> Result<(Workspace, bool), HostError> {
        self.with_command_lock(&req.workspace_id, &req.command_id, || {
            self.refresh_repo_index_locked(&req)
        })
    }

    fn refresh_repo_index_locked(
        &self,
        req: &RefreshRepoIndexRequest,
    ) -> Result<(Workspace, bool), HostError> {
        let command_id = require_text(&req.command_id, "A command ID is required")?;
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let ws_db = self.registry.open(workspace_id)?;

        let payload_hash = hash_payload(&json!({ "workspace_id": workspace_id }));
        if ws_db
            .with_conn(|conn| {
                lookup_receipt(conn, command_id, "refresh_repo_index", &payload_hash)
            })?
            .is_some()
        {
            return Ok((self.get(workspace_id)?, true));
        }

        let identity = self.workspace_git_identity(&ws_db)?;
        let candidate_repo_ids: Vec<String> = ws_db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT workspace_repo_id
                 FROM workspace_repos
                 WHERE removed_at_ms IS NULL
                 ORDER BY workspace_repo_id ASC",
            )?;
            let rows = stmt
                .query_map([], |row| row.get(0))?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })?;

        let deduplicated = self.with_repo_locks(
            workspace_id,
            &candidate_repo_ids,
            || -> Result<bool, HostError> {
                let locked_set: HashSet<&str> =
                    candidate_repo_ids.iter().map(String::as_str).collect();
                // Re-read active repos under the held locks so any repo removed before we
                // acquired its lock is excluded, and keep locks held through DB commit so
                // `RemoveWorkspaceRepo` cannot interleave and leave an obsolete fresh index.
                let active_repos: Vec<(String, String, String)> = ws_db.with_conn(|conn| {
                    let mut stmt = conn.prepare(
                        "SELECT workspace_repo_id, repo_name, discovery_rel_path
                         FROM workspace_repos
                         WHERE removed_at_ms IS NULL
                         ORDER BY repo_name ASC",
                    )?;
                    let rows: Vec<(String, String, String)> = stmt
                        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(rows
                        .into_iter()
                        .filter(|(id, _, _)| locked_set.contains(id.as_str()))
                        .collect())
                })?;

                let mut entries = Vec::with_capacity(active_repos.len());
                for (repo_id, repo_name, rel_path) in &active_repos {
                    let repo_path = ws_db.workspace_dir().join(rel_path);
                    validate_directory_prefix(ws_db.workspace_dir(), &repo_path)?;
                    fetch_discovery_repo(&repo_path, identity.ssh_command())?;
                    let entry = inspect_repo_index_entry(repo_name, &repo_path)?;
                    entries.push((repo_id.clone(), entry));
                }

                let rendered_md = render_repo_index_markdown(&entries);
                let (dedup, _) = ws_db.with_tx_post_commit(
                    |tx| {
                        if lookup_receipt(tx, command_id, "refresh_repo_index", &payload_hash)?
                            .is_some()
                        {
                            return Ok((true, None));
                        }
                        let now = now_ms();
                        tx.execute(
                            "UPDATE workspace_meta
                             SET repo_index_md = ?1, repo_index_updated_at_ms = ?2, updated_at_ms = ?2",
                            params![rendered_md, now],
                        )?;
                        for (repo_id, entry) in &entries {
                            tx.execute(
                                "UPDATE workspace_repos
                                 SET indexed_commit_sha = ?1
                                 WHERE workspace_repo_id = ?2",
                                params![entry.head_sha, repo_id],
                            )?;
                        }
                        // Clear indexed SHAs on soft-removed repos so `is_repo_index_stale` reflects
                        // membership removals accurately until the index is refreshed.
                        tx.execute(
                            "UPDATE workspace_repos
                             SET indexed_commit_sha = NULL
                             WHERE removed_at_ms IS NOT NULL AND indexed_commit_sha IS NOT NULL",
                            [],
                        )?;
                        let evt = append_stream_event(
                            tx,
                            &format!("workspace:{workspace_id}"),
                            "repo_index_refreshed",
                            &json!({
                                "workspace_id": workspace_id,
                                "repo_count": entries.len(),
                                "updated_at_ms": now,
                            }),
                        )?;
                        insert_receipt(
                            tx,
                            command_id,
                            "refresh_repo_index",
                            &payload_hash,
                            &json!({ "updated_at_ms": now }).to_string(),
                        )?;
                        Ok((false, Some(evt)))
                    },
                    |(_, evt)| {
                        if let Some(evt) = evt {
                            self.events.publish_workspace(workspace_id, evt.clone());
                        }
                        Ok(())
                    },
                )?;
                Ok(dedup)
            },
        )?;

        Ok((self.get(workspace_id)?, deduplicated))
    }

    pub fn resolve_active_repo(
        &self,
        workspace_id: &str,
        repo_selector: &str,
    ) -> Result<WorkspaceRepoSelectorMatch, HostError> {
        let workspace_id = require_text(workspace_id, "workspace_id is required")?;
        let selector = require_text(repo_selector, "repo is required")?;
        let ws_db = self.registry.open(workspace_id)?;
        ws_db.with_conn(|conn| {
            let found: Option<WorkspaceRepoSelectorMatch> = conn
                .query_row(
                    "SELECT workspace_repo_id, repo_name, discovery_rel_path, default_branch
                     FROM workspace_repos
                     WHERE removed_at_ms IS NULL
                       AND (workspace_repo_id = ?1 OR repo_name = ?1 COLLATE NOCASE)
                     LIMIT 1",
                    params![selector],
                    |row| {
                        Ok(WorkspaceRepoSelectorMatch {
                            workspace_repo_id: row.get(0)?,
                            repo_name: row.get(1)?,
                            discovery_rel_path: row.get(2)?,
                            default_branch: row.get(3)?,
                        })
                    },
                )
                .optional()?;
            found.ok_or_else(|| {
                HostError::NotFound(format!(
                    "active workspace repository '{selector}' was not found in workspace '{workspace_id}'"
                ))
            })
        })
    }

    pub fn query_repo_index(&self, workspace_id: &str) -> Result<RepoIndexQueryResult, HostError> {
        let workspace_id = require_text(workspace_id, "workspace_id is required")?;
        let ws_db = self.registry.open(workspace_id)?;
        let candidate_repo_ids: Vec<String> = ws_db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT workspace_repo_id
                 FROM workspace_repos
                 WHERE removed_at_ms IS NULL
                 ORDER BY workspace_repo_id ASC",
            )?;
            let rows = stmt
                .query_map([], |row| row.get(0))?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })?;

        self.with_repo_locks(workspace_id, &candidate_repo_ids, || {
            let (repo_index_md, updated_at, has_stale_removed, active_repos) =
                ws_db.with_conn(|conn| {
                    let (index_md, updated): (String, Option<i64>) = conn.query_row(
                        "SELECT repo_index_md, repo_index_updated_at_ms FROM workspace_meta LIMIT 1",
                        [],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )?;
                    let stale_removed: bool = conn.query_row(
                        "SELECT EXISTS(
                             SELECT 1 FROM workspace_repos
                             WHERE removed_at_ms IS NOT NULL AND indexed_commit_sha IS NOT NULL
                         )",
                        [],
                        |row| row.get::<_, i64>(0),
                    )? != 0;
                    let mut stmt = conn.prepare(
                        "SELECT workspace_repo_id, repo_name, default_branch,
                                COALESCE(indexed_commit_sha, ''), discovery_rel_path
                         FROM workspace_repos
                         WHERE removed_at_ms IS NULL
                         ORDER BY repo_name ASC",
                    )?;
                    let rows: Vec<(String, String, String, String, String)> = stmt
                        .query_map([], |row| {
                            Ok((
                                row.get(0)?,
                                row.get(1)?,
                                row.get(2)?,
                                row.get(3)?,
                                row.get(4)?,
                            ))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok((index_md, updated, stale_removed, rows))
                })?;

            let mut stale = updated_at.is_none() || has_stale_removed;
            let mut repos = Vec::with_capacity(active_repos.len());
            for (workspace_repo_id, repo_name, default_branch, indexed_commit_sha, rel_path) in
                active_repos
            {
                let discovery_path = ws_db.workspace_dir().join(&rel_path);
                validate_directory_prefix(ws_db.workspace_dir(), &discovery_path)?;
                let head = inspect_repo_head(&discovery_path)?;
                if indexed_commit_sha.is_empty() || indexed_commit_sha != head.head_oid {
                    stale = true;
                }
                repos.push(RepoIndexRepoSummary {
                    workspace_repo_id,
                    repo_name,
                    default_branch,
                    indexed_commit_sha,
                    live_ref_name: head.ref_name,
                    live_oid: head.head_oid,
                });
            }

            Ok(RepoIndexQueryResult {
                workspace_id: workspace_id.to_owned(),
                repo_index_md,
                repo_index_updated_at_ms: updated_at.unwrap_or(0),
                stale,
                repos,
            })
        })
    }

    pub fn is_repo_index_stale(&self, workspace_id: &str) -> Result<bool, HostError> {
        let ws_db = self.registry.open(workspace_id)?;
        let (updated_at, has_stale_removed, repos): (
            Option<i64>,
            bool,
            Vec<(String, String, Option<String>)>,
        ) = ws_db.with_conn(|conn| {
            let updated: Option<i64> = conn.query_row(
                "SELECT repo_index_updated_at_ms FROM workspace_meta LIMIT 1",
                [],
                |row| row.get(0),
            )?;
            let stale_removed: bool = conn.query_row(
                "SELECT EXISTS(
                     SELECT 1 FROM workspace_repos
                     WHERE removed_at_ms IS NOT NULL AND indexed_commit_sha IS NOT NULL
                 )",
                [],
                |row| row.get::<_, i64>(0),
            )? != 0;
            let mut stmt = conn.prepare(
                "SELECT workspace_repo_id, discovery_rel_path, indexed_commit_sha
                 FROM workspace_repos
                 WHERE removed_at_ms IS NULL",
            )?;
            let rows = stmt
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            Ok((updated, stale_removed, rows))
        })?;
        if updated_at.is_none() || has_stale_removed {
            return Ok(true);
        }
        for (_, rel_path, indexed_sha) in repos {
            let Some(indexed) = indexed_sha.filter(|s| !s.is_empty()) else {
                return Ok(true);
            };
            let head = repo_head_oid(&ws_db.workspace_dir().join(&rel_path))?;
            if head != indexed {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn checkout_session_repos(
        &self,
        req: CheckoutSessionReposRequest,
    ) -> Result<Session, HostError> {
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let session_id = require_text(&req.session_id, "session_id is required")?;
        let command_id = require_text(&req.command_id, "command_id is required")?;
        let payload_hash = hash_payload(&json!({
            "session_id": session_id,
            "repos": req.repos.iter().map(|r| (&r.workspace_repo_id, &r.base_ref, &r.branch_name)).collect::<Vec<_>>(),
        }));
        let ws_db = self.registry.open(workspace_id)?;
        self.with_command_lock(workspace_id, command_id, || {
            if ws_db
                .with_conn(|conn| {
                    lookup_receipt(conn, command_id, "checkout_session_repos", &payload_hash)
                })?
                .is_none()
            {
                self.materialize_session_repos(workspace_id, session_id, &req.repos)?;
                ws_db.with_tx(|tx| {
                    insert_receipt(
                        tx,
                        command_id,
                        "checkout_session_repos",
                        &payload_hash,
                        "{}",
                    )
                })?;
            }
            Ok::<_, HostError>(())
        })?;
        self.get_session(&GetSessionRequest {
            workspace_id: workspace_id.to_owned(),
            session_id: session_id.to_owned(),
        })
    }

    pub fn retry_session_checkouts(&self, req: &GetSessionRequest) -> Result<Session, HostError> {
        let ws_db = self.registry.open(&req.workspace_id)?;
        let selections = ws_db
            .list_session_repos(&req.session_id)?
            .into_iter()
            .filter(|repo| repo.checkout_phase != "ready")
            .map(|repo| CheckoutRepoSpec {
                workspace_repo_id: repo.workspace_repo_id,
                base_ref: repo.base_ref,
                branch_name: repo.branch_name,
            })
            .collect::<Vec<_>>();
        if !selections.is_empty() {
            self.materialize_session_repos(&req.workspace_id, &req.session_id, &selections)?;
        }
        self.get_session(req)
    }

    pub(crate) fn materialize_delegation_targets(
        &self,
        workspace_id: &str,
        session_id: &str,
        targets: &[String],
    ) -> Result<(), HostError> {
        let existing = self
            .registry
            .open(workspace_id)?
            .list_session_repos(session_id)?;
        let mut seen = HashSet::new();
        let mut requested = Vec::new();
        for target in targets
            .iter()
            .map(|target| target.trim())
            .filter(|target| !target.is_empty())
        {
            if existing.iter().any(|repo| {
                repo.checkout_phase == "ready"
                    && (repo.repo_name == target || repo.workspace_repo_id == target)
            }) {
                continue;
            }
            let repo = self.resolve_active_repo(workspace_id, target)?;
            if seen.insert(repo.workspace_repo_id.clone()) {
                requested.push(CheckoutRepoSpec {
                    workspace_repo_id: repo.workspace_repo_id,
                    ..Default::default()
                });
            }
        }
        if !requested.is_empty() {
            self.materialize_session_repos(workspace_id, session_id, &requested)?;
        }
        Ok(())
    }

    pub(crate) fn materialize_session_repos(
        &self,
        workspace_id: &str,
        session_id: &str,
        requested: &[CheckoutRepoSpec],
    ) -> Result<(), HostError> {
        if requested.is_empty() {
            return Err(invalid("at least one repository is required"));
        }
        let ws_db = self.registry.open(workspace_id)?;
        let identity = self.workspace_git_identity(&ws_db)?;
        let selections = requested
            .iter()
            .map(|req| {
                let repo = self.resolve_active_repo(workspace_id, &req.workspace_repo_id)?;
                if let Some(branch) = non_empty(&req.branch_name) {
                    let is_valid = !branch.starts_with('-')
                        && Command::new("git")
                            .args(["check-ref-format", "--branch", branch])
                            .output()?
                            .status
                            .success()
                        && !branch.starts_with("@{");
                    if !is_valid {
                        return Err(invalid(format!("invalid branch name '{branch}'")));
                    }
                }
                Ok(RepoSelection {
                    workspace_repo_id: repo.workspace_repo_id,
                    repo_name: repo.repo_name,
                    discovery_path: ws_db.workspace_dir().join(repo.discovery_rel_path),
                    default_branch: repo.default_branch,
                    requested_base_ref: non_empty(&req.base_ref).map(str::to_owned),
                    requested_branch: non_empty(&req.branch_name).map(str::to_owned),
                })
            })
            .collect::<Result<Vec<_>, HostError>>()?;
        let ids = selections
            .iter()
            .map(|repo| repo.workspace_repo_id.clone())
            .collect::<Vec<_>>();
        if ids.iter().collect::<HashSet<_>>().len() != ids.len() {
            return Err(invalid(
                "each repository may only be checked out once per request",
            ));
        }
        self.checkout_io_locks.with_session_layout_lock(workspace_id, session_id, || {
            self.checkout_io_locks.with_repo_io_locks(workspace_id, session_id, &ids, || {
                let (phase, rel_path): (String, String) = ws_db.with_conn(|conn| {
                    conn.query_row("SELECT cleanup_phase, session_rel_path FROM sessions WHERE session_id = ?1",
                        [session_id], |row| Ok((row.get(0)?, row.get(1)?)))
                        .optional()?.ok_or_else(|| HostError::NotFound(format!("session '{session_id}' was not found")))
                })?;
                if phase != "active" {
                    return Err(HostError::FailedPrecondition(format!("session '{session_id}' is {phase}")));
                }
                let existing = ws_db.list_session_repos(session_id)?;
                let mut pending = Vec::new();
                for selection in selections {
                    if let Some(repo) = existing.iter().find(|repo| repo.repo_name.eq_ignore_ascii_case(&selection.repo_name)) {
                        if repo.workspace_repo_id != selection.workspace_repo_id {
                            return Err(HostError::FailedPrecondition(format!("a checkout named '{}' already belongs to this session", repo.repo_name)));
                        }
                        if repo.checkout_phase == "ready" {
                            let branch_matches = selection.requested_branch.as_ref().is_none_or(|branch| *branch == repo.branch_name);
                            let base_matches = selection.requested_base_ref.as_ref().is_none_or(|base| {
                                *base == repo.base_ref || *base == repo.base_oid
                                    || resolve_explicit_base_ref(&selection.discovery_path, base)
                                        .is_ok_and(|(base_ref, oid)| base_ref == repo.base_ref || oid == repo.base_oid)
                            });
                            if !branch_matches || !base_matches {
                                return Err(HostError::FailedPrecondition(format!("repository '{}' is already checked out on '{}' from '{}'", repo.repo_name, repo.branch_name, repo.base_ref)));
                            }
                            continue;
                        }
                    }
                    pending.push(selection);
                }
                if pending.is_empty() {
                    return Ok(());
                }
                let checkout = CheckoutManager::new(&ws_db).with_git_identity(identity);
                let outcome = checkout.prepare_session_checkouts(
                    session_id, &ws_db.workspace_dir().join(rel_path), &pending,
                    strategy_by_id(DEFAULT_CHECKOUT_STRATEGY_ID).as_ref(), None,
                )?;
                ws_db.with_tx_post_commit(
                    |tx| append_stream_event(tx, &format!("workspace:{workspace_id}"), "session_checkout_changed",
                        &json!({ "session_id": session_id, "materialized_repos": outcome.materialized_repos, "failed_repos": outcome.failed_repos })),
                    |event| { self.events.publish_workspace(workspace_id, event.clone()); Ok(()) },
                )?;
                if !outcome.ready {
                    return Err(HostError::FailedPrecondition(format!("checkout failed for {}", outcome.failed_repos.join(", "))));
                }
                Ok(())
            })
        })
    }

    pub fn get_session(&self, req: &GetSessionRequest) -> Result<Session, HostError> {
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let session_id = require_text(&req.session_id, "session_id is required")?;
        let ws_db = self.registry.open(workspace_id)?;
        let mut session = ws_db.with_conn(|conn| load_session(conn, workspace_id, session_id))?;
        let cleanup_phase = session
            .summary
            .as_ref()
            .map(|s| s.cleanup_phase.as_str())
            .unwrap_or("active");
        if matches!(cleanup_phase, "active" | "confirming") {
            let mut branch_updates: Vec<(String, String)> = Vec::new();
            for repo in &mut session.repos {
                if repo.checkout_phase != "ready" {
                    continue;
                }
                let repo_id = repo.workspace_repo_id.clone();
                let repo_path = ws_db.workspace_dir().join(&repo.canonical_rel_path);
                let base_ref = repo.base_ref.clone();
                let fallback_base_oid = repo.base_oid.clone();
                if let Some((branch_state, local_branches, stat_result)) =
                    self.checkout_io_locks.with_repo_io_locks(
                        workspace_id,
                        session_id,
                        std::slice::from_ref(&repo_id),
                        || {
                            if !fs::symlink_metadata(&repo_path).is_ok_and(|m| m.is_dir()) {
                                return None;
                            }
                            let branch_state = inspect_repo_current_branch(&repo_path).ok();
                            let local_branches = list_local_branches(&repo_path);
                            let stat_result = if !fallback_base_oid.is_empty()
                                || !base_ref.trim().is_empty()
                            {
                                let effective_base_oid = resolve_effective_base_oid(
                                    &repo_path,
                                    &base_ref,
                                    &fallback_base_oid,
                                );
                                if effective_base_oid.is_empty() {
                                    None
                                } else {
                                    compute_repo_stat_against_base(&repo_path, &effective_base_oid)
                                        .ok()
                                        .map(|stat| (effective_base_oid, stat))
                                }
                            } else {
                                None
                            };
                            Some((branch_state, local_branches, stat_result))
                        },
                    )
                {
                    match branch_state {
                        Some(RepoBranchState::Branch(live)) => {
                            if live != repo.branch_name {
                                repo.branch_name = live.clone();
                                branch_updates.push((repo_id, live));
                            }
                        }
                        Some(RepoBranchState::Detached) => {
                            if !repo.branch_name.is_empty() {
                                repo.branch_name.clear();
                                branch_updates.push((repo_id, String::new()));
                            }
                        }
                        None => {}
                    }
                    repo.local_branches = local_branches;
                    if let Some((effective_base_oid, stat)) = stat_result {
                        repo.base_oid = effective_base_oid.clone();
                        repo.lines_added = stat.lines_added;
                        repo.lines_deleted = stat.lines_deleted;
                        repo.modified =
                            stat.has_diff || stat.dirty || stat.head_oid != effective_base_oid;
                    }
                }
            }
            if !branch_updates.is_empty() {
                let now = now_ms();
                let _ = ws_db.with_conn(|conn| {
                    for (repo_id, live_branch) in &branch_updates {
                        conn.execute(
                            "UPDATE session_repos SET branch_name = ?1, updated_at_ms = ?2
                             WHERE session_id = ?3 AND workspace_repo_id = ?4",
                            params![live_branch, now, session_id, repo_id],
                        )?;
                    }
                    Ok::<_, HostError>(())
                });
            }
        }
        Ok(session)
    }

    pub fn update_session_repo_base(
        &self,
        req: &UpdateSessionRepoBaseRequest,
    ) -> Result<Session, HostError> {
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let session_id = require_text(&req.session_id, "session_id is required")?;
        let repo_id = require_text(&req.workspace_repo_id, "workspace_repo_id is required")?;
        let requested_base_ref = require_text(&req.base_ref, "base_ref is required")?;
        let ws_db = self.registry.open(workspace_id)?;
        let lock_repo_ids = [repo_id.to_owned()];

        let envelope = self.checkout_io_locks.with_repo_io_locks(
            workspace_id,
            session_id,
            &lock_repo_ids,
            || -> Result<EventEnvelope, HostError> {
                let (cleanup_phase, canonical_rel, checkout_phase, discovery_rel) =
                    ws_db.with_conn(|conn| {
                        let phase: Option<String> = conn
                            .query_row(
                                "SELECT cleanup_phase FROM sessions WHERE session_id = ?1",
                                params![session_id],
                                |row| row.get(0),
                            )
                            .optional()?;
                        let Some(phase) = phase else {
                            return Err(HostError::NotFound(format!(
                                "session '{session_id}' was not found"
                            )));
                        };
                        let repo_row: Option<(String, String, String)> = conn
                            .query_row(
                                "SELECT tr.canonical_rel_path, tr.checkout_phase, wr.discovery_rel_path
                                 FROM session_repos tr
                                 JOIN workspace_repos wr ON wr.workspace_repo_id = tr.workspace_repo_id
                                 WHERE tr.session_id = ?1 AND tr.workspace_repo_id = ?2",
                                params![session_id, repo_id],
                                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                            )
                            .optional()?;
                        let Some((canonical_rel, checkout_phase, discovery_rel)) = repo_row else {
                            return Err(HostError::NotFound(format!(
                                "repository '{repo_id}' was not found in session '{session_id}'"
                            )));
                        };
                        Ok((phase, canonical_rel, checkout_phase, discovery_rel))
                    })?;

                if cleanup_phase != "active" {
                    return Err(HostError::FailedPrecondition(format!(
                        "cannot update base branch while session '{session_id}' cleanup_phase is '{cleanup_phase}'"
                    )));
                }
                if checkout_phase != "ready" {
                    return Err(HostError::FailedPrecondition(format!(
                        "repository '{repo_id}' checkout is not ready"
                    )));
                }

                let repo_path = ws_db.workspace_dir().join(&canonical_rel);
                let discovery_path = ws_db.workspace_dir().join(&discovery_rel);
                if !fs::symlink_metadata(&repo_path).is_ok_and(|m| m.is_dir()) {
                    return Err(HostError::FailedPrecondition(format!(
                        "repository checkout directory does not exist: {}",
                        repo_path.display()
                    )));
                }

                let resolved = match resolve_base_branch_ref(&repo_path, requested_base_ref) {
                    Ok(found) => found,
                    Err(local_err) => {
                        if fs::symlink_metadata(&discovery_path).is_ok_and(|m| m.is_dir())
                            && let Ok(discovery_resolved) =
                                resolve_base_branch_ref(&discovery_path, requested_base_ref)
                        {
                            fetch_branch_ref_from_local_repo(
                                &repo_path,
                                &discovery_path,
                                &discovery_resolved.full_ref,
                            )?;
                            resolve_base_branch_ref(&repo_path, &discovery_resolved.full_ref)?
                        } else {
                            return Err(local_err);
                        }
                    }
                };

                if let Ok(RepoBranchState::Branch(current_branch)) =
                    inspect_repo_current_branch(&repo_path)
                    && resolved.full_ref == format!("refs/heads/{current_branch}")
                {
                    return Err(HostError::InvalidArgument(format!(
                        "base_ref cannot be the currently checked-out branch '{current_branch}'"
                    )));
                }

                let effective_oid =
                    resolve_effective_base_oid(&repo_path, &resolved.base_ref, &resolved.oid);
                if !repo_has_commit_object(&repo_path, &effective_oid) {
                    return Err(HostError::FailedPrecondition(format!(
                        "resolved base commit '{effective_oid}' for '{}' does not exist in session checkout",
                        resolved.base_ref
                    )));
                }

                let now = now_ms();
                ws_db.with_tx(|tx| {
                    let tx_phase: Option<String> = tx
                        .query_row(
                            "SELECT cleanup_phase FROM sessions WHERE session_id = ?1",
                            params![session_id],
                            |row| row.get(0),
                        )
                        .optional()?;
                    if tx_phase.as_deref() != Some("active") {
                        return Err(HostError::FailedPrecondition(format!(
                            "cannot update base branch while session '{session_id}' cleanup_phase is '{}'",
                            tx_phase.as_deref().unwrap_or("missing")
                        )));
                    }
                    let tx_checkout_phase: Option<String> = tx
                        .query_row(
                            "SELECT checkout_phase FROM session_repos
                             WHERE session_id = ?1 AND workspace_repo_id = ?2",
                            params![session_id, repo_id],
                            |row| row.get(0),
                        )
                        .optional()?;
                    if tx_checkout_phase.as_deref() != Some("ready") {
                        return Err(HostError::FailedPrecondition(format!(
                            "repository '{repo_id}' checkout is not ready"
                        )));
                    }
                    tx.execute(
                        "UPDATE session_repos
                         SET base_ref = ?1, base_oid = ?2, updated_at_ms = ?3
                         WHERE session_id = ?4 AND workspace_repo_id = ?5",
                        params![resolved.base_ref, effective_oid, now, session_id, repo_id],
                    )?;
                    let env = append_stream_event(
                        tx,
                        &format!("workspace:{workspace_id}"),
                        "session_updated",
                        &json!({
                            "session_id": session_id,
                            "workspace_repo_id": repo_id,
                            "base_ref": resolved.base_ref,
                            "base_oid": effective_oid,
                        }),
                    )?;
                    Ok(env)
                })
            },
        )?;

        self.events.publish_workspace(workspace_id, envelope);
        self.get_session(&GetSessionRequest {
            workspace_id: workspace_id.to_owned(),
            session_id: session_id.to_owned(),
        })
    }

    pub fn get_session_diff(
        &self,
        req: &GetSessionDiffRequest,
    ) -> Result<GetSessionDiffResponse, HostError> {
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let session_id = require_text(&req.session_id, "session_id is required")?;
        let requested_mode = SessionDiffMode::try_from(req.mode).map_err(|_| {
            HostError::InvalidArgument(format!("invalid SessionDiffMode value {}", req.mode))
        })?;
        let effective_mode = match requested_mode {
            SessionDiffMode::Unspecified => SessionDiffMode::AgainstBase,
            other => other,
        };
        let repo_filter = non_empty(req.workspace_repo_id.trim());

        let ws_db = self.registry.open(workspace_id)?;
        let (cleanup_phase, session_repos) = ws_db.with_conn(|conn| {
            let phase: Option<String> = conn
                .query_row(
                    "SELECT cleanup_phase FROM sessions WHERE session_id = ?1",
                    params![session_id],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(phase) = phase else {
                return Err(HostError::NotFound(format!(
                    "session '{session_id}' was not found"
                )));
            };
            let mut stmt = conn.prepare(
                "SELECT tr.workspace_repo_id, wr.repo_name, tr.canonical_rel_path,
                        tr.base_ref, tr.base_oid, tr.branch_name, tr.checkout_phase
                 FROM session_repos tr
                 JOIN workspace_repos wr ON wr.workspace_repo_id = tr.workspace_repo_id
                 WHERE tr.session_id = ?1
                 ORDER BY wr.repo_name ASC",
            )?;
            let repos: Vec<(String, String, String, String, String, String, String)> = stmt
                .query_map(params![session_id], |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok((phase, repos))
        })?;

        if !matches!(cleanup_phase.as_str(), "active" | "confirming") {
            return Err(HostError::FailedPrecondition(format!(
                "session '{session_id}' checkouts are unavailable while cleanup_phase is '{cleanup_phase}'"
            )));
        }

        if let Some(filter_id) = repo_filter {
            if !session_repos.iter().any(|(id, ..)| id == filter_id) {
                return Err(HostError::NotFound(format!(
                    "repository '{filter_id}' was not found in session '{session_id}'"
                )));
            }
        }

        let mut diffs = Vec::new();
        match effective_mode {
            SessionDiffMode::AgainstBase => {
                for (
                    repo_id,
                    repo_name,
                    canonical_rel,
                    base_ref,
                    base_oid,
                    stored_branch,
                    checkout_phase,
                ) in &session_repos
                {
                    if repo_filter.is_some_and(|f| f != repo_id) {
                        continue;
                    }
                    if checkout_phase != "ready" || base_oid.is_empty() {
                        continue;
                    }
                    let repo_path = ws_db.workspace_dir().join(canonical_rel);
                    let computed = self.checkout_io_locks.with_repo_io_locks(
                        workspace_id,
                        session_id,
                        std::slice::from_ref(repo_id),
                        || -> Result<Option<RepoDiff>, HostError> {
                            if !fs::symlink_metadata(&repo_path).is_ok_and(|m| m.is_dir()) {
                                return Ok(None);
                            }
                            let effective_base_oid =
                                resolve_effective_base_oid(&repo_path, base_ref, base_oid);
                            let live_branch = match inspect_repo_current_branch(&repo_path) {
                                Ok(RepoBranchState::Branch(branch)) => branch,
                                Ok(RepoBranchState::Detached) => String::new(),
                                Err(_) => stored_branch.clone(),
                            };
                            let diff =
                                compute_repo_diff_against_base(&repo_path, &effective_base_oid)?;
                            if diff.unified_patch.is_empty()
                                && !diff.dirty
                                && diff.head_oid == diff.base_oid
                            {
                                return Ok(None);
                            }
                            Ok(Some(RepoDiff {
                                workspace_repo_id: repo_id.clone(),
                                repo_name: repo_name.clone(),
                                base_oid: diff.base_oid,
                                head_oid: diff.head_oid,
                                unified_patch: diff.unified_patch,
                                lines_added: diff.lines_added,
                                lines_deleted: diff.lines_deleted,
                                dirty: diff.dirty,
                                base_ref: base_ref.clone(),
                                branch_name: live_branch,
                            }))
                        },
                    )?;
                    if let Some(item) = computed {
                        diffs.push(item);
                    }
                }
            }
            SessionDiffMode::Uncommitted => {
                for (
                    repo_id,
                    repo_name,
                    canonical_rel,
                    base_ref,
                    _,
                    stored_branch,
                    checkout_phase,
                ) in &session_repos
                {
                    if repo_filter.is_some_and(|f| f != repo_id) {
                        continue;
                    }
                    if checkout_phase != "ready" {
                        continue;
                    }
                    let repo_path = ws_db.workspace_dir().join(canonical_rel);
                    let computed = self.checkout_io_locks.with_repo_io_locks(
                        workspace_id,
                        session_id,
                        std::slice::from_ref(repo_id),
                        || -> Result<Option<RepoDiff>, HostError> {
                            if !fs::symlink_metadata(&repo_path).is_ok_and(|m| m.is_dir()) {
                                return Ok(None);
                            }
                            let live_branch = match inspect_repo_current_branch(&repo_path) {
                                Ok(RepoBranchState::Branch(branch)) => branch,
                                Ok(RepoBranchState::Detached) => String::new(),
                                Err(_) => stored_branch.clone(),
                            };
                            let diff = compute_repo_diff_uncommitted(&repo_path)?;
                            if diff.unified_patch.is_empty() && !diff.dirty {
                                return Ok(None);
                            }
                            Ok(Some(RepoDiff {
                                workspace_repo_id: repo_id.clone(),
                                repo_name: repo_name.clone(),
                                base_oid: diff.base_oid,
                                head_oid: diff.head_oid,
                                unified_patch: diff.unified_patch,
                                lines_added: diff.lines_added,
                                lines_deleted: diff.lines_deleted,
                                dirty: diff.dirty,
                                base_ref: base_ref.clone(),
                                branch_name: live_branch,
                            }))
                        },
                    )?;
                    if let Some(item) = computed {
                        diffs.push(item);
                    }
                }
            }
            SessionDiffMode::AttemptCheckpoint => {
                let attempt_id = require_text(
                    &req.attempt_id,
                    "attempt_id is required for attempt_checkpoint diff mode",
                )?;
                let checkpoints = ws_db.with_conn(|conn| {
                    let owner_session: Option<Option<String>> = conn
                        .query_row(
                            "SELECT c.session_id
                             FROM attempts a
                             JOIN work_requests wr ON wr.request_id = a.request_id
                             JOIN conversations c ON c.conversation_id = wr.conversation_id
                             WHERE a.attempt_id = ?1",
                            params![attempt_id],
                            |row| row.get(0),
                        )
                        .optional()?;
                    match owner_session {
                        None => {
                            return Err(HostError::NotFound(format!(
                                "attempt '{attempt_id}' was not found"
                            )));
                        }
                        Some(Some(ref owner)) if owner == session_id => {}
                        Some(_) => {
                            return Err(HostError::InvalidArgument(format!(
                                "attempt '{attempt_id}' does not belong to session '{session_id}'"
                            )));
                        }
                    }

                    let mut stmt = conn.prepare(
                        "SELECT ac.workspace_repo_id, wr.repo_name
                         FROM attempt_checkpoints ac
                         JOIN workspace_repos wr ON wr.workspace_repo_id = ac.workspace_repo_id
                         WHERE ac.attempt_id = ?1
                         ORDER BY wr.repo_name ASC",
                    )?;
                    let rows: Vec<(String, String)> = stmt
                        .query_map(params![attempt_id], |row| Ok((row.get(0)?, row.get(1)?)))?
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(rows)
                })?;

                for (repo_id, repo_name) in checkpoints {
                    if repo_filter.is_some_and(|f| f != repo_id) {
                        continue;
                    }
                    let computed = self.checkout_io_locks.with_repo_io_locks(
                        workspace_id,
                        session_id,
                        std::slice::from_ref(&repo_id),
                        || -> Result<Option<RepoDiff>, HostError> {
                            // Reload checkpoint state INSIDE `checkout_io_lock` so we never use a
                            // stale `after_oid = NULL` after concurrent settlement finalized or
                            // pruned the checkpoint while we waited for the lock.
                            let fresh: Option<(
                                String,
                                String,
                                String,
                                Option<String>,
                                Option<String>,
                            )> = ws_db.with_conn(|conn| {
                                conn.query_row(
                                    "SELECT canonical_rel_path, before_oid, before_head_oid,
                                            after_oid, head_oid
                                     FROM attempt_checkpoints
                                     WHERE attempt_id = ?1 AND workspace_repo_id = ?2",
                                    params![attempt_id, repo_id],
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
                                .optional()
                                .map_err(HostError::from)
                            })?;
                            let Some((
                                canonical_rel,
                                before_oid,
                                before_head_oid,
                                after_oid,
                                committed_head_oid,
                            )) = fresh
                            else {
                                return Ok(None);
                            };
                            let repo_path = ws_db.workspace_dir().join(&canonical_rel);
                            if !fs::symlink_metadata(&repo_path).is_ok_and(|m| m.is_dir()) {
                                return Ok(None);
                            }
                            let diff = if let Some(after_oid) = after_oid.as_deref() {
                                let d = compute_repo_diff_commits(
                                    &repo_path,
                                    &before_oid,
                                    after_oid,
                                    committed_head_oid.as_deref(),
                                )?;
                                if d.unified_patch.is_empty()
                                    && d.base_oid == d.head_oid
                                    && !d.dirty
                                {
                                    return Ok(None);
                                }
                                d
                            } else {
                                // Attempt is still active or uncertain (no finalized `after_oid`):
                                // diff the persisted pre-dispatch `before_oid` baseline against
                                // the current working tree. Skip when both tree and `HEAD` match
                                // the pre-dispatch baseline (even on a dirty-start repo).
                                let d = compute_repo_diff_worktree_against_oid(
                                    &repo_path,
                                    &before_oid,
                                )?;
                                if d.unified_patch.is_empty() && d.head_oid == before_head_oid {
                                    return Ok(None);
                                }
                                d
                            };
                            Ok(Some(RepoDiff {
                                workspace_repo_id: repo_id.clone(),
                                repo_name: repo_name.clone(),
                                base_oid: diff.base_oid,
                                head_oid: diff.head_oid,
                                unified_patch: diff.unified_patch,
                                lines_added: diff.lines_added,
                                lines_deleted: diff.lines_deleted,
                                dirty: diff.dirty,
                                base_ref: String::new(),
                                branch_name: String::new(),
                            }))
                        },
                    )?;
                    if let Some(item) = computed {
                        diffs.push(item);
                    }
                }
            }
            SessionDiffMode::Unspecified => unreachable!("normalized above"),
        }

        Ok(GetSessionDiffResponse {
            session_id: session_id.to_owned(),
            mode: effective_mode as i32,
            repos: diffs,
        })
    }

    pub fn discard_session_changes(
        &self,
        req: &DiscardSessionChangesRequest,
    ) -> Result<DiscardSessionChangesResponse, HostError> {
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let session_id = require_text(&req.session_id, "session_id is required")?;
        let workspace_repo_id =
            require_text(&req.workspace_repo_id, "workspace_repo_id is required")?;
        // Preserve exact filenames (including leading/trailing spaces).
        let file_path = req.file_path.as_str();
        if file_path.is_empty() {
            return Err(HostError::InvalidArgument(
                "file_path is required".to_owned(),
            ));
        }
        let old_path = (!req.old_path.is_empty()).then_some(req.old_path.as_str());
        let hunk_patch = non_empty(&req.hunk_patch);

        let ws_db = self.registry.open(workspace_id)?;
        let ws_dir = self.registry.workspace_dir(workspace_id)?;
        let repo_ids = vec![workspace_repo_id.to_owned()];

        self.checkout_io_locks
            .with_repo_io_locks(workspace_id, session_id, &repo_ids, || {
                let (cleanup_phase, canonical_rel, checkout_phase, write_lock_attempt_id): (
                    String,
                    String,
                    String,
                    Option<String>,
                ) = ws_db.with_conn(|conn| {
                    let phase: Option<String> = conn
                        .query_row(
                            "SELECT cleanup_phase FROM sessions WHERE session_id = ?1",
                            params![session_id],
                            |row| row.get(0),
                        )
                        .optional()?;
                    let Some(phase) = phase else {
                        return Err(HostError::NotFound(format!(
                            "session '{session_id}' was not found"
                        )));
                    };
                    let repo: Option<(String, String, Option<String>)> = conn
                        .query_row(
                            "SELECT canonical_rel_path, checkout_phase, write_lock_attempt_id
                             FROM session_repos
                             WHERE session_id = ?1 AND workspace_repo_id = ?2",
                            params![session_id, workspace_repo_id],
                            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                        )
                        .optional()?;
                    let Some((rel, cphase, lock_id)) = repo else {
                        return Err(HostError::NotFound(format!(
                            "repository '{workspace_repo_id}' was not found in session '{session_id}'"
                        )));
                    };
                    Ok((phase, rel, cphase, lock_id))
                })?;

                if cleanup_phase != "active" {
                    return Err(HostError::FailedPrecondition(format!(
                        "session '{session_id}' is not active (cleanup_phase='{cleanup_phase}')"
                    )));
                }
                if checkout_phase != "ready" {
                    return Err(HostError::FailedPrecondition(format!(
                        "repository '{workspace_repo_id}' checkout is not ready (phase='{checkout_phase}')"
                    )));
                }
                if let Some(attempt_id) = write_lock_attempt_id {
                    return Err(HostError::FailedPrecondition(format!(
                        "repo_locked_by_agent: repository '{workspace_repo_id}' is write-locked by attempt '{attempt_id}'"
                    )));
                }

                let repo_path = ws_dir.join(canonical_rel);
                let result = if let Some(patch) = hunk_patch {
                    discard_hunk_changes(&repo_path, file_path, patch)
                } else {
                    discard_file_changes(&repo_path, file_path, old_path)
                };
                result.map_err(|err| HostError::FailedPrecondition(format!("{err:#}")))
            })?;

        Ok(DiscardSessionChangesResponse { reverted: true })
    }

    pub(crate) fn apply_provider_title(
        &self,
        workspace_id: &str,
        session_id: &str,
        title: &str,
    ) -> Result<(), HostError> {
        let title = title.trim();
        if title.is_empty() {
            return Ok(());
        }
        self.registry.open(workspace_id)?.with_tx_post_commit(
            |tx| update_session_title(tx, workspace_id, session_id, title, false),
            |evt| {
                if let Some(evt) = evt {
                    self.events.publish_workspace(workspace_id, evt.clone());
                }
                Ok(())
            },
        )?;
        Ok(())
    }

    pub fn rename_session(&self, req: RenameSessionRequest) -> Result<Session, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?;
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let session_id = require_text(&req.session_id, "session_id is required")?;
        let title = require_text(&req.title, "Session title is required")?;
        let ws_db = self.registry.open(workspace_id)?;
        let payload_hash = hash_payload(&json!({ "session_id": session_id, "title": title }));
        ws_db.with_tx_post_commit(
            |tx| {
                if lookup_receipt(tx, command_id, "rename_session", &payload_hash)?.is_some() {
                    return Ok(None);
                }
                let evt = update_session_title(tx, workspace_id, session_id, title, true)?;
                insert_receipt(tx, command_id, "rename_session", &payload_hash, "{}")?;
                Ok(evt)
            },
            |evt| {
                if let Some(evt) = evt {
                    self.events.publish_workspace(workspace_id, evt.clone());
                }
                Ok(())
            },
        )?;
        self.get_session(&GetSessionRequest {
            workspace_id: workspace_id.to_owned(),
            session_id: session_id.to_owned(),
        })
    }

    pub fn archive_session(
        &self,
        req: CleanupSessionRequest,
    ) -> Result<CleanupSessionResponse, HostError> {
        self.with_command_lock(&req.workspace_id, &req.command_id, || {
            self.cleanup_session(&req, "archive")
        })
    }

    pub fn delete_session(
        &self,
        req: CleanupSessionRequest,
    ) -> Result<CleanupSessionResponse, HostError> {
        self.with_command_lock(&req.workspace_id, &req.command_id, || {
            self.cleanup_session(&req, "delete")
        })
    }

    pub fn cancel_session_cleanup(&self, req: &GetSessionRequest) -> Result<Session, HostError> {
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let session_id = require_text(&req.session_id, "session_id is required")?;
        let ws_db = self.registry.open(workspace_id)?;

        ws_db.with_tx_post_commit(
            |tx| {
                let row: Option<(String, Option<String>)> = tx
                    .query_row(
                        "SELECT cleanup_phase, cleanup_op FROM sessions WHERE session_id = ?1",
                        params![session_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((cleanup_phase, _cleanup_op)) = row else {
                    return Err(HostError::NotFound(format!(
                        "session '{session_id}' was not found"
                    )));
                };
                match cleanup_phase.as_str() {
                    "active" => Ok(None),
                    "confirming" => {
                        let now = now_ms();
                        tx.execute(
                            "UPDATE sessions
                             SET cleanup_op = NULL, cleanup_phase = 'active',
                                 cleanup_command_id = NULL, cleanup_payload_hash = NULL,
                                 updated_at_ms = ?1
                             WHERE session_id = ?2",
                            params![now, session_id],
                        )?;
                        tx.execute(
                            "DELETE FROM command_receipts
                             WHERE command_kind IN ('archive_session', 'delete_session')
                               AND json_extract(response_json, '$.session_id') = ?1
                               AND json_extract(response_json, '$.cleanup_phase') = 'confirming'",
                            params![session_id],
                        )?;
                        let evt = append_stream_event(
                            tx,
                            &format!("workspace:{workspace_id}"),
                            "session_cleanup_cancelled",
                            &json!({ "session_id": session_id }),
                        )?;
                        Ok(Some(evt))
                    }
                    "deleting_files" | "archived" => Err(HostError::FailedPrecondition(format!(
                        "cannot cancel cleanup for session '{session_id}' in phase '{cleanup_phase}'"
                    ))),
                    other => Err(HostError::FailedPrecondition(format!(
                        "cannot cancel cleanup for session '{session_id}' in phase '{other}'"
                    ))),
                }
            },
            |evt| {
                if let Some(evt) = evt {
                    self.events.publish_workspace(workspace_id, evt.clone());
                }
                Ok(())
            },
        )?;

        self.get_session(req)
    }

    fn cleanup_session(
        &self,
        req: &CleanupSessionRequest,
        op: &'static str,
    ) -> Result<CleanupSessionResponse, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?;
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let session_id = require_text(&req.session_id, "session_id is required")?;
        let command_kind = if op == "archive" {
            "archive_session"
        } else {
            "delete_session"
        };
        let delete_artifacts = req.confirm && req.delete_artifacts;
        let _cleanup = self.registry.admission.write().unwrap();

        let ws_db = self.registry.open(workspace_id)?;
        let payload_hash = hash_payload(&json!({
            "workspace_id": workspace_id,
            "session_id": session_id,
            "op": op,
            "confirm": req.confirm,
            "delete_artifacts": delete_artifacts,
        }));

        if let Some(receipt_json) =
            ws_db.with_conn(|conn| lookup_receipt(conn, command_id, command_kind, &payload_hash))?
        {
            let stored: StoredCleanupReceipt = serde_json::from_str(&receipt_json)?;
            return Ok(stored.into());
        }

        if ws_db.has_active_attempts_for_session(session_id)? {
            return Err(HostError::FailedPrecondition(format!(
                "cannot {op} session '{session_id}' while active attempts are running or uncertain"
            )));
        }

        if !req.confirm {
            // Phase 1: serialize with session terminal admission so no new session terminal can slip
            // across the transition into `confirming`, then inspect dirty/unpushed repos.
            let (already_archived_phase, session_repos_to_inspect) = {
                let _terminal_fence = self.terminals.lock_session_cleanup_fence();
                if self
                    .terminals
                    .has_active_for_session(workspace_id, session_id)
                {
                    return Err(HostError::FailedPrecondition(format!(
                        "cannot {op} session '{session_id}' while session terminals are open"
                    )));
                }
                ws_db
                    .with_tx_post_commit(
                        |tx| {
                            let row: Option<(Option<String>, String)> = tx
                                .query_row(
                                    "SELECT cleanup_op, cleanup_phase FROM sessions WHERE session_id = ?1",
                                    params![session_id],
                                    |row| Ok((row.get(0)?, row.get(1)?)),
                                )
                                .optional()?;
                            let Some((existing_op, cleanup_phase)) = row else {
                                return Err(HostError::NotFound(format!(
                                    "session '{session_id}' was not found"
                                )));
                            };

                            if cleanup_phase == "archived" {
                                // Already archived: files are already deleted, no warnings.
                                return Ok((Some("archived".to_owned()), Vec::new(), None));
                            }
                            if cleanup_phase == "deleting_files" {
                                return Err(HostError::FailedPrecondition(format!(
                                    "session '{session_id}' is already deleting files"
                                )));
                            }
                            if cleanup_phase == "confirming" && existing_op.as_deref() != Some(op)
                            {
                                return Err(HostError::FailedPrecondition(format!(
                                    "session '{session_id}' is already confirming a different cleanup operation"
                                )));
                            }
                            if has_active_attempts_for_session_conn(tx, session_id)? {
                                return Err(HostError::FailedPrecondition(format!(
                                    "cannot {op} session '{session_id}' while active attempts are running or uncertain"
                                )));
                            }

                            let now = now_ms();
                            tx.execute(
                                "UPDATE sessions
                                 SET cleanup_op = ?1, cleanup_phase = 'confirming', updated_at_ms = ?2
                                 WHERE session_id = ?3",
                                params![op, now, session_id],
                            )?;
                            let evt = append_stream_event(
                                tx,
                                &format!("workspace:{workspace_id}"),
                                "session_cleanup_confirming",
                                &json!({ "session_id": session_id, "cleanup_op": op }),
                            )?;

                            let mut stmt = tx.prepare(
                                "SELECT tr.workspace_repo_id, wr.repo_name, tr.canonical_rel_path, tr.base_oid
                                 FROM session_repos tr
                                 JOIN workspace_repos wr ON wr.workspace_repo_id = tr.workspace_repo_id
                                 WHERE tr.session_id = ?1
                                 ORDER BY wr.repo_name ASC",
                            )?;
                            let repos: Vec<(String, String, String, String)> = stmt
                                .query_map(params![session_id], |r| {
                                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                                })?
                                .collect::<Result<Vec<_>, _>>()?;
                            drop(stmt);

                            Ok((None, repos, Some(evt)))
                        },
                        |(_, _, evt)| {
                            if let Some(evt) = evt {
                                self.events.publish_workspace(workspace_id, evt.clone());
                            }
                            Ok(())
                        },
                    )
                    .map(|(phase, repos, _)| (phase, repos))?
            };

            let mut warnings = Vec::new();
            let warning_repo_ids: Vec<String> = session_repos_to_inspect
                .iter()
                .map(|(repo_id, ..)| repo_id.clone())
                .collect();
            self.checkout_io_locks.with_repo_io_locks(
                workspace_id,
                session_id,
                &warning_repo_ids,
                || -> Result<(), HostError> {
                    for (repo_id, repo_name, canonical_rel, base_oid) in &session_repos_to_inspect {
                        let repo_path = ws_db.workspace_dir().join(canonical_rel);
                        let (uncommitted_file_count, local_commits) =
                            inspect_repo_cleanup_warnings(&repo_path, base_oid)?;
                        if uncommitted_file_count > 0 || local_commits > 0 {
                            warnings.push(CleanupDirtyRepoWarning {
                                workspace_repo_id: repo_id.clone(),
                                repo_name: repo_name.clone(),
                                uncommitted_file_count,
                                local_only_commit_count: local_commits,
                            });
                        }
                    }
                    Ok(())
                },
            )?;

            let response = CleanupSessionResponse {
                session_id: session_id.to_owned(),
                cleanup_op: op.to_owned(),
                cleanup_phase: already_archived_phase.unwrap_or_else(|| "confirming".to_owned()),
                deleted: false,
                warnings,
                artifacts: ws_db
                    .with_conn(|conn| cleanup_artifacts(conn, Some(session_id), None))?,
            };
            let stored_json = serde_json::to_string(&StoredCleanupReceipt::from(&response))?;
            ws_db.with_tx(|tx| {
                if lookup_receipt(tx, command_id, command_kind, &payload_hash)?.is_none() {
                    insert_receipt(tx, command_id, command_kind, &payload_hash, &stored_json)?;
                }
                Ok(())
            })?;
            return Ok(response);
        }

        // Phase 2 (`confirm == true`): commit durable `deleting_files` BEFORE removing files,
        // fenced against session terminal admission.
        let already_archived = {
            let _terminal_fence = self.terminals.lock_session_cleanup_fence();
            if self
                .terminals
                .has_active_for_session(workspace_id, session_id)
            {
                return Err(HostError::FailedPrecondition(format!(
                    "cannot {op} session '{session_id}' while session terminals are open"
                )));
            }
            ws_db.with_tx_post_commit(
                |tx| {
                    let row: Option<(Option<String>, String, Option<String>, Option<String>)> = tx
                        .query_row(
                            "SELECT cleanup_op, cleanup_phase, cleanup_command_id, cleanup_payload_hash
                             FROM sessions WHERE session_id = ?1",
                            params![session_id],
                            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                        )
                        .optional()?;
                    let Some((existing_op, cleanup_phase, pending_command, pending_hash)) = row else {
                        return Err(HostError::NotFound(format!(
                            "session '{session_id}' was not found"
                        )));
                    };

                    if op == "archive" && cleanup_phase == "archived" {
                        let resp = CleanupSessionResponse {
                            session_id: session_id.to_owned(),
                            cleanup_op: "archive".to_owned(),
                            cleanup_phase: "archived".to_owned(),
                            deleted: false,
                            warnings: Vec::new(),
                            artifacts: Vec::new(),
                        };
                        let stored_json =
                            serde_json::to_string(&StoredCleanupReceipt::from(&resp))?;
                        if lookup_receipt(tx, command_id, command_kind, &payload_hash)?.is_none() {
                            insert_receipt(
                                tx,
                                command_id,
                                command_kind,
                                &payload_hash,
                                &stored_json,
                            )?;
                        }
                        return Ok((true, None));
                    }

                    if cleanup_phase == "deleting_files" {
                        if pending_command.as_deref() == Some(command_id)
                            && pending_hash.as_deref() == Some(payload_hash.as_str())
                        {
                            return Ok((false, None));
                        }
                        return Err(HostError::FailedPrecondition(format!(
                            "session '{session_id}' already has a cleanup in progress"
                        )));
                    }

                    let valid_transition = if op == "archive" {
                        cleanup_phase == "confirming" && existing_op.as_deref() == Some("archive")
                    } else {
                        cleanup_phase == "archived"
                            || (cleanup_phase == "confirming" && existing_op.as_deref() == Some("delete"))
                    };
                    if !valid_transition {
                        return Err(HostError::FailedPrecondition(format!(
                            "session '{session_id}' must be in 'confirming' phase for '{op}' before confirming"
                        )));
                    }
                    if has_active_attempts_for_session_conn(tx, session_id)? {
                        return Err(HostError::FailedPrecondition(format!(
                            "cannot {op} session '{session_id}' while active attempts are running or uncertain"
                        )));
                    }

                    let now = now_ms();
                    tx.execute(
                        "UPDATE sessions
                         SET cleanup_op = ?1, cleanup_phase = 'deleting_files',
                             cleanup_command_id = ?2, cleanup_payload_hash = ?3,
                             updated_at_ms = ?4, cleanup_delete_artifacts = ?5
                         WHERE session_id = ?6",
                        params![op, command_id, payload_hash, now, delete_artifacts, session_id],
                    )?;
                    let evt = append_stream_event(
                        tx,
                        &format!("workspace:{workspace_id}"),
                        "session_cleanup_deleting",
                        &json!({ "session_id": session_id, "cleanup_op": op }),
                    )?;
                    Ok((false, Some(evt)))
                },
                |(_, evt)| {
                    if let Some(evt) = evt {
                        self.events.publish_workspace(workspace_id, evt.clone());
                    }
                    Ok(())
                },
            )?
        };

        if already_archived.0 {
            return Ok(CleanupSessionResponse {
                session_id: session_id.to_owned(),
                cleanup_op: "archive".to_owned(),
                cleanup_phase: "archived".to_owned(),
                deleted: false,
                warnings: Vec::new(),
                artifacts: Vec::new(),
            });
        }

        self.finish_session_cleanup(
            &ws_db,
            workspace_id,
            session_id,
            op,
            Some((command_id, &payload_hash)),
        )
    }

    fn finish_session_cleanup(
        &self,
        ws_db: &WorkspaceDb,
        workspace_id: &str,
        session_id: &str,
        op: &str,
        receipt: Option<(&str, &str)>,
    ) -> Result<CleanupSessionResponse, HostError> {
        let (session_rel_path, session_repo_ids) = ws_db.with_conn(|conn| {
            let rel: String = conn
                .query_row(
                    "SELECT session_rel_path FROM sessions WHERE session_id = ?1",
                    params![session_id],
                    |row| row.get(0),
                )
                .optional()?
                .ok_or_else(|| {
                    HostError::NotFound(format!("session '{session_id}' was not found"))
                })?;
            let mut stmt =
                conn.prepare("SELECT workspace_repo_id FROM session_repos WHERE session_id = ?1")?;
            let ids: Vec<String> = stmt
                .query_map(params![session_id], |row| row.get(0))?
                .collect::<Result<Vec<_>, _>>()?;
            Ok((rel, ids))
        })?;

        self.checkout_io_locks.with_session_layout_lock(
            workspace_id,
            session_id,
            || -> Result<(), HostError> {
                self.checkout_io_locks.with_repo_io_locks(
                    workspace_id,
                    session_id,
                    &session_repo_ids,
                    || -> Result<(), HostError> {
                        let session_dir = ws_db.workspace_dir().join(&session_rel_path);
                        validate_directory_prefix(ws_db.workspace_dir(), &session_dir)?;
                        if fs::symlink_metadata(&session_dir).is_ok() {
                            fs::remove_dir_all(&session_dir).with_context(|| {
                                format!("remove session directory {}", session_dir.display())
                            })?;
                        }
                        Ok(())
                    },
                )
            },
        )?;

        let is_delete = op == "delete";
        let response = CleanupSessionResponse {
            session_id: session_id.to_owned(),
            cleanup_op: op.to_owned(),
            cleanup_phase: if is_delete {
                "deleted".to_owned()
            } else {
                "archived".to_owned()
            },
            deleted: is_delete,
            warnings: Vec::new(),
            artifacts: Vec::new(),
        };
        let command_kind = if is_delete {
            "delete_session"
        } else {
            "archive_session"
        };
        let stored_json = serde_json::to_string(&StoredCleanupReceipt::from(&response))?;

        let (_, removed_artifacts) = ws_db.with_tx_post_commit(
            |tx| {
                let now = now_ms();
                let delete_artifacts: bool = tx.query_row(
                    "SELECT cleanup_delete_artifacts FROM sessions WHERE session_id = ?1",
                    params![session_id],
                    |row| row.get(0),
                )?;
                let removed_artifacts = if delete_artifacts {
                    let artifacts = cleanup_artifacts(tx, Some(session_id), None)?;
                    delete_artifacts_in_tx(tx, &artifacts)?;
                    artifacts
                } else {
                    Vec::new()
                };
                let evt = if is_delete {
                    tx.execute(
                        "DELETE FROM stream_events WHERE scope IN (
                            SELECT 'conversation:' || conversation_id FROM conversations WHERE session_id = ?1
                         )",
                        params![session_id],
                    )?;
                    tx.execute("DELETE FROM sessions WHERE session_id = ?1", params![session_id])?;
                    append_stream_event(
                        tx,
                        &format!("workspace:{workspace_id}"),
                        "session_deleted",
                        &json!({ "session_id": session_id }),
                    )?
                } else {
                    tx.execute(
                        "UPDATE sessions
                         SET cleanup_op = 'archive', cleanup_phase = 'archived',
                             cleanup_command_id = NULL, cleanup_payload_hash = NULL,
                             cleanup_delete_artifacts = 0, updated_at_ms = ?1
                         WHERE session_id = ?2",
                        params![now, session_id],
                    )?;
                    append_stream_event(
                        tx,
                        &format!("workspace:{workspace_id}"),
                        "session_archived",
                        &json!({ "session_id": session_id }),
                    )?
                };
                if let Some((cmd_id, payload_hash)) = receipt {
                    if lookup_receipt(tx, cmd_id, command_kind, payload_hash)?.is_none() {
                        insert_receipt(tx, cmd_id, command_kind, payload_hash, &stored_json)?;
                    }
                }
                Ok((evt, removed_artifacts))
            },
            |(evt, _)| {
                self.events.publish_workspace(workspace_id, evt.clone());
                Ok(())
            },
        )?;
        remove_deleted_artifact_storage(ws_db, &removed_artifacts);

        let _ = self.host_db.with_tx_post_commit(
            |tx| resolve_for_session_in_tx(tx, workspace_id, session_id),
            |evt| {
                if let Some(evt) = evt {
                    self.events.publish_host(evt.clone());
                }
                Ok(())
            },
        );

        Ok(response)
    }
}

fn render_repo_index_markdown(entries: &[(String, RepoIndexEntry)]) -> String {
    let mut out = String::from("# Workspace Repository Index\n\n");
    for (_, entry) in entries {
        let short_sha = &entry.head_sha[..entry.head_sha.len().min(12)];
        out.push_str(&format!(
            "## {} (`{}` @ `{}`)\n",
            entry.repo_name, entry.branch, short_sha
        ));
        if let Some(heading) = &entry.heading {
            out.push_str(&format!("- Summary: {heading}\n"));
        }
        if !entry.manifests.is_empty() {
            out.push_str(&format!("- Manifests: {}\n", entry.manifests.join(", ")));
        }
        if !entry.top_level_entries.is_empty() {
            out.push_str(&format!(
                "- Top-level: {}\n",
                entry.top_level_entries.join(", ")
            ));
        }
        out.push('\n');
    }
    out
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
        workspace_id,
        profile_id,
        name,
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
        routing_rules_json,
        repo_index_md,
        repo_index_updated_at_ms: repo_index_updated_at_ms.unwrap_or(0),
        repos,
        sessions,
    })
}

fn update_session_title(
    tx: &rusqlite::Transaction<'_>,
    workspace_id: &str,
    session_id: &str,
    title: &str,
    manual: bool,
) -> Result<Option<EventEnvelope>, HostError> {
    let changed = tx.execute(
        "UPDATE sessions SET title = ?1, updated_at_ms = ?2, title_manually_set = ?4
         WHERE session_id = ?3 AND cleanup_phase = 'active'
           AND (?4 OR (title_manually_set = 0 AND title <> ?1))",
        params![title, now_ms(), session_id, manual],
    )?;
    if changed == 0 {
        if !manual {
            return Ok(None);
        }
        load_session_summary(tx, workspace_id, session_id)?;
        return Err(HostError::FailedPrecondition(
            "Session title can only be edited while the session is active".to_owned(),
        ));
    }
    append_stream_event(
        tx,
        &format!("workspace:{workspace_id}"),
        "session_title_updated",
        &json!({ "session_id": session_id, "title": title }),
    )
    .map(Some)
}

fn load_session_summary(
    conn: &Connection,
    workspace_id: &str,
    session_id: &str,
) -> Result<SessionSummary, HostError> {
    let (title, cleanup_op, cleanup_phase, created_at_ms, updated_at_ms): (
        String,
        String,
        String,
        i64,
        i64,
    ) = conn
        .query_row(
            "SELECT title, COALESCE(cleanup_op, ''), cleanup_phase, created_at_ms, updated_at_ms
             FROM sessions
             WHERE session_id = ?1",
            params![session_id],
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
        .ok_or_else(|| HostError::NotFound(format!("session '{session_id}' was not found")))?;

    let (checkout_total_count, checkout_ready_count, checkout_failed_count): (i32, i32, i32) = conn
        .query_row(
            "SELECT COUNT(*),
                    COALESCE(SUM(CASE WHEN checkout_phase = 'ready' THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN checkout_phase = 'failed' THEN 1 ELSE 0 END), 0)
             FROM session_repos
             WHERE session_id = ?1",
            params![session_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;

    let running_thread_count: i32 = conn.query_row(
        "SELECT COUNT(*)
         FROM attempts a
         JOIN work_requests wr ON wr.request_id = a.request_id
         JOIN conversations c ON c.conversation_id = wr.conversation_id
         WHERE c.session_id = ?1
           AND a.status IN ('dispatching', 'running', 'background_running', 'waiting_for_input', 'cancelling')",
        params![session_id],
        |row| row.get(0),
    )?;
    let pending_approval_count: i32 = conn.query_row(
        "SELECT COUNT(*)
         FROM runtime_requests rr
         JOIN conversations c ON c.conversation_id = rr.conversation_id
         WHERE c.session_id = ?1 AND rr.status = 'pending'",
        params![session_id],
        |row| row.get(0),
    )?;
    let blocker_count: i32 = conn.query_row(
        "SELECT COUNT(*) FROM delegations WHERE session_id = ?1 AND status = 'blocked'",
        params![session_id],
        |row| row.get(0),
    )?;
    let uncertain_count: i32 = conn.query_row(
        "SELECT COUNT(*)
         FROM attempts a
         JOIN work_requests wr ON wr.request_id = a.request_id
         JOIN conversations c ON c.conversation_id = wr.conversation_id
         WHERE c.session_id = ?1 AND a.status = 'uncertain'",
        params![session_id],
        |row| row.get(0),
    )?;

    let latest_attempt_status = conn
        .query_row(
            "SELECT a.status FROM attempts a
         JOIN work_requests wr ON wr.request_id = a.request_id
         JOIN conversations c ON c.conversation_id = wr.conversation_id
         WHERE c.session_id = ?1 AND c.kind = 'session_main'
         ORDER BY a.created_at_ms DESC, a.rowid DESC LIMIT 1",
            params![session_id],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or_default();

    Ok(SessionSummary {
        latest_attempt_status,
        session_id: session_id.to_owned(),
        workspace_id: workspace_id.to_owned(),
        title,
        cleanup_op,
        cleanup_phase,
        checkout_ready_count,
        checkout_total_count,
        checkout_failed_count,
        running_thread_count,
        pending_approval_count,
        blocker_count,
        uncertain_count,
        linked_tasks: crate::tasks::linked_tasks(conn, session_id)?,
        created_at_ms,
        updated_at_ms,
    })
}

fn load_session(
    conn: &Connection,
    workspace_id: &str,
    session_id: &str,
) -> Result<Session, HostError> {
    let summary = load_session_summary(conn, workspace_id, session_id)?;
    let session_rel_path = conn.query_row(
        "SELECT session_rel_path FROM sessions WHERE session_id = ?1",
        params![session_id],
        |row| row.get(0),
    )?;
    let main_conversation_id: String = conn
        .query_row(
            "SELECT conversation_id FROM conversations WHERE session_id = ?1 AND kind = 'session_main'",
            params![session_id],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or_default();

    let child_conversations = load_workspace_conversation_summaries(
        conn,
        workspace_id,
        Some(session_id),
        Some("session_child"),
    )?;
    let review_conversations = load_workspace_conversation_summaries(
        conn,
        workspace_id,
        Some(session_id),
        Some("session_review"),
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
                    WHERE c.session_id = tr.session_id
                      AND ac.workspace_repo_id = tr.workspace_repo_id
                      AND ac.after_oid IS NOT NULL
                    ORDER BY ac.created_at_ms DESC, ac.rowid DESC LIMIT 1
                ), '')
         FROM session_repos tr
         JOIN workspace_repos wr ON wr.workspace_repo_id = tr.workspace_repo_id
         WHERE tr.session_id = ?1
         ORDER BY wr.repo_name ASC",
    )?;
    let mut repos = Vec::new();
    let mut rows = repos_stmt.query(params![session_id])?;
    while let Some(row) = rows.next()? {
        let latest_checkpoint_oid: String = row.get(11)?;
        let modified = !latest_checkpoint_oid.is_empty();
        repos.push(SessionRepo {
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
            local_branches: Vec::new(),
        });
    }

    Ok(Session {
        linked_tasks: summary.linked_tasks.clone(),
        summary: Some(summary),
        session_rel_path,
        main_conversation_id,
        child_conversations,
        review_conversations,
        repos,
        pull_requests: crate::tasks::session_pull_requests(conn, session_id)?,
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

fn clone_repository(
    url: &str,
    name: &str,
    destination: &Path,
    git_identity: &ProfileGitIdentity,
) -> Result<String, HostError> {
    let mut clone_cmd = Command::new("git");
    clone_cmd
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
        .env("GIT_TERMINAL_PROMPT", "0");
    if let Some(ssh) = git_identity.ssh_command() {
        clone_cmd.env("GIT_SSH_COMMAND", ssh);
    }
    let output = clone_cmd.output().context("start Git clone")?;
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
    git_identity.apply_to_repo(destination)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_titles_respect_manual_renames() {
        let dir = tempfile::tempdir().unwrap();
        let db = WorkspaceDb::open("ws", dir.path().to_owned()).unwrap();
        db.with_tx(|tx| {
            tx.execute("INSERT INTO sessions (session_id, session_rel_path, created_at_ms, updated_at_ms, title_manually_set)
                        VALUES ('s', 'sessions/s', 1, 1, 0)", [])?;
            let update = |title, manual| update_session_title(tx, "ws", "s", title, manual);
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
