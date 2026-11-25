use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use devcroft_next_agent_runtime::ScratchTempDir;
use devcroft_next_host::{
    db::{EventBus, HostDb, WORKSPACE_CREATION_MARKER, WorkspaceDb, WorkspaceRegistry},
    error::{HostError, hash_payload},
    inbox::InboxManager,
    profiles::ProfileManager,
    server::reconcile_orphaned_scratch_dirs_in_root,
    terminal::TerminalManager,
    threads::ThreadManager,
    workspaces::WorkspaceManager,
};
use devcroft_next_protocol::v1::{
    AddWorkspaceRepoRequest, CleanupTaskRequest, ConversationKind, CreateConversationRequest,
    CreateTaskRequest, CreateWorkspaceRequest, DeleteProfileRequest, DeleteWorkspaceRequest,
    GetTaskRequest, ListInboxRequest, OpenTerminalRequest, RefreshRepoIndexRequest,
    RemoveWorkspaceRepoRequest, RepoBasePin, SubscribeEventsRequest, TerminalScope,
    UpdateTaskStateRequest, UpsertProfileRequest,
};
use serde_json::json;
use tokio_stream::StreamExt;

struct HostHarness {
    _temp: tempfile::TempDir,
    data_root: PathBuf,
    host_db: Arc<HostDb>,
    events: Arc<EventBus>,
    registry: Arc<WorkspaceRegistry>,
    profiles: Arc<ProfileManager>,
    inbox: Arc<InboxManager>,
    terminals: Arc<TerminalManager>,
    workspaces: Arc<WorkspaceManager>,
    threads: Arc<ThreadManager>,
}

impl HostHarness {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let data_root = temp.path().join("data");
        fs::create_dir_all(&data_root).unwrap();
        Self::open_existing(temp, data_root)
    }

    fn open_existing(temp: tempfile::TempDir, data_root: PathBuf) -> Self {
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
        let inbox = InboxManager::new(
            Arc::clone(&host_db),
            Arc::clone(&registry),
            Arc::clone(&events),
        );
        let terminals = TerminalManager::new(data_root.clone(), Arc::clone(&registry));
        let workspaces = Arc::new(WorkspaceManager::new(
            Arc::clone(&host_db),
            Arc::clone(&registry),
            Arc::clone(&profiles),
            Arc::clone(&terminals),
            Arc::clone(&events),
        ));
        let threads = ThreadManager::new(
            Arc::clone(&host_db),
            Arc::clone(&registry),
            Arc::clone(&profiles),
            Arc::clone(&events),
        );
        Self {
            _temp: temp,
            data_root,
            host_db,
            events,
            registry,
            profiles,
            inbox,
            terminals,
            workspaces,
            threads,
        }
    }

    fn restart(self) -> Self {
        let HostHarness {
            _temp,
            data_root,
            host_db,
            events,
            registry,
            profiles,
            inbox,
            terminals,
            workspaces,
            threads,
        } = self;
        drop((
            threads, workspaces, terminals, inbox, profiles, registry, events, host_db,
        ));
        let reopened = Self::open_existing(_temp, data_root);
        reopened
            .workspaces
            .recover_interrupted_operations()
            .unwrap();
        reopened.inbox.reconcile_on_startup().unwrap();
        reopened
    }

    fn seed_repos(&self, names: &[&str]) -> Vec<String> {
        let mut urls = Vec::new();
        for name in names {
            let repo = self._temp.path().join("seeds").join(name);
            if !repo.exists() {
                fs::create_dir_all(&repo).unwrap();
                git(&repo, &["init", "-q", "-b", "main"]);
                fs::write(repo.join("README.md"), format!("# {name}\n")).unwrap();
                git(&repo, &["add", "README.md"]);
                git(
                    &repo,
                    &[
                        "-c",
                        "user.name=Test",
                        "-c",
                        "user.email=test@example.com",
                        "-c",
                        "commit.gpgsign=false",
                        "commit",
                        "-qm",
                        "Seed",
                    ],
                );
            }
            urls.push(repo.to_string_lossy().into_owned());
        }
        urls
    }

    fn create_profile(&self, name: &str) -> String {
        self.profiles
            .upsert(UpsertProfileRequest {
                command_id: format!("cmd-prof-{name}"),
                profile_id: String::new(),
                name: name.to_owned(),
                gh_config_dir: String::new(),
                git_author_name: String::new(),
                git_author_email: String::new(),
                ssh_command: String::new(),
                instructions_md: String::new(),
                skills_dir: String::new(),
                provider_instances: Vec::new(),
            })
            .unwrap()
            .profile_id
    }
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn p1_workspace_deletion_intent_survives_partial_removal_and_preserves_retry_receipt() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let profile_id = harness.create_profile("Work");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ws-del-test".to_owned(),
            profile_id,
            name: "Delete Me".to_owned(),
            clone_urls: urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let ws_dir = harness.data_root.join("workspaces").join(&ws_id);

    // Simulate interruption after host.db recorded deletion intent (before ws_dir finished
    // removing, leaving workspace.db and repos intact with no marker file inside ws_dir).
    let payload_hash = hash_payload(&json!({ "workspace_id": ws_id }));
    harness
        .host_db
        .with_tx(|tx| {
            tx.execute(
                "INSERT INTO workspace_deletions (workspace_id, command_id, payload_hash, created_at_ms)
                 VALUES (?1, 'cmd-del-interrupted', ?2, 1)",
                rusqlite::params![ws_id, payload_hash],
            )?;
            Ok(())
        })
        .unwrap();

    // Even before restart, discovery hides the deleting workspace and GetWorkspace returns NotFound.
    assert!(harness.workspaces.list("").unwrap().is_empty());
    assert!(matches!(
        harness.workspaces.get(&ws_id),
        Err(HostError::NotFound(_))
    ));

    // Restart: recovery removes ws_dir AND ensures the delete command receipt is persisted.
    let harness = harness.restart();
    assert!(!ws_dir.exists());
    assert!(harness.workspaces.list("").unwrap().is_empty());

    // Retrying the original DeleteWorkspace command succeeds idempotently instead of NotFound.
    let retried = harness
        .workspaces
        .delete(DeleteWorkspaceRequest {
            command_id: "cmd-del-interrupted".to_owned(),
            workspace_id: ws_id,
        })
        .unwrap();
    assert!(retried.deleted);
}

#[test]
fn p2_unpublished_workspace_creation_without_host_receipt_is_cleaned_up_not_duplicated() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let profile_id = harness.create_profile("Work");

    // Simulate a crash after committing workspace_meta in workspace.db but before committing
    // the create_workspace receipt in host.db.
    let orphan_id = "ws-crashed-before-receipt";
    let orphan_dir = harness.data_root.join("workspaces").join(orphan_id);
    fs::create_dir_all(orphan_dir.join("repos")).unwrap();
    fs::write(
        orphan_dir.join(WORKSPACE_CREATION_MARKER),
        json!({
            "workspace_id": orphan_id,
            "command_id": "cmd-ws-create-retry",
        })
        .to_string(),
    )
    .unwrap();
    let orphan_db = WorkspaceDb::open(orphan_id, orphan_dir.clone()).unwrap();
    orphan_db
        .with_tx(|tx| {
            tx.execute(
                "INSERT INTO workspace_meta (workspace_id, profile_id, name, created_at_ms, updated_at_ms)
                 VALUES (?1, ?2, 'Unpublished', 1, 1)",
                rusqlite::params![orphan_id, profile_id],
            )?;
            Ok(())
        })
        .unwrap();
    drop(orphan_db);

    // Unpublished directory must not be exposed before recovery.
    assert!(harness.workspaces.list("").unwrap().is_empty());

    // After restart, recovery cleans up the unpublished workspace because host.db has no receipt.
    let harness = harness.restart();
    assert!(!orphan_dir.exists());
    assert!(harness.workspaces.list("").unwrap().is_empty());

    // Retrying CreateWorkspace with the same command_id creates exactly one workspace.
    let req = CreateWorkspaceRequest {
        command_id: "cmd-ws-create-retry".to_owned(),
        profile_id,
        name: "Published".to_owned(),
        clone_urls: urls,
        routing_rules_json: String::new(),
    };
    let created = harness.workspaces.create(req.clone()).unwrap();
    let created_id = created.summary.unwrap().workspace_id;
    let replayed = harness.workspaces.create(req).unwrap();
    assert_eq!(replayed.summary.unwrap().workspace_id, created_id);
    assert_eq!(harness.workspaces.list("").unwrap().len(), 1);
}

