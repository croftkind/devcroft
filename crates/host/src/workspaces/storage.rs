use std::time::Duration;

use tokio::sync::Notify;

use super::*;

pub(crate) const DEFAULT_MERGED_PR_GRACE_HOURS: i32 = 24;
pub(crate) const DEFAULT_IDLE_DAYS: i32 = 14;
pub(crate) const DEFAULT_PR_CHECKOUT_IDLE_DAYS: i32 = 14;
const CLEANABLE_BUILD_DIR_NAMES: &[&str] = &[
    "target",
    "node_modules",
    ".next",
    ".nuxt",
    ".astro",
    ".turbo",
    ".parcel-cache",
    ".vite",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    ".gradle",
    "zig-out",
    ".zig-cache",
];
const MAX_BUILD_DIR_SEARCH_DEPTH: usize = 3;

pub(crate) fn default_cleanup_policy() -> WorkspaceCleanupPolicy {
    WorkspaceCleanupPolicy {
        auto_archive_merged_prs: false,
        merged_pr_grace_hours: DEFAULT_MERGED_PR_GRACE_HOURS,
        auto_archive_idle_enabled: false,
        idle_days: DEFAULT_IDLE_DAYS,
        prune_stale_pr_checkouts_enabled: true,
        pr_checkout_idle_days: DEFAULT_PR_CHECKOUT_IDLE_DAYS,
        updated_at_ms: 0,
    }
}

pub(crate) fn load_cleanup_policy(conn: &Connection) -> Result<WorkspaceCleanupPolicy, HostError> {
    let row = conn
        .query_row(
            "SELECT auto_archive_merged_prs, merged_pr_grace_hours,
                    auto_archive_idle_enabled, idle_days,
                    prune_stale_pr_checkouts_enabled, pr_checkout_idle_days,
                    updated_at_ms
             FROM workspace_cleanup_policies
             LIMIT 1",
            [],
            |r| {
                Ok(WorkspaceCleanupPolicy {
                    auto_archive_merged_prs: r.get(0)?,
                    merged_pr_grace_hours: r.get(1)?,
                    auto_archive_idle_enabled: r.get(2)?,
                    idle_days: r.get(3)?,
                    prune_stale_pr_checkouts_enabled: r.get(4)?,
                    pr_checkout_idle_days: r.get(5)?,
                    updated_at_ms: r.get(6)?,
                })
            },
        )
        .optional()?;
    Ok(row.unwrap_or_else(default_cleanup_policy))
}

/// Recursively measures allocated disk usage under `path` without following symlinks.
/// Deduplicates internal hardlinks by `(dev, ino)` on Unix and uses allocated block counts
/// (`st_blocks * 512`) so sparse files are reported accurately.
pub(crate) fn measure_dir_bytes(path: &Path) -> i64 {
    let mut seen_inodes = HashSet::<(u64, u64)>::new();
    let total = measure_path_bytes_inner(path, &mut seen_inodes);
    total.min(i64::MAX as u64) as i64
}

fn measure_path_bytes_inner(path: &Path, seen_inodes: &mut HashSet<(u64, u64)>) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.file_type().is_symlink() {
        return 0;
    }
    if meta.is_file() {
        return file_allocated_bytes(&meta, seen_inodes);
    }
    if !meta.is_dir() {
        return 0;
    }
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        total = total.saturating_add(measure_path_bytes_inner(&entry.path(), seen_inodes));
    }
    total
}

#[cfg(unix)]
fn file_allocated_bytes(meta: &fs::Metadata, seen_inodes: &mut HashSet<(u64, u64)>) -> u64 {
    use std::os::unix::fs::MetadataExt;
    if meta.nlink() > 1 && !seen_inodes.insert((meta.dev(), meta.ino())) {
        return 0;
    }
    meta.blocks().saturating_mul(512)
}

#[cfg(not(unix))]
fn file_allocated_bytes(meta: &fs::Metadata, _seen_inodes: &mut HashSet<(u64, u64)>) -> u64 {
    meta.len()
}

fn is_cleanable_build_dir_name(name: &str) -> bool {
    CLEANABLE_BUILD_DIR_NAMES.contains(&name)
}

