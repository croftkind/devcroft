use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
};

use anyhow::Context;
use devcroft_next_protocol::v1::{
    CreateEntryRequest, CreateEntryResponse, DeleteEntryRequest, DeleteEntryResponse, FileEntry,
    FileScope, FileSearchMatch, ListFilesRequest, ListFilesResponse, ReadFileRequest,
    ReadFileResponse, RenameEntryRequest, RenameEntryResponse, SaveFileRequest, SaveFileResponse,
    SearchFilesRequest, SearchFilesResponse, WorkspaceFileRef,
};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::{
    checkouts::CheckoutIoLocks,
    db::{
        EventBus, WorkspaceDb, WorkspaceRegistry, append_stream_event, insert_receipt,
        lookup_receipt,
    },
    error::{HostError, hash_payload, require_text},
    workspaces::WorkspaceManager,
};

mod artifacts;
pub(crate) use artifacts::{
    MessageAnchor, SessionArtifactRelation, cleanup_artifacts, delete_artifacts_in_tx,
    extract_prompt_attachments, link_session_artifact_in_tx, materialize_file_attachments,
    parse_message_anchors, prepare_artifact_assets, prompt_with_artifact_anchors,
    receive_artifact_upload, remove_deleted_artifact_storage, validate_artifact_anchor,
    validate_provider_attachments,
};

/// Optional test hooks allowing deterministic concurrency and crash-recovery tests of `SaveFile`.
#[doc(hidden)]
#[derive(Default)]
pub struct ContentTestHooks {
    /// Invoked inside the active write lock (`checkout_io_lock`, `workspace_repo_locks`, or
    /// `workspace_root_locks`) after reserving the `command_id` receipt and verifying
    /// preconditions + `expected_content_sha256`, right before writing the file to disk.
    pub before_save_write: Option<Arc<dyn Fn(&str, &str, &str) + Send + Sync>>,
    /// Invoked after `atomic_write_file` has renamed the new bytes into place and right before
    /// finalizing the `command_receipts` row and emitting `file_saved`. Returning `Err(...)`
    /// simulates a crash or SQLite failure between disk rename and receipt commit.
    pub before_save_commit:
        Option<Arc<dyn Fn(&str, &str, &str) -> Result<(), HostError> + Send + Sync>>,
}