#[test]
fn p2_profile_deletion_coordinated_with_concurrent_workspace_creation() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let profile_id = harness.create_profile("Racing");

    let workspaces = Arc::clone(&harness.workspaces);
    let profiles = Arc::clone(&harness.profiles);
    let workspaces_root = harness.data_root.join("workspaces");
    let prof_for_create = profile_id.clone();

    let create_handle = thread::spawn(move || {
        workspaces.create(CreateWorkspaceRequest {
            command_id: "cmd-race-create".to_owned(),
            profile_id: prof_for_create,
            name: "Race WS".to_owned(),
            clone_urls: urls,
            routing_rules_json: String::new(),
        })
    });

    // Wait until workspace creation has allocated its staging directory (during clone window),
    // then immediately invoke DeleteProfile.
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Ok(entries) = fs::read_dir(&workspaces_root) {
            if entries.count() > 0 {
                break;
            }
        }
        thread::sleep(Duration::from_millis(2));
    }

    let delete_res = profiles.delete(DeleteProfileRequest {
        command_id: "cmd-race-delete".to_owned(),
        profile_id: profile_id.clone(),
    });
    let create_res = create_handle.join().unwrap();

    // Invariant: NEVER allow both CreateWorkspace and DeleteProfile to succeed!
    match (create_res, delete_res) {
        (Ok(ws), Err(HostError::FailedPrecondition(_))) => {
            // CreateWorkspace published first -> profile must still exist.
            assert!(harness.profiles.get(&profile_id).is_ok());
            assert_eq!(ws.summary.unwrap().profile_id, profile_id);
        }
        (Err(HostError::NotFound(_)), Ok(resp)) => {
            // DeleteProfile committed first -> CreateWorkspace aborted and cleaned up its tempdir.
            assert!(resp.deleted);
            assert!(harness.workspaces.list("").unwrap().is_empty());
            assert_eq!(fs::read_dir(&workspaces_root).unwrap().count(), 0);
        }
        (other_create, other_delete) => {
            panic!(
                "violated profile/workspace invariant: create={other_create:?}, delete={other_delete:?}"
            );
        }
    }
}

#[test]
fn p2_unreadable_workspace_db_blocks_profile_delete_and_preserves_inbox_items() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let profile_id = harness.create_profile("Work");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ws-corrupt".to_owned(),
            profile_id: profile_id.clone(),
            name: "Fragile WS".to_owned(),
            clone_urls: urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-task-corrupt".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Pending approval task".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            initial_prompt: String::new(),
        })
        .unwrap();
    let main_conv_id = task.main_conversation_id;

    // Seed a pending runtime_request and reconcile it into host.db.inbox_items.
    let ws_db_path = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("workspace.db");
    {
        let ws_db = harness.registry.open(&ws_id).unwrap();
        ws_db
            .with_tx(|tx| {
                tx.execute(
                    "INSERT INTO work_requests (
                         request_id, command_id, conversation_id, source_kind, provider_instance_id,
                         model, prompt, status, created_at_ms, updated_at_ms
                     ) VALUES ('req-1', 'cmd-r1', ?1, 'user', 'pi-1', 'gpt-5.4', 'p', 'running', 1, 1)",
                    rusqlite::params![main_conv_id],
                )?;
                tx.execute(
                    "INSERT INTO attempts (attempt_id, request_id, attempt_no, status, cwd, created_at_ms)
                     VALUES ('att-1', 'req-1', 1, 'waiting_for_input', '/tmp', 1)",
                    [],
                )?;
                tx.execute(
                    "INSERT INTO runtime_requests (
                         runtime_request_id, attempt_id, conversation_id, native_request_id,
                         kind, status, title, detail, created_at_ms
                     ) VALUES ('rr-keep', 'att-1', ?1, 'n1', 'permission', 'pending', 'Approve deploy', 'Deploy api', 1)",
                    rusqlite::params![main_conv_id],
                )?;
                Ok(())
            })
            .unwrap();
    }
    harness.inbox.reconcile_on_startup().unwrap();
    let initial_inbox = harness
        .inbox
        .list(&ListInboxRequest {
            unread_only: false,
            include_resolved: false,
            workspace_id: ws_id.clone(),
            limit: 20,
        })
        .unwrap();
    assert_eq!(initial_inbox.items.len(), 1);

    // Evict cached DB, back up valid DB bytes, and overwrite workspace.db with corrupt bytes.
    let backup = fs::read(&ws_db_path).unwrap();
    harness.registry.evict(&ws_id);
    let _ = fs::remove_file(ws_db_path.with_extension("db-wal"));
    let _ = fs::remove_file(ws_db_path.with_extension("db-shm"));
    fs::write(&ws_db_path, b"not a valid sqlite database").unwrap();

    // 1. DeleteProfile MUST reject with FailedPrecondition because the workspace scan is incomplete.
    let del_err = harness
        .profiles
        .delete(DeleteProfileRequest {
            command_id: "cmd-del-prof-unreadable".to_owned(),
            profile_id: profile_id.clone(),
        })
        .unwrap_err();
    assert!(matches!(del_err, HostError::FailedPrecondition(_)));

    // 2. Startup Inbox reconciliation MUST preserve the unreadable workspace's open inbox item!
    let summary = harness.inbox.reconcile_on_startup().unwrap();
    assert_eq!(summary.failed_workspaces, 1);
    assert_eq!(summary.resolved, 0);
    let preserved = harness
        .inbox
        .list(&ListInboxRequest {
            unread_only: false,
            include_resolved: false,
            workspace_id: ws_id.clone(),
            limit: 20,
        })
        .unwrap();
    assert_eq!(preserved.items.len(), 1);
    assert_eq!(preserved.items[0].source_id, "rr-keep");

    // Restore valid DB -> profile guard still sees workspace reference accurately.
    fs::write(&ws_db_path, backup).unwrap();
    let still_referenced = harness
        .profiles
        .delete(DeleteProfileRequest {
            command_id: "cmd-del-prof-restored".to_owned(),
            profile_id,
        })
        .unwrap_err();
    assert!(matches!(still_referenced, HostError::FailedPrecondition(_)));
}