fn is_gitignored_and_untracked_dir(repo_path: &Path, rel_dir: &str) -> bool {
    let ignored = GitCmd::at(repo_path)
        .with_operands(&["check-ignore", "-q"], [rel_dir])
        .status()
        .is_ok_and(|s| s.success());
    if !ignored {
        return false;
    }
    let tracked = GitCmd::at(repo_path)
        .with_operands(&["--literal-pathspecs", "ls-files"], [rel_dir])
        .output();
    match tracked {
        Ok(out) => out.status.success() && out.stdout.is_empty(),
        Err(_) => false,
    }
}

fn find_cleanable_build_dirs(repo_path: &Path) -> Vec<(PathBuf, String)> {
    if !fs::symlink_metadata(repo_path).is_ok_and(|m| m.is_dir()) {
        return Vec::new();
    }
    if !repo_path.join(".git").exists() {
        return Vec::new();
    }
    let mut results = Vec::new();
    collect_cleanable_build_dirs(repo_path, Path::new(""), 0, &mut results);
    results.sort_by(|a, b| a.1.cmp(&b.1));
    results
}

fn collect_cleanable_build_dirs(
    repo_root: &Path,
    rel: &Path,
    depth: usize,
    out: &mut Vec<(PathBuf, String)>,
) {
    if depth >= MAX_BUILD_DIR_SEARCH_DEPTH {
        return;
    }
    let current = if rel.as_os_str().is_empty() {
        repo_root.to_path_buf()
    } else {
        repo_root.join(rel)
    };
    let Ok(entries) = fs::read_dir(&current) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() || !ft.is_dir() {
            continue;
        }
        let file_name = entry.file_name();
        let name = file_name.to_string_lossy();
        if name == ".git" {
            continue;
        }
        let child_rel = if rel.as_os_str().is_empty() {
            PathBuf::from(&file_name)
        } else {
            rel.join(&file_name)
        };
        if is_cleanable_build_dir_name(&name) {
            let rel_str = child_rel.to_string_lossy().replace('\\', "/");
            if is_gitignored_and_untracked_dir(repo_root, &rel_str) {
                let abs = entry.path();
                out.push((abs, rel_str));
            }
            // Never recurse inside a build artifact directory.
            continue;
        }
        collect_cleanable_build_dirs(repo_root, &child_rel, depth + 1, out);
    }
}

struct SessionRepoStorageRow {
    workspace_repo_id: String,
    repo_name: String,
    canonical_rel_path: String,
    base_oid: String,
    checkout_phase: String,
}

struct SessionActivityInfo {
    session_id: String,
    title: String,
    cleanup_phase: String,
    session_rel_path: String,
    last_activity_ms: i64,
    pr_status: String,
    latest_pr_updated_ms: i64,
    repos: Vec<SessionRepoStorageRow>,
}