fn default_receipt_status() -> String {
    "committed".to_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredSaveFileReceipt {
    #[serde(default = "default_receipt_status")]
    status: String,
    content_sha256: String,
    #[serde(default)]
    previous_sha256: Option<String>,
    /// Immutable `workspace_repo_id` bound when the save was first reserved (critical for
    /// path-addressed `repos/<name>/...` saves so recovery never writes into a replacement repo
    /// added under the same name after the original repo was removed).
    #[serde(default)]
    resolved_workspace_repo_id: Option<String>,
    workspace_id: String,
    scope: i32,
    session_id: String,
    workspace_repo_id: String,
    rel_path: String,
}

enum SaveReceiptLookup {
    None,
    Committed(SaveFileResponse),
    Pending(StoredSaveFileReceipt),
}

enum ParsedFileTarget {
    SessionRepo {
        normalized_ref: WorkspaceFileRef,
        session_id: String,
        workspace_repo_id: String,
        rel_components: Vec<String>,
    },
    WorkspaceRepoById {
        normalized_ref: WorkspaceFileRef,
        workspace_repo_id: String,
        rel_components: Vec<String>,
    },
    WorkspaceRepoByPath {
        normalized_ref: WorkspaceFileRef,
        repo_name: String,
        repo_rel_components: Vec<String>,
    },
    WorkspaceRootOther {
        normalized_ref: WorkspaceFileRef,
        rel_components: Vec<String>,
    },
}

impl ParsedFileTarget {
    fn normalized_ref(&self) -> &WorkspaceFileRef {
        match self {
            Self::SessionRepo { normalized_ref, .. }
            | Self::WorkspaceRepoById { normalized_ref, .. }
            | Self::WorkspaceRepoByPath { normalized_ref, .. }
            | Self::WorkspaceRootOther { normalized_ref, .. } => normalized_ref,
        }
    }
}

pub struct ContentManager {
    registry: Arc<WorkspaceRegistry>,
    workspaces: Arc<WorkspaceManager>,
    events: Arc<EventBus>,
    checkout_io_locks: Arc<CheckoutIoLocks>,
    command_locks: Mutex<HashMap<(String, String), Arc<Mutex<()>>>>,
    workspace_root_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    test_hooks: Mutex<Option<Arc<ContentTestHooks>>>,
}

impl ContentManager {
    pub fn new(
        registry: Arc<WorkspaceRegistry>,
        workspaces: Arc<WorkspaceManager>,
        events: Arc<EventBus>,
        checkout_io_locks: Arc<CheckoutIoLocks>,
    ) -> Arc<Self> {
        Arc::new(Self {
            registry,
            workspaces,
            events,
            checkout_io_locks,
            command_locks: Mutex::new(HashMap::new()),
            workspace_root_locks: Mutex::new(HashMap::new()),
            test_hooks: Mutex::new(None),
        })
    }

    #[doc(hidden)]
    pub fn set_test_hooks(&self, hooks: Option<Arc<ContentTestHooks>>) {
        *self.test_hooks.lock().expect("content test hooks lock") = hooks;
    }

    fn test_hooks(&self) -> Option<Arc<ContentTestHooks>> {
        self.test_hooks
            .lock()
            .expect("content test hooks lock")
            .clone()
    }

    fn with_command_lock<R>(
        &self,
        workspace_id: &str,
        command_id: &str,
        f: impl FnOnce() -> R,
    ) -> R {
        let key = (workspace_id.trim().to_owned(), command_id.trim().to_owned());
        let mutex = {
            let mut map = self
                .command_locks
                .lock()
                .expect("content command locks map");
            Arc::clone(map.entry(key.clone()).or_default())
        };
        let result = {
            let _guard = mutex.lock().expect("content command lock");
            f()
        };
        let mut map = self
            .command_locks
            .lock()
            .expect("content command locks map");
        if Arc::strong_count(&mutex) == 2 {
            map.remove(&key);
        }
        result
    }

    /// Serializes reads/writes of non-repo workspace-root files (e.g., `AGENTS.md`, `skills/...`)
    /// per workspace so concurrent `SaveFile` calls enforce `expected_content_sha256` atomically
    /// and never race on nested directory creation.
    fn with_workspace_root_lock<R>(&self, workspace_id: &str, f: impl FnOnce() -> R) -> R {
        let mutex = {
            let mut map = self
                .workspace_root_locks
                .lock()
                .expect("workspace root locks map");
            Arc::clone(map.entry(workspace_id.to_owned()).or_default())
        };
        let _guard = mutex.lock().expect("workspace root lock");
        f()
    }

    pub fn read_file(&self, req: &ReadFileRequest) -> Result<ReadFileResponse, HostError> {
        let file_ref = req
            .file_ref
            .as_ref()
            .ok_or_else(|| HostError::InvalidArgument("file_ref is required".to_owned()))?;
        let target = parse_file_target(file_ref)?;
        let workspace_id = target.normalized_ref().workspace_id.clone();
        let ws_db = self.registry.open(&workspace_id)?;

        match target {
            ParsedFileTarget::SessionRepo {
                normalized_ref,
                session_id,
                workspace_repo_id,
                rel_components,
            } => self.checkout_io_locks.with_repo_io_locks(
                &workspace_id,
                &session_id,
                std::slice::from_ref(&workspace_repo_id),
                || {
                    let state = load_session_repo_file_state(&ws_db, &session_id, &workspace_repo_id)?;
                    if !matches!(state.cleanup_phase.as_str(), "active" | "confirming") {
                        return Err(HostError::FailedPrecondition(format!(
                            "session '{session_id}' checkouts are unavailable while cleanup_phase is '{}'",
                            state.cleanup_phase
                        )));
                    }
                    if state.checkout_phase != "ready" {
                        return Err(HostError::FailedPrecondition(format!(
                            "session repository '{workspace_repo_id}' checkout is not ready (phase: '{}')",
                            state.checkout_phase
                        )));
                    }
                    let repo_root = ws_db.workspace_dir().join(&state.canonical_rel_path);
                    let target_path =
                        resolve_existing_file_path(&ws_db, &repo_root, &rel_components)?;
                    let content = read_regular_file_nofollow(&target_path)?;
                    let content_sha256 = sha256_hex(&content);
                    let read_only =
                        state.cleanup_phase != "active" || state.locked_by_attempt_id.is_some();

                    Ok(ReadFileResponse {
                        file_ref: Some(normalized_ref),
                        content,
                        content_sha256,
                        read_only,
                        locked_by_attempt_id: state.locked_by_attempt_id.unwrap_or_default(),
                        locked_by_conversation_id: state
                            .locked_by_conversation_id
                            .unwrap_or_default(),
                    })
                },
            ),
            ParsedFileTarget::WorkspaceRepoById {
                normalized_ref,
                workspace_repo_id,
                rel_components,
            } => self.read_workspace_repo_file(
                &ws_db,
                &workspace_id,
                &workspace_repo_id,
                normalized_ref,
                &rel_components,
            ),
            ParsedFileTarget::WorkspaceRepoByPath {
                normalized_ref,
                repo_name,
                repo_rel_components,
            } => {
                let workspace_repo_id = resolve_active_repo_id_by_name(&ws_db, &repo_name)?;
                self.read_workspace_repo_file(
                    &ws_db,
                    &workspace_id,
                    &workspace_repo_id,
                    normalized_ref,
                    &repo_rel_components,
                )
            }
            ParsedFileTarget::WorkspaceRootOther {
                normalized_ref,
                rel_components,
            } => self.with_workspace_root_lock(&workspace_id, || {
                let root_dir = ws_db.workspace_dir().to_path_buf();
                let target_path =
                    resolve_existing_file_path(&ws_db, &root_dir, &rel_components)?;
                let content = read_regular_file_nofollow(&target_path)?;
                let content_sha256 = sha256_hex(&content);
                Ok(ReadFileResponse {
                    file_ref: Some(normalized_ref),
                    content,
                    content_sha256,
                    read_only: false,
                    locked_by_attempt_id: String::new(),
                    locked_by_conversation_id: String::new(),
                })
            }),
        }
    }

    fn read_workspace_repo_file(
        &self,
        ws_db: &WorkspaceDb,
        workspace_id: &str,
        workspace_repo_id: &str,
        normalized_ref: WorkspaceFileRef,
        rel_components: &[String],
    ) -> Result<ReadFileResponse, HostError> {
        self.workspaces
            .with_repo_locks(workspace_id, &[workspace_repo_id.to_owned()], || {
                // Re-verify `removed_at_ms IS NULL` inside `workspace_repo_locks` to eliminate
                // TOCTOU races with `RemoveWorkspaceRepo` (and remove+re-add of the same name).
                let discovery_rel_path =
                    load_active_repo_discovery_rel_path(ws_db, workspace_repo_id)?;
                let root_dir = ws_db.workspace_dir().join(discovery_rel_path);
                let target_path = resolve_existing_file_path(ws_db, &root_dir, rel_components)?;
                let content = read_regular_file_nofollow(&target_path)?;
                let content_sha256 = sha256_hex(&content);
                Ok(ReadFileResponse {
                    file_ref: Some(normalized_ref),
                    content,
                    content_sha256,
                    read_only: false,
                    locked_by_attempt_id: String::new(),
                    locked_by_conversation_id: String::new(),
                })
            })
    }

    pub fn list_files(&self, req: &ListFilesRequest) -> Result<ListFilesResponse, HostError> {
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?.to_owned();
        let scope = FileScope::try_from(req.scope).map_err(|_| {
            HostError::InvalidArgument(format!("invalid FileScope value {}", req.scope))
        })?;
        if scope == FileScope::Unspecified {
            return Err(HostError::InvalidArgument(
                "file scope is required".to_owned(),
            ));
        }
        let max_entries = if req.max_entries <= 0 {
            1000usize
        } else {
            (req.max_entries as usize).min(5000)
        };
        let prefix_components = if req.rel_prefix.is_empty() {
            Vec::new()
        } else {
            parse_safe_rel_path(&req.rel_prefix)?
        };
        let query_lower = req.query.trim().to_ascii_lowercase();
        let query_filter = (!query_lower.is_empty()).then_some(query_lower.as_str());
        let ws_db = self.registry.open(&workspace_id)?;

        match scope {
            FileScope::Unspecified => unreachable!(),
            FileScope::SessionRepo => {
                let session_id = require_text(
                    &req.session_id,
                    "session_id is required for FILE_SCOPE_TASK_REPO",
                )?
                .to_owned();
                let workspace_repo_id = require_text(
                    &req.workspace_repo_id,
                    "workspace_repo_id is required for FILE_SCOPE_TASK_REPO",
                )?
                .to_owned();
                self.checkout_io_locks.with_repo_io_locks(
                    &workspace_id,
                    &session_id,
                    std::slice::from_ref(&workspace_repo_id),
                    || {
                        let state = load_session_repo_file_state(&ws_db, &session_id, &workspace_repo_id)?;
                        if !matches!(state.cleanup_phase.as_str(), "active" | "confirming") {
                            return Err(HostError::FailedPrecondition(format!(
                                "session '{session_id}' checkouts are unavailable while cleanup_phase is '{}'",
                                state.cleanup_phase
                            )));
                        }
                        if state.checkout_phase != "ready" {
                            return Err(HostError::FailedPrecondition(format!(
                                "session repository '{workspace_repo_id}' checkout is not ready (phase: '{}')",
                                state.checkout_phase
                            )));
                        }
                        let repo_root = ws_db.workspace_dir().join(&state.canonical_rel_path);
                        let (entries, truncated) = walk_safe_files(
                            &ws_db,
                            &repo_root,
                            &prefix_components,
                            max_entries,
                            false,
                            query_filter,
                        )?;
                        let read_only =
                            state.cleanup_phase != "active" || state.locked_by_attempt_id.is_some();
                        Ok(ListFilesResponse {
                            entries,
                            truncated,
                            read_only,
                            locked_by_attempt_id: state.locked_by_attempt_id.unwrap_or_default(),
                            locked_by_conversation_id: state
                                .locked_by_conversation_id
                                .unwrap_or_default(),
                        })
                    },
                )
            }
            FileScope::WorkspaceRoot => {
                if !req.session_id.trim().is_empty() {
                    return Err(HostError::InvalidArgument(
                        "session_id must be empty for FILE_SCOPE_WORKSPACE_ROOT".to_owned(),
                    ));
                }
                let repo_id_trimmed = req.workspace_repo_id.trim();
                if !repo_id_trimmed.is_empty() {
                    let workspace_repo_id = repo_id_trimmed.to_owned();
                    return self.workspaces.with_repo_locks(
                        &workspace_id,
                        std::slice::from_ref(&workspace_repo_id),
                        || {
                            let discovery_rel_path =
                                load_active_repo_discovery_rel_path(&ws_db, &workspace_repo_id)?;
                            let root_dir = ws_db.workspace_dir().join(discovery_rel_path);
                            let (entries, truncated) = walk_safe_files(
                                &ws_db,
                                &root_dir,
                                &prefix_components,
                                max_entries,
                                false,
                                query_filter,
                            )?;
                            Ok(ListFilesResponse {
                                entries,
                                truncated,
                                read_only: false,
                                locked_by_attempt_id: String::new(),
                                locked_by_conversation_id: String::new(),
                            })
                        },
                    );
                }
                self.with_workspace_root_lock(&workspace_id, || {
                    let root_dir = ws_db.workspace_dir().to_path_buf();
                    let (entries, truncated) = walk_safe_files(
                        &ws_db,
                        &root_dir,
                        &prefix_components,
                        max_entries,
                        true,
                        query_filter,
                    )?;
                    Ok(ListFilesResponse {
                        entries,
                        truncated,
                        read_only: false,
                        locked_by_attempt_id: String::new(),
                        locked_by_conversation_id: String::new(),
                    })
                })
            }
        }
    }

    pub fn search_files(&self, req: &SearchFilesRequest) -> Result<SearchFilesResponse, HostError> {
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?.to_owned();
        let scope = FileScope::try_from(req.scope).map_err(|_| {
            HostError::InvalidArgument(format!("invalid FileScope value {}", req.scope))
        })?;
        if scope == FileScope::Unspecified {
            return Err(HostError::InvalidArgument(
                "file scope is required".to_owned(),
            ));
        }
        let query = req.query.trim();
        if query.is_empty() {
            return Err(HostError::InvalidArgument("query is required".to_owned()));
        }
        let max_matches = if req.max_matches <= 0 {
            200usize
        } else {
            (req.max_matches as usize).min(1000)
        };
        let query_needle = if req.case_sensitive {
            query.to_owned()
        } else {
            query.to_ascii_lowercase()
        };
        let ws_db = self.registry.open(&workspace_id)?;
        let repo_filter = req.workspace_repo_id.trim();

        let targets: Vec<(String, String, PathBuf)> = match scope {
            FileScope::Unspecified => unreachable!(),
            FileScope::SessionRepo => {
                let session_id = require_text(
                    &req.session_id,
                    "session_id is required for FILE_SCOPE_TASK_REPO",
                )?
                .to_owned();
                ws_db.with_conn(|conn| {
                    let mut stmt = conn.prepare(
                        "SELECT tr.workspace_repo_id, wr.repo_name, tr.canonical_rel_path
                         FROM session_repos tr
                         JOIN workspace_repos wr ON wr.workspace_repo_id = tr.workspace_repo_id
                         JOIN sessions t ON t.session_id = tr.session_id
                         WHERE tr.session_id = ?1
                           AND t.cleanup_phase IN ('active', 'confirming')
                           AND tr.checkout_phase = 'ready'
                         ORDER BY wr.repo_name ASC",
                    )?;
                    let rows = stmt
                        .query_map(params![session_id], |row| {
                            Ok((
                                row.get::<_, String>(0)?,
                                row.get::<_, String>(1)?,
                                row.get::<_, String>(2)?,
                            ))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(rows
                        .into_iter()
                        .filter(|(rid, _, _)| repo_filter.is_empty() || rid == repo_filter)
                        .map(|(rid, name, rel)| (rid, name, ws_db.workspace_dir().join(rel)))
                        .collect())
                })?
            }
            FileScope::WorkspaceRoot => {
                if !req.session_id.trim().is_empty() {
                    return Err(HostError::InvalidArgument(
                        "session_id must be empty for FILE_SCOPE_WORKSPACE_ROOT".to_owned(),
                    ));
                }
                ws_db.with_conn(|conn| {
                    let mut stmt = conn.prepare(
                        "SELECT workspace_repo_id, repo_name, discovery_rel_path
                         FROM workspace_repos
                         WHERE removed_at_ms IS NULL
                         ORDER BY repo_name ASC",
                    )?;
                    let rows = stmt
                        .query_map([], |row| {
                            Ok((
                                row.get::<_, String>(0)?,
                                row.get::<_, String>(1)?,
                                row.get::<_, String>(2)?,
                            ))
                        })?
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(rows
                        .into_iter()
                        .filter(|(rid, _, _)| repo_filter.is_empty() || rid == repo_filter)
                        .map(|(rid, name, rel)| (rid, name, ws_db.workspace_dir().join(rel)))
                        .collect())
                })?
            }
        };

        let mut matches = Vec::new();
        let mut truncated = false;
        let mut hit_match_limit = false;
        const MAX_SEARCH_FILE_BYTES: i64 = 1024 * 1024;

        for (workspace_repo_id, repo_name, root_dir) in targets {
            let (entries, walk_truncated) =
                walk_safe_files(&ws_db, &root_dir, &[], 10_000, false, None)?;
            if walk_truncated {
                truncated = true;
            }
            for entry in entries {
                if entry.is_dir || entry.size_bytes > MAX_SEARCH_FILE_BYTES {
                    continue;
                }
                let full_path = root_dir.join(&entry.rel_path);
                let Ok(bytes) = read_regular_file_nofollow(&full_path) else {
                    continue;
                };
                if bytes.contains(&0) {
                    continue;
                }
                let Ok(text) = std::str::from_utf8(&bytes) else {
                    continue;
                };
                for (idx, line) in text.lines().enumerate() {
                    let matched = if req.case_sensitive {
                        line.contains(&query_needle)
                    } else {
                        line.to_ascii_lowercase().contains(&query_needle)
                    };
                    if matched {
                        if matches.len() >= max_matches {
                            truncated = true;
                            hit_match_limit = true;
                            break;
                        }
                        let trimmed = line.trim();
                        let snippet: String = trimmed.chars().take(240).collect();
                        matches.push(FileSearchMatch {
                            workspace_repo_id: workspace_repo_id.clone(),
                            repo_name: repo_name.clone(),
                            rel_path: entry.rel_path.clone(),
                            line_number: (idx + 1) as i32,
                            line_text: snippet,
                        });
                    }
                }
                if hit_match_limit {
                    break;
                }
            }
            if hit_match_limit {
                break;
            }
        }

        Ok(SearchFilesResponse { matches, truncated })
    }

    fn with_mutable_target<R>(
        &self,
        file_ref: &WorkspaceFileRef,
        f: impl FnOnce(&WorkspaceDb, &Path, &[String], WorkspaceFileRef, bool) -> Result<R, HostError>,
    ) -> Result<R, HostError> {
        let target = parse_file_target(file_ref)?;
        let workspace_id = target.normalized_ref().workspace_id.clone();
        let ws_db = self.registry.open(&workspace_id)?;

        match target {
            ParsedFileTarget::SessionRepo {
                normalized_ref,
                session_id,
                workspace_repo_id,
                rel_components,
            } => self.checkout_io_locks.with_repo_io_locks(
                &workspace_id,
                &session_id,
                std::slice::from_ref(&workspace_repo_id),
                || {
                    let state = load_session_repo_file_state(&ws_db, &session_id, &workspace_repo_id)?;
                    if state.cleanup_phase != "active" {
                        return Err(HostError::FailedPrecondition(format!(
                            "cannot modify files while session '{session_id}' cleanup_phase is '{}'",
                            state.cleanup_phase
                        )));
                    }
                    if state.checkout_phase != "ready" {
                        return Err(HostError::FailedPrecondition(format!(
                            "session repository '{workspace_repo_id}' checkout is not ready (phase: '{}')",
                            state.checkout_phase
                        )));
                    }
                    if let Some(lock_attempt) = state.locked_by_attempt_id.as_deref() {
                        return Err(HostError::FailedPrecondition(format!(
                            "repository '{workspace_repo_id}' is locked by active attempt '{lock_attempt}'"
                        )));
                    }
                    let repo_root = ws_db.workspace_dir().join(&state.canonical_rel_path);
                    f(&ws_db, &repo_root, &rel_components, normalized_ref, false)
                },
            ),
            ParsedFileTarget::WorkspaceRepoById {
                normalized_ref,
                workspace_repo_id,
                rel_components,
            } => self.workspaces.with_repo_locks(
                &workspace_id,
                std::slice::from_ref(&workspace_repo_id),
                || {
                    let discovery_rel_path =
                        load_active_repo_discovery_rel_path(&ws_db, &workspace_repo_id)?;
                    let repo_root = ws_db.workspace_dir().join(discovery_rel_path);
                    f(&ws_db, &repo_root, &rel_components, normalized_ref, false)
                },
            ),
            ParsedFileTarget::WorkspaceRepoByPath {
                normalized_ref,
                repo_name,
                repo_rel_components,
            } => {
                let workspace_repo_id = resolve_active_repo_id_by_name(&ws_db, &repo_name)?;
                self.workspaces.with_repo_locks(
                    &workspace_id,
                    std::slice::from_ref(&workspace_repo_id),
                    || {
                        let discovery_rel_path =
                            load_active_repo_discovery_rel_path(&ws_db, &workspace_repo_id)?;
                        let repo_root = ws_db.workspace_dir().join(&discovery_rel_path);
                        f(
                            &ws_db,
                            &repo_root,
                            &repo_rel_components,
                            normalized_ref,
                            false,
                        )
                    },
                )
            }
            ParsedFileTarget::WorkspaceRootOther {
                normalized_ref,
                rel_components,
            } => self.with_workspace_root_lock(&workspace_id, || {
                let root_dir = ws_db.workspace_dir().to_path_buf();
                f(&ws_db, &root_dir, &rel_components, normalized_ref, true)
            }),
        }
    }

    pub fn create_entry(&self, req: CreateEntryRequest) -> Result<CreateEntryResponse, HostError> {
        let _command_id = require_text(&req.command_id, "command_id is required")?;
        let file_ref = req
            .file_ref
            .as_ref()
            .ok_or_else(|| HostError::InvalidArgument("file_ref is required".to_owned()))?;
        self.with_mutable_target(
            file_ref,
            |ws_db, root_dir, rel_components, normalized_ref, _| {
                ensure_root_dir_safe(ws_db, root_dir)?;
                let parent_dir =
                    ensure_safe_parent_dirs(root_dir, &rel_components[..rel_components.len() - 1])?;
                let target_path =
                    parent_dir.join(rel_components.last().expect("non-empty components"));
                if fs::symlink_metadata(&target_path).is_ok() {
                    return Err(HostError::FailedPrecondition(format!(
                        "'{}' already exists",
                        rel_components.join("/")
                    )));
                }
                if req.is_dir {
                    fs::create_dir(&target_path)?;
                } else {
                    atomic_write_file(root_dir, rel_components, &req.initial_content)?;
                }
                Ok(CreateEntryResponse {
                    file_ref: Some(normalized_ref),
                    is_dir: req.is_dir,
                })
            },
        )
    }

    pub fn rename_entry(&self, req: RenameEntryRequest) -> Result<RenameEntryResponse, HostError> {
        let _command_id = require_text(&req.command_id, "command_id is required")?;
        let from_ref = req
            .from_ref
            .as_ref()
            .ok_or_else(|| HostError::InvalidArgument("from_ref is required".to_owned()))?;
        let new_components = parse_safe_rel_path(&req.new_rel_path)?;
        self.with_mutable_target(
            from_ref,
            |ws_db, root_dir, from_components, mut normalized_ref, check_root_forbidden| {
                if check_root_forbidden
                    && (is_forbidden_workspace_root_entry(&new_components[0])
                        || new_components[0].eq_ignore_ascii_case("repos"))
                {
                    return Err(HostError::InvalidArgument(format!(
                        "path '{}' is not accessible via FILE_SCOPE_WORKSPACE_ROOT",
                        new_components.join("/")
                    )));
                }
                let src_path = resolve_existing_entry_path(ws_db, root_dir, from_components)?;
                let dest_parent =
                    ensure_safe_parent_dirs(root_dir, &new_components[..new_components.len() - 1])?;
                let dest_path = dest_parent.join(new_components.last().expect("non-empty"));
                if fs::symlink_metadata(&dest_path).is_ok() {
                    return Err(HostError::FailedPrecondition(format!(
                        "'{}' already exists",
                        new_components.join("/")
                    )));
                }
                fs::rename(&src_path, &dest_path)?;
                normalized_ref.rel_path = new_components.join("/");
                Ok(RenameEntryResponse {
                    file_ref: Some(normalized_ref),
                })
            },
        )
    }

    pub fn delete_entry(&self, req: DeleteEntryRequest) -> Result<DeleteEntryResponse, HostError> {
        let _command_id = require_text(&req.command_id, "command_id is required")?;
        let file_ref = req
            .file_ref
            .as_ref()
            .ok_or_else(|| HostError::InvalidArgument("file_ref is required".to_owned()))?;
        self.with_mutable_target(
            file_ref,
            |ws_db, root_dir, rel_components, normalized_ref, _| {
                let target_path = resolve_existing_entry_path(ws_db, root_dir, rel_components)?;
                let meta = fs::symlink_metadata(&target_path)?;
                if meta.is_dir() {
                    if req.recursive {
                        fs::remove_dir_all(&target_path)?;
                    } else {
                        fs::remove_dir(&target_path).map_err(|err| {
                        HostError::FailedPrecondition(format!(
                            "directory '{}' is not empty (pass recursive=true to delete): {err}",
                            rel_components.join("/")
                        ))
                    })?;
                    }
                } else {
                    fs::remove_file(&target_path)?;
                }
                Ok(DeleteEntryResponse {
                    file_ref: Some(normalized_ref),
                    deleted: true,
                })
            },
        )
    }

    pub fn save_file(&self, req: SaveFileRequest) -> Result<SaveFileResponse, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?.to_owned();
        let file_ref = req
            .file_ref
            .as_ref()
            .ok_or_else(|| HostError::InvalidArgument("file_ref is required".to_owned()))?;
        let target = parse_file_target(file_ref)?;
        let workspace_id = target.normalized_ref().workspace_id.clone();
        let ws_db = self.registry.open(&workspace_id)?;
        let expected_sha = normalize_expected_sha(&req.expected_content_sha256)?;
        let new_sha = sha256_hex(&req.content);

        let normalized_ref = target.normalized_ref().clone();
        let payload_hash = hash_payload(&json!({
            "workspace_id": normalized_ref.workspace_id,
            "scope": normalized_ref.scope,
            "session_id": normalized_ref.session_id,
            "workspace_repo_id": normalized_ref.workspace_repo_id,
            "rel_path": normalized_ref.rel_path,
            "content_sha256": new_sha,
            "expected_content_sha256": expected_sha.as_deref().unwrap_or(""),
        }));

        self.with_command_lock(&workspace_id, &command_id, || {
            // Check idempotency receipt BEFORE inspecting live repo/session rows so retries of an
            // already-committed `SaveFile` still deduplicate cleanly after repo removal or archive,
            // and retries of a pending path-addressed repo save stay pinned to the original repo ID.
            let initial_receipt = lookup_save_receipt_state(&ws_db, &command_id, &payload_hash)?;
            let initial_pending_repo_id = match initial_receipt {
                SaveReceiptLookup::Committed(resp) => return Ok(resp),
                SaveReceiptLookup::Pending(pending) => pending.resolved_workspace_repo_id,
                SaveReceiptLookup::None => None,
            };

            match target {
                ParsedFileTarget::SessionRepo {
                    normalized_ref,
                    session_id,
                    workspace_repo_id,
                    rel_components,
                } => self.checkout_io_locks.with_repo_io_locks(
                    &workspace_id,
                    &session_id,
                    std::slice::from_ref(&workspace_repo_id),
                    || {
                        let receipt_state =
                            lookup_save_receipt_state(&ws_db, &command_id, &payload_hash)?;
                        if let SaveReceiptLookup::Committed(resp) = receipt_state {
                            return Ok(resp);
                        }
                        let pending = match receipt_state {
                            SaveReceiptLookup::Pending(p) => Some(p),
                            SaveReceiptLookup::None => None,
                            SaveReceiptLookup::Committed(_) => unreachable!(),
                        };

                        let state =
                            load_session_repo_file_state(&ws_db, &session_id, &workspace_repo_id)?;
                        let repo_root = ws_db.workspace_dir().join(&state.canonical_rel_path);

                        // If recovering from a post-rename failure and the disk already contains
                        // the exact target bytes, finalize the pending receipt without re-writing.
                        if pending.is_some()
                            && matches!(state.cleanup_phase.as_str(), "active" | "confirming")
                            && state.checkout_phase == "ready"
                        {
                            if let Ok(target_path) =
                                resolve_existing_file_path(&ws_db, &repo_root, &rel_components)
                            {
                                if read_existing_sha_on_disk(&target_path)?.as_deref()
                                    == Some(new_sha.as_str())
                                {
                                    return self.finalize_pending_save_receipt(
                                        &ws_db,
                                        &workspace_id,
                                        &command_id,
                                        normalized_ref,
                                        new_sha,
                                        &session_id,
                                        &workspace_repo_id,
                                    );
                                }
                            }
                        }

                        if state.cleanup_phase != "active" {
                            return Err(HostError::FailedPrecondition(format!(
                                "cannot save file in session '{session_id}' while cleanup_phase is '{}'",
                                state.cleanup_phase
                            )));
                        }
                        if state.checkout_phase != "ready" {
                            return Err(HostError::FailedPrecondition(format!(
                                "session repository '{workspace_repo_id}' checkout is not ready (phase: '{}')",
                                state.checkout_phase
                            )));
                        }
                        if let Some(attempt_id) = state.locked_by_attempt_id {
                            let conv_suffix = state
                                .locked_by_conversation_id
                                .map(|c| format!(" (conversation '{c}')"))
                                .unwrap_or_default();
                            return Err(HostError::FailedPrecondition(format!(
                                "repo_locked_by_agent: repository '{workspace_repo_id}' is write-locked by attempt '{attempt_id}'{conv_suffix}"
                            )));
                        }

                        self.execute_reserved_write_and_commit(
                            &ws_db,
                            &workspace_id,
                            &command_id,
                            &payload_hash,
                            normalized_ref,
                            &repo_root,
                            &rel_components,
                            &req.content,
                            expected_sha.as_deref(),
                            new_sha,
                            pending,
                            &session_id,
                            &workspace_repo_id,
                        )
                    },
                ),
                ParsedFileTarget::WorkspaceRepoById {
                    normalized_ref,
                    workspace_repo_id,
                    rel_components,
                } => self.save_workspace_repo_file(
                    &ws_db,
                    &workspace_id,
                    &workspace_repo_id,
                    &command_id,
                    &payload_hash,
                    normalized_ref,
                    &rel_components,
                    &req.content,
                    expected_sha.as_deref(),
                    new_sha,
                ),
                ParsedFileTarget::WorkspaceRepoByPath {
                    normalized_ref,
                    repo_name,
                    repo_rel_components,
                } => {
                    // When recovering a pending path-addressed save, stay bound to the immutable
                    // `workspace_repo_id` that received the original reservation rather than
                    // re-resolving `repo_name` (which could now point to a different repo).
                    let workspace_repo_id = match initial_pending_repo_id {
                        Some(orig_id) => orig_id,
                        None => resolve_active_repo_id_by_name(&ws_db, &repo_name)?,
                    };
                    self.save_workspace_repo_file(
                        &ws_db,
                        &workspace_id,
                        &workspace_repo_id,
                        &command_id,
                        &payload_hash,
                        normalized_ref,
                        &repo_rel_components,
                        &req.content,
                        expected_sha.as_deref(),
                        new_sha,
                    )
                }
                ParsedFileTarget::WorkspaceRootOther {
                    normalized_ref,
                    rel_components,
                } => self.with_workspace_root_lock(&workspace_id, || {
                    let receipt_state =
                        lookup_save_receipt_state(&ws_db, &command_id, &payload_hash)?;
                    if let SaveReceiptLookup::Committed(resp) = receipt_state {
                        return Ok(resp);
                    }
                    let pending = match receipt_state {
                        SaveReceiptLookup::Pending(p) => Some(p),
                        SaveReceiptLookup::None => None,
                        SaveReceiptLookup::Committed(_) => unreachable!(),
                    };
                    let root_dir = ws_db.workspace_dir().to_path_buf();
                    self.execute_reserved_write_and_commit(
                        &ws_db,
                        &workspace_id,
                        &command_id,
                        &payload_hash,
                        normalized_ref,
                        &root_dir,
                        &rel_components,
                        &req.content,
                        expected_sha.as_deref(),
                        new_sha,
                        pending,
                        "",
                        "",
                    )
                }),
            }
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn save_workspace_repo_file(
        &self,
        ws_db: &WorkspaceDb,
        workspace_id: &str,
        workspace_repo_id: &str,
        command_id: &str,
        payload_hash: &str,
        normalized_ref: WorkspaceFileRef,
        rel_components: &[String],
        content: &[u8],
        expected_sha: Option<&str>,
        new_sha: String,
    ) -> Result<SaveFileResponse, HostError> {
        self.workspaces
            .with_repo_locks(workspace_id, &[workspace_repo_id.to_owned()], || {
                let receipt_state = lookup_save_receipt_state(ws_db, command_id, payload_hash)?;
                if let SaveReceiptLookup::Committed(resp) = receipt_state {
                    return Ok(resp);
                }
                let pending = match receipt_state {
                    SaveReceiptLookup::Pending(p) => Some(p),
                    SaveReceiptLookup::None => None,
                    SaveReceiptLookup::Committed(_) => unreachable!(),
                };
                // Re-verify `removed_at_ms IS NULL` inside `workspace_repo_locks` so a concurrent
                // `RemoveWorkspaceRepo` cannot have deleted `<ws>/repos/<repo>` underneath us,
                // and bind `root_dir` to `<ws>/<discovery_rel_path>` so `atomic_write_file` can
                // never recreate a removed repo directory.
                let discovery_rel_path =
                    load_active_repo_discovery_rel_path(ws_db, workspace_repo_id)?;
                let root_dir = ws_db.workspace_dir().join(discovery_rel_path);
                self.execute_reserved_write_and_commit(
                    ws_db,
                    workspace_id,
                    command_id,
                    payload_hash,
                    normalized_ref,
                    &root_dir,
                    rel_components,
                    content,
                    expected_sha,
                    new_sha,
                    pending,
                    "",
                    workspace_repo_id,
                )
            })
    }

    /// Reserves `command_id` durably in `workspace.db.command_receipts` (`status = "pending"`)
    /// BEFORE writing to disk, preventing any concurrent RPC sharing `command_receipts` from
    /// claiming the same `command_id` after preflight, and enabling idempotent recovery if a
    /// crash or DB failure happens between atomic disk rename and receipt finalization.
    #[allow(clippy::too_many_arguments)]
    fn execute_reserved_write_and_commit(
        &self,
        ws_db: &WorkspaceDb,
        workspace_id: &str,
        command_id: &str,
        payload_hash: &str,
        normalized_ref: WorkspaceFileRef,
        root_dir: &Path,
        rel_components: &[String],
        content: &[u8],
        expected_sha: Option<&str>,
        new_sha: String,
        pending: Option<StoredSaveFileReceipt>,
        hook_session_id: &str,
        hook_repo_id: &str,
    ) -> Result<SaveFileResponse, HostError> {
        let target_path = resolve_writable_file_path(ws_db, root_dir, rel_components)?;
        let current_sha = read_existing_sha_on_disk(&target_path)?;
        let resolved_repo_id = (!hook_repo_id.is_empty()).then(|| hook_repo_id.to_owned());

        if let Some(pending_receipt) = pending {
            if pending_receipt.resolved_workspace_repo_id != resolved_repo_id {
                return Err(HostError::FailedPrecondition(
                    "pending save_file belongs to a different repository instance".to_owned(),
                ));
            }
            // Recovering a previously reserved save:
            if current_sha.as_deref() == Some(new_sha.as_str()) {
                // Disk write already landed before the previous failure/crash -> finalize only.
                return self.finalize_pending_save_receipt(
                    ws_db,
                    workspace_id,
                    command_id,
                    normalized_ref,
                    new_sha,
                    hook_session_id,
                    hook_repo_id,
                );
            }
            if current_sha != pending_receipt.previous_sha256 {
                return Err(HostError::FailedPrecondition(format!(
                    "content_sha256_conflict: file changed on disk during save recovery (expected {:?}, actual {:?})",
                    pending_receipt.previous_sha256, current_sha
                )));
            }
        } else {
            verify_expected_sha(current_sha.as_deref(), expected_sha)?;
            // Atomically reserve `command_id` in `workspace.db.command_receipts` BEFORE mutating
            // disk so any competing RPC (e.g., `UpdateSessionState` with the same `command_id`)
            // is strictly serialized via SQLite's PRIMARY KEY constraint.
            let pending_record = StoredSaveFileReceipt {
                status: "pending".to_owned(),
                content_sha256: new_sha.clone(),
                previous_sha256: current_sha.clone(),
                resolved_workspace_repo_id: resolved_repo_id.clone(),
                workspace_id: normalized_ref.workspace_id.clone(),
                scope: normalized_ref.scope,
                session_id: normalized_ref.session_id.clone(),
                workspace_repo_id: normalized_ref.workspace_repo_id.clone(),
                rel_path: normalized_ref.rel_path.clone(),
            };
            let pending_json = serde_json::to_string(&pending_record)?;
            let existing = ws_db.with_tx(|tx| {
                if let Some(existing_json) =
                    lookup_receipt(tx, command_id, "save_file", payload_hash)?
                {
                    let stored: StoredSaveFileReceipt = serde_json::from_str(&existing_json)?;
                    return Ok(Some(stored));
                }
                insert_receipt(tx, command_id, "save_file", payload_hash, &pending_json)?;
                Ok(None)
            })?;
            if let Some(stored) = existing {
                if stored.status == "committed" {
                    return Ok(stored_to_dedup_response(stored));
                }
                if stored.resolved_workspace_repo_id != resolved_repo_id {
                    return Err(HostError::FailedPrecondition(
                        "pending save_file belongs to a different repository instance".to_owned(),
                    ));
                }
                if current_sha.as_deref() == Some(new_sha.as_str()) {
                    return self.finalize_pending_save_receipt(
                        ws_db,
                        workspace_id,
                        command_id,
                        normalized_ref,
                        new_sha,
                        hook_session_id,
                        hook_repo_id,
                    );
                }
            }
        }

        if let Some(hook) = self.test_hooks().and_then(|h| h.before_save_write.clone()) {
            hook(hook_session_id, hook_repo_id, &normalized_ref.rel_path);
        }

        if let Err(err) = atomic_write_file(root_dir, rel_components, content) {
            // If the disk write failed without landing `new_sha`, clean up the pending
            // reservation so the caller can fix the issue or retry cleanly.
            if read_existing_sha_on_disk(&target_path)
                .ok()
                .flatten()
                .as_deref()
                != Some(new_sha.as_str())
            {
                let _ = ws_db.with_tx(|tx| {
                    tx.execute(
                        "DELETE FROM command_receipts
                         WHERE command_id = ?1 AND command_kind = 'save_file'
                           AND json_extract(response_json, '$.status') = 'pending'",
                        params![command_id],
                    )?;
                    Ok(())
                });
            }
            return Err(err);
        }

        self.finalize_pending_save_receipt(
            ws_db,
            workspace_id,
            command_id,
            normalized_ref,
            new_sha,
            hook_session_id,
            hook_repo_id,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn finalize_pending_save_receipt(
        &self,
        ws_db: &WorkspaceDb,
        workspace_id: &str,
        command_id: &str,
        normalized_ref: WorkspaceFileRef,
        content_sha256: String,
        hook_session_id: &str,
        hook_repo_id: &str,
    ) -> Result<SaveFileResponse, HostError> {
        if let Some(hook) = self.test_hooks().and_then(|h| h.before_save_commit.clone()) {
            hook(hook_session_id, hook_repo_id, &normalized_ref.rel_path)?;
        }

        let stored = StoredSaveFileReceipt {
            status: "committed".to_owned(),
            content_sha256: content_sha256.clone(),
            previous_sha256: None,
            resolved_workspace_repo_id: (!hook_repo_id.is_empty()).then(|| hook_repo_id.to_owned()),
            workspace_id: normalized_ref.workspace_id.clone(),
            scope: normalized_ref.scope,
            session_id: normalized_ref.session_id.clone(),
            workspace_repo_id: normalized_ref.workspace_repo_id.clone(),
            rel_path: normalized_ref.rel_path.clone(),
        };
        let stored_json = serde_json::to_string(&stored)?;
        let event_payload = json!({
            "workspace_id": normalized_ref.workspace_id,
            "scope": normalized_ref.scope,
            "session_id": normalized_ref.session_id,
            "workspace_repo_id": normalized_ref.workspace_repo_id,
            "rel_path": normalized_ref.rel_path,
            "content_sha256": content_sha256,
        });

        ws_db.with_tx_post_commit(
            |tx| {
                let updated = tx.execute(
                    "UPDATE command_receipts
                     SET response_json = ?1
                     WHERE command_id = ?2 AND command_kind = 'save_file'",
                    params![stored_json, command_id],
                )?;
                if updated == 0 {
                    return Err(HostError::Internal(anyhow::anyhow!(
                        "missing pending save_file receipt for command_id '{command_id}'"
                    )));
                }
                let evt = append_stream_event(
                    tx,
                    &format!("workspace:{workspace_id}"),
                    "file_saved",
                    &event_payload,
                )?;
                Ok(evt)
            },
            |evt| {
                self.events.publish_workspace(workspace_id, evt.clone());
                Ok(())
            },
        )?;

        Ok(SaveFileResponse {
            file_ref: Some(normalized_ref),
            content_sha256,
            deduplicated: false,
        })
    }
}

struct SessionRepoFileState {
    cleanup_phase: String,
    canonical_rel_path: String,
    checkout_phase: String,
    locked_by_attempt_id: Option<String>,
    locked_by_conversation_id: Option<String>,
}

fn load_active_repo_discovery_rel_path(
    ws_db: &WorkspaceDb,
    workspace_repo_id: &str,
) -> Result<String, HostError> {
    let discovery_rel_path: Option<String> = ws_db.with_conn(|conn| {
        conn.query_row(
            "SELECT discovery_rel_path
             FROM workspace_repos
             WHERE workspace_repo_id = ?1 AND removed_at_ms IS NULL",
            params![workspace_repo_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(HostError::from)
    })?;
    discovery_rel_path.ok_or_else(|| {
        HostError::NotFound(format!(
            "active workspace repository '{workspace_repo_id}' was not found"
        ))
    })
}

fn resolve_active_repo_id_by_name(
    ws_db: &WorkspaceDb,
    repo_name: &str,
) -> Result<String, HostError> {
    let row: Option<(String, String)> = ws_db.with_conn(|conn| {
        conn.query_row(
            "SELECT workspace_repo_id, repo_name
             FROM workspace_repos
             WHERE LOWER(repo_name) = LOWER(?1) AND removed_at_ms IS NULL",
            params![repo_name],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(HostError::from)
    })?;
    match row {
        Some((id, exact_name)) if exact_name == repo_name => Ok(id),
        Some((_, exact_name)) => Err(HostError::InvalidArgument(format!(
            "repository name '{repo_name}' must match exact casing '{exact_name}'"
        ))),
        None => Err(HostError::NotFound(format!(
            "active workspace repository '{repo_name}' was not found"
        ))),
    }
}

fn load_session_repo_file_state(
    ws_db: &WorkspaceDb,
    session_id: &str,
    workspace_repo_id: &str,
) -> Result<SessionRepoFileState, HostError> {
    ws_db.with_conn(|conn| {
        let cleanup_phase: Option<String> = conn
            .query_row(
                "SELECT cleanup_phase FROM sessions WHERE session_id = ?1",
                params![session_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(cleanup_phase) = cleanup_phase else {
            return Err(HostError::NotFound(format!(
                "session '{session_id}' was not found"
            )));
        };

        let row: Option<(String, String, Option<String>, Option<String>)> = conn
            .query_row(
                "SELECT tr.canonical_rel_path, tr.checkout_phase, tr.write_lock_attempt_id, wr.conversation_id
                 FROM session_repos tr
                 LEFT JOIN attempts a ON a.attempt_id = tr.write_lock_attempt_id
                 LEFT JOIN work_requests wr ON wr.request_id = a.request_id
                 WHERE tr.session_id = ?1 AND tr.workspace_repo_id = ?2",
                params![session_id, workspace_repo_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        let Some((
            canonical_rel_path,
            checkout_phase,
            locked_by_attempt_id,
            locked_by_conversation_id,
        )) = row
        else {
            return Err(HostError::NotFound(format!(
                "repository '{workspace_repo_id}' was not found in session '{session_id}'"
            )));
        };

        Ok(SessionRepoFileState {
            cleanup_phase,
            canonical_rel_path,
            checkout_phase,
            locked_by_attempt_id,
            locked_by_conversation_id,
        })
    })
}

fn stored_to_dedup_response(stored: StoredSaveFileReceipt) -> SaveFileResponse {
    SaveFileResponse {
        file_ref: Some(WorkspaceFileRef {
            workspace_id: stored.workspace_id,
            scope: stored.scope,
            session_id: stored.session_id,
            workspace_repo_id: stored.workspace_repo_id,
            rel_path: stored.rel_path,
        }),
        content_sha256: stored.content_sha256,
        deduplicated: true,
    }
}

fn lookup_save_receipt_state(
    ws_db: &WorkspaceDb,
    command_id: &str,
    payload_hash: &str,
) -> Result<SaveReceiptLookup, HostError> {
    let Some(json_str) =
        ws_db.with_conn(|conn| lookup_receipt(conn, command_id, "save_file", payload_hash))?
    else {
        return Ok(SaveReceiptLookup::None);
    };
    let stored: StoredSaveFileReceipt = serde_json::from_str(&json_str)?;
    if stored.status == "pending" {
        Ok(SaveReceiptLookup::Pending(stored))
    } else {
        Ok(SaveReceiptLookup::Committed(stored_to_dedup_response(
            stored,
        )))
    }
}

fn parse_file_target(file_ref: &WorkspaceFileRef) -> Result<ParsedFileTarget, HostError> {
    let scope = FileScope::try_from(file_ref.scope).map_err(|_| {
        HostError::InvalidArgument(format!("invalid FileScope value {}", file_ref.scope))
    })?;
    let workspace_id = require_text(&file_ref.workspace_id, "workspace_id is required")?;
    let rel_components = parse_safe_rel_path(&file_ref.rel_path)?;
    let normalized_rel = rel_components.join("/");

    match scope {
        FileScope::Unspecified => Err(HostError::InvalidArgument(
            "file_ref.scope must be FILE_SCOPE_WORKSPACE_ROOT or FILE_SCOPE_TASK_REPO".to_owned(),
        )),
        FileScope::SessionRepo => {
            let session_id = require_text(
                &file_ref.session_id,
                "session_id is required for FILE_SCOPE_TASK_REPO",
            )?;
            let workspace_repo_id = require_text(
                &file_ref.workspace_repo_id,
                "workspace_repo_id is required for FILE_SCOPE_TASK_REPO",
            )?;
            Ok(ParsedFileTarget::SessionRepo {
                normalized_ref: WorkspaceFileRef {
                    workspace_id: workspace_id.to_owned(),
                    scope: FileScope::SessionRepo as i32,
                    session_id: session_id.to_owned(),
                    workspace_repo_id: workspace_repo_id.to_owned(),
                    rel_path: normalized_rel,
                },
                session_id: session_id.to_owned(),
                workspace_repo_id: workspace_repo_id.to_owned(),
                rel_components,
            })
        }
        FileScope::WorkspaceRoot => {
            if !file_ref.session_id.trim().is_empty() {
                return Err(HostError::InvalidArgument(
                    "session_id must be empty for FILE_SCOPE_WORKSPACE_ROOT".to_owned(),
                ));
            }
            let repo_id_trimmed = file_ref.workspace_repo_id.trim();
            if !repo_id_trimmed.is_empty() {
                return Ok(ParsedFileTarget::WorkspaceRepoById {
                    normalized_ref: WorkspaceFileRef {
                        workspace_id: workspace_id.to_owned(),
                        scope: FileScope::WorkspaceRoot as i32,
                        session_id: String::new(),
                        workspace_repo_id: repo_id_trimmed.to_owned(),
                        rel_path: normalized_rel,
                    },
                    workspace_repo_id: repo_id_trimmed.to_owned(),
                    rel_components,
                });
            }

            let first = rel_components[0].as_str();
            if is_forbidden_workspace_root_entry(first) {
                return Err(HostError::InvalidArgument(format!(
                    "path '{normalized_rel}' is not accessible via FILE_SCOPE_WORKSPACE_ROOT"
                )));
            }

            // Enforce exact casing on `repos/` so case-insensitive filesystems (macOS APFS)
            // cannot bypass `workspace_repo_locks` or active-repo validation via `REPOS/...`.
            if first.eq_ignore_ascii_case("repos") {
                if first != "repos" {
                    return Err(HostError::InvalidArgument(format!(
                        "path '{normalized_rel}' must use lowercase 'repos/' prefix"
                    )));
                }
                if rel_components.len() < 3 {
                    return Err(HostError::InvalidArgument(
                        "workspace repos file path must target a file inside a repository"
                            .to_owned(),
                    ));
                }
                return Ok(ParsedFileTarget::WorkspaceRepoByPath {
                    normalized_ref: WorkspaceFileRef {
                        workspace_id: workspace_id.to_owned(),
                        scope: FileScope::WorkspaceRoot as i32,
                        session_id: String::new(),
                        workspace_repo_id: String::new(),
                        rel_path: normalized_rel,
                    },
                    repo_name: rel_components[1].clone(),
                    repo_rel_components: rel_components[2..].to_vec(),
                });
            }

            Ok(ParsedFileTarget::WorkspaceRootOther {
                normalized_ref: WorkspaceFileRef {
                    workspace_id: workspace_id.to_owned(),
                    scope: FileScope::WorkspaceRoot as i32,
                    session_id: String::new(),
                    workspace_repo_id: String::new(),
                    rel_path: normalized_rel,
                },
                rel_components,
            })
        }
    }
}

fn is_forbidden_workspace_root_entry(first_component: &str) -> bool {
    let lower = first_component.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "sessions" | "pr-checkouts" | "artifacts" | "attachments"
    ) || lower == "workspace.db"
        || lower.starts_with("workspace.db-")
        || lower.starts_with(".devcroft-")
}

/// Validates a relative path while preserving significant leading/trailing whitespace in
/// filename components (valid POSIX filenames such as `" notes.txt"`).
fn parse_safe_rel_path(raw: &str) -> Result<Vec<String>, HostError> {
    if raw.contains('\0') {
        return Err(HostError::InvalidArgument(
            "rel_path must not contain NUL bytes".to_owned(),
        ));
    }
    if raw.is_empty() {
        return Err(HostError::InvalidArgument(
            "rel_path is required".to_owned(),
        ));
    }
    let path = Path::new(raw);
    if path.is_absolute() {
        return Err(HostError::InvalidArgument(
            "rel_path must be relative".to_owned(),
        ));
    }
    let mut parts = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(seg) => {
                let s = seg.to_str().ok_or_else(|| {
                    HostError::InvalidArgument("rel_path must be valid UTF-8".to_owned())
                })?;
                if s.eq_ignore_ascii_case(".git") {
                    return Err(HostError::InvalidArgument(
                        "access to .git internals is not allowed".to_owned(),
                    ));
                }
                parts.push(s.to_owned());
            }
            Component::ParentDir
            | Component::RootDir
            | Component::Prefix(_)
            | Component::CurDir => {
                return Err(HostError::InvalidArgument(format!(
                    "rel_path '{raw}' contains disallowed path components"
                )));
            }
        }
    }
    if parts.is_empty() {
        return Err(HostError::InvalidArgument(
            "rel_path is required".to_owned(),
        ));
    }
    Ok(parts)
}

fn ensure_root_dir_safe(ws_db: &WorkspaceDb, root_dir: &Path) -> Result<(), HostError> {
    let ws_dir = ws_db.workspace_dir();
    let rel = root_dir
        .strip_prefix(ws_dir)
        .map_err(|_| HostError::InvalidArgument("target root escapes workspace".to_owned()))?;
    let mut cur = ws_dir.to_path_buf();
    let ws_meta = fs::symlink_metadata(&cur).map_err(|err| {
        HostError::FailedPrecondition(format!("workspace directory unavailable: {err}"))
    })?;
    if !ws_meta.is_dir() {
        return Err(HostError::FailedPrecondition(
            "workspace root is not a real directory".to_owned(),
        ));
    }
    for comp in rel.components() {
        let Component::Normal(seg) = comp else {
            return Err(HostError::InvalidArgument(
                "invalid root directory path".to_owned(),
            ));
        };
        cur.push(seg);
        let meta = match fs::symlink_metadata(&cur) {
            Ok(meta) => meta,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Err(HostError::NotFound(format!(
                    "target root directory '{}' does not exist",
                    rel.display()
                )));
            }
            Err(err) => return Err(HostError::from(err)),
        };
        if !meta.is_dir() {
            return Err(HostError::InvalidArgument(format!(
                "path component '{}' is not a real directory",
                seg.to_string_lossy()
            )));
        }
    }
    Ok(())
}

fn resolve_existing_entry_path(
    ws_db: &WorkspaceDb,
    root_dir: &Path,
    rel_components: &[String],
) -> Result<PathBuf, HostError> {
    ensure_root_dir_safe(ws_db, root_dir)?;
    let mut cur = root_dir.to_path_buf();
    let (parents, name) = rel_components.split_at(rel_components.len() - 1);
    for seg in parents {
        cur.push(seg);
        let meta = match fs::symlink_metadata(&cur) {
            Ok(meta) => meta,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Err(HostError::NotFound(format!(
                    "path '{}' was not found",
                    rel_components.join("/")
                )));
            }
            Err(err) => return Err(HostError::from(err)),
        };
        if meta.file_type().is_symlink() {
            return Err(HostError::InvalidArgument(format!(
                "refusing to traverse symlink at '{seg}'"
            )));
        }
        if !meta.is_dir() {
            return Err(HostError::NotFound(format!(
                "path '{}' was not found",
                rel_components.join("/")
            )));
        }
    }
    cur.push(&name[0]);
    let meta = match fs::symlink_metadata(&cur) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Err(HostError::NotFound(format!(
                "path '{}' was not found",
                rel_components.join("/")
            )));
        }
        Err(err) => return Err(HostError::from(err)),
    };
    if meta.file_type().is_symlink() {
        return Err(HostError::InvalidArgument(format!(
            "refusing to modify symlink '{}'",
            rel_components.join("/")
        )));
    }
    Ok(cur)
}

fn ensure_safe_parent_dirs(root_dir: &Path, parents: &[String]) -> Result<PathBuf, HostError> {
    let mut cur = root_dir.to_path_buf();
    for seg in parents {
        cur.push(seg);
        match fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(HostError::InvalidArgument(format!(
                        "refusing to traverse symlink at '{seg}'"
                    )));
                }
                if !meta.is_dir() {
                    return Err(HostError::InvalidArgument(format!(
                        "parent component '{seg}' is not a directory"
                    )));
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                fs::create_dir(&cur)?;
            }
            Err(err) => return Err(HostError::from(err)),
        }
    }
    Ok(cur)
}

fn resolve_existing_file_path(
    ws_db: &WorkspaceDb,
    root_dir: &Path,
    rel_components: &[String],
) -> Result<PathBuf, HostError> {
    ensure_root_dir_safe(ws_db, root_dir)?;
    let mut cur = root_dir.to_path_buf();
    let (parents, file_name) = rel_components.split_at(rel_components.len() - 1);
    for seg in parents {
        cur.push(seg);
        let meta = match fs::symlink_metadata(&cur) {
            Ok(meta) => meta,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Err(HostError::NotFound(format!(
                    "file '{}' was not found",
                    rel_components.join("/")
                )));
            }
            Err(err) => return Err(HostError::from(err)),
        };
        if meta.file_type().is_symlink() {
            return Err(HostError::InvalidArgument(format!(
                "refusing to traverse symlink at '{seg}'"
            )));
        }
        if !meta.is_dir() {
            return Err(HostError::NotFound(format!(
                "file '{}' was not found",
                rel_components.join("/")
            )));
        }
    }
    cur.push(&file_name[0]);
    let meta = match fs::symlink_metadata(&cur) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Err(HostError::NotFound(format!(
                "file '{}' was not found",
                rel_components.join("/")
            )));
        }
        Err(err) => return Err(HostError::from(err)),
    };
    if meta.file_type().is_symlink() {
        return Err(HostError::InvalidArgument(format!(
            "refusing to read symlink '{}'",
            rel_components.join("/")
        )));
    }
    if !meta.is_file() {
        return Err(HostError::InvalidArgument(format!(
            "path '{}' is not a regular file",
            rel_components.join("/")
        )));
    }
    Ok(cur)
}

fn resolve_writable_file_path(
    ws_db: &WorkspaceDb,
    root_dir: &Path,
    rel_components: &[String],
) -> Result<PathBuf, HostError> {
    ensure_root_dir_safe(ws_db, root_dir)?;
    let mut cur = root_dir.to_path_buf();
    let (parents, file_name) = rel_components.split_at(rel_components.len() - 1);
    for seg in parents {
        cur.push(seg);
        match fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(HostError::InvalidArgument(format!(
                        "refusing to traverse symlink at '{seg}'"
                    )));
                }
                if !meta.is_dir() {
                    return Err(HostError::InvalidArgument(format!(
                        "parent path '{seg}' is not a directory"
                    )));
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                // Missing ancestor directories will be created safely during write.
            }
            Err(err) => return Err(HostError::from(err)),
        }
    }
    cur.push(&file_name[0]);
    match fs::symlink_metadata(&cur) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(HostError::InvalidArgument(format!(
                    "refusing to overwrite symlink '{}'",
                    rel_components.join("/")
                )));
            }
            if !meta.is_file() {
                return Err(HostError::InvalidArgument(format!(
                    "target path '{}' is not a regular file",
                    rel_components.join("/")
                )));
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(HostError::from(err)),
    }
    Ok(cur)
}