#[tokio::test]
async fn p2_live_subscribe_events_receives_workspace_and_profile_crud_events_in_seq_order() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);

    // Subscribe to host stream BEFORE profile & workspace CRUD.
    let mut host_stream = harness
        .threads
        .subscribe_events(SubscribeEventsRequest {
            workspace_id: String::new(),
            profile_id: String::new(),
            scope: "*".to_owned(),
            after_seq: 0,
        })
        .unwrap();

    let profile_id = harness.create_profile("Streamed");
    let evt_prof = tokio::time::timeout(Duration::from_secs(2), host_stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(evt_prof.kind, "profile_upserted");
    assert_eq!(evt_prof.seq, 1);

    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ws-stream".to_owned(),
            profile_id,
            name: "Stream WS".to_owned(),
            clone_urls: urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;

    let evt_ws = tokio::time::timeout(Duration::from_secs(2), host_stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(evt_ws.kind, "workspace_created");
    assert_eq!(evt_ws.seq, 2);

    // Subscribe to workspace stream after seq 1 (workspace_created), then perform task CRUD
    // followed by conversation creation and verify every event arrives live in strict seq order.
    let mut ws_stream = harness
        .threads
        .subscribe_events(SubscribeEventsRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            scope: "*".to_owned(),
            after_seq: 1,
        })
        .unwrap();

    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-task-stream".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Track events".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            initial_prompt: String::new(),
        })
        .unwrap();
    let task_id = task.summary.unwrap().task_id;

    harness
        .workspaces
        .update_task_state(UpdateTaskStateRequest {
            command_id: "cmd-task-state-stream".to_owned(),
            workspace_id: ws_id.clone(),
            task_id,
            user_state: "in_progress".to_owned(),
        })
        .unwrap();

    harness
        .threads
        .create_conversation(CreateConversationRequest {
            command_id: "cmd-conv-stream".to_owned(),
            workspace_id: ws_id,
            profile_id: String::new(),
            task_id: String::new(),
            parent_conversation_id: String::new(),
            pull_request_id: String::new(),
            kind: ConversationKind::WorkspaceChat as i32,
            title: "Explore".to_owned(),
            provider_instance_id: String::new(),
        })
        .unwrap();

    let e1 = tokio::time::timeout(Duration::from_secs(2), ws_stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let e2 = tokio::time::timeout(Duration::from_secs(2), ws_stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let e3 = tokio::time::timeout(Duration::from_secs(2), ws_stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();

    assert_eq!(e1.kind, "task_created");
    assert_eq!(e2.kind, "task_state_updated");
    assert_eq!(e3.kind, "conversation_created");
    assert_eq!(e1.seq, 2);
    assert_eq!(e2.seq, 3);
    assert_eq!(e3.seq, 4);
}

#[test]
fn p1_committed_workspace_with_unreadable_db_is_preserved_during_recovery() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let profile_id = harness.create_profile("Work");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ws-committed-corrupt".to_owned(),
            profile_id: profile_id.clone(),
            name: "Committed WS".to_owned(),
            clone_urls: urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let ws_dir = harness.data_root.join("workspaces").join(&ws_id);
    let local_file = ws_dir.join("local-work.txt");
    fs::write(&local_file, "important uncommitted work").unwrap();

    // Simulate crash after host.db receipt committed (leaving creation marker) combined with
    // an unreadable/corrupt workspace.db during startup recovery.
    harness.registry.evict(&ws_id);
    fs::write(
        ws_dir.join(WORKSPACE_CREATION_MARKER),
        json!({
            "workspace_id": ws_id,
            "command_id": "cmd-ws-committed-corrupt",
        })
        .to_string(),
    )
    .unwrap();
    let ws_db_path = ws_dir.join("workspace.db");
    let _ = fs::remove_file(ws_db_path.with_extension("db-wal"));
    let _ = fs::remove_file(ws_db_path.with_extension("db-shm"));
    fs::write(&ws_db_path, b"corrupt database bytes").unwrap();

    // Recovery MUST report an error and MUST preserve the directory and local files!
    assert!(harness.workspaces.recover_interrupted_operations().is_err());
    assert!(ws_dir.is_dir());
    assert_eq!(
        fs::read_to_string(&local_file).unwrap(),
        "important uncommitted work"
    );

    // Profile deletion MUST also remain blocked while the committed workspace DB is unreadable.
    let del_err = harness
        .profiles
        .delete(DeleteProfileRequest {
            command_id: "cmd-del-prof-committed-unreadable".to_owned(),
            profile_id,
        })
        .unwrap_err();
    assert!(matches!(del_err, HostError::FailedPrecondition(_)));
}

#[test]
fn p2_delete_workspace_retry_resumes_pending_cleanup_before_returning_cached_receipt() {
    use std::os::unix::fs::PermissionsExt;

    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let profile_id = harness.create_profile("Work");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ws-del-retry".to_owned(),
            profile_id,
            name: "Retry Delete WS".to_owned(),
            clone_urls: urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let ws_dir = harness.data_root.join("workspaces").join(&ws_id);
    let locked_dir = ws_dir.join("locked-child");
    let locked_file = locked_dir.join("stuck.txt");
    fs::create_dir_all(&locked_dir).unwrap();
    fs::write(&locked_file, "stuck").unwrap();
    fs::set_permissions(&locked_dir, fs::Permissions::from_mode(0o500)).unwrap();

    let del_req = DeleteWorkspaceRequest {
        command_id: "cmd-del-retry-1".to_owned(),
        workspace_id: ws_id.clone(),
    };

    // First attempt fails during file removal and leaves pending deletion intent in host.db.
    assert!(harness.workspaces.delete(del_req.clone()).is_err());
    assert!(harness.host_db.is_workspace_deleting(&ws_id).unwrap());
    assert!(locked_file.exists());

    // Retrying while still unwritable MUST fail again and retain pending deletion intent.
    assert!(harness.workspaces.delete(del_req.clone()).is_err());
    assert!(harness.host_db.is_workspace_deleting(&ws_id).unwrap());

    // Repair permissions -> retrying the SAME command_id completes cleanup and clears intent!
    fs::set_permissions(&locked_dir, fs::Permissions::from_mode(0o700)).unwrap();
    let ok = harness.workspaces.delete(del_req).unwrap();
    assert!(ok.deleted);
    assert!(!ws_dir.exists());
    assert!(!harness.host_db.is_workspace_deleting(&ws_id).unwrap());
}

#[test]
fn p2_failed_deletion_recovery_does_not_skip_other_workspaces_or_bypass_profile_guard() {
    use std::os::unix::fs::PermissionsExt;

    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let prof_a = harness.create_profile("ProfileA");
    let prof_b = harness.create_profile("ProfileB");

    let ws_a = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ws-a".to_owned(),
            profile_id: prof_a,
            name: "WS A".to_owned(),
            clone_urls: urls.clone(),
            routing_rules_json: String::new(),
        })
        .unwrap()
        .summary
        .unwrap()
        .workspace_id;
    let ws_b = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ws-b".to_owned(),
            profile_id: prof_b.clone(),
            name: "WS B".to_owned(),
            clone_urls: urls,
            routing_rules_json: String::new(),
        })
        .unwrap()
        .summary
        .unwrap()
        .workspace_id;

    // Make ws-a's pending deletion fail with a non-writable child dir.
    let ws_a_dir = harness.data_root.join("workspaces").join(&ws_a);
    let locked_dir = ws_a_dir.join("locked-child");
    fs::create_dir_all(&locked_dir).unwrap();
    fs::write(locked_dir.join("stuck.txt"), "stuck").unwrap();
    fs::set_permissions(&locked_dir, fs::Permissions::from_mode(0o500)).unwrap();
    let del_hash = hash_payload(&json!({ "workspace_id": ws_a }));
    harness
        .host_db
        .with_tx(|tx| {
            tx.execute(
                "INSERT INTO workspace_deletions (workspace_id, command_id, payload_hash, created_at_ms)
                 VALUES (?1, 'cmd-del-ws-a', ?2, 1)",
                rusqlite::params![ws_a, del_hash],
            )?;
            Ok(())
        })
        .unwrap();

    // Plant crash-left creation marker on committed ws-b (whose host receipt IS committed).
    let ws_b_dir = harness.data_root.join("workspaces").join(&ws_b);
    let ws_b_marker = ws_b_dir.join(WORKSPACE_CREATION_MARKER);
    let marker_json = json!({
        "workspace_id": ws_b,
        "command_id": "cmd-ws-b",
    })
    .to_string();
    fs::write(&ws_b_marker, &marker_json).unwrap();
    harness.registry.evict(&ws_b);

    // Even BEFORE recovery runs, DeleteProfile(prof_b) MUST see committed ws-b and reject!
    let pre_recovery_del = harness
        .profiles
        .delete(DeleteProfileRequest {
            command_id: "cmd-del-prof-b-pre".to_owned(),
            profile_id: prof_b.clone(),
        })
        .unwrap_err();
    assert!(matches!(pre_recovery_del, HostError::FailedPrecondition(_)));

    // Recovery fails on ws-a, YET STILL proceeds to clean up ws-b's stale creation marker!
    assert!(harness.workspaces.recover_interrupted_operations().is_err());
    assert!(!ws_b_marker.exists());
    assert!(harness.workspaces.get(&ws_b).is_ok());

    // DeleteProfile(prof_b) STILL rejects because ws-b references prof_b.
    let post_recovery_del = harness
        .profiles
        .delete(DeleteProfileRequest {
            command_id: "cmd-del-prof-b-post".to_owned(),
            profile_id: prof_b,
        })
        .unwrap_err();
    assert!(matches!(
        post_recovery_del,
        HostError::FailedPrecondition(_)
    ));

    // Repair ws-a permissions -> recovery now completes cleanly!
    fs::set_permissions(&locked_dir, fs::Permissions::from_mode(0o700)).unwrap();
    harness.workspaces.recover_interrupted_operations().unwrap();
    assert!(!ws_a_dir.exists());
}