fn load_active_sessions_for_storage(
    conn: &Connection,
) -> Result<Vec<SessionActivityInfo>, HostError> {
    let mut stmt = conn.prepare(
        "SELECT s.session_id, s.title, s.cleanup_phase, s.session_rel_path,
                MAX(
                    s.updated_at_ms,
                    COALESCE((SELECT MAX(c.updated_at_ms) FROM conversations c WHERE c.session_id = s.session_id), 0),
                    COALESCE((
                        SELECT MAX(COALESCE(a.completed_at_ms, a.created_at_ms))
                        FROM attempts a
                        JOIN work_requests w ON w.request_id = a.request_id
                        JOIN conversations c ON c.conversation_id = w.conversation_id
                        WHERE c.session_id = s.session_id
                    ), 0)
                )
         FROM sessions s
         WHERE s.cleanup_phase = 'active'
         ORDER BY s.updated_at_ms DESC",
    )?;
    let raw_sessions: Vec<(String, String, String, String, i64)> = stmt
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
    drop(stmt);

    let mut repos_stmt = conn.prepare(
        "SELECT sr.session_id, sr.workspace_repo_id, wr.repo_name,
                sr.canonical_rel_path, sr.base_oid, sr.checkout_phase
         FROM session_repos sr
         JOIN checkout_repos wr ON wr.workspace_repo_id = sr.workspace_repo_id
         ORDER BY wr.repo_name ASC",
    )?;
    let mut repos_by_session: HashMap<String, Vec<SessionRepoStorageRow>> = HashMap::new();
    let mut repo_rows = repos_stmt.query([])?;
    while let Some(row) = repo_rows.next()? {
        let session_id: String = row.get(0)?;
        repos_by_session
            .entry(session_id)
            .or_default()
            .push(SessionRepoStorageRow {
                workspace_repo_id: row.get(1)?,
                repo_name: row.get(2)?,
                canonical_rel_path: row.get(3)?,
                base_oid: row.get(4)?,
                checkout_phase: row.get(5)?,
            });
    }
    drop(repo_rows);
    drop(repos_stmt);

    let mut pr_stmt = conn.prepare(
        "SELECT session_id, state, MAX(updated_at_ms, synced_at_ms)
         FROM pull_requests
         WHERE session_id IS NOT NULL AND session_id != ''",
    )?;
    let mut prs_by_session: HashMap<String, Vec<(String, i64)>> = HashMap::new();
    let mut pr_rows = pr_stmt.query([])?;
    while let Some(row) = pr_rows.next()? {
        let session_id: String = row.get(0)?;
        prs_by_session
            .entry(session_id)
            .or_default()
            .push((row.get(1)?, row.get(2)?));
    }
    drop(pr_rows);
    drop(pr_stmt);

    let mut out = Vec::with_capacity(raw_sessions.len());
    for (session_id, title, cleanup_phase, session_rel_path, last_activity_ms) in raw_sessions {
        let prs = prs_by_session.remove(&session_id).unwrap_or_default();
        let (pr_status, latest_pr_updated_ms) = summarize_session_pr_state(&prs);
        let repos = repos_by_session.remove(&session_id).unwrap_or_default();
        out.push(SessionActivityInfo {
            session_id,
            title,
            cleanup_phase,
            session_rel_path,
            last_activity_ms,
            pr_status,
            latest_pr_updated_ms,
            repos,
        });
    }
    Ok(out)
}

fn summarize_session_pr_state(prs: &[(String, i64)]) -> (String, i64) {
    if prs.is_empty() {
        return (String::new(), 0);
    }
    let latest_ms = prs.iter().map(|(_, ts)| *ts).max().unwrap_or(0);
    if prs.iter().any(|(state, _)| state == "open") {
        return ("open".to_owned(), latest_ms);
    }
    if prs.iter().any(|(state, _)| state == "merged") {
        return ("merged".to_owned(), latest_ms);
    }
    ("closed".to_owned(), latest_ms)
}

fn count_pr_checkouts(ws_dir: &Path) -> (i32, i64) {
    let root = ws_dir.join("pr-checkouts");
    if !fs::symlink_metadata(&root).is_ok_and(|m| m.is_dir()) {
        return (0, 0);
    }
    let mut count = 0i32;
    let Ok(repo_entries) = fs::read_dir(&root) else {
        return (0, 0);
    };
    for repo_entry in repo_entries.flatten() {
        if !repo_entry.file_type().is_ok_and(|ft| ft.is_dir()) {
            continue;
        }
        if let Ok(pr_entries) = fs::read_dir(repo_entry.path()) {
            for pr_entry in pr_entries.flatten() {
                if pr_entry.file_type().is_ok_and(|ft| ft.is_dir()) {
                    count += 1;
                }
            }
        }
    }
    (count, measure_dir_bytes(&root))
}

fn count_orphaned_session_dirs(ws_dir: &Path, active_ids: &HashSet<&str>) -> i32 {
    let root = ws_dir.join("sessions");
    if !fs::symlink_metadata(&root).is_ok_and(|m| m.is_dir()) {
        return 0;
    }
    let Ok(entries) = fs::read_dir(&root) else {
        return 0;
    };
    let mut count = 0i32;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(id) = name.to_str() else {
            continue;
        };
        if id.starts_with('.') || active_ids.contains(id) {
            continue;
        }
        count += 1;
    }
    count
}

