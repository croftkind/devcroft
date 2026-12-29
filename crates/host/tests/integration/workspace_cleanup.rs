use crate::support;

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
};

use devcroft_host::{
    checkouts::CheckoutIoLocks,
    db::{EventBus, HostDb, WorkspaceRegistry},
    profiles::ProfileManager,
    pull_requests::PullRequestManager,
    terminal::TerminalManager,
    workspaces::WorkspaceManager,
};
use devcroft_protocol::v1::{
    BulkCleanupAction, BulkCleanupWorkspaceRequest, CheckoutSessionReposRequest,
    CleanupSessionRequest, CreateWorkspaceRequest, InspectWorkspaceStorageRequest,
    OpenTerminalRequest, ProviderInstanceInput, ProviderKind, RemoveWorkspaceRepoRequest,
    TerminalScope, UpdateWorkspaceCleanupPolicyRequest, UpsertProfileRequest,
    WorkspaceCleanupPolicy,
};

struct CleanupHarness {
    _temp: tempfile::TempDir,
    host_db: Arc<HostDb>,
    registry: Arc<WorkspaceRegistry>,
    terminals: Arc<TerminalManager>,
    workspaces: Arc<WorkspaceManager>,
    pull_requests: Arc<PullRequestManager>,
    workspace_id: String,
    workspace_dir: PathBuf,
    api_repo_id: String,
    client_repo_id: String,
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {:?} failed in {}: {}",
        args,
        dir.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn seed_bare_repo(root: &Path, name: &str) -> PathBuf {
    let bare = root.join("remotes").join(format!("{name}.git"));
    fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "--bare", "--initial-branch=main"]);

    let seed = root.join("seeds").join(name);
    fs::create_dir_all(seed.join("src/target")).unwrap();
    git(&seed, &["init", "--initial-branch=main"]);
    git(&seed, &["config", "user.name", "Devcroft Test"]);
    git(&seed, &["config", "user.email", "test@devcroft.local"]);
    git(&seed, &["config", "commit.gpgsign", "false"]);
    fs::write(seed.join(".gitignore"), "/target/\nnode_modules/\n").unwrap();
    fs::write(seed.join("README.md"), format!("# {name}\n")).unwrap();
    fs::write(seed.join("src/target/tracked.rs"), "pub fn keep_me() {}\n").unwrap();
    git(&seed, &["add", "."]);
    git(&seed, &["commit", "-m", "initial commit"]);
    git(&seed, &["remote", "add", "origin", &bare.to_string_lossy()]);
    git(&seed, &["push", "-u", "origin", "main"]);
    bare
}

impl CleanupHarness {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let data_root = temp.path().join("data");
        fs::create_dir_all(&data_root).unwrap();

        let api_remote = seed_bare_repo(temp.path(), "api");
        let client_remote = seed_bare_repo(temp.path(), "client");

        let host_db = Arc::new(HostDb::open(&data_root).unwrap());
        let events = EventBus::new();
        let registry = Arc::new(WorkspaceRegistry::new(
            data_root.clone(),
            Arc::clone(&host_db),
        ));
        let profiles = Arc::new(ProfileManager::new(
            Arc::clone(&host_db),
            Arc::clone(&registry),
            Arc::clone(&events),
        ));
        let inbox = devcroft_host::inbox::InboxManager::new(
            Arc::clone(&host_db),
            Arc::clone(&registry),
            Arc::clone(&events),
        );
        let terminals = TerminalManager::new(data_root.clone(), Arc::clone(&registry));
        let checkout_io_locks = CheckoutIoLocks::new();
        let workspaces = Arc::new(WorkspaceManager::new(
            Arc::clone(&host_db),
            Arc::clone(&registry),
            Arc::clone(&profiles),
            Arc::clone(&terminals),
            Arc::clone(&events),
            Arc::clone(&checkout_io_locks),
        ));
        let pull_requests = Arc::new(PullRequestManager::new(
            Arc::clone(&registry),
            Arc::clone(&profiles),
            Arc::clone(&inbox),
            Arc::clone(&events),
        ));

        let profile = profiles
            .upsert(UpsertProfileRequest {
                profile_id: String::new(),
                name: "Test Profile".into(),
                git_author_name: "Devcroft Test".into(),
                git_author_email: "test@devcroft.local".into(),
                provider_instances: vec![ProviderInstanceInput {
                    provider_instance_id: String::new(),
                    provider: ProviderKind::Scripted as i32,
                    display_name: "Scripted".into(),
                    default_model: "scripted-v1".into(),
                    default_effort: String::new(),
                    config_json: "{}".into(),
                }],
                ..Default::default()
            })
            .unwrap();