#[test]
fn m2_2_archive_and_delete_task_cleanup_warnings_and_crash_recovery() {
    use std::os::unix::fs::PermissionsExt;

    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let profile_id = harness.create_profile("Work");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ws-cleanup".to_owned(),
            profile_id,
            name: "Cleanup WS".to_owned(),
            clone_urls: urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;

    // Create two tasks: one to archive, one to delete.
    let task_arch = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-task-arch".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Task to archive".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            initial_prompt: String::new(),
        })
        .unwrap();
    let arch_id = task_arch.summary.unwrap().task_id;
    let arch_main_conv = task_arch.main_conversation_id;

    // Seed an artifact link and a PR link on task_arch so we verify archive preserves them!
    {
        let ws_db = harness.registry.open(&ws_id).unwrap();
        let api_repo_id = ws
            .repos
            .iter()
            .find(|r| r.repo_name == "api")
            .unwrap()
            .workspace_repo_id
            .clone();
        ws_db
            .with_tx(|tx| {
                tx.execute(
                    "INSERT INTO artifacts (artifact_id, title, mime_type, created_at_ms, updated_at_ms)
                     VALUES ('art-1', 'Design Doc', 'text/markdown', 1, 1)",
                    [],
                )?;
                tx.execute(
                    "INSERT INTO task_artifacts (task_id, artifact_id, relation, created_at_ms)
                     VALUES (?1, 'art-1', 'produced', 1)",
                    rusqlite::params![arch_id],
                )?;
                tx.execute(
                    "INSERT INTO pull_requests (
                         pull_request_id, workspace_repo_id, pr_number, title, author, state,
                         base_ref, head_ref, base_oid, head_oid, watched, task_id, synced_at_ms
                     ) VALUES ('pr-1', ?1, 42, 'Auth PR', 'alice', 'open', 'main', 'feat', 'aaa', 'bbb', 1, ?2, 1)",
                    rusqlite::params![api_repo_id, arch_id],
                )?;
                tx.execute(
                    "INSERT INTO timeline_items (item_id, conversation_id, item_seq, role, kind, content, created_at_ms)
                     VALUES ('item-1', ?1, 1, 'user', 'message', 'Please ship auth', 1)",
                    rusqlite::params![arch_main_conv],
                )?;
                Ok(())
            })
            .unwrap();
    }

    // Marking Done keeps checkouts intact!
    let done = harness
        .workspaces
        .update_task_state(UpdateTaskStateRequest {
            command_id: "cmd-mark-done".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: arch_id.clone(),
            user_state: "done".to_owned(),
        })
        .unwrap();
    assert_eq!(done.summary.unwrap().user_state, "done");
    let arch_dir = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("tasks")
        .join(&arch_id);
    assert!(arch_dir.join("repos/api").is_dir());

    // Make `api` dirty (uncommitted file) and `client` have 2 local-only commits.
    fs::write(arch_dir.join("repos/api/UNCOMMITTED.txt"), "dirty\n").unwrap();
    let client_dir = arch_dir.join("repos/client");
    for n in 1..=2 {
        fs::write(
            client_dir.join(format!("c{n}.txt")),
            format!("commit {n}\n"),
        )
        .unwrap();
        git(&client_dir, &["add", "."]);
        git(
            &client_dir,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                &format!("Local commit {n}"),
            ],
        );
    }

    // Open a task-scoped terminal -> ArchiveTask must be rejected while terminal is alive!
    let term = harness
        .terminals
        .open(&OpenTerminalRequest {
            scope: TerminalScope::TaskScoped as i32,
            workspace_id: ws_id.clone(),
            task_id: arch_id.clone(),
            repo_name: "api".to_owned(),
            cwd: String::new(),
            cols: 80,
            rows: 24,
            command: vec!["/bin/sh".to_owned(), "-c".to_owned(), "sleep 30".to_owned()],
            label: "task-term".to_owned(),
        })
        .unwrap();
    assert!(matches!(
        harness.workspaces.archive_task(CleanupTaskRequest {
            command_id: "cmd-arch-blocked-term".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: arch_id.clone(),
            confirm: false,
        }),
        Err(HostError::FailedPrecondition(_))
    ));
    harness.terminals.close(&term.terminal_id);

    // Phase 1: confirm=false transitions to confirming and reports dirty + local commit warnings.
    let confirming = harness
        .workspaces
        .archive_task(CleanupTaskRequest {
            command_id: "cmd-arch-confirm-1".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: arch_id.clone(),
            confirm: false,
        })
        .unwrap();
    assert_eq!(confirming.cleanup_op, "archive");
    assert_eq!(confirming.cleanup_phase, "confirming");
    assert!(!confirming.deleted);
    assert_eq!(confirming.warnings.len(), 2);
    let api_warn = confirming
        .warnings
        .iter()
        .find(|w| w.repo_name == "api")
        .unwrap();
    assert!(api_warn.has_uncommitted_changes);
    assert_eq!(api_warn.local_only_commit_count, 0);
    let client_warn = confirming
        .warnings
        .iter()
        .find(|w| w.repo_name == "client")
        .unwrap();
    assert!(!client_warn.has_uncommitted_changes);
    assert_eq!(client_warn.local_only_commit_count, 2);

    // Restart while in `confirming` -> rolls back cleanly to `active` with cleanup_op = ""!
    let harness = harness.restart();
    let rolled_back = harness
        .workspaces
        .get_task(&GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: arch_id.clone(),
        })
        .unwrap();
    assert_eq!(
        rolled_back.summary.as_ref().unwrap().cleanup_phase,
        "active"
    );
    assert_eq!(rolled_back.summary.as_ref().unwrap().cleanup_op, "");

    // Re-enter confirming, then simulate crash mid-`deleting_files` for Archive!
    harness
        .workspaces
        .archive_task(CleanupTaskRequest {
            command_id: "cmd-arch-confirm-2".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: arch_id.clone(),
            confirm: false,
        })
        .unwrap();
    let arch_confirm_hash = hash_payload(&json!({
        "workspace_id": ws_id,
        "task_id": arch_id,
        "op": "archive",
        "confirm": true,
    }));
    {
        let ws_db = harness.registry.open(&ws_id).unwrap();
        ws_db
            .with_tx(|tx| {
                tx.execute(
                    "UPDATE tasks
                     SET cleanup_phase = 'deleting_files', cleanup_command_id = 'cmd-arch-exec',
                         cleanup_payload_hash = ?1
                     WHERE task_id = ?2",
                    rusqlite::params![arch_confirm_hash, arch_id],
                )?;
                Ok(())
            })
            .unwrap();
    }
    // Simulate first checkout already removed before crash.
    fs::remove_dir_all(arch_dir.join("repos/api")).unwrap();

    // Restart: resumes `deleting_files` -> finishes as `archived`, deletes remaining files,
    // preserves conversations, artifacts, and PR links, AND persists retry receipt!
    let harness = harness.restart();
    assert!(!arch_dir.exists());
    let archived = harness
        .workspaces
        .get_task(&GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: arch_id.clone(),
        })
        .unwrap();
    assert_eq!(archived.summary.as_ref().unwrap().cleanup_phase, "archived");
    assert_eq!(archived.summary.as_ref().unwrap().cleanup_op, "archive");
    assert_eq!(archived.main_conversation_id, arch_main_conv);
    assert_eq!(archived.artifacts.len(), 1);
    assert_eq!(archived.pull_requests.len(), 1);

    let arch_retry = harness
        .workspaces
        .archive_task(CleanupTaskRequest {
            command_id: "cmd-arch-exec".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: arch_id,
            confirm: true,
        })
        .unwrap();
    assert_eq!(arch_retry.cleanup_phase, "archived");
    assert!(!arch_retry.deleted);

    // Now test interrupted DeleteTask AND permission-retry DeleteTask!
    let task_del = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-task-del".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Task to delete".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            initial_prompt: String::new(),
        })
        .unwrap();
    let del_id = task_del.summary.unwrap().task_id;
    let del_dir = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("tasks")
        .join(&del_id);

    // Confirming without confirm=false first must be rejected.
    assert!(matches!(
        harness.workspaces.delete_task(CleanupTaskRequest {
            command_id: "cmd-del-premature".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: del_id.clone(),
            confirm: true,
        }),
        Err(HostError::FailedPrecondition(_))
    ));

    harness
        .workspaces
        .delete_task(CleanupTaskRequest {
            command_id: "cmd-del-confirm".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: del_id.clone(),
            confirm: false,
        })
        .unwrap();

    // Make a child dir unwritable -> confirm=true enters deleting_files and fails;
    // fix permissions -> restart resumes deleting_files and deletes task record cleanly!
    let locked = del_dir.join("locked");
    fs::create_dir_all(&locked).unwrap();
    fs::write(locked.join("stuck.txt"), "x").unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();

    assert!(
        harness
            .workspaces
            .delete_task(CleanupTaskRequest {
                command_id: "cmd-del-exec".to_owned(),
                workspace_id: ws_id.clone(),
                task_id: del_id.clone(),
                confirm: true,
            })
            .is_err()
    );
    let stuck_task = harness
        .workspaces
        .get_task(&GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: del_id.clone(),
        })
        .unwrap();
    assert_eq!(
        stuck_task.summary.as_ref().unwrap().cleanup_phase,
        "deleting_files"
    );
    assert_eq!(stuck_task.summary.as_ref().unwrap().cleanup_op, "delete");

    // Repair permissions and simulate crash/restart -> recovery finishes deleting the task!
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
    let harness = harness.restart();
    assert!(!del_dir.exists());
    assert!(matches!(
        harness.workspaces.get_task(&GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: del_id.clone(),
        }),
        Err(HostError::NotFound(_))
    ));
    // Retrying the original DeleteTask command succeeds idempotently via persisted receipt!
    let del_retry = harness
        .workspaces
        .delete_task(CleanupTaskRequest {
            command_id: "cmd-del-exec".to_owned(),
            workspace_id: ws_id,
            task_id: del_id,
            confirm: true,
        })
        .unwrap();
    assert!(del_retry.deleted);
    assert_eq!(del_retry.cleanup_phase, "deleted");
}