impl WorkspaceManager {
    pub fn update_cleanup_policy(
        &self,
        req: UpdateWorkspaceCleanupPolicyRequest,
    ) -> Result<WorkspaceCleanupPolicy, HostError> {
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let policy = req
            .policy
            .ok_or_else(|| invalid("cleanup policy is required"))?;
        if !(0..=24 * 365).contains(&policy.merged_pr_grace_hours) {
            return Err(invalid(
                "merged_pr_grace_hours must be between 0 and 8760 hours",
            ));
        }
        if !(1..=3650).contains(&policy.idle_days) {
            return Err(invalid("idle_days must be between 1 and 3650 days"));
        }
        if !(1..=3650).contains(&policy.pr_checkout_idle_days) {
            return Err(invalid(
                "pr_checkout_idle_days must be between 1 and 3650 days",
            ));
        }

        let ws_db = self.registry.open(workspace_id)?;
        let now = now_ms();
        let saved = WorkspaceCleanupPolicy {
            auto_archive_merged_prs: policy.auto_archive_merged_prs,
            merged_pr_grace_hours: policy.merged_pr_grace_hours,
            auto_archive_idle_enabled: policy.auto_archive_idle_enabled,
            idle_days: policy.idle_days,
            prune_stale_pr_checkouts_enabled: policy.prune_stale_pr_checkouts_enabled,
            pr_checkout_idle_days: policy.pr_checkout_idle_days,
            updated_at_ms: now,
        };

        ws_db.with_tx_post_commit(
            |tx| {
                tx.execute(
                    "INSERT INTO main.workspace_cleanup_policies (
                         workspace_id, auto_archive_merged_prs, merged_pr_grace_hours,
                         auto_archive_idle_enabled, idle_days,
                         prune_stale_pr_checkouts_enabled, pr_checkout_idle_days, updated_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                     ON CONFLICT(workspace_id) DO UPDATE SET
                         auto_archive_merged_prs = excluded.auto_archive_merged_prs,
                         merged_pr_grace_hours = excluded.merged_pr_grace_hours,
                         auto_archive_idle_enabled = excluded.auto_archive_idle_enabled,
                         idle_days = excluded.idle_days,
                         prune_stale_pr_checkouts_enabled = excluded.prune_stale_pr_checkouts_enabled,
                         pr_checkout_idle_days = excluded.pr_checkout_idle_days,
                         updated_at_ms = excluded.updated_at_ms",
                    params![
                        workspace_id,
                        saved.auto_archive_merged_prs,
                        saved.merged_pr_grace_hours,
                        saved.auto_archive_idle_enabled,
                        saved.idle_days,
                        saved.prune_stale_pr_checkouts_enabled,
                        saved.pr_checkout_idle_days,
                        now,
                    ],
                )?;
                append_stream_event(
                    tx,
                    &format!("workspace:{workspace_id}"),
                    "workspace_cleanup_policy_updated",
                    &json!({ "workspace_id": workspace_id }),
                )
            },
            |evt| {
                self.events.publish_workspace(workspace_id, evt.clone());
                Ok(())
            },
        )?;

        Ok(saved)
    }