        let ws = workspaces
            .create(CreateWorkspaceRequest {
                command_id: "cmd-ws-create".into(),
                profile_id: profile.profile_id,
                name: "Cleanup Test".into(),
                clone_urls: vec![
                    api_remote.to_string_lossy().into_owned(),
                    client_remote.to_string_lossy().into_owned(),
                ],
                accent_color: String::new(),
            })
            .unwrap();
        let workspace_id = ws.summary.as_ref().unwrap().workspace_id.clone();
        let workspace_dir = registry.workspace_dir(&workspace_id).unwrap();
        let api_repo_id = ws
            .repos
            .iter()
            .find(|r| r.repo_name == "api")
            .unwrap()
            .workspace_repo_id
            .clone();
        let client_repo_id = ws
            .repos
            .iter()
            .find(|r| r.repo_name == "client")
            .unwrap()
            .workspace_repo_id
            .clone();

        Self {
            _temp: temp,
            host_db,
            registry,
            terminals,
            workspaces,
            pull_requests,
            workspace_id,
            workspace_dir,
            api_repo_id,
            client_repo_id,
        }
    }

    fn seed_checked_out_session(&self, session_id: &str, title: &str, repo_ids: &[&str]) {
        let all_specs =
            support::seed_idle_session(&self.workspace_dir, &self.workspace_id, session_id, title);
        let selected = all_specs
            .into_iter()
            .filter(|spec| repo_ids.contains(&spec.workspace_repo_id.as_str()))
            .collect();
        self.workspaces
            .checkout_session_repos(CheckoutSessionReposRequest {
                workspace_id: self.workspace_id.clone(),
                session_id: session_id.to_owned(),
                repos: selected,
            })
            .unwrap();
    }

    fn seed_active_attempt(&self, session_id: &str, timestamp: i64) {
        let ws_db = self.registry.open(&self.workspace_id).unwrap();
        ws_db
        .with_tx(|tx| {
            tx.execute(
                "INSERT INTO main.work_requests (
                     request_id, command_id, conversation_id, source_kind, provider_instance_id,
                     model, prompt, status, created_at_ms, updated_at_ms
                 ) VALUES ('req-active', 'cmd-active', ?2, 'user', 'pi-1', 'scripted', 'work', 'running', ?1, ?1)",
                rusqlite::params![timestamp, format!("conv-{session_id}")],
            )?;
            tx.execute(
                "INSERT INTO main.attempts (
                     attempt_id, request_id, attempt_no, status, cwd, created_at_ms
                 ) VALUES ('att-active', 'req-active', 1, 'running', '/tmp', ?1)",
                rusqlite::params![timestamp],
            )?;
            Ok(())
        })
        .unwrap();
    }

    fn set_session_updated_at(&self, session_id: &str, ts_ms: i64) {
        let ws_db = self.registry.open(&self.workspace_id).unwrap();
        ws_db
            .with_tx(|tx| {
                tx.execute(
                    "UPDATE main.sessions SET updated_at_ms = ?1 WHERE session_id = ?2",
                    rusqlite::params![ts_ms, session_id],
                )?;
                tx.execute(
                    "UPDATE main.conversations SET updated_at_ms = ?1 WHERE session_id = ?2",
                    rusqlite::params![ts_ms, session_id],
                )?;
                Ok(())
            })
            .unwrap();
    }

    fn assert_archive_preserved_activity(&self, session_id: &str, last_activity_ms: i64) {
        let summary = self
            .workspaces
            .get_session_db_only(&self.workspace_id, session_id)
            .unwrap()
            .summary
            .unwrap();
        assert_eq!(summary.cleanup_phase, "archived");
        assert_eq!(summary.updated_at_ms, last_activity_ms);
    }

    fn insert_pr(
        &self,
        pr_id: &str,
        repo_id: &str,
        repo_name: &str,
        pr_number: i64,
        state: &str,
        watched: bool,
        session_id: Option<&str>,
        updated_at_ms: i64,
    ) {
        let ws_db = self.registry.open(&self.workspace_id).unwrap();
        ws_db
            .with_tx(|tx| {
                tx.execute(
                    "INSERT INTO main.pull_requests (
                         pull_request_id, workspace_repo_id, pr_number, title, author, state,
                         base_ref, head_ref, base_oid, head_oid, watched, session_id,
                         synced_at_ms, repo_name, updated_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, 'alice', ?5, 'main', 'feat', 'abc', 'def', ?6, ?7, ?8, ?9, ?8)",
                    rusqlite::params![
                        pr_id,
                        repo_id,
                        pr_number,
                        format!("PR #{pr_number}"),
                        state,
                        watched,
                        session_id,
                        updated_at_ms,
                        repo_name,
                    ],
                )?;
                Ok(())
            })
            .unwrap();
    }
}