#[test]
fn m2_2_add_workspace_repo_remove_readd_isolation_and_root_writable_deferral() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let profile_id = harness.create_profile("Work");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ws-add-iso".to_owned(),
            profile_id,
            name: "AddRepo WS".to_owned(),
            clone_urls: urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let old_api_id = ws
        .repos
        .iter()
        .find(|r| r.repo_name == "api")
        .unwrap()
        .workspace_repo_id
        .clone();

    // Task 1 has the OLD `api` repo with local edits.
    let task1 = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-t1".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Task 1 (old api)".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            initial_prompt: String::new(),
        })
        .unwrap();
    let t1_id = task1.summary.unwrap().task_id;
    let t1_api_dir = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("tasks")
        .join(&t1_id)
        .join("repos/api");
    fs::write(t1_api_dir.join("KEEP_OLD_API.txt"), "old task work").unwrap();

    // Soft-remove `api` from workspace.
    harness
        .workspaces
        .remove_repo(RemoveWorkspaceRepoRequest {
            command_id: "cmd-rm-old-api".to_owned(),
            workspace_id: ws_id.clone(),
            workspace_repo_id: old_api_id,
        })
        .unwrap();

    // Create Task 2 (idle) and Task 3 (will have active root-writable attempt) — neither has `api`.
    let t2_id = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-t2".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Task 2 (idle)".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            initial_prompt: String::new(),
        })
        .unwrap()
        .summary
        .unwrap()
        .task_id;
    let task3 = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-t3".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Task 3 (root writable)".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            initial_prompt: String::new(),
        })
        .unwrap();
    let t3_id = task3.summary.unwrap().task_id;
    let t3_main_conv = task3.main_conversation_id;
    let t3_repos_dir = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("tasks")
        .join(&t3_id)
        .join("repos");

    // Seed an active root-writable attempt on Task 3 (`cwd = <t3>/repos`, `locked_repos = ["client"]`).
    {
        let ws_db = harness.registry.open(&ws_id).unwrap();
        ws_db
            .with_tx(|tx| {
                tx.execute(
                    "INSERT INTO work_requests (
                         request_id, command_id, conversation_id, source_kind, provider_instance_id,
                         model, prompt, status, created_at_ms, updated_at_ms
                     ) VALUES ('req-rw', 'cmd-rw', ?1, 'user', 'pi-1', 'gpt-5.4', 'edit', 'running', 1, 1)",
                    rusqlite::params![t3_main_conv],
                )?;
                tx.execute(
                    "INSERT INTO attempts (
                         attempt_id, request_id, attempt_no, status, cwd, locked_repos_json, created_at_ms
                     ) VALUES ('att-rw', 'req-rw', 1, 'running', ?1, '[\"client\"]', 1)",
                    rusqlite::params![t3_repos_dir.to_string_lossy()],
                )?;
                Ok(())
            })
            .unwrap();
    }

    // Create a brand-new git repository ALSO named `api` with distinct content, then re-add it!
    let new_api_seed = harness._temp.path().join("readded/api");
    fs::create_dir_all(&new_api_seed).unwrap();
    git(&new_api_seed, &["init", "-q", "-b", "main"]);
    fs::write(new_api_seed.join("README.md"), "# brand new api v2\n").unwrap();
    git(&new_api_seed, &["add", "."]);
    git(
        &new_api_seed,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "Seed new api",
        ],
    );

    harness
        .workspaces
        .add_repo(AddWorkspaceRepoRequest {
            command_id: "cmd-readd-api".to_owned(),
            workspace_id: ws_id.clone(),
            clone_url: new_api_seed.to_string_lossy().into_owned(),
        })
        .unwrap();

    // 1. Task 1 MUST keep its old `api` checkout untouched!
    assert_eq!(
        fs::read_to_string(t1_api_dir.join("KEEP_OLD_API.txt")).unwrap(),
        "old task work"
    );
    assert_eq!(
        fs::read_to_string(t1_api_dir.join("README.md")).unwrap(),
        "# api\n"
    );
    let t1_after = harness
        .workspaces
        .get_task(&GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: t1_id,
        })
        .unwrap();
    assert_eq!(t1_after.repos.len(), 3);

    // 2. Task 2 (idle) MUST immediately have the new `api` materialized & ready!
    let t2_after = harness
        .workspaces
        .get_task(&GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: t2_id.clone(),
        })
        .unwrap();
    let t2_api = t2_after
        .repos
        .iter()
        .find(|r| r.repo_name == "api")
        .unwrap();
    assert_eq!(t2_api.checkout_phase, "ready");
    assert_eq!(
        fs::read_to_string(
            harness
                .data_root
                .join("workspaces")
                .join(&ws_id)
                .join("tasks")
                .join(&t2_id)
                .join("repos/api/README.md")
        )
        .unwrap(),
        "# brand new api v2\n"
    );

    // 3. Task 3 (active root-writable attempt) MUST defer materialization (`pending`, not on disk)!
    let t3_after = harness
        .workspaces
        .get_task(&GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: t3_id.clone(),
        })
        .unwrap();
    let t3_api = t3_after
        .repos
        .iter()
        .find(|r| r.repo_name == "api")
        .unwrap();
    assert_eq!(t3_api.checkout_phase, "pending");
    assert!(!t3_repos_dir.join("api").exists());
    assert!(matches!(
        harness.workspaces.prepare_task(
            &GetTaskRequest {
                workspace_id: ws_id.clone(),
                task_id: t3_id.clone(),
            },
            &[]
        ),
        Err(HostError::FailedPrecondition(_))
    ));

    // Once Task 3's root-writable attempt finishes, prepare_task materializes the deferred repo!
    {
        let ws_db = harness.registry.open(&ws_id).unwrap();
        ws_db
            .with_tx(|tx| {
                tx.execute(
                    "UPDATE attempts SET status = 'completed', completed_at_ms = 2 WHERE attempt_id = 'att-rw'",
                    [],
                )?;
                tx.execute(
                    "UPDATE work_requests SET status = 'completed', updated_at_ms = 2 WHERE request_id = 'req-rw'",
                    [],
                )?;
                Ok(())
            })
            .unwrap();
    }
    let t3_ready = harness
        .workspaces
        .prepare_task(
            &GetTaskRequest {
                workspace_id: ws_id,
                task_id: t3_id,
            },
            &[],
        )
        .unwrap();
    assert_eq!(
        t3_ready
            .repos
            .iter()
            .find(|r| r.repo_name == "api")
            .unwrap()
            .checkout_phase,
        "ready"
    );
    assert!(t3_repos_dir.join("api/README.md").is_file());
}

#[test]
fn m2_2_refresh_repo_index_and_strict_create_task_base_ref() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let profile_id = harness.create_profile("Work");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ws-idx".to_owned(),
            profile_id,
            name: "Index WS".to_owned(),
            clone_urls: urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let api_id = ws
        .repos
        .iter()
        .find(|r| r.repo_name == "api")
        .unwrap()
        .workspace_repo_id
        .clone();

    // Fresh workspace index is stale until refreshed.
    assert!(harness.workspaces.is_repo_index_stale(&ws_id).unwrap());

    let indexed = harness
        .workspaces
        .refresh_repo_index(RefreshRepoIndexRequest {
            command_id: "cmd-idx-1".to_owned(),
            workspace_id: ws_id.clone(),
        })
        .unwrap();
    assert!(indexed.repo_index_updated_at_ms > 0);
    assert!(indexed.repo_index_md.contains("## api"));
    assert!(indexed.repo_index_md.contains("## client"));
    assert!(indexed.repo_index_md.contains("## shared"));
    assert!(
        indexed
            .repos
            .iter()
            .all(|r| !r.indexed_commit_sha.is_empty())
    );
    assert!(!harness.workspaces.is_repo_index_stale(&ws_id).unwrap());

    // Committing directly in `<ws>/repos/api` marks the index stale again.
    let api_discovery = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("repos/api");
    fs::write(
        api_discovery.join("Cargo.toml"),
        "[package]\nname = \"api\"\n",
    )
    .unwrap();
    git(&api_discovery, &["add", "."]);
    git(
        &api_discovery,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "Add Cargo.toml",
        ],
    );
    assert!(harness.workspaces.is_repo_index_stale(&ws_id).unwrap());

    let refreshed = harness
        .workspaces
        .refresh_repo_index(RefreshRepoIndexRequest {
            command_id: "cmd-idx-2".to_owned(),
            workspace_id: ws_id.clone(),
        })
        .unwrap();
    assert!(refreshed.repo_index_md.contains("Cargo.toml"));
    assert!(!harness.workspaces.is_repo_index_stale(&ws_id).unwrap());

    // Strict CreateTask base_pin: missing explicit base_ref fails with InvalidArgument and creates 0 tasks.
    let err = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-bad-base-ref".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Should fail".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: vec![RepoBasePin {
                workspace_repo_id: api_id.clone(),
                base_ref: "branch-does-not-exist".to_owned(),
            }],
            artifact_ids: Vec::new(),
            initial_prompt: String::new(),
        })
        .unwrap_err();
    assert!(matches!(err, HostError::InvalidArgument(_)));
    assert!(harness.workspaces.get(&ws_id).unwrap().tasks.is_empty());

    // Removing a previously-indexed repo without moving any remaining repo's HEAD MUST mark the
    // Repository Index stale until refreshed, and refreshing drops the removed repo's section.
    assert!(!harness.workspaces.is_repo_index_stale(&ws_id).unwrap());
    harness
        .workspaces
        .remove_repo(RemoveWorkspaceRepoRequest {
            command_id: "cmd-idx-rm-api".to_owned(),
            workspace_id: ws_id.clone(),
            workspace_repo_id: api_id,
        })
        .unwrap();
    assert!(
        harness.workspaces.is_repo_index_stale(&ws_id).unwrap(),
        "removing a previously-indexed repo must invalidate Repository Index freshness"
    );
    let after_rm_refresh = harness
        .workspaces
        .refresh_repo_index(RefreshRepoIndexRequest {
            command_id: "cmd-idx-3".to_owned(),
            workspace_id: ws_id.clone(),
        })
        .unwrap();
    assert!(!after_rm_refresh.repo_index_md.contains("## api"));
    assert!(after_rm_refresh.repo_index_md.contains("## client"));
    assert!(after_rm_refresh.repo_index_md.contains("## shared"));
    assert!(!harness.workspaces.is_repo_index_stale(&ws_id).unwrap());
}