    pub fn inspect_workspace_storage(
        &self,
        req: InspectWorkspaceStorageRequest,
    ) -> Result<WorkspaceStorageReport, HostError> {
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let ws_db = self.registry.open(workspace_id)?;
        let ws_dir = ws_db.workspace_dir().to_path_buf();

        let (policy, active_sessions) = ws_db.with_conn(|conn| {
            let policy = load_cleanup_policy(conn)?;
            let sessions = load_active_sessions_for_storage(conn)?;
            Ok((policy, sessions))
        })?;

        let active_id_set: HashSet<&str> = active_sessions
            .iter()
            .map(|s| s.session_id.as_str())
            .collect();
        let orphaned_session_dir_count = count_orphaned_session_dirs(&ws_dir, &active_id_set);
        let discovery_repos_bytes = measure_dir_bytes(&ws_dir.join("repos"));
        let (pr_checkout_count, pr_checkouts_bytes) = count_pr_checkouts(&ws_dir);

        let mut total_session_bytes = 0i64;
        let mut total_build_artifact_bytes = 0i64;
        let mut entries = Vec::with_capacity(active_sessions.len());

        for info in active_sessions {
            let has_active_attempts = ws_db.has_active_attempts_for_session(&info.session_id)?;
            let has_open_terminals = self
                .terminals
                .has_active_for_session(workspace_id, &info.session_id);

            let session_dir = ws_dir.join(&info.session_rel_path);
            let checkout_bytes = if fs::symlink_metadata(&session_dir).is_ok_and(|m| m.is_dir()) {
                measure_dir_bytes(&session_dir)
            } else {
                0
            };

            let mut uncommitted_total = 0i32;
            let mut local_commits_total = 0i32;
            let mut build_artifact_bytes = 0i64;
            let mut build_artifact_dirs = Vec::new();
            let mut ready_repo_count = 0i32;

            for repo in &info.repos {
                if repo.checkout_phase != "ready" {
                    continue;
                }
                ready_repo_count += 1;
                let repo_path = ws_dir.join(&repo.canonical_rel_path);
                if !fs::symlink_metadata(&repo_path).is_ok_and(|m| m.is_dir()) {
                    continue;
                }

                let inspect_repo = || -> Result<(i32, i32), HostError> {
                    inspect_repo_cleanup_warnings(&repo_path, &repo.base_oid).map_err(Into::into)
                };
                let warnings = if has_active_attempts {
                    self.checkout_io_locks
                        .try_with_repo_io_lock(
                            workspace_id,
                            &info.session_id,
                            &repo.workspace_repo_id,
                            inspect_repo,
                        )
                        .transpose()?
                } else {
                    Some(self.checkout_io_locks.with_repo_io_locks(
                        workspace_id,
                        &info.session_id,
                        std::slice::from_ref(&repo.workspace_repo_id),
                        inspect_repo,
                    )?)
                };
                if let Some((uncommitted, local_commits)) = warnings {
                    uncommitted_total = uncommitted_total.saturating_add(uncommitted);
                    local_commits_total = local_commits_total.saturating_add(local_commits);
                }

                for (path, rel_dir) in find_cleanable_build_dirs(&repo_path) {
                    let bytes = measure_dir_bytes(&path);
                    build_artifact_bytes = build_artifact_bytes.saturating_add(bytes);
                    build_artifact_dirs.push(format!("{}/{rel_dir}", repo.repo_name));
                }
            }

            let safe_to_archive = info.cleanup_phase == "active"
                && !has_active_attempts
                && !has_open_terminals
                && uncommitted_total == 0
                && local_commits_total == 0;

            total_session_bytes = total_session_bytes.saturating_add(checkout_bytes);
            total_build_artifact_bytes =
                total_build_artifact_bytes.saturating_add(build_artifact_bytes);

            entries.push(SessionStorageEntry {
                session_id: info.session_id,
                title: info.title,
                cleanup_phase: info.cleanup_phase,
                checkout_bytes,
                build_artifact_bytes,
                checkout_repo_count: ready_repo_count,
                uncommitted_file_count: uncommitted_total,
                local_only_commit_count: local_commits_total,
                has_active_attempts,
                has_open_terminals,
                pr_status: info.pr_status,
                last_activity_ms: info.last_activity_ms,
                safe_to_archive,
                build_artifact_dirs,
            });
        }

        entries.sort_by(|a, b| {
            b.checkout_bytes
                .cmp(&a.checkout_bytes)
                .then_with(|| a.last_activity_ms.cmp(&b.last_activity_ms))
                .then_with(|| a.session_id.cmp(&b.session_id))
        });

        Ok(WorkspaceStorageReport {
            workspace_id: workspace_id.to_owned(),
            total_session_bytes,
            total_build_artifact_bytes,
            pr_checkouts_bytes,
            discovery_repos_bytes,
            pr_checkout_count,
            orphaned_session_dir_count,
            sessions: entries,
            policy: Some(policy),
        })
    }

