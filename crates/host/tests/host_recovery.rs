use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use devcroft_next_host::{
    db::{EventBus, HostDb, WORKSPACE_CREATION_MARKER, WorkspaceDb, WorkspaceRegistry},
    error::{HostError, hash_payload},
    inbox::InboxManager,
    profiles::ProfileManager,
    terminal::TerminalManager,
    threads::ThreadManager,
    workspaces::WorkspaceManager,
};
use devcroft_next_protocol::v1::{
    ConversationKind, CreateConversationRequest, CreateTaskRequest, CreateWorkspaceRequest,
    DeleteProfileRequest, DeleteWorkspaceRequest, ListInboxRequest, SubscribeEventsRequest,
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