#[test]
fn m2_2_cleanup_warnings_cover_other_local_branches_and_exclude_checkpoints() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let profile_id = harness.create_profile("Work");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ws-branches".to_owned(),
            profile_id,
            name: "Branches WS".to_owned(),
            clone_urls: urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;

    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-task-branches".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Other local branch task".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            initial_prompt: String::new(),
        })
        .unwrap();
    let task_id = task.summary.unwrap().task_id;
    let task_branch = format!("devcroft-next/{task_id}");
    let api_dir = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("tasks")
        .join(&task_id)
        .join("repos/api");

    // Create a commit on a separate local branch `local-work`, then switch back to the task branch
    // so the working tree is clean and `HEAD` itself has 0 local commits.
    git(&api_dir, &["checkout", "-qb", "local-work"]);
    fs::write(api_dir.join("feature.txt"), "important local branch work\n").unwrap();
    git(&api_dir, &["add", "feature.txt"]);
    git(
        &api_dir,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "Work on local-work",
        ],
    );
    git(&api_dir, &["checkout", "-q", &task_branch]);

    // Also create a hidden internal checkpoint ref pointing to a separate commit so we verify
    // `refs/devcroft/*` does not inflate local-only commit warnings.
    let head_tree = Command::new("git")
        .arg("-C")
        .arg(&api_dir)
        .args(["rev-parse", "HEAD^{tree}"])
        .output()
        .unwrap();
    let tree_oid = String::from_utf8_lossy(&head_tree.stdout).trim().to_owned();
    let ckpt_out = Command::new("git")
        .arg("-C")
        .arg(&api_dir)
        .env("GIT_AUTHOR_NAME", "Devcroft")
        .env("GIT_AUTHOR_EMAIL", "ckpt@devcroft.local")
        .env("GIT_COMMITTER_NAME", "Devcroft")
        .env("GIT_COMMITTER_EMAIL", "ckpt@devcroft.local")
        .args(["commit-tree", &tree_oid, "-p", "HEAD", "-m", "checkpoint"])
        .output()
        .unwrap();
    assert!(ckpt_out.status.success());
    let ckpt_oid = String::from_utf8_lossy(&ckpt_out.stdout).trim().to_owned();
    git(
        &api_dir,
        &[
            "update-ref",
            "refs/devcroft/checkpoints/att-1/after",
            &ckpt_oid,
        ],
    );

    let preview = harness
        .workspaces
        .archive_task(CleanupTaskRequest {
            command_id: "cmd-branch-warn-1".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            confirm: false,
        })
        .unwrap();
    assert_eq!(preview.cleanup_phase, "confirming");
    assert_eq!(preview.warnings.len(), 1);
    assert_eq!(preview.warnings[0].repo_name, "api");
    assert!(!preview.warnings[0].has_uncommitted_changes);
    assert_eq!(
        preview.warnings[0].local_only_commit_count, 1,
        "must warn on unpushed commits on other local branches without counting refs/devcroft/*"
    );

    // Push `local-work` to origin -> after rollback, preview reports zero warnings.
    let harness = harness.restart();
    git(&api_dir, &["push", "-q", "-u", "origin", "local-work"]);
    let clean_preview = harness
        .workspaces
        .archive_task(CleanupTaskRequest {
            command_id: "cmd-branch-warn-1".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            confirm: false,
        })
        .unwrap();
    assert_eq!(clean_preview.cleanup_phase, "confirming");
    assert!(
        clean_preview.warnings.is_empty(),
        "pushed local branch commits and internal refs/devcroft/* should produce zero warnings"
    );

    // Stashed untracked work (`git stash push -u`) leaves a clean worktree with `refs/stash`;
    // cleanup preview MUST still warn before destroying the stash!
    let harness = harness.restart();
    fs::write(api_dir.join("stashed-untracked.txt"), "precious stash\n").unwrap();
    git(
        &api_dir,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
            "stash",
            "push",
            "-u",
            "-q",
            "-m",
            "save untracked work",
        ],
    );
    let stash_preview = harness
        .workspaces
        .archive_task(CleanupTaskRequest {
            command_id: "cmd-stash-warn".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            confirm: false,
        })
        .unwrap();
    assert_eq!(stash_preview.warnings.len(), 1);
    assert_eq!(stash_preview.warnings[0].repo_name, "api");
    assert!(!stash_preview.warnings[0].has_uncommitted_changes);
    assert!(
        stash_preview.warnings[0].local_only_commit_count > 0,
        "refs/stash must trigger local-only work warning"
    );

    // Dropping the stash clears the warning; a local tag on an unpushed commit warns again.
    let harness = harness.restart();
    git(&api_dir, &["stash", "drop", "-q"]);
    let after_drop = harness
        .workspaces
        .archive_task(CleanupTaskRequest {
            command_id: "cmd-after-stash-drop".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            confirm: false,
        })
        .unwrap();
    assert!(after_drop.warnings.is_empty());

    let harness = harness.restart();
    let base_head = String::from_utf8_lossy(
        &Command::new("git")
            .arg("-C")
            .arg(&api_dir)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap()
            .stdout,
    )
    .trim()
    .to_owned();
    fs::write(api_dir.join("tagged.txt"), "tagged local commit\n").unwrap();
    git(&api_dir, &["add", "tagged.txt"]);
    git(
        &api_dir,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "Local tagged commit",
        ],
    );
    git(&api_dir, &["-c", "tag.gpgSign=false", "tag", "local-save"]);
    git(&api_dir, &["reset", "--hard", "-q", &base_head]);

    let tag_preview = harness
        .workspaces
        .archive_task(CleanupTaskRequest {
            command_id: "cmd-tag-warn".to_owned(),
            workspace_id: ws_id,
            task_id,
            confirm: false,
        })
        .unwrap();
    assert_eq!(tag_preview.warnings.len(), 1);
    assert_eq!(tag_preview.warnings[0].local_only_commit_count, 1);
}

#[test]
fn m2_2_rollback_reconciles_preview_receipt_for_retry_and_fences_task_terminals() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let profile_id = harness.create_profile("Work");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ws-fence".to_owned(),
            profile_id,
            name: "Fence WS".to_owned(),
            clone_urls: urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;

    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-task-fence".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Fence task".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            initial_prompt: String::new(),
        })
        .unwrap();
    let task_id = task.summary.unwrap().task_id;

    // 1. Preview enters `confirming` -> opening a new task-scoped terminal MUST be rejected!
    let preview1 = harness
        .workspaces
        .archive_task(CleanupTaskRequest {
            command_id: "cmd-preview-retryable".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            confirm: false,
        })
        .unwrap();
    assert_eq!(preview1.cleanup_phase, "confirming");

    let blocked_term = harness.terminals.open(&OpenTerminalRequest {
        scope: TerminalScope::TaskScoped as i32,
        workspace_id: ws_id.clone(),
        task_id: task_id.clone(),
        repo_name: "api".to_owned(),
        cwd: String::new(),
        cols: 80,
        rows: 24,
        command: vec!["/bin/sh".to_owned(), "-c".to_owned(), "sleep 30".to_owned()],
        label: "blocked".to_owned(),
    });
    assert!(
        matches!(blocked_term, Err(HostError::FailedPrecondition(_))),
        "opening a task terminal during cleanup confirmation must fail with FailedPrecondition"
    );

    // 2. Restart rolls `confirming` back to `active` and reconciles the abandoned preview receipt.
    let harness = harness.restart();
    let after_rollback = harness
        .workspaces
        .get_task(&GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
        })
        .unwrap();
    assert_eq!(
        after_rollback.summary.as_ref().unwrap().cleanup_phase,
        "active"
    );

    // Retrying the EXACT SAME preview command_id re-enters `confirming` in DB so confirmation succeeds!
    let preview_retry = harness
        .workspaces
        .archive_task(CleanupTaskRequest {
            command_id: "cmd-preview-retryable".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            confirm: false,
        })
        .unwrap();
    assert_eq!(preview_retry.cleanup_phase, "confirming");
    assert_eq!(
        harness
            .workspaces
            .get_task(&GetTaskRequest {
                workspace_id: ws_id.clone(),
                task_id: task_id.clone(),
            })
            .unwrap()
            .summary
            .as_ref()
            .unwrap()
            .cleanup_phase,
        "confirming",
        "replaying the rolled-back preview command_id must actually transition DB back to confirming"
    );

    let confirmed = harness
        .workspaces
        .archive_task(CleanupTaskRequest {
            command_id: "cmd-confirm-after-retry".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            confirm: true,
        })
        .unwrap();
    assert_eq!(confirmed.cleanup_phase, "archived");

    // Archived task also rejects task-scoped terminals.
    assert!(matches!(
        harness.terminals.open(&OpenTerminalRequest {
            scope: TerminalScope::TaskScoped as i32,
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            repo_name: String::new(),
            cwd: String::new(),
            cols: 80,
            rows: 24,
            command: vec!["/bin/sh".to_owned(), "-c".to_owned(), "sleep 30".to_owned()],
            label: "archived-blocked".to_owned(),
        }),
        Err(HostError::FailedPrecondition(_))
    ));

    // 3. Concurrent admission/cleanup race: terminal open and archive confirmation MUST be mutually exclusive.
    for round in 0..8 {
        let race_task = harness
            .workspaces
            .create_task(CreateTaskRequest {
                command_id: format!("cmd-race-task-{round}"),
                workspace_id: ws_id.clone(),
                title: format!("Race task {round}"),
                source_chat_id: String::new(),
                source_attempt_id: String::new(),
                base_pins: Vec::new(),
                artifact_ids: Vec::new(),
                initial_prompt: String::new(),
            })
            .unwrap();
        let race_task_id = race_task.summary.unwrap().task_id;
        let barrier = Arc::new(std::sync::Barrier::new(2));

        let b1 = Arc::clone(&barrier);
        let ws1 = Arc::clone(&harness.workspaces);
        let ws_id1 = ws_id.clone();
        let tid1 = race_task_id.clone();
        let t_cleanup = std::thread::spawn(move || {
            b1.wait();
            ws1.archive_task(CleanupTaskRequest {
                command_id: format!("cmd-race-arch-{round}"),
                workspace_id: ws_id1,
                task_id: tid1,
                confirm: false,
            })
        });

        let b2 = Arc::clone(&barrier);
        let terms2 = Arc::clone(&harness.terminals);
        let ws_id2 = ws_id.clone();
        let tid2 = race_task_id.clone();
        let t_term = std::thread::spawn(move || {
            b2.wait();
            terms2.open(&OpenTerminalRequest {
                scope: TerminalScope::TaskScoped as i32,
                workspace_id: ws_id2,
                task_id: tid2,
                repo_name: "api".to_owned(),
                cwd: String::new(),
                cols: 80,
                rows: 24,
                command: vec!["/bin/sh".to_owned(), "-c".to_owned(), "sleep 30".to_owned()],
                label: "race-term".to_owned(),
            })
        });

        let cleanup_res = t_cleanup.join().unwrap();
        let term_res = t_term.join().unwrap();

        match (cleanup_res, term_res) {
            (Ok(resp), Err(HostError::FailedPrecondition(_))) => {
                assert_eq!(resp.cleanup_phase, "confirming");
                assert!(!harness.terminals.has_active_for_task(&ws_id, &race_task_id));
            }
            (Err(HostError::FailedPrecondition(_)), Ok(info)) => {
                let phase = harness
                    .workspaces
                    .get_task(&GetTaskRequest {
                        workspace_id: ws_id.clone(),
                        task_id: race_task_id.clone(),
                    })
                    .unwrap()
                    .summary
                    .unwrap()
                    .cleanup_phase;
                assert_eq!(phase, "active");
                harness.terminals.close(&info.terminal_id);
            }
            (c, t) => panic!(
                "round {round}: terminal admission and cleanup confirmation crossed! cleanup={c:?}, term={t:?}"
            ),
        }
    }
}