    pub fn bulk_cleanup_workspace(
        &self,
        req: BulkCleanupWorkspaceRequest,
    ) -> Result<BulkCleanupWorkspaceResponse, HostError> {
        let workspace_id = require_text(&req.workspace_id, "workspace_id is required")?;
        let action =
            BulkCleanupAction::try_from(req.action).unwrap_or(BulkCleanupAction::Unspecified);
        match action {
            BulkCleanupAction::Unspecified => {
                Err(invalid("a bulk cleanup action must be specified"))
            }
            BulkCleanupAction::ArchiveCleanSessions => {
                self.bulk_archive_clean_sessions(workspace_id, &req.session_ids)
            }
            BulkCleanupAction::ArchiveMergedPrSessions => {
                self.bulk_archive_merged_pr_sessions(workspace_id)
            }
            BulkCleanupAction::ArchiveIdleSessions => {
                let ws_db = self.registry.open(workspace_id)?;
                let policy = ws_db.with_conn(load_cleanup_policy)?;
                let idle_days = if req.idle_days > 0 {
                    req.idle_days
                } else {
                    policy.idle_days
                };
                self.bulk_archive_idle_sessions(workspace_id, idle_days, now_ms())
            }
            BulkCleanupAction::CleanBuildArtifacts => {
                self.bulk_clean_build_artifacts(workspace_id, &req.session_ids)
            }
            BulkCleanupAction::PrunePrCheckouts => {
                let ws_db = self.registry.open(workspace_id)?;
                let (pruned, reclaimed_bytes) =
                    crate::pull_requests::prune_pr_checkouts_in_workspace(
                        &ws_db,
                        None,
                        true,
                        now_ms(),
                    )?;
                Ok(BulkCleanupWorkspaceResponse {
                    pruned_pr_checkout_count: pruned as i32,
                    reclaimed_bytes,
                    ..Default::default()
                })
            }
            BulkCleanupAction::RunRetentionSweep => {
                self.run_retention_sweep_for_workspace(workspace_id)
            }
        }
    }