fn read_regular_file_nofollow(path: &Path) -> Result<Vec<u8>, HostError> {
    let mut buf = Vec::new();
    open_regular_file_nofollow(path)?.read_to_end(&mut buf)?;
    Ok(buf)
}

fn open_regular_file_nofollow(path: &Path) -> Result<File, HostError> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|err| match err.kind() {
            io::ErrorKind::NotFound => HostError::NotFound("file was not found".to_owned()),
            _ if err.raw_os_error() == Some(libc::ELOOP) => {
                HostError::InvalidArgument("refusing to follow symlink".to_owned())
            }
            _ => HostError::from(err),
        })?;
    if !file.metadata()?.is_file() {
        return Err(HostError::InvalidArgument(
            "path is not a regular file".to_owned(),
        ));
    }
    Ok(file)
}

fn read_existing_sha_on_disk(target_path: &Path) -> Result<Option<String>, HostError> {
    match read_regular_file_nofollow(target_path) {
        Ok(bytes) => Ok(Some(sha256_hex(&bytes))),
        Err(HostError::NotFound(_)) => Ok(None),
        Err(err) => Err(err),
    }
}

fn normalize_expected_sha(raw: &str) -> Result<Option<String>, HostError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.len() != 64 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(HostError::InvalidArgument(
            "expected_content_sha256 must be a 64-character hex SHA-256 digest".to_owned(),
        ));
    }
    Ok(Some(trimmed.to_ascii_lowercase()))
}