#[test]
fn m2_2_explicit_cwd_task_terminal_is_fenced_and_close_confirms_child_exit() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let profile_id = harness.create_profile("Work");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ws-explicit-cwd".to_owned(),
            profile_id,
            name: "Explicit Cwd WS".to_owned(),
            clone_urls: urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;

    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-task-explicit-cwd".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Explicit cwd terminal task".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            initial_prompt: String::new(),
        })
        .unwrap();
    let task_id = task.summary.unwrap().task_id;
    let api_dir = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("tasks")
        .join(&task_id)
        .join("repos/api");

    // 1. Open terminal using ONLY `cwd` (Unspecified scope, empty workspace_id/task_id) with a
    //    delayed file writer -> MUST be tracked as belonging to the task and block cleanup!
    let writer_term = harness
        .terminals
        .open(&OpenTerminalRequest {
            scope: TerminalScope::Unspecified as i32,
            workspace_id: String::new(),
            task_id: String::new(),
            repo_name: String::new(),
            cwd: api_dir.to_string_lossy().into_owned(),
            cols: 80,
            rows: 24,
            command: vec![
                "/bin/sh".to_owned(),
                "-c".to_owned(),
                "sleep 0.3; echo late > new-after-close.txt".to_owned(),
            ],
            label: "explicit-cwd-writer".to_owned(),
        })
        .unwrap();
    assert_eq!(writer_term.workspace_id, ws_id);
    assert_eq!(writer_term.task_id, task_id);
    assert_eq!(writer_term.scope, TerminalScope::TaskScoped as i32);
    assert!(harness.terminals.has_active_for_task(&ws_id, &task_id));
    assert!(matches!(
        harness.workspaces.archive_task(CleanupTaskRequest {
            command_id: "cmd-arch-blocked-explicit-cwd".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            confirm: false,
        }),
        Err(HostError::FailedPrecondition(_))
    ));

    // 2. Closing the terminal MUST terminate and reap the child process before returning, so the
    //    delayed writer never creates `new-after-close.txt` after cleanup preview!
    assert!(harness.terminals.close(&writer_term.terminal_id));
    assert!(!harness.terminals.has_active_for_task(&ws_id, &task_id));

    let preview = harness
        .workspaces
        .archive_task(CleanupTaskRequest {
            command_id: "cmd-arch-after-close".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            confirm: false,
        })
        .unwrap();
    assert_eq!(preview.cleanup_phase, "confirming");
    assert!(preview.warnings.is_empty());

    // Wait past the killed writer's 0.3s delay and confirm no late file was created.
    std::thread::sleep(std::time::Duration::from_millis(450));
    assert!(
        !api_dir.join("new-after-close.txt").exists(),
        "closed terminal child must be terminated before close() returns"
    );

    // 3. Opening a terminal via ONLY explicit `cwd` while task is `confirming` MUST be rejected!
    assert!(matches!(
        harness.terminals.open(&OpenTerminalRequest {
            scope: TerminalScope::Unspecified as i32,
            workspace_id: String::new(),
            task_id: String::new(),
            repo_name: String::new(),
            cwd: api_dir.to_string_lossy().into_owned(),
            cols: 80,
            rows: 24,
            command: vec!["/bin/sh".to_owned(), "-c".to_owned(), "sleep 30".to_owned()],
            label: "blocked-explicit-cwd".to_owned(),
        }),
        Err(HostError::FailedPrecondition(_))
    ));

    // Confirm archive -> explicit `cwd` into the archived task also fails with FailedPrecondition.
    let archived = harness
        .workspaces
        .archive_task(CleanupTaskRequest {
            command_id: "cmd-arch-confirm-explicit".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            confirm: true,
        })
        .unwrap();
    assert_eq!(archived.cleanup_phase, "archived");
    assert!(matches!(
        harness.terminals.open(&OpenTerminalRequest {
            scope: TerminalScope::Unspecified as i32,
            workspace_id: String::new(),
            task_id: String::new(),
            repo_name: String::new(),
            cwd: api_dir.to_string_lossy().into_owned(),
            cols: 80,
            rows: 24,
            command: vec!["/bin/sh".to_owned(), "-c".to_owned(), "sleep 30".to_owned()],
            label: "blocked-archived-explicit-cwd".to_owned(),
        }),
        Err(HostError::FailedPrecondition(_))
    ));
}

#[test]
fn m2_2_concurrent_refresh_repo_index_and_remove_repo_stays_consistent() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let profile_id = harness.create_profile("Work");

    for round in 0..6 {
        let ws = harness
            .workspaces
            .create(CreateWorkspaceRequest {
                command_id: format!("cmd-ws-conc-idx-{round}"),
                profile_id: profile_id.clone(),
                name: format!("Concurrent Index WS {round}"),
                clone_urls: urls.clone(),
                routing_rules_json: String::new(),
            })
            .unwrap();
        let ws_id = ws.summary.unwrap().workspace_id;
        let shared_id = ws
            .repos
            .iter()
            .find(|r| r.repo_name == "shared")
            .unwrap()
            .workspace_repo_id
            .clone();

        // Write a large README heading in `shared` to widen rendering time.
        let shared_readme = harness
            .data_root
            .join("workspaces")
            .join(&ws_id)
            .join("repos/shared/README.md");
        fs::write(&shared_readme, format!("# {}\n", "S".repeat(64 * 1024))).unwrap();

        let barrier = Arc::new(std::sync::Barrier::new(2));

        let b1 = Arc::clone(&barrier);
        let ws1 = Arc::clone(&harness.workspaces);
        let ws_id1 = ws_id.clone();
        let t_refresh = std::thread::spawn(move || {
            b1.wait();
            ws1.refresh_repo_index(RefreshRepoIndexRequest {
                command_id: format!("cmd-conc-refresh-{round}"),
                workspace_id: ws_id1,
            })
        });

        let b2 = Arc::clone(&barrier);
        let ws2 = Arc::clone(&harness.workspaces);
        let ws_id2 = ws_id.clone();
        let t_remove = std::thread::spawn(move || {
            b2.wait();
            ws2.remove_repo(RemoveWorkspaceRepoRequest {
                command_id: format!("cmd-conc-remove-{round}"),
                workspace_id: ws_id2,
                workspace_repo_id: shared_id,
            })
        });

        t_refresh.join().unwrap().unwrap();
        t_remove.join().unwrap().unwrap();

        let final_ws = harness.workspaces.get(&ws_id).unwrap();
        let stale = harness.workspaces.is_repo_index_stale(&ws_id).unwrap();
        assert!(
            final_ws.repos.iter().all(|r| r.repo_name != "shared"),
            "round {round}: shared must be removed"
        );
        if final_ws.repo_index_md.contains("## shared") {
            assert!(
                stale,
                "round {round}: index still contains removed `shared` so is_repo_index_stale MUST be true"
            );
        } else {
            assert!(
                !stale,
                "round {round}: index reflects post-removal membership so is_repo_index_stale MUST be false"
            );
        }
    }
}