    fn bulk_archive_clean_sessions(
        &self,
        workspace_id: &str,
        explicit_session_ids: &[String],
    ) -> Result<BulkCleanupWorkspaceResponse, HostError> {
        let ws_db = self.registry.open(workspace_id)?;
        let targets: Vec<String> = if explicit_session_ids.is_empty() {
            ws_db.with_conn(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT session_id FROM sessions
                     WHERE cleanup_phase = 'active'
                     ORDER BY updated_at_ms ASC",
                )?;
                let rows = stmt
                    .query_map([], |r| r.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(rows)
            })?
        } else {
            explicit_session_ids.to_vec()
        };
        self.archive_clean_candidates(workspace_id, &targets)
    }

    fn bulk_archive_merged_pr_sessions(
        &self,
        workspace_id: &str,
    ) -> Result<BulkCleanupWorkspaceResponse, HostError> {
        let ws_db = self.registry.open(workspace_id)?;
        let sessions = ws_db.with_conn(load_active_sessions_for_storage)?;
        let targets: Vec<String> = sessions
            .into_iter()
            .filter(|s| matches!(s.pr_status.as_str(), "merged" | "closed"))
            .map(|s| s.session_id)
            .collect();
        self.archive_clean_candidates(workspace_id, &targets)
    }

    fn bulk_archive_idle_sessions(
        &self,
        workspace_id: &str,
        idle_days: i32,
        now_ms_val: i64,
    ) -> Result<BulkCleanupWorkspaceResponse, HostError> {
        let threshold_ms = i64::from(idle_days.max(1)).saturating_mul(86_400_000);
        let ws_db = self.registry.open(workspace_id)?;
        let sessions = ws_db.with_conn(load_active_sessions_for_storage)?;
        let targets: Vec<String> = sessions
            .into_iter()
            .filter(|s| now_ms_val.saturating_sub(s.last_activity_ms) >= threshold_ms)
            .map(|s| s.session_id)
            .collect();
        self.archive_clean_candidates(workspace_id, &targets)
    }

    fn archive_clean_candidates(
        &self,
        workspace_id: &str,
        session_ids: &[String],
    ) -> Result<BulkCleanupWorkspaceResponse, HostError> {
        let mut resp = BulkCleanupWorkspaceResponse::default();
        for session_id in session_ids {
            match self.archive_session_if_clean(workspace_id, session_id) {
                Ok(Ok(reclaimed)) => {
                    resp.archived_session_count += 1;
                    resp.reclaimed_bytes = resp.reclaimed_bytes.saturating_add(reclaimed);
                    resp.archived_session_ids.push(session_id.clone());
                }
                Ok(Err(reason)) => {
                    resp.skipped_session_count += 1;
                    resp.skipped_reasons.push(format!("{session_id}: {reason}"));
                }
                Err(HostError::NotFound(_)) => {
                    resp.skipped_session_count += 1;
                    resp.skipped_reasons
                        .push(format!("{session_id}: session not found"));
                }
                Err(err) => return Err(err),
            }
        }
        Ok(resp)
    }

    fn bulk_clean_build_artifacts(
        &self,
        workspace_id: &str,
        explicit_session_ids: &[String],
    ) -> Result<BulkCleanupWorkspaceResponse, HostError> {
        let ws_db = self.registry.open(workspace_id)?;
        let ws_dir = ws_db.workspace_dir().to_path_buf();
        let all_sessions = ws_db.with_conn(load_active_sessions_for_storage)?;
        let filter: Option<HashSet<&str>> = (!explicit_session_ids.is_empty())
            .then(|| explicit_session_ids.iter().map(String::as_str).collect());

        let mut resp = BulkCleanupWorkspaceResponse::default();
        for info in all_sessions {
            if let Some(ref set) = filter
                && !set.contains(info.session_id.as_str())
            {
                continue;
            }
            if info.repos.is_empty() {
                continue;
            }

            // Detach ignored directories atomically while admission is fenced.
            // Size walks and recursive deletion run after releasing all locks.
            let trash = tempfile::Builder::new()
                .prefix(".devcroft-cleanup-")
                .tempdir_in(&ws_dir)?;
            let mut detached = Vec::new();
            let admission = self.registry.admission.write().unwrap();
            let terminal_fence = self.terminals.lock_session_cleanup_fence();
            if ws_db.has_active_attempts_for_session(&info.session_id)? {
                resp.skipped_session_count += 1;
                resp.skipped_reasons.push(format!(
                    "{}: active or uncertain attempts running",
                    info.session_id
                ));
                continue;
            }
            if self
                .terminals
                .has_active_for_session(workspace_id, &info.session_id)
            {
                resp.skipped_session_count += 1;
                resp.skipped_reasons
                    .push(format!("{}: session terminals are open", info.session_id));
                continue;
            }

            let repo_ids: Vec<String> = info
                .repos
                .iter()
                .map(|r| r.workspace_repo_id.clone())
                .collect();
            self.checkout_io_locks.with_session_layout_lock(
                workspace_id,
                &info.session_id,
                || -> Result<(), HostError> {
                    self.checkout_io_locks.with_repo_io_locks(
                        workspace_id,
                        &info.session_id,
                        &repo_ids,
                        || -> Result<(), HostError> {
                            for repo in &info.repos {
                                if repo.checkout_phase != "ready" {
                                    continue;
                                }
                                let repo_path = ws_dir.join(&repo.canonical_rel_path);
                                for (dir_path, _) in find_cleanable_build_dirs(&repo_path) {
                                    validate_directory_prefix(&ws_dir, &dir_path)?;
                                    if fs::symlink_metadata(&dir_path)
                                        .is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
                                    {
                                        let path = trash.path().join(detached.len().to_string());
                                        fs::rename(&dir_path, &path).with_context(|| {
                                            format!("detach {}", dir_path.display())
                                        })?;
                                        detached.push(path);
                                    }
                                }
                            }
                            Ok(())
                        },
                    )
                },
            )?;
            drop(terminal_fence);
            drop(admission);
            for path in detached {
                let bytes = measure_dir_bytes(&path);
                fs::remove_dir_all(&path).with_context(|| format!("remove {}", path.display()))?;
                resp.cleaned_build_dir_count += 1;
                resp.reclaimed_bytes = resp.reclaimed_bytes.saturating_add(bytes);
            }
        }

        if resp.cleaned_build_dir_count > 0 {
            let _ = ws_db.with_tx_post_commit(
                |tx| {
                    append_stream_event(
                        tx,
                        &format!("workspace:{workspace_id}"),
                        "workspace_storage_cleaned",
                        &json!({
                            "workspace_id": workspace_id,
                            "cleaned_build_dir_count": resp.cleaned_build_dir_count,
                            "reclaimed_bytes": resp.reclaimed_bytes,
                        }),
                    )
                },
                |evt| {
                    self.events.publish_workspace(workspace_id, evt.clone());
                    Ok(())
                },
            );
        }

        Ok(resp)
    }

    pub fn run_retention_sweep_for_workspace(
        &self,
        workspace_id: &str,
    ) -> Result<BulkCleanupWorkspaceResponse, HostError> {
        self.run_retention_sweep_for_workspace_at(workspace_id, now_ms())
    }

    pub fn run_retention_sweep_for_workspace_at(
        &self,
        workspace_id: &str,
        now_ms_val: i64,
    ) -> Result<BulkCleanupWorkspaceResponse, HostError> {
        let ws_db = self.registry.open(workspace_id)?;
        let _ = self.reconcile_orphaned_session_checkouts_for_db(&ws_db)?;
        let (policy, sessions) = ws_db.with_conn(|conn| {
            let policy = load_cleanup_policy(conn)?;
            let sessions = load_active_sessions_for_storage(conn)?;
            Ok((policy, sessions))
        })?;

        let mut resp = BulkCleanupWorkspaceResponse::default();
        if policy.auto_archive_merged_prs || policy.auto_archive_idle_enabled {
            let merged_grace_ms =
                i64::from(policy.merged_pr_grace_hours.max(0)).saturating_mul(3_600_000);
            let idle_threshold_ms = i64::from(policy.idle_days.max(1)).saturating_mul(86_400_000);

            let mut candidate_ids = Vec::new();
            for s in sessions {
                let merged_eligible = policy.auto_archive_merged_prs
                    && matches!(s.pr_status.as_str(), "merged" | "closed")
                    && now_ms_val.saturating_sub(s.last_activity_ms.max(s.latest_pr_updated_ms))
                        >= merged_grace_ms;
                let idle_eligible = policy.auto_archive_idle_enabled
                    && now_ms_val.saturating_sub(s.last_activity_ms) >= idle_threshold_ms;
                if merged_eligible || idle_eligible {
                    candidate_ids.push(s.session_id);
                }
            }
            if !candidate_ids.is_empty() {
                let archived = self.archive_clean_candidates(workspace_id, &candidate_ids)?;
                resp.archived_session_count = archived.archived_session_count;
                resp.skipped_session_count = archived.skipped_session_count;
                resp.reclaimed_bytes = resp
                    .reclaimed_bytes
                    .saturating_add(archived.reclaimed_bytes);
                resp.archived_session_ids = archived.archived_session_ids;
                resp.skipped_reasons = archived.skipped_reasons;
            }
        }

        if policy.prune_stale_pr_checkouts_enabled {
            let max_idle_ms =
                i64::from(policy.pr_checkout_idle_days.max(1)).saturating_mul(86_400_000);
            let (pruned, bytes) = crate::pull_requests::prune_pr_checkouts_in_workspace(
                &ws_db,
                Some(max_idle_ms),
                false,
                now_ms_val,
            )?;
            resp.pruned_pr_checkout_count = pruned as i32;
            resp.reclaimed_bytes = resp.reclaimed_bytes.saturating_add(bytes);
        }

        Ok(resp)
    }

    pub fn run_retention_sweep_all(&self) -> Result<usize, HostError> {
        let workspaces = self.registry.list()?;
        let mut total_actions = 0usize;
        for ws_db in workspaces {
            match self.run_retention_sweep_for_workspace(ws_db.workspace_id()) {
                Ok(res) => {
                    total_actions += (res.archived_session_count.max(0) as usize)
                        + (res.pruned_pr_checkout_count.max(0) as usize);
                }
                Err(error) => {
                    eprintln!(
                        "Retention sweep skipped workspace '{}': {error}",
                        ws_db.workspace_id()
                    );
                }
            }
        }
        Ok(total_actions)
    }

    pub fn spawn_retention_sweeper(self: &Arc<Self>, shutdown: Arc<Notify>) {
        let manager = Arc::clone(self);
        let interval_secs = std::env::var("DEVCROFT_CLEANUP_SWEEP_SECS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|&v| v >= 10)
            .unwrap_or(3600);
        tokio::spawn(async move {
            // Run an initial retention pass on startup in a blocking worker.
            let initial = Arc::clone(&manager);
            let _ = tokio::task::spawn_blocking(move || initial.run_retention_sweep_all()).await;

            loop {
                tokio::select! {
                    _ = shutdown.notified() => break,
                    _ = tokio::time::sleep(Duration::from_secs(interval_secs)) => {
                        let m = Arc::clone(&manager);
                        let _ = tokio::task::spawn_blocking(move || m.run_retention_sweep_all()).await;
                    }
                }
            }
        });
    }
}