#[test]
fn manual_archive_preserves_session_activity_time() {
    let h = CleanupHarness::new();
    let session_id = "ses-manual";
    let last_activity_ms = 1_700_000_000_000;
    h.seed_checked_out_session(session_id, "Manual archive", &[&h.api_repo_id]);
    h.set_session_updated_at(session_id, last_activity_ms);

    h.workspaces
        .archive_session(CleanupSessionRequest {
            workspace_id: h.workspace_id.clone(),
            session_id: session_id.to_owned(),
            delete_artifacts: false,
        })
        .unwrap();

    h.assert_archive_preserved_activity(session_id, last_activity_ms);
}

#[test]
fn orphaned_session_dirs_swept_on_startup_while_active_sessions_preserved() {
    let h = CleanupHarness::new();
    h.seed_checked_out_session("ses-active", "Active Session", &[&h.api_repo_id]);
    h.seed_checked_out_session("ses-archived", "Archived Leftover", &[&h.api_repo_id]);

    // Simulate an archived session whose directory was left behind plus a deleted session dir.
    let ws_db = h.registry.open(&h.workspace_id).unwrap();
    ws_db
        .with_tx(|tx| {
            tx.execute(
                "UPDATE main.sessions
                 SET cleanup_op = 'archive', cleanup_phase = 'archived'
                 WHERE session_id = 'ses-archived'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    let orphan_deleted = h.workspace_dir.join("sessions/ses-deleted/repos/api");
    fs::create_dir_all(&orphan_deleted).unwrap();
    fs::write(orphan_deleted.join("stale.txt"), "leftover").unwrap();

    // Inspect reports the 2 orphaned dirs before startup reconciliation.
    let report = h
        .workspaces
        .inspect_workspace_storage(InspectWorkspaceStorageRequest {
            workspace_id: h.workspace_id.clone(),
        })
        .unwrap();
    assert_eq!(report.orphaned_session_dir_count, 2);

    h.workspaces.recover_interrupted_operations().unwrap();

    assert!(
        h.workspace_dir
            .join("sessions/ses-active/repos/api")
            .is_dir()
    );
    assert!(!h.workspace_dir.join("sessions/ses-archived").exists());
    assert!(!h.workspace_dir.join("sessions/ses-deleted").exists());
}

#[test]
fn repository_usage_and_removal_agree_on_active_checkouts() {
    let h = CleanupHarness::new();
    h.seed_checked_out_session("ses-busy", "Busy", &[&h.api_repo_id, &h.client_repo_id]);
    let usage = || h.workspaces.repo_usage(&h.workspace_id).unwrap();
    assert!(usage().terminal_repo_ids.is_empty());
    let terminal = h
        .terminals
        .open(&OpenTerminalRequest {
            scope: TerminalScope::SessionScoped as i32,
            workspace_id: h.workspace_id.clone(),
            session_id: "ses-busy".to_owned(),
            repo_name: "api".to_owned(),
            cols: 80,
            rows: 24,
            ..Default::default()
        })
        .unwrap();
    h.seed_active_attempt("ses-busy", 1);
    let db = h.registry.open(&h.workspace_id).unwrap();
    db.with_tx(|tx| {
        tx.execute(
            "UPDATE main.session_repos SET write_lock_attempt_id = 'att-active' WHERE session_id = 'ses-busy' AND workspace_repo_id = ?1",
            [&h.client_repo_id],
        )?;
        Ok(())
    }).unwrap();
    let busy = usage();
    assert_eq!(busy.terminal_repo_ids, [h.api_repo_id.clone()]);
    assert_eq!(busy.agent_repo_ids, [h.client_repo_id.clone()]);
    for (repo, reason) in [
        (&h.api_repo_id, "active terminal"),
        (&h.client_repo_id, "active attempt"),
    ] {
        let err = h
            .workspaces
            .remove_repo(RemoveWorkspaceRepoRequest {
                workspace_id: h.workspace_id.clone(),
                workspace_repo_id: repo.clone(),
            })
            .unwrap_err();
        assert!(err.to_string().contains(reason));
    }
    assert!(h.terminals.close(&terminal.terminal_id));
    assert!(usage().terminal_repo_ids.is_empty());
}

#[test]
fn remove_repo_cleans_clean_session_checkouts_and_preserves_dirty_ones() {
    let h = CleanupHarness::new();
    h.seed_checked_out_session(
        "ses-clean",
        "Clean Client",
        &[&h.api_repo_id, &h.client_repo_id],
    );
    h.seed_checked_out_session(
        "ses-dirty",
        "Dirty Client",
        &[&h.api_repo_id, &h.client_repo_id],
    );

    let dirty_file = h
        .workspace_dir
        .join("sessions/ses-dirty/repos/client/README.md");
    fs::write(&dirty_file, "# modified uncommitted work\n").unwrap();

    h.workspaces
        .remove_repo(RemoveWorkspaceRepoRequest {
            workspace_id: h.workspace_id.clone(),
            workspace_repo_id: h.client_repo_id.clone(),
        })
        .unwrap();

    assert!(!h.workspace_dir.join("repos/client").exists());
    assert!(
        !h.workspace_dir
            .join("sessions/ses-clean/repos/client")
            .exists(),
        "clean session checkout for removed repo should be reclaimed"
    );
    assert!(
        h.workspace_dir
            .join("sessions/ses-clean/repos/api")
            .is_dir(),
        "other repo checkouts in the session must stay intact"
    );
    assert!(
        dirty_file.is_file(),
        "dirty session checkout must be preserved so uncommitted work is never silently discarded"
    );
    assert_eq!(
        fs::read_to_string(&dirty_file).unwrap(),
        "# modified uncommitted work\n"
    );
}

#[test]
fn inspect_storage_and_clean_build_artifacts_protect_tracked_and_uncommitted_files() {
    let h = CleanupHarness::new();
    h.seed_checked_out_session("ses-build", "Rust Build Session", &[&h.api_repo_id]);

    let repo_dir = h.workspace_dir.join("sessions/ses-build/repos/api");
    let target_dir = repo_dir.join("target/debug");
    let nm_dir = repo_dir.join("node_modules/pkg");
    fs::create_dir_all(&target_dir).unwrap();
    fs::create_dir_all(&nm_dir).unwrap();
    fs::write(target_dir.join("blob.rlib"), vec![b'a'; 128 * 1024]).unwrap();
    fs::write(nm_dir.join("index.js"), vec![b'b'; 64 * 1024]).unwrap();
    // Uncommitted source edit must survive build artifact cleanup.
    fs::write(repo_dir.join("README.md"), "# dirty edit\n").unwrap();

    let report = h
        .workspaces
        .inspect_workspace_storage(InspectWorkspaceStorageRequest {
            workspace_id: h.workspace_id.clone(),
        })
        .unwrap();
    assert_eq!(report.sessions.len(), 1);
    let entry = &report.sessions[0];
    assert_eq!(entry.session_id, "ses-build");
    assert_eq!(entry.uncommitted_file_count, 1);
    assert!(!entry.safe_to_archive);
    assert!(entry.checkout_bytes > 0);
    assert!(entry.build_artifact_bytes > 0);
    assert_eq!(
        entry.build_artifact_dirs,
        vec!["api/node_modules".to_owned(), "api/target".to_owned()]
    );

    let cleaned = h
        .workspaces
        .bulk_cleanup_workspace(BulkCleanupWorkspaceRequest {
            workspace_id: h.workspace_id.clone(),
            action: BulkCleanupAction::CleanBuildArtifacts as i32,
            session_ids: vec!["ses-build".to_owned()],
            idle_days: 0,
        })
        .unwrap();
    assert_eq!(cleaned.cleaned_build_dir_count, 2);
    assert!(cleaned.reclaimed_bytes > 0);
    assert!(!repo_dir.join("target").exists());
    assert!(!repo_dir.join("node_modules").exists());
    assert!(
        repo_dir.join("src/target/tracked.rs").is_file(),
        "tracked directory named `target` must never be removed"
    );
    assert_eq!(
        fs::read_to_string(repo_dir.join("README.md")).unwrap(),
        "# dirty edit\n",
        "uncommitted edits must survive build cache cleanup"
    );
}

#[test]
fn retention_sweeper_and_bulk_archive_enforce_safety_invariants() {
    let h = CleanupHarness::new();
    let now_ms_val: i64 = 1_800_000_000_000;
    let hour_ms: i64 = 3_600_000;
    let day_ms: i64 = 86_400_000;

    for (id, title) in [
        ("ses-clean-merged", "Clean Merged"),
        ("ses-clean-merged-recent", "Clean Merged Recent"),
        ("ses-dirty-merged", "Dirty Merged"),
        ("ses-local-commit", "Local Commit Idle"),
        ("ses-active-attempt", "Active Attempt Idle"),
        ("ses-open-terminal", "Open Terminal Idle"),
        ("ses-clean-idle", "Clean Idle"),
    ] {
        h.seed_checked_out_session(id, title, &[&h.api_repo_id]);
    }

    // 1. Clean merged PR past grace period (48h ago) -> SHOULD archive.
    h.set_session_updated_at("ses-clean-merged", now_ms_val - 48 * hour_ms);
    h.insert_pr(
        "pr-1",
        &h.api_repo_id,
        "api",
        1,
        "merged",
        false,
        Some("ses-clean-merged"),
        now_ms_val - 48 * hour_ms,
    );

    // 2. Clean merged PR inside 24h grace period (1h ago) -> MUST NOT auto-archive yet.
    h.set_session_updated_at("ses-clean-merged-recent", now_ms_val - hour_ms);
    h.insert_pr(
        "pr-2",
        &h.api_repo_id,
        "api",
        2,
        "merged",
        false,
        Some("ses-clean-merged-recent"),
        now_ms_val - hour_ms,
    );

    // 3. Dirty merged PR (48h ago) -> MUST NOT archive.
    fs::write(
        h.workspace_dir
            .join("sessions/ses-dirty-merged/repos/api/UNCOMMITTED.txt"),
        "keep me\n",
    )
    .unwrap();
    h.set_session_updated_at("ses-dirty-merged", now_ms_val - 48 * hour_ms);
    h.insert_pr(
        "pr-3",
        &h.api_repo_id,
        "api",
        3,
        "merged",
        false,
        Some("ses-dirty-merged"),
        now_ms_val - 48 * hour_ms,
    );

    // 4. Local-only unpushed commit (idle 30d) -> MUST NOT archive.
    let local_commit_repo = h.workspace_dir.join("sessions/ses-local-commit/repos/api");
    fs::write(local_commit_repo.join("local.txt"), "unpushed commit\n").unwrap();
    git(&local_commit_repo, &["add", "local.txt"]);
    git(
        &local_commit_repo,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@devcroft.local",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "local only",
        ],
    );
    h.set_session_updated_at("ses-local-commit", now_ms_val - 30 * day_ms);

    // 5. Active running attempt (idle 30d) -> MUST NOT archive.
    h.seed_active_attempt("ses-active-attempt", now_ms_val - 30 * day_ms);
    h.set_session_updated_at("ses-active-attempt", now_ms_val - 30 * day_ms);

    // 6. Open terminal (idle 30d) -> MUST NOT archive.
    let term_info = h
        .terminals
        .open(&OpenTerminalRequest {
            scope: TerminalScope::SessionScoped as i32,
            workspace_id: h.workspace_id.clone(),
            session_id: "ses-open-terminal".to_owned(),
            repo_name: "api".to_owned(),
            cwd: String::new(),
            cols: 80,
            rows: 24,
            ..Default::default()
        })
        .unwrap();
    h.set_session_updated_at("ses-open-terminal", now_ms_val - 30 * day_ms);

    // 7. Clean idle session (20d ago) -> SHOULD archive.
    h.set_session_updated_at("ses-clean-idle", now_ms_val - 20 * day_ms);

    // Seed PR checkouts: #10 stale unwatched open, #11 watched open, #12 closed.
    h.insert_pr(
        "pr-10",
        &h.api_repo_id,
        "api",
        10,
        "open",
        false,
        None,
        now_ms_val - 20 * day_ms,
    );
    h.insert_pr(
        "pr-11",
        &h.api_repo_id,
        "api",
        11,
        "open",
        true,
        None,
        now_ms_val - 20 * day_ms,
    );
    h.insert_pr(
        "pr-12",
        &h.api_repo_id,
        "api",
        12,
        "closed",
        false,
        None,
        now_ms_val - hour_ms,
    );
    for num in [10, 11, 12] {
        let dir = h.workspace_dir.join(format!("pr-checkouts/api/{num}"));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("file.txt"), vec![b'x'; 8192]).unwrap();
    }
    // Backdate PR #10 directory mtime so it exceeds the 14-day idle threshold.
    let pr10_dir = h.workspace_dir.join("pr-checkouts/api/10");
    let old_mtime =
        std::time::UNIX_EPOCH + std::time::Duration::from_millis((now_ms_val - 20 * day_ms) as u64);
    let _ = fs::File::open(&pr10_dir).and_then(|f| f.set_modified(old_mtime));

    // Configure retention policy.
    let saved_policy = h
        .workspaces
        .update_cleanup_policy(UpdateWorkspaceCleanupPolicyRequest {
            workspace_id: h.workspace_id.clone(),
            policy: Some(WorkspaceCleanupPolicy {
                auto_archive_merged_prs: true,
                merged_pr_grace_hours: 24,
                auto_archive_idle_enabled: true,
                idle_days: 14,
                prune_stale_pr_checkouts_enabled: true,
                pr_checkout_idle_days: 14,
                updated_at_ms: 0,
            }),
        })
        .unwrap();
    assert!(saved_policy.auto_archive_merged_prs);
    assert!(saved_policy.auto_archive_idle_enabled);

    // Run deterministic retention sweep at `now_ms_val`.
    let sweep = h
        .workspaces
        .run_retention_sweep_for_workspace_at(&h.workspace_id, now_ms_val)
        .unwrap();
    assert_eq!(sweep.archived_session_count, 2);
    assert!(
        sweep
            .archived_session_ids
            .contains(&"ses-clean-merged".to_owned())
    );
    assert!(
        sweep
            .archived_session_ids
            .contains(&"ses-clean-idle".to_owned())
    );
    h.assert_archive_preserved_activity("ses-clean-idle", now_ms_val - 20 * day_ms);
    assert_eq!(sweep.skipped_session_count, 4);
    assert!(sweep.reclaimed_bytes > 0);
    assert!(
        !h.workspace_dir.join("sessions/ses-clean-merged").exists(),
        "clean merged session checkout should be removed"
    );
    assert!(
        !h.workspace_dir.join("sessions/ses-clean-idle").exists(),
        "clean idle session checkout should be removed"
    );

    // All protected sessions MUST remain active on disk.
    for kept in [
        "ses-clean-merged-recent",
        "ses-dirty-merged",
        "ses-local-commit",
        "ses-active-attempt",
        "ses-open-terminal",
    ] {
        assert!(
            h.workspace_dir.join("sessions").join(kept).is_dir(),
            "protected session '{kept}' must not be auto-archived"
        );
    }

    // Closed PR #12 and stale unwatched PR #10 should be pruned; watched PR #11 must stay.
    assert!(!h.workspace_dir.join("pr-checkouts/api/12").exists());
    assert!(!h.workspace_dir.join("pr-checkouts/api/10").exists());
    assert!(h.workspace_dir.join("pr-checkouts/api/11").is_dir());

    // Bulk archive all clean sessions archives only `ses-clean-merged-recent` and skips the 4 unsafe ones.
    let bulk = h
        .workspaces
        .bulk_cleanup_workspace(BulkCleanupWorkspaceRequest {
            workspace_id: h.workspace_id.clone(),
            action: BulkCleanupAction::ArchiveCleanSessions as i32,
            session_ids: Vec::new(),
            idle_days: 0,
        })
        .unwrap();
    assert_eq!(bulk.archived_session_count, 1);
    assert_eq!(
        bulk.archived_session_ids,
        vec!["ses-clean-merged-recent".to_owned()]
    );
    h.assert_archive_preserved_activity("ses-clean-merged-recent", now_ms_val - hour_ms);
    assert_eq!(bulk.skipped_session_count, 4);

    // Manual prune PR checkouts removes watched inactive PR #11 too.
    let pruned_prs = h
        .workspaces
        .bulk_cleanup_workspace(BulkCleanupWorkspaceRequest {
            workspace_id: h.workspace_id.clone(),
            action: BulkCleanupAction::PrunePrCheckouts as i32,
            session_ids: Vec::new(),
            idle_days: 0,
        })
        .unwrap();
    assert_eq!(pruned_prs.pruned_pr_checkout_count, 1);
    assert!(!h.workspace_dir.join("pr-checkouts/api/11").exists());

    // Clean up open terminal cleanly before drop.
    let _ = h.terminals.close(&term_info.terminal_id);
    let _ = h.pull_requests.reconcile_orphaned_pr_checkouts_on_startup();
    let _ = &h.host_db;
}