#[test]
fn m2_3_scratch_reconciliation_skips_when_workspace_discovery_fails() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let profile_id = harness.create_profile("Work");

    let ws_healthy = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ws-scratch-healthy".to_owned(),
            profile_id: profile_id.clone(),
            name: "Healthy WS".to_owned(),
            clone_urls: urls.clone(),
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_healthy_id = ws_healthy.summary.unwrap().workspace_id;

    let ws_corrupt = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ws-scratch-corrupt".to_owned(),
            profile_id,
            name: "Corrupt WS".to_owned(),
            clone_urls: urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_corrupt_id = ws_corrupt.summary.unwrap().workspace_id;

    let scratch_root_tmp = tempfile::tempdir().unwrap();
    let scratch_root = scratch_root_tmp.path().join("devcroft-next-tmp-test");

    let active_dir =
        ScratchTempDir::create_in_root(&scratch_root, Some("host-a"), Some("att-live"))
            .unwrap()
            .keep();
    let orphan_dir =
        ScratchTempDir::create_in_root(&scratch_root, Some("host-a"), Some("att-settled"))
            .unwrap()
            .keep();

    // Seed an active attempt referencing `active_dir` in the healthy workspace.
    let ws_db = harness.registry.open(&ws_healthy_id).unwrap();
    let active_dir_str = active_dir.to_string_lossy().into_owned();
    ws_db
        .with_tx(|tx| {
            tx.execute(
                "INSERT INTO conversations (
                     conversation_id, kind, title, provider_instance_id, created_at_ms, updated_at_ms
                 ) VALUES ('conv-s1', 'workspace_chat', 'Chat', 'pi-1', 1, 1)",
                [],
            )?;
            tx.execute(
                "INSERT INTO work_requests (
                     request_id, command_id, conversation_id, source_kind, provider_instance_id,
                     model, prompt, status, created_at_ms, updated_at_ms
                 ) VALUES ('wr-s1', 'cmd-wr-s1', 'conv-s1', 'user', 'pi-1', 'gpt', 'hi', 'running', 1, 1)",
                [],
            )?;
            tx.execute(
                "INSERT INTO attempts (
                     attempt_id, request_id, attempt_no, status, cwd, temp_dir, created_at_ms
                 ) VALUES ('att-live', 'wr-s1', 1, 'running', '/tmp', ?1, 1)",
                rusqlite::params![active_dir_str],
            )?;
            Ok(())
        })
        .unwrap();

    // Evict and corrupt `ws_corrupt`'s workspace.db so workspace discovery fails.
    harness.registry.evict(&ws_corrupt_id);
    let corrupt_db_path = harness
        .data_root
        .join("workspaces")
        .join(&ws_corrupt_id)
        .join("workspace.db");
    fs::write(&corrupt_db_path, b"not-a-valid-sqlite-database").unwrap();

    // Incomplete discovery MUST fail and skip destructive scratch cleanup completely.
    let err = reconcile_orphaned_scratch_dirs_in_root(
        &scratch_root,
        "host-a",
        &harness.host_db,
        &harness.registry,
    )
    .expect_err("reconciliation must fail when any workspace DB is unreadable");
    assert!(
        err.to_string().contains("complete workspace scan"),
        "unexpected error: {err:#}"
    );
    assert!(
        active_dir.exists(),
        "active attempt scratch dir must survive"
    );
    assert!(
        orphan_dir.exists(),
        "no scratch dirs may be deleted when discovery is incomplete"
    );

    // Once the unreadable workspace is removed, complete discovery cleans ONLY the orphan.
    fs::remove_dir_all(harness.data_root.join("workspaces").join(&ws_corrupt_id)).unwrap();
    let removed = reconcile_orphaned_scratch_dirs_in_root(
        &scratch_root,
        "host-a",
        &harness.host_db,
        &harness.registry,
    )
    .expect("healthy reconciliation succeeds");
    assert_eq!(removed, 1);
    assert!(
        active_dir.exists(),
        "active attempt scratch dir must survive"
    );
    assert!(!orphan_dir.exists(), "same-host orphan must be removed");
}

#[test]
fn m2_3_scratch_reconciliation_isolates_two_data_roots_with_orphaned_daemon() {
    let host_a = HostHarness::new();
    let host_b = HostHarness::new();

    let scratch_root_tmp = tempfile::tempdir().unwrap();
    let scratch_root = scratch_root_tmp.path().join("devcroft-next-tmp-shared");

    // Host A's daemon died (dead PID in owner metadata) while its provider attempt's scratch dir
    // is still in use on disk.
    let host_a_surviving =
        ScratchTempDir::create_in_root(&scratch_root, Some("host-a"), Some("att-a-surviving"))
            .unwrap();
    let host_a_id = host_a_surviving.id().to_owned();
    let host_a_surviving_path = host_a_surviving.keep();
    fs::write(
        scratch_root.join(format!(".owner-{host_a_id}.json")),
        serde_json::to_vec(&json!({
            "host_id": "host-a",
            "host_pid": 999_999_991u32,
            "host_start_ms": 1,
            "attempt_id": "att-a-surviving",
            "created_at_ms": 1
        }))
        .unwrap(),
    )
    .unwrap();

    // Seed Host A's surviving `uncertain` attempt in Host A's general_attempts table.
    let profile_a = host_a.create_profile("Profile A");
    let host_a_path_str = host_a_surviving_path.to_string_lossy().into_owned();
    host_a
        .host_db
        .with_tx(|tx| {
            tx.execute(
                "INSERT INTO general_conversations (
                     conversation_id, profile_id, title, provider_instance_id, created_at_ms, updated_at_ms
                 ) VALUES ('gconv-a', ?1, 'Gen A', 'pi-a', 1, 1)",
                rusqlite::params![profile_a],
            )?;
            tx.execute(
                "INSERT INTO general_work_requests (
                     request_id, command_id, conversation_id, provider_instance_id,
                     model, prompt, status, created_at_ms, updated_at_ms
                 ) VALUES ('gwr-a', 'cmd-gwr-a', 'gconv-a', 'pi-a', 'gpt', 'hi', 'uncertain', 1, 1)",
                [],
            )?;
            tx.execute(
                "INSERT INTO general_attempts (
                     attempt_id, request_id, attempt_no, status, cwd, temp_dir, created_at_ms
                 ) VALUES ('att-a-surviving', 'gwr-a', 1, 'uncertain', '/tmp', ?1, 1)",
                rusqlite::params![host_a_path_str],
            )?;
            Ok(())
        })
        .unwrap();

    // Host B starts on a separate data root with its own orphan and active scratch dirs.
    let host_b_orphan =
        ScratchTempDir::create_in_root(&scratch_root, Some("host-b"), Some("att-b-old"))
            .unwrap()
            .keep();
    let host_b_active =
        ScratchTempDir::create_in_root(&scratch_root, Some("host-b"), Some("att-b-live"))
            .unwrap()
            .keep();
    let profile_b = host_b.create_profile("Profile B");
    let host_b_active_str = host_b_active.to_string_lossy().into_owned();
    host_b
        .host_db
        .with_tx(|tx| {
            tx.execute(
                "INSERT INTO general_conversations (
                     conversation_id, profile_id, title, provider_instance_id, created_at_ms, updated_at_ms
                 ) VALUES ('gconv-b', ?1, 'Gen B', 'pi-b', 1, 1)",
                rusqlite::params![profile_b],
            )?;
            tx.execute(
                "INSERT INTO general_work_requests (
                     request_id, command_id, conversation_id, provider_instance_id,
                     model, prompt, status, created_at_ms, updated_at_ms
                 ) VALUES ('gwr-b', 'cmd-gwr-b', 'gconv-b', 'pi-b', 'gpt', 'hi', 'running', 1, 1)",
                [],
            )?;
            tx.execute(
                "INSERT INTO general_attempts (
                     attempt_id, request_id, attempt_no, status, cwd, temp_dir, created_at_ms
                 ) VALUES ('att-b-live', 'gwr-b', 1, 'running', '/tmp', ?1, 1)",
                rusqlite::params![host_b_active_str],
            )?;
            Ok(())
        })
        .unwrap();

    // Starting Host B reconciles ONLY Host B's orphan; Host A's surviving scratch dir MUST stay
    // intact despite Host A's dead daemon PID.
    let removed_b = reconcile_orphaned_scratch_dirs_in_root(
        &scratch_root,
        "host-b",
        &host_b.host_db,
        &host_b.registry,
    )
    .unwrap();
    assert_eq!(removed_b, 1);
    assert!(!host_b_orphan.exists());
    assert!(host_b_active.exists());
    assert!(
        host_a_surviving_path.exists(),
        "Host B must never delete Host A's scratch dir when Host A's daemon PID died"
    );

    // When Host A later restarts cleanly, it preserves its `uncertain` attempt scratch dir too.
    let removed_a = reconcile_orphaned_scratch_dirs_in_root(
        &scratch_root,
        "host-a",
        &host_a.host_db,
        &host_a.registry,
    )
    .unwrap();
    assert_eq!(removed_a, 0);
    assert!(host_a_surviving_path.exists());
}