fn verify_expected_sha(
    actual_sha: Option<&str>,
    expected_sha: Option<&str>,
) -> Result<(), HostError> {
    let Some(expected) = expected_sha else {
        return Ok(());
    };
    let Some(actual) = actual_sha else {
        return Err(HostError::FailedPrecondition(format!(
            "content_sha256_conflict: file does not exist on disk (expected {expected})"
        )));
    };
    if actual != expected {
        return Err(HostError::FailedPrecondition(format!(
            "content_sha256_conflict: file changed on disk (expected {expected}, actual {actual})"
        )));
    }
    Ok(())
}

fn atomic_write_file(
    root_dir: &Path,
    rel_components: &[String],
    content: &[u8],
) -> Result<(), HostError> {
    let mut parent = root_dir.to_path_buf();
    let (parents, file_name) = rel_components.split_at(rel_components.len() - 1);
    for seg in parents {
        parent.push(seg);
        match fs::symlink_metadata(&parent) {
            Ok(meta) => {
                if meta.file_type().is_symlink() || !meta.is_dir() {
                    return Err(HostError::InvalidArgument(format!(
                        "parent '{seg}' is not a real directory"
                    )));
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                fs::create_dir(&parent)
                    .with_context(|| format!("create parent directory {}", parent.display()))?;
            }
            Err(err) => return Err(HostError::from(err)),
        }
    }

    let target = parent.join(&file_name[0]);
    let existing_mode = match fs::symlink_metadata(&target) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_file() {
                return Err(HostError::InvalidArgument(format!(
                    "target '{}' is not a regular file",
                    rel_components.join("/")
                )));
            }
            Some(meta.permissions().mode())
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => return Err(HostError::from(err)),
    };

    let mut tmp = tempfile::Builder::new()
        .prefix(".devcroft-save-")
        .tempfile_in(&parent)
        .with_context(|| format!("create temp file in {}", parent.display()))?;
    tmp.write_all(content)
        .with_context(|| format!("write temp file for {}", target.display()))?;
    tmp.as_file()
        .sync_all()
        .with_context(|| format!("fsync temp file for {}", target.display()))?;
    let mode = existing_mode.unwrap_or(0o644);
    fs::set_permissions(tmp.path(), fs::Permissions::from_mode(mode))
        .with_context(|| format!("set permissions on temp file for {}", target.display()))?;
    tmp.persist(&target).map_err(|err| {
        HostError::Internal(anyhow::anyhow!(
            "persist {}: {}",
            target.display(),
            err.error
        ))
    })?;
    if let Ok(dir) = File::open(&parent) {
        let _ = dir.sync_all();
    }
    Ok(())
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    format!("{digest:x}")
}

fn is_skipped_list_dir(name: &str) -> bool {
    matches!(
        name,
        ".git" | "node_modules" | "target" | ".next" | "dist" | "build" | "__pycache__" | ".venv"
    )
}

fn walk_safe_files(
    ws_db: &WorkspaceDb,
    root_dir: &Path,
    prefix_components: &[String],
    max_entries: usize,
    filter_workspace_root_entries: bool,
    query_lower: Option<&str>,
) -> Result<(Vec<FileEntry>, bool), HostError> {
    ensure_root_dir_safe(ws_db, root_dir)?;
    let mut start_dir = root_dir.to_path_buf();
    for seg in prefix_components {
        if filter_workspace_root_entries && is_forbidden_workspace_root_entry(seg) {
            return Err(HostError::InvalidArgument(format!(
                "path '{}' is not accessible via FILE_SCOPE_WORKSPACE_ROOT",
                prefix_components.join("/")
            )));
        }
        start_dir.push(seg);
        let meta = match fs::symlink_metadata(&start_dir) {
            Ok(meta) => meta,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Ok((Vec::new(), false));
            }
            Err(err) => return Err(HostError::from(err)),
        };
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(HostError::InvalidArgument(format!(
                "prefix '{}' is not a real directory",
                prefix_components.join("/")
            )));
        }
    }

    let mut entries = Vec::new();
    let mut truncated = false;
    let mut stack: Vec<(PathBuf, String, bool)> = vec![(
        start_dir,
        prefix_components.join("/"),
        prefix_components.is_empty(),
    )];

    while let Some((dir, rel_prefix, at_root)) = stack.pop() {
        let read_dir = match fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(err) => return Err(HostError::from(err)),
        };
        let mut children: Vec<(String, PathBuf)> = Vec::new();
        for entry in read_dir {
            let entry = entry.map_err(HostError::from)?;
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if is_skipped_list_dir(&name) {
                continue;
            }
            if at_root
                && filter_workspace_root_entries
                && (is_forbidden_workspace_root_entry(&name) || name.eq_ignore_ascii_case("repos"))
            {
                continue;
            }
            children.push((name, entry.path()));
        }
        children.sort_by(|a, b| a.0.cmp(&b.0));

        let mut subdirs = Vec::new();
        let mut saw_child = false;
        for (name, path) in children {
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            let rel_path = if rel_prefix.is_empty() {
                name
            } else {
                format!("{rel_prefix}/{name}")
            };
            if meta.is_dir() {
                saw_child = true;
                subdirs.push((path, rel_path, false));
            } else if meta.is_file() {
                saw_child = true;
                if let Some(q) = query_lower
                    && !rel_path.to_ascii_lowercase().contains(q)
                {
                    continue;
                }
                if entries.len() >= max_entries {
                    truncated = true;
                    break;
                }
                entries.push(FileEntry {
                    rel_path,
                    is_dir: false,
                    size_bytes: meta.len() as i64,
                });
            }
        }
        if truncated {
            break;
        }
        if !saw_child && !rel_prefix.is_empty() {
            let matches_query = query_lower
                .map(|q| rel_prefix.to_ascii_lowercase().contains(q))
                .unwrap_or(true);
            if matches_query {
                if entries.len() >= max_entries {
                    truncated = true;
                    break;
                }
                entries.push(FileEntry {
                    rel_path: rel_prefix,
                    is_dir: true,
                    size_bytes: 0,
                });
            }
        }
        for sub in subdirs.into_iter().rev() {
            stack.push(sub);
        }
    }

    entries.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    Ok((entries, truncated))
}
