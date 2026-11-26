use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use devcroft_next_agent_runtime::{
    ScratchTempDir, ScriptChunk, ScriptFileWrite, ScriptRequest, ScriptSpec, process_start_time_ms,
};
use devcroft_next_host::{
    checkouts::{CheckoutIoLocks, capture_baseline_checkpoint, checkout_discovery_repo_ref},
    db::{EventBus, HostDb, WORKSPACE_CREATION_MARKER, WorkspaceDb, WorkspaceRegistry},
    error::{HostError, hash_payload},
    inbox::InboxManager,
    mcp::{McpAttemptContext, McpServer, McpTestHooks},
    orchestrator::{Orchestrator, OrchestratorTestHooks},
    profiles::ProfileManager,
    server::reconcile_orphaned_scratch_dirs_in_root,
    terminal::TerminalManager,
    threads::ThreadManager,
    workspaces::{WorkspaceChatTurnContext, WorkspaceManager},
};
use devcroft_next_protocol::v1::{
    AddWorkspaceRepoRequest, AnswerRequestRequest, AttemptStatus, CancelAttemptRequest,
    CleanupTaskRequest, ConversationKind, CreateConversationRequest, CreateTaskRequest,
    CreateWorkspaceRequest, DeleteProfileRequest, DeleteWorkspaceRequest, EnqueueWorkRequest,
    GetConversationRequest, GetTaskRequest, ListInboxRequest, OpenTerminalRequest,
    ProviderInstanceInput, ProviderKind, RefreshRepoIndexRequest, RemoveWorkspaceRepoRequest,
    RepoBasePin, ResolveUncertainAttemptRequest, RetryAttemptRequest, SubscribeEventsRequest,
    TerminalScope, UpdateTaskStateRequest, UpsertProfileRequest, WorkRequestStatus,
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
    mcp: Arc<McpServer>,
    orchestrator: Arc<Orchestrator>,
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
        let checkout_io_locks = CheckoutIoLocks::new();
        let workspaces = Arc::new(WorkspaceManager::new(
            Arc::clone(&host_db),
            Arc::clone(&registry),
            Arc::clone(&profiles),
            Arc::clone(&terminals),
            Arc::clone(&events),
            Arc::clone(&checkout_io_locks),
        ));
        let mcp = McpServer::new(Arc::clone(&workspaces));
        let orchestrator = Orchestrator::new(
            "test-host".to_owned(),
            Arc::clone(&registry),
            Arc::clone(&profiles),
            Arc::clone(&workspaces),
            Arc::clone(&inbox),
            Arc::clone(&events),
            Arc::clone(&checkout_io_locks),
            Arc::clone(&mcp),
        );
        let threads = ThreadManager::new(
            Arc::clone(&host_db),
            Arc::clone(&registry),
            Arc::clone(&profiles),
            Arc::clone(&events),
            Arc::clone(&orchestrator),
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
            mcp,
            orchestrator,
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
            mcp,
            orchestrator,
            threads,
        } = self;
        mcp.shutdown();
        drop((
            threads,
            orchestrator,
            mcp,
            workspaces,
            terminals,
            inbox,
            profiles,
            registry,
            events,
            host_db,
        ));
        let reopened = Self::open_existing(_temp, data_root);
        reopened
            .workspaces
            .recover_interrupted_operations()
            .unwrap();
        reopened.threads.recover_attempts_on_startup().unwrap();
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

fn create_scripted_and_codex_profile(
    harness: &HostHarness,
    name: &str,
) -> (String, String, String) {
    let profile = harness
        .profiles
        .upsert(UpsertProfileRequest {
            command_id: format!("cmd-prof-orch-{name}"),
            profile_id: String::new(),
            name: name.to_owned(),
            gh_config_dir: String::new(),
            git_author_name: "Test Author".to_owned(),
            git_author_email: "test@example.com".to_owned(),
            ssh_command: String::new(),
            instructions_md: "Profile rule.".to_owned(),
            skills_dir: String::new(),
            provider_instances: vec![
                ProviderInstanceInput {
                    provider_instance_id: String::new(),
                    provider: ProviderKind::Scripted as i32,
                    display_name: "Scripted Default".to_owned(),
                    home_dir: String::new(),
                    app_data_dir: String::new(),
                    shared_default_account: false,
                    default_model: "scripted-v1".to_owned(),
                    default_effort: "low".to_owned(),
                    config_json: "{}".to_owned(),
                },
                ProviderInstanceInput {
                    provider_instance_id: String::new(),
                    provider: ProviderKind::Codex as i32,
                    display_name: "Codex Alt".to_owned(),
                    home_dir: "/tmp/codex-alt".to_owned(),
                    app_data_dir: String::new(),
                    shared_default_account: false,
                    default_model: "gpt-5.4".to_owned(),
                    default_effort: "medium".to_owned(),
                    config_json: "{}".to_owned(),
                },
            ],
        })
        .unwrap();
    let scripted_id = profile
        .provider_instances
        .iter()
        .find(|p| p.provider == ProviderKind::Scripted as i32)
        .unwrap()
        .provider_instance_id
        .clone();
    let codex_id = profile
        .provider_instances
        .iter()
        .find(|p| p.provider == ProviderKind::Codex as i32)
        .unwrap()
        .provider_instance_id
        .clone();
    (profile.profile_id, scripted_id, codex_id)
}

async fn wait_for_attempt_status_in_harness(
    harness: &HostHarness,
    ws_id: &str,
    conv_id: &str,
    attempt_id: &str,
    expected: &[AttemptStatus],
) -> devcroft_next_protocol::v1::ConversationSnapshot {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let snap = harness
            .threads
            .get_conversation(&GetConversationRequest {
                workspace_id: ws_id.to_owned(),
                profile_id: String::new(),
                conversation_id: conv_id.to_owned(),
                limit: 100,
                before_item_seq: 0,
            })
            .unwrap();
        if let Some(att) = snap.attempts.iter().find(|a| a.attempt_id == attempt_id) {
            let st = AttemptStatus::try_from(att.status).unwrap_or(AttemptStatus::Unspecified);
            if expected.contains(&st) {
                return snap;
            }
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for attempt {attempt_id} to reach {expected:?}"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
}

async fn wait_for_request_status_in_harness(
    harness: &HostHarness,
    ws_id: &str,
    conv_id: &str,
    request_id: &str,
    expected: &[WorkRequestStatus],
) -> devcroft_next_protocol::v1::ConversationSnapshot {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let snap = harness
            .threads
            .get_conversation(&GetConversationRequest {
                workspace_id: ws_id.to_owned(),
                profile_id: String::new(),
                conversation_id: conv_id.to_owned(),
                limit: 100,
                before_item_seq: 0,
            })
            .unwrap();
        if let Some(wr) = snap
            .work_requests
            .iter()
            .find(|r| r.request_id == request_id)
        {
            let st =
                WorkRequestStatus::try_from(wr.status).unwrap_or(WorkRequestStatus::Unspecified);
            if expected.contains(&st) {
                return snap;
            }
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for request {request_id} to reach {expected:?}"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
}

fn git_stdout(dir: &Path, args: &[&str]) -> String {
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
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn git_ref_exists(dir: &Path, ref_name: &str) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["show-ref", "--verify", "--quiet", ref_name])
        .status()
        .is_ok_and(|s| s.success())
}

#[tokio::test]
async fn m2_4_task_main_unlocked_repo_lease_checkpoints_pruning_and_per_conversation_serialization()
{
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let (profile_id, scripted_pi, codex_pi) = create_scripted_and_codex_profile(&harness, "Work");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ws-24-lease".to_owned(),
            profile_id,
            name: "Orch WS".to_owned(),
            clone_urls: urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-task-24-lease".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Direct task_main work".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            initial_prompt: String::new(),
        })
        .unwrap();
    let task_id = task.summary.unwrap().task_id;
    let main_conv = task.main_conversation_id;

    let task_repos_dir = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("tasks")
        .join(&task_id)
        .join("repos");
    // Pre-seed dirty state in `client`; Turn 1 will edit ONLY `api` and leave dirty `client` +
    // clean `shared` completely untouched so both untouched repos must be pruned on settlement!
    fs::write(task_repos_dir.join("client/PRE_DIRTY.txt"), "keep-dirty\n").unwrap();

    let spec1 = ScriptSpec {
        ack_delay_ms: 5,
        chunks: vec![ScriptChunk {
            text: "Preparing api edit.\n".to_owned(),
            delay_ms: 5,
        }],
        requests: vec![ScriptRequest {
            native_request_id: "perm-1".to_owned(),
            kind: "permission".to_owned(),
            title: "Allow api edit".to_owned(),
            detail: "Write api/hello.txt".to_owned(),
            options: vec!["approve".to_owned(), "deny".to_owned()],
            duplicate_once: true,
            delay_ms: 5,
        }],
        write_files: vec![ScriptFileWrite {
            rel_path: "api/hello.txt".to_owned(),
            content: "hello from task_main\n".to_owned(),
        }],
        post_request_chunks: vec![ScriptChunk {
            text: "Edited api/hello.txt cleanly.".to_owned(),
            delay_ms: 5,
        }],
        ..Default::default()
    };

    let req1 = EnqueueWorkRequest {
        command_id: "cmd-enq-1".to_owned(),
        workspace_id: ws_id.clone(),
        profile_id: String::new(),
        conversation_id: main_conv.clone(),
        provider_instance_id: scripted_pi.clone(),
        model: "scripted-v1".to_owned(),
        effort: "low".to_owned(),
        options_json: serde_json::to_string(&spec1).unwrap(),
        prompt: "Update api".to_owned(),
        target_repos: Vec::new(),
        anchors_json: "[]".to_owned(),
        expected_revision: 0,
    };
    let resp1 = harness.threads.enqueue_work(req1.clone()).await.unwrap();
    assert!(!resp1.deduplicated);
    let wr1 = resp1.work_request.unwrap();
    let att1 = resp1.attempt.expect("turn 1 admitted immediately");
    assert_eq!(att1.attempt_no, 1);
    assert_eq!(att1.locked_repos, vec!["api", "client", "shared"]);
    assert!(!att1.temp_dir.is_empty());
    assert!(Path::new(&att1.temp_dir).is_dir());

    // Idempotent command replay returns deduplicated=true.
    let replay1 = harness.threads.enqueue_work(req1).await.unwrap();
    assert!(replay1.deduplicated);
    assert_eq!(replay1.work_request.unwrap().request_id, wr1.request_id);

    // Wait for permission prompt (verifying duplicate_once deduplicated to 1 pending request).
    let waiting = wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &main_conv,
        &att1.attempt_id,
        &[AttemptStatus::WaitingForInput],
    )
    .await;
    assert_eq!(waiting.pending_requests.len(), 1);
    let rr = &waiting.pending_requests[0];
    assert_eq!(rr.native_request_id, "perm-1");

    // Verify all 3 repos locked on GetTask, Inbox item live, and pre-dispatch `before` checkpoints persisted.
    let mid_task = harness
        .workspaces
        .get_task(&GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
        })
        .unwrap();
    assert_eq!(mid_task.summary.as_ref().unwrap().running_thread_count, 1);
    assert_eq!(mid_task.summary.as_ref().unwrap().pending_approval_count, 1);
    assert!(
        mid_task
            .repos
            .iter()
            .all(|r| r.write_lock_attempt_id == att1.attempt_id)
    );

    let ws_db = harness.registry.open(&ws_id).unwrap();
    let baselines = ws_db.list_attempt_checkpoints(&att1.attempt_id).unwrap();
    assert_eq!(baselines.len(), 3);
    let client_cp = baselines
        .iter()
        .find(|c| c.canonical_rel_path.ends_with("/client"))
        .unwrap();
    assert_ne!(
        client_cp.before_oid, client_cp.before_head_oid,
        "dirty client checkout must capture synthetic before commit distinct from HEAD"
    );
    let api_cp = baselines
        .iter()
        .find(|c| c.canonical_rel_path.ends_with("/api"))
        .unwrap();
    assert_eq!(
        api_cp.before_oid, api_cp.before_head_oid,
        "clean api checkout should reuse HEAD directly"
    );

    let inbox_open = harness
        .inbox
        .list(&ListInboxRequest {
            unread_only: false,
            include_resolved: false,
            workspace_id: ws_id.clone(),
            limit: 20,
        })
        .unwrap();
    assert!(
        inbox_open
            .items
            .iter()
            .any(|i| i.source_kind == "runtime_request" && i.source_id == rr.runtime_request_id)
    );

    // Pre-Milestone-5 guard: switching provider_instance_id on an already-pinned conversation fails.
    let cross_err = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-cross-provider".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv.clone(),
            provider_instance_id: codex_pi,
            model: String::new(),
            effort: String::new(),
            options_json: "{}".to_owned(),
            prompt: "Switch provider".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap_err();
    assert!(matches!(cross_err, HostError::FailedPrecondition(_)));

    // ArchiveTask is blocked while Turn 1 holds locks.
    assert!(matches!(
        harness.workspaces.archive_task(CleanupTaskRequest {
            command_id: "cmd-arch-busy".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            confirm: false,
        }),
        Err(HostError::FailedPrecondition(_))
    ));

    // Enqueue Turn 2 while Turn 1 is active -> MUST stay queued (per-conversation serialization)!
    let spec2 = ScriptSpec {
        ack_delay_ms: 5,
        chunks: vec![ScriptChunk {
            text: "Follow-up complete.".to_owned(),
            delay_ms: 5,
        }],
        ..Default::default()
    };
    let resp2 = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-enq-2".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv.clone(),
            provider_instance_id: String::new(),
            model: String::new(),
            effort: String::new(),
            options_json: serde_json::to_string(&spec2).unwrap(),
            prompt: "Second turn".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let wr2 = resp2.work_request.unwrap();
    assert_eq!(wr2.status, WorkRequestStatus::Queued as i32);
    assert!(resp2.attempt.is_none());

    // Answer Turn 1's permission request (+ verify idempotent replay).
    let ans_req = AnswerRequestRequest {
        command_id: "cmd-ans-1".to_owned(),
        workspace_id: ws_id.clone(),
        profile_id: String::new(),
        runtime_request_id: rr.runtime_request_id.clone(),
        decision: "approve".to_owned(),
        answer_json: "{}".to_owned(),
    };
    let ans_resp = harness
        .threads
        .answer_request(ans_req.clone())
        .await
        .unwrap();
    assert!(!ans_resp.deduplicated);
    let ans_replay = harness.threads.answer_request(ans_req).await.unwrap();
    assert!(ans_replay.deduplicated);

    // Turn 1 completes AND Turn 2 automatically drains from queue to completion!
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &main_conv,
        &att1.attempt_id,
        &[AttemptStatus::Completed],
    )
    .await;
    let final_snap = wait_for_request_status_in_harness(
        &harness,
        &ws_id,
        &main_conv,
        &wr2.request_id,
        &[WorkRequestStatus::Completed],
    )
    .await;
    assert_eq!(final_snap.attempts.len(), 2);
    assert_eq!(
        fs::read_to_string(task_repos_dir.join("api/hello.txt")).unwrap(),
        "hello from task_main\n"
    );

    // Scratch dir deleted after confirmed stop.
    assert!(!Path::new(&att1.temp_dir).exists());

    // Checkpoints for att1: ONLY `api` retained with `after_ref`/`after_oid`; untouched dirty
    // `client` and clean `shared` were pruned from both SQLite and Git refs!
    let final_cps = ws_db.list_attempt_checkpoints(&att1.attempt_id).unwrap();
    assert_eq!(final_cps.len(), 1);
    assert!(final_cps[0].canonical_rel_path.ends_with("/api"));
    assert!(final_cps[0].after_oid.is_some());
    assert!(git_ref_exists(
        &task_repos_dir.join("api"),
        &format!("refs/devcroft/checkpoints/{}/before", att1.attempt_id)
    ));
    assert!(git_ref_exists(
        &task_repos_dir.join("api"),
        &format!("refs/devcroft/checkpoints/{}/after", att1.attempt_id)
    ));
    assert!(!git_ref_exists(
        &task_repos_dir.join("client"),
        &format!("refs/devcroft/checkpoints/{}/before", att1.attempt_id)
    ));
    assert!(!git_ref_exists(
        &task_repos_dir.join("shared"),
        &format!("refs/devcroft/checkpoints/{}/before", att1.attempt_id)
    ));

    // All repo write locks released, and Inbox approval item resolved.
    let done_task = harness
        .workspaces
        .get_task(&GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id,
        })
        .unwrap();
    assert!(
        done_task
            .repos
            .iter()
            .all(|r| r.write_lock_attempt_id.is_empty())
    );
    let inbox_after = harness
        .inbox
        .list(&ListInboxRequest {
            unread_only: false,
            include_resolved: false,
            workspace_id: ws_id,
            limit: 20,
        })
        .unwrap();
    assert!(inbox_after.items.is_empty());
}

#[tokio::test]
async fn m2_4_per_repo_write_locks_child_contention_and_task_main_readonly_fallback() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let (profile_id, scripted_pi, _) = create_scripted_and_codex_profile(&harness, "Work");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ws-24-locks".to_owned(),
            profile_id,
            name: "Lock WS".to_owned(),
            clone_urls: urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-task-24-locks".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Lock contention".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            initial_prompt: String::new(),
        })
        .unwrap();
    let task_id = task.summary.unwrap().task_id;
    let main_conv = task.main_conversation_id;

    // Create two task_child conversations.
    let child_a = harness
        .threads
        .create_conversation(CreateConversationRequest {
            command_id: "cmd-child-a".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            task_id: task_id.clone(),
            parent_conversation_id: main_conv.clone(),
            pull_request_id: String::new(),
            kind: ConversationKind::TaskChild as i32,
            title: "Child A (api)".to_owned(),
            provider_instance_id: scripted_pi.clone(),
        })
        .unwrap()
        .summary
        .unwrap()
        .conversation_id;
    let child_b = harness
        .threads
        .create_conversation(CreateConversationRequest {
            command_id: "cmd-child-b".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            task_id: task_id.clone(),
            parent_conversation_id: main_conv.clone(),
            pull_request_id: String::new(),
            kind: ConversationKind::TaskChild as i32,
            title: "Child B (api queued)".to_owned(),
            provider_instance_id: scripted_pi.clone(),
        })
        .unwrap()
        .summary
        .unwrap()
        .conversation_id;

    // Child A locks `api` and pauses on permission prompt.
    let child_a_spec = ScriptSpec {
        requests: vec![ScriptRequest {
            native_request_id: "child-a-perm".to_owned(),
            kind: "permission".to_owned(),
            title: "Hold api lock".to_owned(),
            detail: String::new(),
            options: vec!["approve".to_owned()],
            duplicate_once: false,
            delay_ms: 5,
        }],
        write_files: vec![ScriptFileWrite {
            rel_path: "api/child_a.txt".to_owned(),
            content: "child-a\n".to_owned(),
        }],
        ..Default::default()
    };
    let child_a_resp = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-enq-child-a".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: child_a.clone(),
            provider_instance_id: scripted_pi.clone(),
            model: String::new(),
            effort: String::new(),
            options_json: serde_json::to_string(&child_a_spec).unwrap(),
            prompt: "Edit api".to_owned(),
            target_repos: vec!["api".to_owned()],
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let child_a_att = child_a_resp.attempt.expect("child A admitted");
    assert_eq!(child_a_att.locked_repos, vec!["api"]);
    let child_a_wait = wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &child_a,
        &child_a_att.attempt_id,
        &[AttemptStatus::WaitingForInput],
    )
    .await;
    let child_a_rr = child_a_wait.pending_requests[0].runtime_request_id.clone();

    // Child B ALSO targets `api` -> MUST queue visibly until Child A releases `api`!
    let child_b_spec = ScriptSpec {
        write_files: vec![ScriptFileWrite {
            rel_path: "api/child_b.txt".to_owned(),
            content: "child-b\n".to_owned(),
        }],
        ..Default::default()
    };
    let child_b_resp = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-enq-child-b".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: child_b.clone(),
            provider_instance_id: scripted_pi.clone(),
            model: String::new(),
            effort: String::new(),
            options_json: serde_json::to_string(&child_b_spec).unwrap(),
            prompt: "Edit api second".to_owned(),
            target_repos: vec!["api".to_owned()],
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let child_b_wr = child_b_resp.work_request.unwrap();
    assert_eq!(child_b_wr.status, WorkRequestStatus::Queued as i32);
    assert!(child_b_resp.attempt.is_none());

    // Direct `task_main` prompt (empty target_repos) while Child A holds `api`:
    // MUST default to read-only mode at `<task-root>/repos` (`locked_repos = []`) and run immediately!
    let main_ro_spec = ScriptSpec {
        chunks: vec![ScriptChunk {
            text: "Inspected read-only while child works.".to_owned(),
            delay_ms: 5,
        }],
        ..Default::default()
    };
    let main_ro = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-main-ro".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv.clone(),
            provider_instance_id: scripted_pi.clone(),
            model: String::new(),
            effort: String::new(),
            options_json: serde_json::to_string(&main_ro_spec).unwrap(),
            prompt: "Check status".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let main_ro_att = main_ro.attempt.expect("task_main admitted read-only");
    assert!(main_ro_att.locked_repos.is_empty());
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &main_conv,
        &main_ro_att.attempt_id,
        &[AttemptStatus::Completed],
    )
    .await;

    // Explicit non-overlapping subset `target_repos = ["client"]` on `task_main` while Child A
    // holds `api`: acquires `client` directly and writes in parallel!
    let main_client_spec = ScriptSpec {
        write_files: vec![ScriptFileWrite {
            rel_path: "client/main_parallel.txt".to_owned(),
            content: "parallel-client\n".to_owned(),
        }],
        ..Default::default()
    };
    let main_client = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-main-client".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv.clone(),
            provider_instance_id: scripted_pi,
            model: String::new(),
            effort: String::new(),
            options_json: serde_json::to_string(&main_client_spec).unwrap(),
            prompt: "Edit client in parallel".to_owned(),
            target_repos: vec!["client".to_owned()],
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let main_client_att = main_client.attempt.expect("task_main subset admitted");
    assert_eq!(main_client_att.locked_repos, vec!["client"]);
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &main_conv,
        &main_client_att.attempt_id,
        &[AttemptStatus::Completed],
    )
    .await;

    // Release Child A -> Child B automatically acquires `api` and completes!
    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-ans-child-a".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: child_a_rr,
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();

    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &child_a,
        &child_a_att.attempt_id,
        &[AttemptStatus::Completed],
    )
    .await;
    wait_for_request_status_in_harness(
        &harness,
        &ws_id,
        &child_b,
        &child_b_wr.request_id,
        &[WorkRequestStatus::Completed],
    )
    .await;

    let task_repos_dir = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("tasks")
        .join(&task_id)
        .join("repos");
    assert_eq!(
        fs::read_to_string(task_repos_dir.join("api/child_a.txt")).unwrap(),
        "child-a\n"
    );
    assert_eq!(
        fs::read_to_string(task_repos_dir.join("api/child_b.txt")).unwrap(),
        "child-b\n"
    );
    assert_eq!(
        fs::read_to_string(task_repos_dir.join("client/main_parallel.txt")).unwrap(),
        "parallel-client\n"
    );
}

#[tokio::test]
async fn m2_4_confirmed_stop_cancel_escalation_stop_unconfirmed_and_retry() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let (profile_id, scripted_pi, _) = create_scripted_and_codex_profile(&harness, "Work");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ws-24-cancel".to_owned(),
            profile_id,
            name: "Cancel WS".to_owned(),
            clone_urls: urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-task-24-cancel".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Cancel & Retry".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            initial_prompt: String::new(),
        })
        .unwrap();
    let task_id = task.summary.unwrap().task_id;
    let main_conv = task.main_conversation_id;

    // 1. Turn ignores graceful cancel -> watchdog escalates to force_kill -> settles Cancelled
    //    (ignoring late_complete_after_cancel_ms), captures partial edit checkpoint, releases locks!
    let cancel_opts = json!({
        "cancel_grace_ms": 60,
        "script_spec": ScriptSpec {
            write_files_before_requests: vec![ScriptFileWrite {
                rel_path: "api/partial.txt".to_owned(),
                content: "partial before cancel\n".to_owned(),
            }],
            requests: vec![ScriptRequest {
                native_request_id: "stall-1".to_owned(),
                kind: "permission".to_owned(),
                title: "Stalled".to_owned(),
                detail: String::new(),
                options: vec!["approve".to_owned()],
                duplicate_once: false,
                delay_ms: 5,
            }],
            ignore_cancel: true,
            late_complete_after_cancel_ms: Some(40),
            ..Default::default()
        }
    });
    let enq1 = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-enq-cancel".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv.clone(),
            provider_instance_id: scripted_pi.clone(),
            model: String::new(),
            effort: String::new(),
            options_json: cancel_opts.to_string(),
            prompt: "Partial edit then stall".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let wr1 = enq1.work_request.unwrap();
    let att1 = enq1.attempt.unwrap();
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &main_conv,
        &att1.attempt_id,
        &[AttemptStatus::WaitingForInput],
    )
    .await;

    let cancel_resp = harness
        .threads
        .cancel_attempt(CancelAttemptRequest {
            command_id: "cmd-cancel-1".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            attempt_id: att1.attempt_id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(
        cancel_resp.attempt.unwrap().status,
        AttemptStatus::Cancelling as i32
    );

    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &main_conv,
        &att1.attempt_id,
        &[AttemptStatus::Cancelled],
    )
    .await;
    // Wait past late_complete_after_cancel_ms to prove late completion never overwrites Cancelled.
    tokio::time::sleep(Duration::from_millis(80)).await;
    let snap_after_cancel = harness
        .threads
        .get_conversation(&GetConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv.clone(),
            limit: 50,
            before_item_seq: 0,
        })
        .unwrap();
    assert_eq!(
        snap_after_cancel.work_requests[0].status,
        WorkRequestStatus::Cancelled as i32
    );
    let ws_db = harness.registry.open(&ws_id).unwrap();
    let cps1 = ws_db.list_attempt_checkpoints(&att1.attempt_id).unwrap();
    assert_eq!(cps1.len(), 1);
    assert!(cps1[0].canonical_rel_path.ends_with("/api"));
    assert!(cps1[0].after_oid.is_some());

    // 2. RetryAttempt on the cancelled request allocates attempt_no = 2 with a fresh attempt_id.
    //    (Note: wr1 still has `requests` in options_json, so we answer attempt 2's request cleanly!)
    let retry_req = RetryAttemptRequest {
        command_id: "cmd-retry-1".to_owned(),
        workspace_id: ws_id.clone(),
        profile_id: String::new(),
        request_id: wr1.request_id.clone(),
    };
    let retry_resp = harness
        .threads
        .retry_attempt(retry_req.clone())
        .await
        .unwrap();
    assert!(!retry_resp.deduplicated);
    let att2 = retry_resp.attempt.expect("retry attempt admitted");
    assert_eq!(att2.attempt_no, 2);
    assert_ne!(att2.attempt_id, att1.attempt_id);
    let retry_replay = harness.threads.retry_attempt(retry_req).await.unwrap();
    assert!(retry_replay.deduplicated);
    assert_eq!(retry_replay.attempt.unwrap().attempt_id, att2.attempt_id);

    let wait2 = wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &main_conv,
        &att2.attempt_id,
        &[AttemptStatus::WaitingForInput],
    )
    .await;
    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-ans-retry-2".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: wait2.pending_requests[0].runtime_request_id.clone(),
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &main_conv,
        &att2.attempt_id,
        &[AttemptStatus::Completed],
    )
    .await;

    // 3. `emit_stop_unconfirmed: true` -> settles as `uncertain`, retains locks, blocks RetryAttempt
    //    until `ResolveUncertainAttempt` releases locks!
    let unconfirmed_spec = ScriptSpec {
        emit_stop_unconfirmed: true,
        write_files: vec![ScriptFileWrite {
            rel_path: "client/uncertain_edit.txt".to_owned(),
            content: "uncertain\n".to_owned(),
        }],
        ..Default::default()
    };
    let enq_unc = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-enq-unconfirmed".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv.clone(),
            provider_instance_id: scripted_pi,
            model: String::new(),
            effort: String::new(),
            options_json: serde_json::to_string(&unconfirmed_spec).unwrap(),
            prompt: "Unconfirmed stop".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let unc_wr = enq_unc.work_request.unwrap();
    let unc_att = enq_unc.attempt.unwrap();

    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &main_conv,
        &unc_att.attempt_id,
        &[AttemptStatus::Uncertain],
    )
    .await;

    let locked_task = harness
        .workspaces
        .get_task(&GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
        })
        .unwrap();
    assert_eq!(locked_task.summary.as_ref().unwrap().uncertain_count, 1);
    assert!(
        locked_task
            .repos
            .iter()
            .all(|r| r.write_lock_attempt_id == unc_att.attempt_id)
    );

    // RetryAttempt rejected while uncertain!
    assert!(matches!(
        harness
            .threads
            .retry_attempt(RetryAttemptRequest {
                command_id: "cmd-retry-while-unc".to_owned(),
                workspace_id: ws_id.clone(),
                profile_id: String::new(),
                request_id: unc_wr.request_id.clone(),
            })
            .await,
        Err(HostError::FailedPrecondition(_))
    ));

    // ResolveUncertainAttempt releases locks, finalizes checkpoint for `client`, and resolves Inbox!
    let resolved = harness
        .threads
        .resolve_uncertain_attempt(ResolveUncertainAttemptRequest {
            command_id: "cmd-resolve-unc".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            attempt_id: unc_att.attempt_id.clone(),
            resolution: "interrupted".to_owned(),
            note: "verified process exited".to_owned(),
        })
        .await
        .unwrap();
    assert!(!resolved.deduplicated);
    assert_eq!(resolved.released_repos, vec!["api", "client", "shared"]);
    assert_eq!(
        resolved.attempt.unwrap().status,
        AttemptStatus::Interrupted as i32
    );

    let unlocked_task = harness
        .workspaces
        .get_task(&GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id,
        })
        .unwrap();
    assert_eq!(unlocked_task.summary.as_ref().unwrap().uncertain_count, 0);
    assert!(
        unlocked_task
            .repos
            .iter()
            .all(|r| r.write_lock_attempt_id.is_empty())
    );
    let unc_cps = ws_db.list_attempt_checkpoints(&unc_att.attempt_id).unwrap();
    assert_eq!(unc_cps.len(), 1);
    assert!(unc_cps[0].canonical_rel_path.ends_with("/client"));
    assert!(unc_cps[0].after_oid.is_some());
}

#[tokio::test]
async fn m2_4_startup_recovery_matrix_unspawned_dead_dirty_start_alive_and_failed_checkpoint() {
    use std::os::unix::process::CommandExt;

    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let (profile_id, scripted_pi, _) = create_scripted_and_codex_profile(&harness, "Work");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ws-24-matrix".to_owned(),
            profile_id,
            name: "Recovery Matrix WS".to_owned(),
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
    let client_id = ws
        .repos
        .iter()
        .find(|r| r.repo_name == "client")
        .unwrap()
        .workspace_repo_id
        .clone();
    let shared_id = ws
        .repos
        .iter()
        .find(|r| r.repo_name == "shared")
        .unwrap()
        .workspace_repo_id
        .clone();

    // Create 4 independent tasks for each §4.2 recovery row.
    let mut tasks = Vec::new();
    for idx in 1..=4 {
        let t = harness
            .workspaces
            .create_task(CreateTaskRequest {
                command_id: format!("cmd-matrix-task-{idx}"),
                workspace_id: ws_id.clone(),
                title: format!("Matrix Task {idx}"),
                source_chat_id: String::new(),
                source_attempt_id: String::new(),
                base_pins: Vec::new(),
                artifact_ids: Vec::new(),
                initial_prompt: String::new(),
            })
            .unwrap();
        tasks.push((t.summary.unwrap().task_id, t.main_conversation_id));
    }

    let ws_dir = harness.data_root.join("workspaces").join(&ws_id);
    let ws_db = harness.registry.open(&ws_id).unwrap();

    // Task 1: Unspawned `dispatching` (process_pid IS NULL, acknowledged_at_ms IS NULL).
    let (t1_id, t1_conv) = &tasks[0];
    let t1_api = ws_dir.join("tasks").join(t1_id).join("repos/api");
    let cp_t1 = capture_baseline_checkpoint(&t1_api, "att-unspawned").unwrap();
    ws_db
        .with_tx(|tx| {
            tx.execute(
                "INSERT INTO work_requests (request_id, command_id, conversation_id, source_kind, provider_instance_id, model, prompt, status, created_at_ms, updated_at_ms)
                 VALUES ('wr-unspawned', 'cmd-wr-unsp', ?1, 'user', ?2, 'm', 'p', 'running', 1, 1)",
                rusqlite::params![t1_conv, scripted_pi],
            )?;
            tx.execute(
                "INSERT INTO attempts (attempt_id, request_id, attempt_no, status, cwd, locked_repos_json, created_at_ms)
                 VALUES ('att-unspawned', 'wr-unspawned', 1, 'dispatching', ?1, '[\"api\"]', 1)",
                rusqlite::params![t1_api.parent().unwrap().to_string_lossy()],
            )?;
            tx.execute(
                "UPDATE task_repos SET write_lock_attempt_id = 'att-unspawned' WHERE task_id = ?1 AND workspace_repo_id = ?2",
                rusqlite::params![t1_id, api_id],
            )?;
            tx.execute(
                "INSERT INTO attempt_checkpoints (attempt_id, workspace_repo_id, canonical_rel_path, before_ref, before_oid, before_head_oid, created_at_ms)
                 VALUES ('att-unspawned', ?1, ?2, ?3, ?4, ?5, 1)",
                rusqlite::params![api_id, format!("tasks/{t1_id}/repos/api"), cp_t1.before_ref, cp_t1.before_oid, cp_t1.before_head_oid],
            )?;
            Ok(())
        })
        .unwrap();

    // Task 2: Dirty-start crash with confirmed-dead PID (`running` -> `interrupted` + exact before/after diff)
    //         AND a `cancelling` attempt on a child conversation with confirmed-dead PID (`cancelling` -> `cancelled`).
    let (t2_id, t2_conv) = &tasks[1];
    let t2_repos = ws_dir.join("tasks").join(t2_id).join("repos");
    let t2_api = t2_repos.join("api");
    let t2_client = t2_repos.join("client");
    fs::write(t2_api.join("PRE_EXISTING.txt"), "dirty before attempt\n").unwrap();
    let cp_t2_api = capture_baseline_checkpoint(&t2_api, "att-dead-dirty").unwrap();
    let cp_t2_client = capture_baseline_checkpoint(&t2_client, "att-dead-dirty").unwrap();
    // Simulate agent crash edit in `api` while leaving `client` untouched.
    fs::write(t2_api.join("AGENT_CRASH.txt"), "written before crash\n").unwrap();

    let dead_pid: i64 = 999_999_987;
    ws_db
        .with_tx(|tx| {
            tx.execute(
                "INSERT INTO work_requests (request_id, command_id, conversation_id, source_kind, provider_instance_id, model, prompt, status, created_at_ms, updated_at_ms)
                 VALUES ('wr-dead-dirty', 'cmd-wr-dd', ?1, 'user', ?2, 'm', 'p', 'running', 1, 1)",
                rusqlite::params![t2_conv, scripted_pi],
            )?;
            tx.execute(
                "INSERT INTO attempts (attempt_id, request_id, attempt_no, status, cwd, locked_repos_json, process_pid, process_start_ms, acknowledged_at_ms, created_at_ms)
                 VALUES ('att-dead-dirty', 'wr-dead-dirty', 1, 'running', ?1, '[\"api\",\"client\"]', ?2, 1, 2, 1)",
                rusqlite::params![t2_repos.to_string_lossy(), dead_pid],
            )?;
            tx.execute(
                "UPDATE task_repos SET write_lock_attempt_id = 'att-dead-dirty' WHERE task_id = ?1 AND workspace_repo_id IN (?2, ?3)",
                rusqlite::params![t2_id, api_id, client_id],
            )?;
            tx.execute(
                "INSERT INTO attempt_checkpoints (attempt_id, workspace_repo_id, canonical_rel_path, before_ref, before_oid, before_head_oid, created_at_ms)
                 VALUES ('att-dead-dirty', ?1, ?2, ?3, ?4, ?5, 1),
                        ('att-dead-dirty', ?6, ?7, ?8, ?9, ?10, 1)",
                rusqlite::params![
                    api_id, format!("tasks/{t2_id}/repos/api"), cp_t2_api.before_ref, cp_t2_api.before_oid, cp_t2_api.before_head_oid,
                    client_id, format!("tasks/{t2_id}/repos/client"), cp_t2_client.before_ref, cp_t2_client.before_oid, cp_t2_client.before_head_oid,
                ],
            )?;
            // Second conversation in Task 2 in `cancelling` with dead PID on `shared`.
            tx.execute(
                "INSERT INTO conversations (conversation_id, kind, task_id, parent_conversation_id, title, provider_instance_id, created_at_ms, updated_at_ms)
                 VALUES ('conv-t2-cancelling', 'task_child', ?1, ?2, 'Cancelling child', ?3, 1, 1)",
                rusqlite::params![t2_id, t2_conv, scripted_pi],
            )?;
            tx.execute(
                "INSERT INTO work_requests (request_id, command_id, conversation_id, source_kind, provider_instance_id, model, prompt, status, created_at_ms, updated_at_ms)
                 VALUES ('wr-dead-cancel', 'cmd-wr-dc', 'conv-t2-cancelling', 'user', ?1, 'm', 'p', 'running', 1, 1)",
                rusqlite::params![scripted_pi],
            )?;
            tx.execute(
                "INSERT INTO attempts (attempt_id, request_id, attempt_no, status, cwd, locked_repos_json, process_pid, process_start_ms, acknowledged_at_ms, created_at_ms)
                 VALUES ('att-dead-cancel', 'wr-dead-cancel', 1, 'cancelling', ?1, '[\"shared\"]', ?2, 1, 2, 1)",
                rusqlite::params![t2_repos.join("shared").to_string_lossy(), dead_pid],
            )?;
            tx.execute(
                "UPDATE task_repos SET write_lock_attempt_id = 'att-dead-cancel' WHERE task_id = ?1 AND workspace_repo_id = ?2",
                rusqlite::params![t2_id, shared_id],
            )?;
            Ok(())
        })
        .unwrap();

    // Task 3: Live surviving subprocess in its own process group -> MUST become `uncertain` and
    //         RETAIN lock until `ResolveUncertainAttempt` terminates it!
    let (t3_id, t3_conv) = &tasks[2];
    let t3_api = ws_dir.join("tasks").join(t3_id).join("repos/api");
    let mut sleeper = Command::new("/bin/sh");
    sleeper.args(["-c", "sleep 30"]).process_group(0);
    let mut sleeper_child = sleeper.spawn().unwrap();
    let sleeper_pid = sleeper_child.id();
    let sleeper_start_ms = process_start_time_ms(sleeper_pid).unwrap_or(1);
    // Reap in background as soon as ResolveUncertainAttempt terminates it (just like PID 1 after crash).
    let reaper = thread::spawn(move || {
        let _ = sleeper_child.wait();
    });
    let cp_t3 = capture_baseline_checkpoint(&t3_api, "att-alive").unwrap();
    ws_db
        .with_tx(|tx| {
            tx.execute(
                "INSERT INTO work_requests (request_id, command_id, conversation_id, source_kind, provider_instance_id, model, prompt, status, created_at_ms, updated_at_ms)
                 VALUES ('wr-alive', 'cmd-wr-alive', ?1, 'user', ?2, 'm', 'p', 'running', 1, 1)",
                rusqlite::params![t3_conv, scripted_pi],
            )?;
            tx.execute(
                "INSERT INTO attempts (attempt_id, request_id, attempt_no, status, cwd, locked_repos_json, process_pid, process_start_ms, acknowledged_at_ms, created_at_ms)
                 VALUES ('att-alive', 'wr-alive', 1, 'running', ?1, '[\"api\"]', ?2, ?3, 2, 1)",
                rusqlite::params![t3_api.to_string_lossy(), sleeper_pid as i64, sleeper_start_ms],
            )?;
            tx.execute(
                "UPDATE task_repos SET write_lock_attempt_id = 'att-alive' WHERE task_id = ?1 AND workspace_repo_id = ?2",
                rusqlite::params![t3_id, api_id],
            )?;
            tx.execute(
                "INSERT INTO attempt_checkpoints (attempt_id, workspace_repo_id, canonical_rel_path, before_ref, before_oid, before_head_oid, created_at_ms)
                 VALUES ('att-alive', ?1, ?2, ?3, ?4, ?5, 1)",
                rusqlite::params![api_id, format!("tasks/{t3_id}/repos/api"), cp_t3.before_ref, cp_t3.before_oid, cp_t3.before_head_oid],
            )?;
            Ok(())
        })
        .unwrap();

    // Task 4: Dead PID, but `.git` removed so checkpoint reconciliation FAILS -> MUST become `uncertain` & retain lock!
    let (t4_id, t4_conv) = &tasks[3];
    let t4_api = ws_dir.join("tasks").join(t4_id).join("repos/api");
    let cp_t4 = capture_baseline_checkpoint(&t4_api, "att-ckpt-fail").unwrap();
    fs::remove_dir_all(t4_api.join(".git")).unwrap();
    ws_db
        .with_tx(|tx| {
            tx.execute(
                "INSERT INTO work_requests (request_id, command_id, conversation_id, source_kind, provider_instance_id, model, prompt, status, created_at_ms, updated_at_ms)
                 VALUES ('wr-ckpt-fail', 'cmd-wr-cf', ?1, 'user', ?2, 'm', 'p', 'running', 1, 1)",
                rusqlite::params![t4_conv, scripted_pi],
            )?;
            tx.execute(
                "INSERT INTO attempts (attempt_id, request_id, attempt_no, status, cwd, locked_repos_json, process_pid, process_start_ms, acknowledged_at_ms, created_at_ms)
                 VALUES ('att-ckpt-fail', 'wr-ckpt-fail', 1, 'running', ?1, '[\"api\"]', ?2, 1, 2, 1)",
                rusqlite::params![t4_api.to_string_lossy(), dead_pid],
            )?;
            tx.execute(
                "UPDATE task_repos SET write_lock_attempt_id = 'att-ckpt-fail' WHERE task_id = ?1 AND workspace_repo_id = ?2",
                rusqlite::params![t4_id, api_id],
            )?;
            tx.execute(
                "INSERT INTO attempt_checkpoints (attempt_id, workspace_repo_id, canonical_rel_path, before_ref, before_oid, before_head_oid, created_at_ms)
                 VALUES ('att-ckpt-fail', ?1, ?2, ?3, ?4, ?5, 1)",
                rusqlite::params![api_id, format!("tasks/{t4_id}/repos/api"), cp_t4.before_ref, cp_t4.before_oid, cp_t4.before_head_oid],
            )?;
            Ok(())
        })
        .unwrap();
    drop(ws_db);

    // Restart host -> runs startup recovery across all 4 tasks!
    let t1_id = t1_id.clone();
    let t2_id = t2_id.clone();
    let t3_id = t3_id.clone();
    let t4_id = t4_id.clone();
    let t1_conv = t1_conv.clone();
    let t2_conv = t2_conv.clone();
    let t3_conv = t3_conv.clone();
    let t4_conv = t4_conv.clone();
    let harness = harness.restart();
    let ws_db = harness.registry.open(&ws_id).unwrap();

    // Verify Row 1: unspawned `dispatching` -> `interrupted`, lock released, baseline pruned.
    let s1 = harness
        .threads
        .get_conversation(&GetConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: t1_conv,
            limit: 20,
            before_item_seq: 0,
        })
        .unwrap();
    assert_eq!(s1.attempts[0].status, AttemptStatus::Interrupted as i32);
    assert_eq!(
        s1.work_requests[0].status,
        WorkRequestStatus::Interrupted as i32
    );
    assert!(
        ws_db
            .list_attempt_checkpoints("att-unspawned")
            .unwrap()
            .is_empty()
    );
    assert!(
        harness
            .workspaces
            .get_task(&GetTaskRequest {
                workspace_id: ws_id.clone(),
                task_id: t1_id,
            })
            .unwrap()
            .repos
            .iter()
            .all(|r| r.write_lock_attempt_id.is_empty())
    );

    // Verify Row 2 & Row 3: dead PID dirty-start -> `interrupted` with exact before/after diff;
    // untouched `client` pruned; `cancelling` with dead PID -> `cancelled`; all Task 2 locks released!
    let s2 = harness
        .threads
        .get_conversation(&GetConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: t2_conv,
            limit: 20,
            before_item_seq: 0,
        })
        .unwrap();
    assert_eq!(s2.attempts[0].status, AttemptStatus::Interrupted as i32);
    let s2_cancel = harness
        .threads
        .get_conversation(&GetConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: "conv-t2-cancelling".to_owned(),
            limit: 20,
            before_item_seq: 0,
        })
        .unwrap();
    assert_eq!(
        s2_cancel.attempts[0].status,
        AttemptStatus::Cancelled as i32
    );
    assert_eq!(
        s2_cancel.work_requests[0].status,
        WorkRequestStatus::Cancelled as i32
    );

    let t2_cps = ws_db.list_attempt_checkpoints("att-dead-dirty").unwrap();
    assert_eq!(t2_cps.len(), 1, "untouched client baseline must be pruned");
    assert!(t2_cps[0].canonical_rel_path.ends_with("/api"));
    let diff_names = git_stdout(
        &t2_api,
        &[
            "diff",
            "--name-only",
            &t2_cps[0].before_ref,
            t2_cps[0].after_ref.as_deref().unwrap(),
        ],
    );
    assert_eq!(
        diff_names, "AGENT_CRASH.txt",
        "dirty-start checkpoint diff must isolate ONLY the crashed attempt's edit, not PRE_EXISTING.txt"
    );
    assert!(
        harness
            .workspaces
            .get_task(&GetTaskRequest {
                workspace_id: ws_id.clone(),
                task_id: t2_id,
            })
            .unwrap()
            .repos
            .iter()
            .all(|r| r.write_lock_attempt_id.is_empty())
    );

    // Verify Row 4a: alive external process -> `uncertain` AND lock RETAINED until ResolveUncertainAttempt!
    let s3 = harness
        .threads
        .get_conversation(&GetConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: t3_conv,
            limit: 20,
            before_item_seq: 0,
        })
        .unwrap();
    assert_eq!(s3.attempts[0].status, AttemptStatus::Uncertain as i32);
    let t3_state = harness
        .workspaces
        .get_task(&GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: t3_id.clone(),
        })
        .unwrap();
    assert_eq!(
        t3_state
            .repos
            .iter()
            .find(|r| r.repo_name == "api")
            .unwrap()
            .write_lock_attempt_id,
        "att-alive"
    );

    // Verify Row 4b: failed checkpoint reconciliation -> `uncertain` AND lock RETAINED!
    let s4 = harness
        .threads
        .get_conversation(&GetConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: t4_conv,
            limit: 20,
            before_item_seq: 0,
        })
        .unwrap();
    assert_eq!(s4.attempts[0].status, AttemptStatus::Uncertain as i32);
    let t4_state = harness
        .workspaces
        .get_task(&GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: t4_id,
        })
        .unwrap();
    assert_eq!(
        t4_state
            .repos
            .iter()
            .find(|r| r.repo_name == "api")
            .unwrap()
            .write_lock_attempt_id,
        "att-ckpt-fail"
    );

    // Resolve Task 3's alive uncertain attempt -> kills sleeper process group and releases lock!
    let res_alive = harness
        .threads
        .resolve_uncertain_attempt(ResolveUncertainAttemptRequest {
            command_id: "cmd-res-alive".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            attempt_id: "att-alive".to_owned(),
            resolution: "force_kill".to_owned(),
            note: "killed surviving sleeper".to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(res_alive.released_repos, vec!["api"]);
    reaper.join().unwrap();
    assert!(
        harness
            .workspaces
            .get_task(&GetTaskRequest {
                workspace_id: ws_id,
                task_id: t3_id,
            })
            .unwrap()
            .repos
            .iter()
            .all(|r| r.write_lock_attempt_id.is_empty())
    );
}

#[tokio::test]
async fn m2_4_review_launch_start_boundary_crash_before_pid_retains_locks_as_uncertain() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let (profile_id, scripted_pi, _) =
        create_scripted_and_codex_profile(&harness, "Review-P1-Launch");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-rev-p1-ws".to_owned(),
            profile_id,
            name: "Launch Boundary WS".to_owned(),
            clone_urls: urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-rev-p1-task".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Launch boundary crash".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            initial_prompt: String::new(),
        })
        .unwrap();
    let task_id = task.summary.unwrap().task_id;
    let main_conv = task.main_conversation_id;

    let saw_launch_boundary = Arc::new(AtomicBool::new(false));
    let saw_flag = Arc::clone(&saw_launch_boundary);
    let registry_for_hook = Arc::clone(&harness.registry);
    let ws_id_for_hook = ws_id.clone();

    // Verify `launch_started_at_ms` is durably persisted BEFORE provider dispatch begins, and
    // simulate an abrupt host crash immediately after provider spawn BEFORE PID persistence.
    harness
        .orchestrator
        .set_test_hooks(Some(Arc::new(OrchestratorTestHooks {
            before_provider_dispatch: Some(Arc::new(move |attempt_id: &str| {
                let ws_db = registry_for_hook.open(&ws_id_for_hook).unwrap();
                let (launch_ts, pid): (Option<i64>, Option<i64>) = ws_db
                    .with_conn(|conn| {
                        conn.query_row(
                            "SELECT launch_started_at_ms, process_pid FROM attempts WHERE attempt_id = ?1",
                            rusqlite::params![attempt_id],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .map_err(Into::into)
                    })
                    .unwrap();
                assert!(
                    launch_ts.is_some(),
                    "launch_started_at_ms must be committed BEFORE invoking provider adapter"
                );
                assert!(pid.is_none());
                saw_flag.store(true, Ordering::Release);
            })),
            simulate_crash_before_pid_persist: Some(Arc::new(|_| true)),
            ..Default::default()
        })));

    let spec = ScriptSpec {
        ack_delay_ms: 500,
        chunks: vec![ScriptChunk {
            text: "never reaches completion".to_owned(),
            delay_ms: 500,
        }],
        ..Default::default()
    };
    let resp = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-rev-p1-enq".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv.clone(),
            provider_instance_id: scripted_pi,
            model: "scripted".to_owned(),
            effort: String::new(),
            options_json: serde_json::to_string(&spec).unwrap(),
            prompt: "crash at spawn boundary".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let att_id = resp.attempt.unwrap().attempt_id;
    assert!(saw_launch_boundary.load(Ordering::Acquire));

    // Confirm workspace.db holds `status = 'dispatching'`, `launch_started_at_ms IS NOT NULL`,
    // `process_pid IS NULL`, `acknowledged_at_ms IS NULL`.
    {
        let ws_db = harness.registry.open(&ws_id).unwrap();
        let (st, launch_ts, pid, ack): (String, Option<i64>, Option<i64>, Option<i64>) = ws_db
            .with_conn(|conn| {
                conn.query_row(
                    "SELECT status, launch_started_at_ms, process_pid, acknowledged_at_ms
                     FROM attempts WHERE attempt_id = ?1",
                    rusqlite::params![att_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .map_err(Into::into)
            })
            .unwrap();
        assert_eq!(st, "dispatching");
        assert!(launch_ts.is_some());
        assert!(pid.is_none());
        assert!(ack.is_none());
    }

    // Host restarts -> startup recovery MUST classify this attempt as `uncertain` and retain ALL
    // 3 repo write locks (never treating post-launch-boundary `dispatching` as unspawned!).
    let harness = harness.restart();
    let snap = harness
        .threads
        .get_conversation(&GetConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv,
            limit: 20,
            before_item_seq: 0,
        })
        .unwrap();
    assert_eq!(snap.attempts[0].status, AttemptStatus::Uncertain as i32);
    let task_after = harness
        .workspaces
        .get_task(&GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
        })
        .unwrap();
    for repo in &task_after.repos {
        assert_eq!(
            repo.write_lock_attempt_id, att_id,
            "write lock on '{}' must be retained across restart when launch boundary was crossed",
            repo.repo_name
        );
    }

    // ResolveUncertainAttempt cleans up and releases all locks cleanly.
    let resolved = harness
        .threads
        .resolve_uncertain_attempt(ResolveUncertainAttemptRequest {
            command_id: "cmd-rev-p1-res".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            attempt_id: att_id,
            resolution: "interrupted".to_owned(),
            note: "confirmed stopped".to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(resolved.released_repos, vec!["api", "client", "shared"]);
}

#[tokio::test]
async fn m2_4_review_dropped_enqueue_future_during_blocking_admission_still_dispatches_and_settles()
{
    use std::sync::{Condvar, Mutex};

    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let (profile_id, scripted_pi, _) =
        create_scripted_and_codex_profile(&harness, "Review-P1-Drop");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-rev-drop-ws".to_owned(),
            profile_id,
            name: "Dropped Future WS".to_owned(),
            clone_urls: urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-rev-drop-task".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Drop enqueue future mid-admission".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            initial_prompt: String::new(),
        })
        .unwrap();
    let task_id = task.summary.unwrap().task_id;
    let main_conv = task.main_conversation_id;

    // Gate inside the blocking admission worker so we can drop the caller's `enqueue_work`
    // future while `spawn_blocking` is in flight, then release it and verify host-owned dispatch!
    let entered = Arc::new((Mutex::new(false), Condvar::new()));
    let release = Arc::new((Mutex::new(false), Condvar::new()));
    let entered_hook = Arc::clone(&entered);
    let release_hook = Arc::clone(&release);

    harness
        .orchestrator
        .set_test_hooks(Some(Arc::new(OrchestratorTestHooks {
            inside_admission_worker: Some(Arc::new(move |_| {
                let (lock, cv) = &*entered_hook;
                *lock.lock().unwrap() = true;
                cv.notify_all();

                let (rlock, rcv) = &*release_hook;
                let mut ready = rlock.lock().unwrap();
                while !*ready {
                    ready = rcv.wait(ready).unwrap();
                }
            })),
            ..Default::default()
        })));

    let spec = ScriptSpec {
        ack_delay_ms: 5,
        chunks: vec![ScriptChunk {
            text: "Host-owned admission completed even after RPC future drop".to_owned(),
            delay_ms: 5,
        }],
        write_files: vec![ScriptFileWrite {
            rel_path: "api/HOST_OWNED.txt".to_owned(),
            content: "dispatched-despite-drop\n".to_owned(),
        }],
        ..Default::default()
    };

    let threads = Arc::clone(&harness.threads);
    let ws_id_req = ws_id.clone();
    let conv_req = main_conv.clone();
    let enqueue_handle = tokio::spawn(async move {
        threads
            .enqueue_work(EnqueueWorkRequest {
                command_id: "cmd-rev-drop-enq".to_owned(),
                workspace_id: ws_id_req,
                profile_id: String::new(),
                conversation_id: conv_req,
                provider_instance_id: scripted_pi,
                model: "scripted".to_owned(),
                effort: String::new(),
                options_json: serde_json::to_string(&spec).unwrap(),
                prompt: "Write file after future dropped".to_owned(),
                target_repos: Vec::new(),
                anchors_json: "[]".to_owned(),
                expected_revision: 0,
            })
            .await
    });

    // Wait until the blocking admission worker is actively running.
    tokio::task::spawn_blocking({
        let entered = Arc::clone(&entered);
        move || {
            let (lock, cv) = &*entered;
            let mut guard = lock.lock().unwrap();
            while !*guard {
                guard = cv.wait(guard).unwrap();
            }
        }
    })
    .await
    .unwrap();

    // Cancel/drop the caller's `enqueue_work` future while admission is still blocked!
    enqueue_handle.abort();
    let _ = enqueue_handle.await;

    // Release the blocking admission worker so it commits admission & hands off to dispatch.
    {
        let (lock, cv) = &*release;
        *lock.lock().unwrap() = true;
        cv.notify_all();
    }

    // Host-owned task must still launch, complete, write the file, and release all locks!
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let snap = harness
            .threads
            .get_conversation(&GetConversationRequest {
                workspace_id: ws_id.clone(),
                profile_id: String::new(),
                conversation_id: main_conv.clone(),
                limit: 20,
                before_item_seq: 0,
            })
            .unwrap();
        if snap
            .attempts
            .first()
            .is_some_and(|a| a.status == AttemptStatus::Completed as i32)
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "attempt committed during dropped enqueue_work future never launched/settled"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let api_file = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("tasks")
        .join(&task_id)
        .join("repos/api/HOST_OWNED.txt");
    assert_eq!(
        fs::read_to_string(&api_file).unwrap(),
        "dispatched-despite-drop\n"
    );
    assert!(
        harness
            .workspaces
            .get_task(&GetTaskRequest {
                workspace_id: ws_id,
                task_id,
            })
            .unwrap()
            .repos
            .iter()
            .all(|r| r.write_lock_attempt_id.is_empty())
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn m2_4_review_cancel_attempt_interleaved_with_runtime_registration_cancels_cleanly() {
    use std::sync::{
        Condvar, Mutex,
        atomic::{AtomicUsize, Ordering},
    };

    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let (profile_id, scripted_pi, _) =
        create_scripted_and_codex_profile(&harness, "Review-P2-CancelRace");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-rev-cancel-ws".to_owned(),
            profile_id,
            name: "Cancel Race WS".to_owned(),
            clone_urls: urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-rev-cancel-task".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Cancel vs runtime registration race".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            initial_prompt: String::new(),
        })
        .unwrap();
    let task_id = task.summary.unwrap().task_id;
    let main_conv = task.main_conversation_id;
    let api_dir = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("tasks")
        .join(&task_id)
        .join("repos/api");

    // --- Interleaving A (exact 5-step race):
    // 1. Dispatch pauses in `before_runtime_registered` (attempt committed in DB, NOT in active_attempts).
    // 2. CancelAttempt starts -> pre-TX lookup sees `active_attempts[att_id] == None` -> enters `before_cancel_tx`.
    // 3. Dispatch resumes -> inserts runtime into `active_attempts` -> sees DB still `'dispatching'` ->
    //    commits `launch_started_at_ms` -> enters `before_provider_dispatch` and releases CancelAttempt's TX.
    // 4. CancelAttempt commits `'cancelling'`, re-resolves `active_attempts` (finds runtime!), signals cancel.
    // 5. Dispatch resumes -> calls `dispatch_turn` -> `set_handle` immediately cancels -> settles as `Cancelled`! ---
    let attempt_id_slot: Arc<(Mutex<Option<String>>, Condvar)> =
        Arc::new((Mutex::new(None), Condvar::new()));
    let cancel_saw_none_before_tx = Arc::new((Mutex::new(false), Condvar::new()));
    let allow_cancel_tx = Arc::new((Mutex::new(false), Condvar::new()));
    let cancel_finished = Arc::new((Mutex::new(false), Condvar::new()));

    let slot_before_reg = Arc::clone(&attempt_id_slot);
    let wait_cancel_before_tx = Arc::clone(&cancel_saw_none_before_tx);
    let cancel_entered_hook = Arc::clone(&cancel_saw_none_before_tx);
    let allow_cancel_hook = Arc::clone(&allow_cancel_tx);
    let release_cancel_from_dispatch = Arc::clone(&allow_cancel_tx);
    let cancel_done_dispatch = Arc::clone(&cancel_finished);

    harness
        .orchestrator
        .set_test_hooks(Some(Arc::new(OrchestratorTestHooks {
            before_runtime_registered: Some(Arc::new(move |att_id: &str| {
                // Publish attempt_id while runtime is NOT yet in `active_attempts`, then wait
                // until CancelAttempt has already run its pre-TX lookup (observing None).
                {
                    let (l, cv) = &*slot_before_reg;
                    *l.lock().unwrap() = Some(att_id.to_owned());
                    cv.notify_all();
                }
                let (cl, ccv) = &*wait_cancel_before_tx;
                let mut seen = cl.lock().unwrap();
                while !*seen {
                    seen = ccv.wait(seen).unwrap();
                }
            })),
            before_cancel_tx: Some(Arc::new(move |_| {
                // Pre-TX lookup has just completed with `None`; let dispatch register runtime and
                // commit its launch boundary before CancelAttempt runs its DB transaction!
                {
                    let (l, cv) = &*cancel_entered_hook;
                    *l.lock().unwrap() = true;
                    cv.notify_all();
                }
                let (al, acv) = &*allow_cancel_hook;
                let mut ok = al.lock().unwrap();
                while !*ok {
                    ok = acv.wait(ok).unwrap();
                }
            })),
            before_provider_dispatch: Some(Arc::new(move |_| {
                // Runtime is registered AND launch boundary committed while status was still
                // 'dispatching'; now let CancelAttempt commit 'cancelling' and re-resolve runtime!
                {
                    let (al, acv) = &*release_cancel_from_dispatch;
                    *al.lock().unwrap() = true;
                    acv.notify_all();
                }
                let (dl, dcv) = &*cancel_done_dispatch;
                let mut done = dl.lock().unwrap();
                while !*done {
                    done = dcv.wait(done).unwrap();
                }
            })),
            ..Default::default()
        })));

    let slow_spec = ScriptSpec {
        ack_delay_ms: 40,
        chunks: vec![ScriptChunk {
            text: "Should be cancelled before writing".to_owned(),
            delay_ms: 250,
        }],
        write_files: vec![ScriptFileWrite {
            rel_path: "api/RUNAWAY_WRITE.txt".to_owned(),
            content: "must-never-be-written\n".to_owned(),
        }],
        ..Default::default()
    };

    let threads_enq = Arc::clone(&harness.threads);
    let ws_id_enq = ws_id.clone();
    let conv_enq = main_conv.clone();
    let pi_enq = scripted_pi.clone();
    let enq_task = tokio::spawn(async move {
        threads_enq
            .enqueue_work(EnqueueWorkRequest {
                command_id: "cmd-rev-cancel-enq-a".to_owned(),
                workspace_id: ws_id_enq,
                profile_id: String::new(),
                conversation_id: conv_enq,
                provider_instance_id: pi_enq,
                model: "scripted".to_owned(),
                effort: String::new(),
                options_json: serde_json::to_string(&slow_spec).unwrap(),
                prompt: "Interleaving A".to_owned(),
                target_repos: Vec::new(),
                anchors_json: "[]".to_owned(),
                expected_revision: 0,
            })
            .await
            .unwrap()
    });

    // Wait for attempt_id to reach `before_runtime_registered` (committed in DB, NOT in active_attempts yet).
    let att_a_id = tokio::task::spawn_blocking({
        let slot = Arc::clone(&attempt_id_slot);
        move || {
            let (l, cv) = &*slot;
            let mut guard = l.lock().unwrap();
            while guard.is_none() {
                guard = cv.wait(guard).unwrap();
            }
            guard.clone().unwrap()
        }
    })
    .await
    .unwrap();

    // Run CancelAttempt while runtime is not yet registered!
    let cancel_resp = harness
        .threads
        .cancel_attempt(CancelAttemptRequest {
            command_id: "cmd-rev-cancel-a".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            attempt_id: att_a_id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(
        cancel_resp.attempt.unwrap().status,
        AttemptStatus::Cancelling as i32
    );

    // Let `spawn_dispatched_attempt` proceed into `dispatch_turn` + `set_handle`.
    {
        let (dl, dcv) = &*cancel_finished;
        *dl.lock().unwrap() = true;
        dcv.notify_all();
    }
    let _ = enq_task.await.unwrap();

    // Attempt MUST settle as Cancelled (never Completed) and NEVER write RUNAWAY_WRITE.txt!
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let snap = harness
            .threads
            .get_conversation(&GetConversationRequest {
                workspace_id: ws_id.clone(),
                profile_id: String::new(),
                conversation_id: main_conv.clone(),
                limit: 20,
                before_item_seq: 0,
            })
            .unwrap();
        let att = snap
            .attempts
            .iter()
            .find(|a| a.attempt_id == att_a_id)
            .unwrap();
        if att.status == AttemptStatus::Cancelled as i32 {
            break;
        }
        assert_ne!(
            att.status,
            AttemptStatus::Completed as i32,
            "cancelled attempt must NEVER run to completion!"
        );
        assert!(Instant::now() < deadline, "timed out waiting for cancel A");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!api_dir.join("RUNAWAY_WRITE.txt").exists());

    // --- Interleaving B: CancelAttempt commits BEFORE the launch-start DB boundary -> provider
    //     adapter must NOT even be invoked! ---
    let slot_b: Arc<(Mutex<Option<String>>, Condvar)> =
        Arc::new((Mutex::new(None), Condvar::new()));
    let resume_b = Arc::new((Mutex::new(false), Condvar::new()));
    let dispatch_count_b = Arc::new(AtomicUsize::new(0));
    let slot_b_hook = Arc::clone(&slot_b);
    let resume_b_hook = Arc::clone(&resume_b);
    let count_b_hook = Arc::clone(&dispatch_count_b);

    harness
        .orchestrator
        .set_test_hooks(Some(Arc::new(OrchestratorTestHooks {
            after_runtime_registered: Some(Arc::new(move |att_id: &str| {
                {
                    let (l, cv) = &*slot_b_hook;
                    *l.lock().unwrap() = Some(att_id.to_owned());
                    cv.notify_all();
                }
                let (rl, rcv) = &*resume_b_hook;
                let mut ok = rl.lock().unwrap();
                while !*ok {
                    ok = rcv.wait(ok).unwrap();
                }
            })),
            before_provider_dispatch: Some(Arc::new(move |_| {
                count_b_hook.fetch_add(1, Ordering::AcqRel);
            })),
            ..Default::default()
        })));

    let threads_b = Arc::clone(&harness.threads);
    let ws_id_b = ws_id.clone();
    let conv_b = main_conv.clone();
    let enq_b = tokio::spawn(async move {
        threads_b
            .enqueue_work(EnqueueWorkRequest {
                command_id: "cmd-rev-cancel-enq-b".to_owned(),
                workspace_id: ws_id_b,
                profile_id: String::new(),
                conversation_id: conv_b,
                provider_instance_id: scripted_pi,
                model: "scripted".to_owned(),
                effort: String::new(),
                options_json: "{}".to_owned(),
                prompt: "Interleaving B".to_owned(),
                target_repos: Vec::new(),
                anchors_json: "[]".to_owned(),
                expected_revision: 0,
            })
            .await
            .unwrap()
    });

    let att_b_id = tokio::task::spawn_blocking({
        let slot = Arc::clone(&slot_b);
        move || {
            let (l, cv) = &*slot;
            let mut guard = l.lock().unwrap();
            while guard.is_none() {
                guard = cv.wait(guard).unwrap();
            }
            guard.clone().unwrap()
        }
    })
    .await
    .unwrap();

    harness
        .threads
        .cancel_attempt(CancelAttemptRequest {
            command_id: "cmd-rev-cancel-b".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            attempt_id: att_b_id.clone(),
        })
        .await
        .unwrap();

    {
        let (rl, rcv) = &*resume_b;
        *rl.lock().unwrap() = true;
        rcv.notify_all();
    }
    let _ = enq_b.await.unwrap();

    let snap_b = harness
        .threads
        .get_conversation(&GetConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv,
            limit: 20,
            before_item_seq: 0,
        })
        .unwrap();
    let att_b = snap_b
        .attempts
        .iter()
        .find(|a| a.attempt_id == att_b_id)
        .unwrap();
    assert_eq!(att_b.status, AttemptStatus::Cancelled as i32);
    assert_eq!(
        dispatch_count_b.load(Ordering::Acquire),
        0,
        "provider adapter must never be invoked when cancel wins before launch boundary"
    );
    assert!(
        harness
            .workspaces
            .get_task(&GetTaskRequest {
                workspace_id: ws_id,
                task_id,
            })
            .unwrap()
            .repos
            .iter()
            .all(|r| r.write_lock_attempt_id.is_empty())
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn m2_4_review_cancel_watchdog_while_handle_pending_blocks_resolve_until_confirmed_stop() {
    use std::sync::{Condvar, Mutex};

    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let (profile_id, scripted_pi, _) =
        create_scripted_and_codex_profile(&harness, "Review2-P1-HandlePending");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-rev2-p1-ws".to_owned(),
            profile_id,
            name: "Handle Pending WS".to_owned(),
            clone_urls: urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-rev2-p1-task".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Watchdog vs handle install race".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            initial_prompt: String::new(),
        })
        .unwrap();
    let task_id = task.summary.unwrap().task_id;
    let main_conv = task.main_conversation_id;
    let api_dir = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("tasks")
        .join(&task_id)
        .join("repos/api");

    // --- Part 1: Provider already dispatched & running, paused BEFORE `runtime.set_handle(handle)`.
    // Watchdog expires -> marks `uncertain` with no PID while keeping runtime ownership in
    // `active_attempts`. `ResolveUncertainAttempt` MUST reject and retain locks until handle
    // installation + force_kill + confirmed stop complete, and `api/late.txt` is NEVER written! ---
    let att_slot: Arc<(Mutex<Option<String>>, Condvar)> =
        Arc::new((Mutex::new(None), Condvar::new()));
    let resume_handle_install = Arc::new((Mutex::new(false), Condvar::new()));
    let att_slot_hook = Arc::clone(&att_slot);
    let resume_hook = Arc::clone(&resume_handle_install);

    harness
        .orchestrator
        .set_test_hooks(Some(Arc::new(OrchestratorTestHooks {
            after_provider_dispatch_before_handle_install: Some(Arc::new(move |att_id: &str| {
                {
                    let (l, cv) = &*att_slot_hook;
                    *l.lock().unwrap() = Some(att_id.to_owned());
                    cv.notify_all();
                }
                let (rl, rcv) = &*resume_hook;
                let mut ok = rl.lock().unwrap();
                while !*ok {
                    ok = rcv.wait(ok).unwrap();
                }
            })),
            ..Default::default()
        })));

    // Use a 3.5s chunk delay (> 30ms cancel_grace + 1500ms force-kill wait + 500ms resolve wait)
    // so the provider is genuinely alive during the entire watchdog + first-resolve window and
    // would write `api/late.txt` if not force-killed before lock release.
    let opts1 = json!({
        "cancel_grace_ms": 30,
        "script_spec": ScriptSpec {
            ack_delay_ms: 5,
            chunks: vec![ScriptChunk {
                text: "slow write".to_owned(),
                delay_ms: 3_500,
            }],
            write_files: vec![ScriptFileWrite {
                rel_path: "api/late.txt".to_owned(),
                content: "late-write-must-not-happen\n".to_owned(),
            }],
            ..Default::default()
        }
    });

    let threads_enq1 = Arc::clone(&harness.threads);
    let ws_id_enq1 = ws_id.clone();
    let conv_enq1 = main_conv.clone();
    let pi_enq1 = scripted_pi.clone();
    let enq1_task = tokio::spawn(async move {
        threads_enq1
            .enqueue_work(EnqueueWorkRequest {
                command_id: "cmd-rev2-p1-enq1".to_owned(),
                workspace_id: ws_id_enq1,
                profile_id: String::new(),
                conversation_id: conv_enq1,
                provider_instance_id: pi_enq1,
                model: "scripted".to_owned(),
                effort: String::new(),
                options_json: opts1.to_string(),
                prompt: "Attempt with delayed handle install".to_owned(),
                target_repos: Vec::new(),
                anchors_json: "[]".to_owned(),
                expected_revision: 0,
            })
            .await
            .unwrap()
    });

    // Wait until `dispatch_turn` has returned and dispatcher is paused right before `set_handle`.
    let att1_id = tokio::task::spawn_blocking({
        let slot = Arc::clone(&att_slot);
        move || {
            let (l, cv) = &*slot;
            let mut guard = l.lock().unwrap();
            while guard.is_none() {
                guard = cv.wait(guard).unwrap();
            }
            guard.clone().unwrap()
        }
    })
    .await
    .unwrap();

    harness
        .threads
        .cancel_attempt(CancelAttemptRequest {
            command_id: "cmd-rev2-p1-cancel1".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            attempt_id: att1_id.clone(),
        })
        .await
        .unwrap();

    // Wait for watchdog escalation to mark attempt `uncertain` (with no PID and handle still pending).
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &main_conv,
        &att1_id,
        &[AttemptStatus::Uncertain],
    )
    .await;

    // Resolving while handle is still uninstalled and provider is still running MUST be rejected!
    let blocked = harness
        .threads
        .resolve_uncertain_attempt(ResolveUncertainAttemptRequest {
            command_id: "cmd-rev2-p1-res1-early".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            attempt_id: att1_id.clone(),
            resolution: "cancelled".to_owned(),
            note: "early resolve must be rejected".to_owned(),
        })
        .await
        .unwrap_err();
    assert!(
        matches!(blocked, HostError::FailedPrecondition(_)),
        "expected FailedPrecondition while provider handle is pending stop confirmation, got: {blocked:?}"
    );
    let task_still_locked = harness
        .workspaces
        .get_task(&GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
        })
        .unwrap();
    assert!(
        task_still_locked
            .repos
            .iter()
            .all(|r| r.write_lock_attempt_id == att1_id),
        "all 3 write locks must remain held while live provider stop is unconfirmed"
    );

    // Release handle installation -> `set_handle` immediately forwards `force_kill()` ->
    // provider exits cleanly without writing `api/late.txt` -> resolve now succeeds!
    {
        let (rl, rcv) = &*resume_handle_install;
        *rl.lock().unwrap() = true;
        rcv.notify_all();
    }
    let _ = enq1_task.await.unwrap();

    let resolved1 = harness
        .threads
        .resolve_uncertain_attempt(ResolveUncertainAttemptRequest {
            command_id: "cmd-rev2-p1-res1-ok".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            attempt_id: att1_id,
            resolution: "cancelled".to_owned(),
            note: "provider stop confirmed".to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(resolved1.released_repos, vec!["api", "client", "shared"]);
    assert!(
        !api_dir.join("late.txt").exists(),
        "force-killed provider must NEVER write api/late.txt"
    );

    // --- Part 2: Delayed dispatcher paused BEFORE `dispatch_turn` while watchdog marks `uncertain`.
    // `ResolveUncertainAttempt` rejects while dispatcher is still paused; once dispatcher resumes,
    // it sees `runtime.is_settled() == true`, refuses to launch the provider, and releases
    // in-process ownership so `ResolveUncertainAttempt` succeeds cleanly! ---
    let att2_slot: Arc<(Mutex<Option<String>>, Condvar)> =
        Arc::new((Mutex::new(None), Condvar::new()));
    let resume_before_dispatch = Arc::new((Mutex::new(false), Condvar::new()));
    let att2_slot_hook = Arc::clone(&att2_slot);
    let resume2_hook = Arc::clone(&resume_before_dispatch);

    harness
        .orchestrator
        .set_test_hooks(Some(Arc::new(OrchestratorTestHooks {
            before_provider_dispatch: Some(Arc::new(move |att_id: &str| {
                {
                    let (l, cv) = &*att2_slot_hook;
                    *l.lock().unwrap() = Some(att_id.to_owned());
                    cv.notify_all();
                }
                let (rl, rcv) = &*resume2_hook;
                let mut ok = rl.lock().unwrap();
                while !*ok {
                    ok = rcv.wait(ok).unwrap();
                }
            })),
            ..Default::default()
        })));

    let opts2 = json!({
        "cancel_grace_ms": 30,
        "script_spec": ScriptSpec {
            ack_delay_ms: 5,
            write_files: vec![ScriptFileWrite {
                rel_path: "api/delayed_spawn.txt".to_owned(),
                content: "must-never-spawn\n".to_owned(),
            }],
            ..Default::default()
        }
    });
    let threads_enq2 = Arc::clone(&harness.threads);
    let ws_id_enq2 = ws_id.clone();
    let conv_enq2 = main_conv.clone();
    let enq2_task = tokio::spawn(async move {
        threads_enq2
            .enqueue_work(EnqueueWorkRequest {
                command_id: "cmd-rev2-p1-enq2".to_owned(),
                workspace_id: ws_id_enq2,
                profile_id: String::new(),
                conversation_id: conv_enq2,
                provider_instance_id: scripted_pi,
                model: "scripted".to_owned(),
                effort: String::new(),
                options_json: opts2.to_string(),
                prompt: "Delayed dispatcher after settlement".to_owned(),
                target_repos: Vec::new(),
                anchors_json: "[]".to_owned(),
                expected_revision: 0,
            })
            .await
            .unwrap()
    });

    let att2_id = tokio::task::spawn_blocking({
        let slot = Arc::clone(&att2_slot);
        move || {
            let (l, cv) = &*slot;
            let mut guard = l.lock().unwrap();
            while guard.is_none() {
                guard = cv.wait(guard).unwrap();
            }
            guard.clone().unwrap()
        }
    })
    .await
    .unwrap();

    harness
        .threads
        .cancel_attempt(CancelAttemptRequest {
            command_id: "cmd-rev2-p1-cancel2".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            attempt_id: att2_id.clone(),
        })
        .await
        .unwrap();

    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &main_conv,
        &att2_id,
        &[AttemptStatus::Uncertain],
    )
    .await;

    let blocked2 = harness
        .threads
        .resolve_uncertain_attempt(ResolveUncertainAttemptRequest {
            command_id: "cmd-rev2-p1-res2-early".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            attempt_id: att2_id.clone(),
            resolution: "cancelled".to_owned(),
            note: "dispatcher still pending".to_owned(),
        })
        .await
        .unwrap_err();
    assert!(matches!(blocked2, HostError::FailedPrecondition(_)));

    // Release delayed dispatcher -> must see `runtime.is_settled() == true`, skip `dispatch_turn`,
    // and release ownership so resolve succeeds!
    {
        let (rl, rcv) = &*resume_before_dispatch;
        *rl.lock().unwrap() = true;
        rcv.notify_all();
    }
    let _ = enq2_task.await.unwrap();

    let resolved2 = harness
        .threads
        .resolve_uncertain_attempt(ResolveUncertainAttemptRequest {
            command_id: "cmd-rev2-p1-res2-ok".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            attempt_id: att2_id,
            resolution: "cancelled".to_owned(),
            note: "delayed dispatcher exited cleanly".to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(resolved2.released_repos, vec!["api", "client", "shared"]);
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert!(
        !api_dir.join("delayed_spawn.txt").exists(),
        "delayed dispatcher must NEVER launch provider after settlement"
    );
    assert!(
        harness
            .workspaces
            .get_task(&GetTaskRequest {
                workspace_id: ws_id,
                task_id,
            })
            .unwrap()
            .repos
            .iter()
            .all(|r| r.write_lock_attempt_id.is_empty())
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn m2_4_review_enqueue_work_returns_only_attempt_belonging_to_enqueued_request() {
    use std::sync::{
        Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    };

    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let (profile_id, scripted_pi, _) =
        create_scripted_and_codex_profile(&harness, "Review2-P2-EnqueueAttemptFilter");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-rev2-p2-ws".to_owned(),
            profile_id,
            name: "Enqueue Attempt Filter WS".to_owned(),
            clone_urls: urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-rev2-p2-task".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Filter admitted attempt by request_id".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            initial_prompt: String::new(),
        })
        .unwrap();
    let main_conv = task.main_conversation_id;

    // Pause ONLY the first admission worker (Request A's) before it acquires the task lock,
    // then submit Request B in the same conversation so Request B's admission call admits Request A!
    let paused_once = Arc::new(AtomicBool::new(false));
    let first_entered = Arc::new((Mutex::new(false), Condvar::new()));
    let release_first = Arc::new((Mutex::new(false), Condvar::new()));
    let paused_once_hook = Arc::clone(&paused_once);
    let first_entered_hook = Arc::clone(&first_entered);
    let release_first_hook = Arc::clone(&release_first);

    harness
        .orchestrator
        .set_test_hooks(Some(Arc::new(OrchestratorTestHooks {
            inside_admission_worker: Some(Arc::new(move |_| {
                if !paused_once_hook.swap(true, Ordering::AcqRel) {
                    {
                        let (l, cv) = &*first_entered_hook;
                        *l.lock().unwrap() = true;
                        cv.notify_all();
                    }
                    let (rl, rcv) = &*release_first_hook;
                    let mut ok = rl.lock().unwrap();
                    while !*ok {
                        ok = rcv.wait(ok).unwrap();
                    }
                }
            })),
            ..Default::default()
        })));

    let fast_spec = ScriptSpec {
        ack_delay_ms: 5,
        chunks: vec![ScriptChunk {
            text: "ok".to_owned(),
            delay_ms: 40,
        }],
        ..Default::default()
    };
    let opts = serde_json::to_string(&fast_spec).unwrap();

    // Start Request A; its admission worker pauses before acquiring `task_layout_lock`.
    let threads_a = Arc::clone(&harness.threads);
    let ws_a = ws_id.clone();
    let conv_a = main_conv.clone();
    let pi_a = scripted_pi.clone();
    let opts_a = opts.clone();
    let enq_a_task = tokio::spawn(async move {
        threads_a
            .enqueue_work(EnqueueWorkRequest {
                command_id: "cmd-rev2-p2-enq-a".to_owned(),
                workspace_id: ws_a,
                profile_id: String::new(),
                conversation_id: conv_a,
                provider_instance_id: pi_a,
                model: "scripted".to_owned(),
                effort: String::new(),
                options_json: opts_a,
                prompt: "Prompt A".to_owned(),
                target_repos: Vec::new(),
                anchors_json: "[]".to_owned(),
                expected_revision: 0,
            })
            .await
            .unwrap()
    });

    tokio::task::spawn_blocking({
        let entered = Arc::clone(&first_entered);
        move || {
            let (l, cv) = &*entered;
            let mut guard = l.lock().unwrap();
            while !*guard {
                guard = cv.wait(guard).unwrap();
            }
        }
    })
    .await
    .unwrap();

    // Submit Request B while A's admission worker is paused -> B's `try_admit_conversation`
    // progresses A, so B's response MUST return B's queued `work_request` with `attempt: None`!
    let resp_b = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-rev2-p2-enq-b".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv.clone(),
            provider_instance_id: scripted_pi,
            model: "scripted".to_owned(),
            effort: String::new(),
            options_json: opts,
            prompt: "Prompt B".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let wr_b = resp_b.work_request.unwrap();
    assert_eq!(wr_b.status, WorkRequestStatus::Queued as i32);
    assert!(
        resp_b.attempt.is_none(),
        "EnqueueWork for B must NOT return A's admitted attempt: {:?}",
        resp_b.attempt
    );

    // Release Request A's admission worker and verify both A and B complete cleanly!
    {
        let (rl, rcv) = &*release_first;
        *rl.lock().unwrap() = true;
        rcv.notify_all();
    }
    let resp_a = enq_a_task.await.unwrap();
    let wr_a = resp_a.work_request.unwrap();
    assert_ne!(wr_a.request_id, wr_b.request_id);

    wait_for_request_status_in_harness(
        &harness,
        &ws_id,
        &main_conv,
        &wr_a.request_id,
        &[WorkRequestStatus::Completed],
    )
    .await;
    wait_for_request_status_in_harness(
        &harness,
        &ws_id,
        &main_conv,
        &wr_b.request_id,
        &[WorkRequestStatus::Completed],
    )
    .await;
}

async fn send_raw_mcp_http(
    addr: std::net::SocketAddr,
    method: &str,
    path: &str,
    extra_headers: &[(&str, &str)],
    body: Option<&[u8]>,
) -> (u16, String, Vec<u8>) {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpStream;

    let mut stream = TcpStream::connect(addr).await.expect("connect MCP server");
    let body_bytes = body.unwrap_or(&[]);
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Length: {}\r\n",
        body_bytes.len()
    );
    if body.is_some() {
        req.push_str("Content-Type: application/json\r\n");
    }
    for (k, v) in extra_headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).await.unwrap();
    if !body_bytes.is_empty() {
        stream.write_all(body_bytes).await.unwrap();
    }
    stream.flush().await.unwrap();

    let mut reader = BufReader::new(stream);
    let mut status_line = String::new();
    reader.read_line(&mut status_line).await.unwrap();
    let status_code: u16 = status_line
        .split_whitespace()
        .nth(1)
        .expect("HTTP status code")
        .parse()
        .unwrap();

    let mut headers_raw = String::new();
    let mut content_length: usize = 0;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).await.unwrap();
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("content-length")
        {
            content_length = v.trim().parse().unwrap_or(0);
        }
        headers_raw.push_str(&line);
    }

    let mut resp_body = vec![0u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut resp_body).await.unwrap();
    }
    (status_code, headers_raw, resp_body)
}

async fn mcp_post_json(
    addr: std::net::SocketAddr,
    token: &str,
    payload: serde_json::Value,
) -> (u16, serde_json::Value) {
    let path = format!("/mcp/{token}");
    let auth = format!("Bearer {token}");
    let bytes = serde_json::to_vec(&payload).unwrap();
    let (status, _, resp_bytes) = send_raw_mcp_http(
        addr,
        "POST",
        &path,
        &[("Authorization", auth.as_str())],
        Some(&bytes),
    )
    .await;
    let body = if resp_bytes.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_slice(&resp_bytes).expect("parse MCP JSON response")
    };
    (status, body)
}

fn git_in(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_AUTHOR_NAME", "Test User")
        .env("GIT_AUTHOR_EMAIL", "test@devcroft.local")
        .env("GIT_COMMITTER_NAME", "Test User")
        .env("GIT_COMMITTER_EMAIL", "test@devcroft.local")
        .args(args)
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {:?} failed in {}: {}",
        args,
        repo.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn init_source_repo(root: &Path, name: &str) -> PathBuf {
    let repo = root.join(name);
    fs::create_dir_all(&repo).unwrap();
    git_in(&repo, &["init", "-q", "-b", "main"]);
    fs::write(repo.join("README.md"), format!("# {name}\n")).unwrap();
    git_in(&repo, &["add", "README.md"]);
    git_in(&repo, &["commit", "-qm", "Seed"]);
    repo
}

fn create_scripted_profile(harness: &HostHarness) -> (String, String) {
    let profile = harness
        .profiles
        .upsert(UpsertProfileRequest {
            command_id: format!("cmd-prof-scripted-{}", uuid::Uuid::new_v4()),
            profile_id: String::new(),
            name: "Scripted MCP Profile".to_owned(),
            gh_config_dir: String::new(),
            git_author_name: "Test User".to_owned(),
            git_author_email: "test@devcroft.local".to_owned(),
            ssh_command: String::new(),
            instructions_md: String::new(),
            skills_dir: String::new(),
            provider_instances: vec![ProviderInstanceInput {
                provider_instance_id: String::new(),
                provider: ProviderKind::Scripted as i32,
                display_name: "Scripted".to_owned(),
                home_dir: String::new(),
                app_data_dir: String::new(),
                shared_default_account: false,
                default_model: "scripted".to_owned(),
                default_effort: String::new(),
                config_json: "{}".to_owned(),
            }],
        })
        .unwrap();
    let pi_id = profile.provider_instances[0].provider_instance_id.clone();
    (profile.profile_id, pi_id)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mcp_protocol_scoping_and_idempotency_across_workspace_chat_tools() {
    let harness = HostHarness::new();
    let mcp_addr = harness.mcp.start().await.expect("start MCP loopback");
    let source_dir = tempfile::tempdir().unwrap();
    let api_src = init_source_repo(source_dir.path(), "api");
    let web_src = init_source_repo(source_dir.path(), "web");
    let shared_src = init_source_repo(source_dir.path(), "shared");
    let init_api_oid = git_in(&api_src, &["rev-parse", "HEAD"]);

    // Add a feature branch in the upstream `api` origin so workspace_chat can switch to it.
    git_in(&api_src, &["checkout", "-b", "feature/auth"]);
    fs::write(api_src.join("auth.txt"), "auth v1\n").unwrap();
    git_in(&api_src, &["add", "auth.txt"]);
    git_in(&api_src, &["commit", "-m", "Add auth"]);
    let feature_api_oid = git_in(&api_src, &["rev-parse", "HEAD"]);
    git_in(&api_src, &["checkout", "main"]);

    let (profile_id, scripted_pi) = create_scripted_profile(&harness);
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-mcp-ws".to_owned(),
            profile_id,
            name: "MCP Exploration WS".to_owned(),
            clone_urls: vec![
                api_src.to_string_lossy().into_owned(),
                web_src.to_string_lossy().into_owned(),
                shared_src.to_string_lossy().into_owned(),
            ],
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;

    // Create an active Task BEFORE workspace_chat runs to prove workspace_chat git ops never
    // disturb active task checkouts.
    let existing_task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-mcp-existing-task".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Active background task".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            initial_prompt: String::new(),
        })
        .unwrap();
    let existing_task_id = existing_task.summary.unwrap().task_id;
    let existing_task_api = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("tasks")
        .join(&existing_task_id)
        .join("repos/api");
    let existing_task_api_before_oid = git_in(&existing_task_api, &["rev-parse", "HEAD"]);
    let existing_task_api_before_branch =
        git_in(&existing_task_api, &["rev-parse", "--abbrev-ref", "HEAD"]);

    // Advance upstream `api` `main` AFTER workspace creation so `sync_repo` has commits to pull!
    fs::write(api_src.join("upstream.txt"), "new upstream commit\n").unwrap();
    git_in(&api_src, &["add", "upstream.txt"]);
    git_in(&api_src, &["commit", "-m", "Upstream main update"]);
    let upstream_main_oid = git_in(&api_src, &["rev-parse", "HEAD"]);

    // Create a workspace_chat and start an attempt paused on a permission request so its MCP
    // endpoint stays live while we exercise all Streamable HTTP methods and tools.
    let chat = harness
        .threads
        .create_conversation(CreateConversationRequest {
            command_id: "cmd-mcp-chat".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            task_id: String::new(),
            parent_conversation_id: String::new(),
            pull_request_id: String::new(),
            kind: ConversationKind::WorkspaceChat as i32,
            title: "Explore auth".to_owned(),
            provider_instance_id: scripted_pi.clone(),
        })
        .unwrap();
    let chat_id = chat.summary.unwrap().conversation_id;

    let hold_spec = serde_json::to_string(&ScriptSpec {
        ack_delay_ms: 5,
        requests: vec![ScriptRequest {
            native_request_id: "req-hold-chat".to_owned(),
            kind: "permission".to_owned(),
            title: "Pause workspace_chat".to_owned(),
            detail: "hold open for MCP tests".to_owned(),
            options: vec!["approve".to_owned()],
            duplicate_once: false,
            delay_ms: 0,
        }],
        ..ScriptSpec::default()
    })
    .unwrap();
    let enq = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-mcp-chat-turn1".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: chat_id.clone(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted".to_owned(),
            effort: String::new(),
            options_json: hold_spec,
            prompt: "Explore workspace repos".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let att_id = enq.attempt.unwrap().attempt_id;
    let snap = wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &chat_id,
        &att_id,
        &[AttemptStatus::WaitingForInput],
    )
    .await;
    let rr_id = snap.pending_requests[0].runtime_request_id.clone();

    let (_url, token) = harness
        .mcp
        .active_endpoint_for_attempt(&att_id)
        .expect("active MCP endpoint registered for workspace_chat attempt");

    // 1. Auth & Streamable HTTP transport checks.
    let (unauth_status, _, unauth_body) = send_raw_mcp_http(
        mcp_addr,
        "POST",
        "/mcp/not-a-valid-token",
        &[],
        Some(br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#),
    )
    .await;
    assert_eq!(unauth_status, 401);
    let unauth_json: serde_json::Value = serde_json::from_slice(&unauth_body).unwrap();
    assert_eq!(unauth_json["error"]["code"], -32001);

    // Conflicting URL token vs Authorization header must be rejected with 401.
    let (conflict_status, _, _) = send_raw_mcp_http(
        mcp_addr,
        "POST",
        &format!("/mcp/{token}"),
        &[("Authorization", "Bearer wrong-other-token")],
        Some(br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#),
    )
    .await;
    assert_eq!(conflict_status, 401);

    // `initialize` + `notifications/initialized` + `GET` (405) + `DELETE` (204).
    let (init_status, init_body) = mcp_post_json(
        mcp_addr,
        &token,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2025-03-26" }
        }),
    )
    .await;
    assert_eq!(init_status, 200);
    assert_eq!(init_body["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(
        init_body["result"]["serverInfo"]["name"],
        "devcroft-next-host"
    );

    let (notif_status, notif_body) = mcp_post_json(
        mcp_addr,
        &token,
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    )
    .await;
    assert_eq!(notif_status, 202);
    assert!(notif_body.is_null());

    let (get_status, _, _) =
        send_raw_mcp_http(mcp_addr, "GET", &format!("/mcp/{token}"), &[], None).await;
    assert_eq!(get_status, 405);

    let (del_status, _, _) =
        send_raw_mcp_http(mcp_addr, "DELETE", &format!("/mcp/{token}"), &[], None).await;
    assert_eq!(del_status, 204);

    // 2. Per-conversation-kind tool scoping (`workspace_chat` vs `task_main`).
    let (list_status, list_body) = mcp_post_json(
        mcp_addr,
        &token,
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} }),
    )
    .await;
    assert_eq!(list_status, 200);
    let tool_names: Vec<&str> = list_body["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        tool_names,
        vec![
            "query_repo_index",
            "refresh_repo_index",
            "git_status",
            "sync_repo",
            "checkout_ref",
            "create_task",
        ]
    );

    // Register a synthetic `task_main` attempt lease to verify strict tool filtering.
    let task_main_lease = harness
        .mcp
        .register_attempt(McpAttemptContext {
            workspace_id: ws_id.clone(),
            conversation_id: existing_task.main_conversation_id.clone(),
            conversation_kind: "task_main".to_owned(),
            task_id: Some(existing_task_id.clone()),
            attempt_id: "att-task-main-scope-check".to_owned(),
        })
        .unwrap();
    let (_, tm_list) = mcp_post_json(
        mcp_addr,
        &task_main_lease.token,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }),
    )
    .await;
    let tm_tools: Vec<&str> = tm_list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(tm_tools, vec!["query_repo_index"]);
    let (_, tm_denied) = mcp_post_json(
        mcp_addr,
        &task_main_lease.token,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "checkout_ref", "arguments": { "repo": "api", "ref": "main" } }
        }),
    )
    .await;
    assert_eq!(tm_denied["error"]["code"], -32601);
    harness.mcp.fence_attempt_immediate(
        &existing_task.main_conversation_id,
        "att-task-main-scope-check",
        true,
    );

    // 3. `query_repo_index` -> `refresh_repo_index` (+ idempotency).
    let (_, q1) = mcp_post_json(
        mcp_addr,
        &token,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "query_repo_index", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(q1["result"]["isError"], false);
    assert_eq!(q1["result"]["structuredContent"]["stale"], true);

    let (_, ref1) = mcp_post_json(
        mcp_addr,
        &token,
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": { "name": "refresh_repo_index", "arguments": { "tool_call_id": "tc-idx-1" } }
        }),
    )
    .await;
    assert_eq!(ref1["result"]["isError"], false);
    assert_eq!(ref1["result"]["structuredContent"]["stale"], false);
    assert_eq!(ref1["result"]["structuredContent"]["deduplicated"], false);
    let updated_at_1 = ref1["result"]["structuredContent"]["repo_index_updated_at_ms"]
        .as_i64()
        .unwrap();

    let (_, ref1_replay) = mcp_post_json(
        mcp_addr,
        &token,
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": { "name": "refresh_repo_index", "arguments": { "tool_call_id": "tc-idx-1" } }
        }),
    )
    .await;
    assert_eq!(
        ref1_replay["result"]["structuredContent"]["deduplicated"],
        true
    );
    assert_eq!(
        ref1_replay["result"]["structuredContent"]["repo_index_updated_at_ms"]
            .as_i64()
            .unwrap(),
        updated_at_1
    );

    // 4. `git_status` + `sync_repo` (+ idempotency + conflict check).
    let (_, gs1) = mcp_post_json(
        mcp_addr,
        &token,
        json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": { "name": "git_status", "arguments": { "repo": "api" } }
        }),
    )
    .await;
    assert_eq!(gs1["result"]["structuredContent"]["branch"], "main");
    assert_eq!(gs1["result"]["structuredContent"]["dirty"], false);
    assert_eq!(gs1["result"]["structuredContent"]["head_oid"], init_api_oid);

    let (_, sync1) = mcp_post_json(
        mcp_addr,
        &token,
        json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": { "name": "sync_repo", "arguments": { "repo": "api", "tool_call_id": "tc-sync-1" } }
        }),
    )
    .await;
    assert_eq!(sync1["result"]["isError"], false);
    assert_eq!(sync1["result"]["structuredContent"]["updated"], true);
    assert_eq!(
        sync1["result"]["structuredContent"]["head_oid"],
        upstream_main_oid
    );
    assert_eq!(sync1["result"]["structuredContent"]["deduplicated"], false);

    // Replaying the earlier refresh after `sync_repo` moved `api` must not claim a fresh index:
    // the deduplicated result reuses the old index, so it reports live staleness.
    let (_, ref1_stale_replay) = mcp_post_json(
        mcp_addr,
        &token,
        json!({
            "jsonrpc": "2.0",
            "id": 71,
            "method": "tools/call",
            "params": { "name": "refresh_repo_index", "arguments": { "tool_call_id": "tc-idx-1" } }
        }),
    )
    .await;
    assert_eq!(
        ref1_stale_replay["result"]["structuredContent"]["deduplicated"],
        true
    );
    assert_eq!(
        ref1_stale_replay["result"]["structuredContent"]["stale"], true,
        "replayed refresh must report the index as stale after sync moved HEAD: {ref1_stale_replay}"
    );

    let (_, sync1_replay) = mcp_post_json(
        mcp_addr,
        &token,
        json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "tools/call",
            "params": { "name": "sync_repo", "arguments": { "repo": "api", "tool_call_id": "tc-sync-1" } }
        }),
    )
    .await;
    assert_eq!(
        sync1_replay["result"]["structuredContent"]["deduplicated"],
        true
    );
    assert_eq!(
        sync1_replay["result"]["structuredContent"]["head_oid"],
        upstream_main_oid
    );

    let (_, sync1_conflict) = mcp_post_json(
        mcp_addr,
        &token,
        json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "tools/call",
            "params": { "name": "sync_repo", "arguments": { "repo": "web", "tool_call_id": "tc-sync-1" } }
        }),
    )
    .await;
    assert_eq!(sync1_conflict["result"]["isError"], true);
    assert_eq!(
        sync1_conflict["result"]["structuredContent"]["error"]["code"],
        "command_conflict"
    );

    // Reusing the exact same `(attempt_id, tool_call_id)` across DIFFERENT mutating tools MUST
    // also produce `command_conflict` (shared per-attempt receipt namespace).
    for (rpc_id, tool_name, arguments) in [
        (
            901,
            "checkout_ref",
            json!({ "repo": "api", "ref": "feature/auth", "tool_call_id": "tc-sync-1" }),
        ),
        (
            902,
            "refresh_repo_index",
            json!({ "tool_call_id": "tc-sync-1" }),
        ),
        (
            903,
            "create_task",
            json!({ "title": "Cross-tool reuse must fail", "tool_call_id": "tc-sync-1" }),
        ),
    ] {
        let (_, cross_conflict) = mcp_post_json(
            mcp_addr,
            &token,
            json!({
                "jsonrpc": "2.0",
                "id": rpc_id,
                "method": "tools/call",
                "params": { "name": tool_name, "arguments": arguments }
            }),
        )
        .await;
        assert_eq!(
            cross_conflict["result"]["isError"], true,
            "expected command_conflict when reusing tc-sync-1 on {tool_name}"
        );
        assert_eq!(
            cross_conflict["result"]["structuredContent"]["error"]["code"], "command_conflict",
            "unexpected error for {tool_name}: {cross_conflict}"
        );
    }

    // 5. `checkout_ref` (+ strict missing ref error + dirty tree protection + task isolation).
    let (_, co_bad) = mcp_post_json(
        mcp_addr,
        &token,
        json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": { "name": "checkout_ref", "arguments": { "repo": "api", "ref": "does-not-exist" } }
        }),
    )
    .await;
    assert_eq!(co_bad["result"]["isError"], true);
    assert_eq!(
        co_bad["result"]["structuredContent"]["error"]["code"],
        "invalid_argument"
    );

    let (_, co1) = mcp_post_json(
        mcp_addr,
        &token,
        json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "tools/call",
            "params": { "name": "checkout_ref", "arguments": { "repo": "api", "ref": "feature/auth", "tool_call_id": "tc-co-1" } }
        }),
    )
    .await;
    assert_eq!(co1["result"]["isError"], false);
    assert_eq!(
        co1["result"]["structuredContent"]["ref_name"],
        "feature/auth"
    );
    assert_eq!(
        co1["result"]["structuredContent"]["head_oid"],
        feature_api_oid
    );
    assert_eq!(co1["result"]["structuredContent"]["detached"], false);
    assert_eq!(co1["result"]["structuredContent"]["deduplicated"], false);

    // Existing active task checkout must be completely unaffected by workspace_chat branch switch.
    assert_eq!(
        git_in(&existing_task_api, &["rev-parse", "HEAD"]),
        existing_task_api_before_oid
    );
    assert_eq!(
        git_in(&existing_task_api, &["rev-parse", "--abbrev-ref", "HEAD"]),
        existing_task_api_before_branch
    );

    // Verify `workspace_chat_repo_refs` preserves `turn_start_oid` while updating `discussed_*`.
    let ws_db = harness.registry.open(&ws_id).unwrap();
    let (turn_start_oid, discussed_ref, discussed_oid): (String, String, String) = ws_db
        .with_conn(|conn| {
            conn.query_row(
                "SELECT wcr.turn_start_oid, wcr.discussed_ref_name, wcr.discussed_oid
                 FROM workspace_chat_repo_refs wcr
                 JOIN workspace_repos wr ON wr.workspace_repo_id = wcr.workspace_repo_id
                 WHERE wcr.conversation_id = ?1 AND wcr.attempt_id = ?2 AND wr.repo_name = 'api'",
                rusqlite::params![chat_id, att_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(Into::into)
        })
        .unwrap();
    assert_eq!(turn_start_oid, init_api_oid);
    assert_eq!(discussed_ref, "feature/auth");
    assert_eq!(discussed_oid, feature_api_oid);

    // Dirty tree protection: never clobber uncommitted changes in `<workspace>/repos/api`.
    let discovery_api = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("repos/api");
    let dirty_file = discovery_api.join("uncommitted.tmp");
    fs::write(&dirty_file, "keep me safe\n").unwrap();
    let (_, co_dirty) = mcp_post_json(
        mcp_addr,
        &token,
        json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "tools/call",
            "params": { "name": "checkout_ref", "arguments": { "repo": "api", "ref": "main" } }
        }),
    )
    .await;
    assert_eq!(co_dirty["result"]["isError"], true);
    assert_eq!(
        co_dirty["result"]["structuredContent"]["error"]["code"],
        "failed_precondition"
    );
    let (_, sync_dirty) = mcp_post_json(
        mcp_addr,
        &token,
        json!({
            "jsonrpc": "2.0",
            "id": 13,
            "method": "tools/call",
            "params": { "name": "sync_repo", "arguments": { "repo": "api" } }
        }),
    )
    .await;
    assert_eq!(sync_dirty["result"]["isError"], true);
    assert_eq!(
        sync_dirty["result"]["structuredContent"]["error"]["code"],
        "failed_precondition"
    );
    assert_eq!(fs::read_to_string(&dirty_file).unwrap(), "keep me safe\n");

    // 6. `create_task` via MCP (idempotency + conflict + live dirty drift disclosure + 0..N tasks).
    let (_, ct1) = mcp_post_json(
        mcp_addr,
        &token,
        json!({
            "jsonrpc": "2.0",
            "id": 14,
            "method": "tools/call",
            "params": {
                "name": "create_task",
                "arguments": {
                    "title": "Auth Task 1",
                    "initial_prompt": "Wire OAuth flow",
                    "tool_call_id": "tc-task-1"
                }
            }
        }),
    )
    .await;
    assert_eq!(ct1["result"]["isError"], false);
    assert_eq!(ct1["result"]["structuredContent"]["deduplicated"], false);
    let task1_id = ct1["result"]["structuredContent"]["task_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let disclosures1 = ct1["result"]["structuredContent"]["drift_disclosures"]
        .as_array()
        .unwrap();
    assert_eq!(disclosures1.len(), 1);
    assert_eq!(disclosures1[0]["repo_name"], "api");
    assert_eq!(disclosures1[0]["head_moved"], false);
    assert_eq!(disclosures1[0]["has_uncommitted_changes"], true);

    // Replay same `(attempt_id, tc-task-1)` -> deduplicated without creating a 2nd task.
    let (_, ct1_replay) = mcp_post_json(
        mcp_addr,
        &token,
        json!({
            "jsonrpc": "2.0",
            "id": 15,
            "method": "tools/call",
            "params": {
                "name": "create_task",
                "arguments": {
                    "title": "Auth Task 1",
                    "initial_prompt": "Wire OAuth flow",
                    "tool_call_id": "tc-task-1"
                }
            }
        }),
    )
    .await;
    assert_eq!(
        ct1_replay["result"]["structuredContent"]["deduplicated"],
        true
    );
    assert_eq!(
        ct1_replay["result"]["structuredContent"]["task_id"],
        task1_id
    );
    assert_eq!(
        ct1_replay["result"]["structuredContent"]["drift_disclosures"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // Same `tool_call_id` with conflicting payload must fail cleanly.
    let (_, ct1_conflict) = mcp_post_json(
        mcp_addr,
        &token,
        json!({
            "jsonrpc": "2.0",
            "id": 16,
            "method": "tools/call",
            "params": {
                "name": "create_task",
                "arguments": {
                    "title": "Different Title",
                    "tool_call_id": "tc-task-1"
                }
            }
        }),
    )
    .await;
    assert_eq!(ct1_conflict["result"]["isError"], true);
    assert_eq!(
        ct1_conflict["result"]["structuredContent"]["error"]["code"],
        "command_conflict"
    );

    // Spawn a 2nd task from the SAME open workspace_chat turn (`0..N` tasks).
    let (_, ct2) = mcp_post_json(
        mcp_addr,
        &token,
        json!({
            "jsonrpc": "2.0",
            "id": 17,
            "method": "tools/call",
            "params": {
                "name": "create_task",
                "arguments": {
                    "title": "Auth Task 2",
                    "tool_call_id": "tc-task-2"
                }
            }
        }),
    )
    .await;
    assert_eq!(ct2["result"]["isError"], false);
    assert_ne!(ct2["result"]["structuredContent"]["task_id"], task1_id);

    // Finish the workspace_chat turn cleanly.
    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-mcp-chat-approve".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: rr_id,
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &chat_id,
        &att_id,
        &[AttemptStatus::Completed],
    )
    .await;
    harness.mcp.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mcp_attempt_fencing_rejects_delayed_calls_and_drains_in_flight_before_next_attempt() {
    use std::sync::{Condvar, Mutex as StdMutex};

    let harness = HostHarness::new();
    let mcp_addr = harness.mcp.start().await.expect("start MCP loopback");
    let source_dir = tempfile::tempdir().unwrap();
    let api_src = init_source_repo(source_dir.path(), "api");
    let web_src = init_source_repo(source_dir.path(), "web");
    let shared_src = init_source_repo(source_dir.path(), "shared");
    let (profile_id, scripted_pi) = create_scripted_profile(&harness);
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-fence-ws".to_owned(),
            profile_id,
            name: "MCP Fence WS".to_owned(),
            clone_urls: vec![
                api_src.to_string_lossy().into_owned(),
                web_src.to_string_lossy().into_owned(),
                shared_src.to_string_lossy().into_owned(),
            ],
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;

    let chat = harness
        .threads
        .create_conversation(CreateConversationRequest {
            command_id: "cmd-fence-chat".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            task_id: String::new(),
            parent_conversation_id: String::new(),
            pull_request_id: String::new(),
            kind: ConversationKind::WorkspaceChat as i32,
            title: "Fence chat".to_owned(),
            provider_instance_id: scripted_pi.clone(),
        })
        .unwrap();
    let chat_id = chat.summary.unwrap().conversation_id;

    // Install a barrier hook on `query_repo_index` so Attempt A has a genuinely in-flight MCP
    // handler when Attempt A's provider completes!
    let tool_entered = Arc::new((StdMutex::new(false), Condvar::new()));
    let release_tool = Arc::new((StdMutex::new(false), Condvar::new()));
    let entered_hook = Arc::clone(&tool_entered);
    let release_hook = Arc::clone(&release_tool);
    harness.mcp.set_test_hooks(Some(Arc::new(McpTestHooks {
        before_tool_execute: Some(Arc::new(move |_att_id, tool_name| {
            if tool_name == "query_repo_index" {
                let (l, cv) = &*entered_hook;
                *l.lock().unwrap() = true;
                cv.notify_all();
                let (rl, rcv) = &*release_hook;
                let mut g = rl.lock().unwrap();
                while !*g {
                    g = rcv.wait(g).unwrap();
                }
            }
        })),
    })));

    // Enqueue Turn A (pauses on permission request) and Turn B (also pauses on permission request
    // once admitted so we can fire delayed Attempt A calls while Attempt B is live!).
    let hold_a = serde_json::to_string(&ScriptSpec {
        ack_delay_ms: 5,
        requests: vec![ScriptRequest {
            native_request_id: "req-hold-a".to_owned(),
            kind: "permission".to_owned(),
            title: "Hold A".to_owned(),
            detail: "hold".to_owned(),
            options: vec!["approve".to_owned()],
            duplicate_once: false,
            delay_ms: 0,
        }],
        ..ScriptSpec::default()
    })
    .unwrap();
    let hold_b = serde_json::to_string(&ScriptSpec {
        ack_delay_ms: 5,
        requests: vec![ScriptRequest {
            native_request_id: "req-hold-b".to_owned(),
            kind: "permission".to_owned(),
            title: "Hold B".to_owned(),
            detail: "hold".to_owned(),
            options: vec!["approve".to_owned()],
            duplicate_once: false,
            delay_ms: 0,
        }],
        ..ScriptSpec::default()
    })
    .unwrap();

    let enq_a = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-fence-enq-a".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: chat_id.clone(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted".to_owned(),
            effort: String::new(),
            options_json: hold_a,
            prompt: "Attempt A".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let att_a_id = enq_a.attempt.unwrap().attempt_id;
    let snap_a = wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &chat_id,
        &att_a_id,
        &[AttemptStatus::WaitingForInput],
    )
    .await;
    let rr_a_id = snap_a.pending_requests[0].runtime_request_id.clone();

    let enq_b = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-fence-enq-b".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: chat_id.clone(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted".to_owned(),
            effort: String::new(),
            options_json: hold_b,
            prompt: "Attempt B".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let req_b_id = enq_b.work_request.unwrap().request_id;
    assert!(enq_b.attempt.is_none());

    let (_url_a, token_a) = harness
        .mcp
        .active_endpoint_for_attempt(&att_a_id)
        .expect("Attempt A MCP token");

    // Register a session-scoped token on the same conversation to test idle/drain rejection and
    // revocation on non-clean stop.
    let session_lease = harness
        .mcp
        .register_session(&ws_id, &chat_id, "workspace_chat", None);

    // Start an in-flight MCP call on Attempt A and wait until it enters the barrier.
    let inflight_call = tokio::spawn({
        let tok = token_a.clone();
        async move {
            mcp_post_json(
                mcp_addr,
                &tok,
                json!({
                    "jsonrpc": "2.0",
                    "id": 100,
                    "method": "tools/call",
                    "params": { "name": "query_repo_index", "arguments": {} }
                }),
            )
            .await
        }
    });
    tokio::task::spawn_blocking({
        let entered = Arc::clone(&tool_entered);
        move || {
            let (l, cv) = &*entered;
            let mut g = l.lock().unwrap();
            while !*g {
                g = cv.wait(g).unwrap();
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(harness.mcp.in_flight_count(&chat_id), 1);

    // Complete Attempt A's provider turn while the MCP handler is still in flight!
    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-fence-approve-a".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: rr_a_id,
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();

    // Give settlement loop a moment to enter `fence_and_drain_attempt` and verify:
    // 1) New calls with Attempt A's token OR the session token are IMMEDIATELY rejected (403)
    //    during the drain window (`active_attempt_id IS NULL`),
    // 2) Attempt B is STILL queued (NOT admitted until the in-flight handler drains!).
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let (status_during_drain, _) = mcp_post_json(
            mcp_addr,
            &session_lease.token,
            json!({ "jsonrpc": "2.0", "id": 101, "method": "ping" }),
        )
        .await;
        if status_during_drain == 403 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "expected Attempt A to enter MCP fence/drain window"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }

    // Wait long enough that buggy early settlement would have committed Attempt A and admitted B,
    // proving `fence_and_drain_attempt` genuinely blocks while `in_flight == 1`!
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(harness.mcp.in_flight_count(&chat_id), 1);
    assert!(
        !harness
            .mcp
            .fence_and_drain_attempt(&chat_id, &att_a_id, true, Duration::from_millis(60))
            .await,
        "fence_and_drain_attempt must return false while in-flight handler is still running"
    );

    let snap_mid = harness
        .threads
        .get_conversation(&GetConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: chat_id.clone(),
            before_item_seq: 0,
            limit: 50,
        })
        .unwrap();
    let att_a_mid = snap_mid
        .attempts
        .iter()
        .find(|a| a.attempt_id == att_a_id)
        .unwrap();
    assert_eq!(
        att_a_mid.status,
        AttemptStatus::Running as i32,
        "Attempt A must NOT settle while its in-flight MCP handler is still running"
    );
    let wr_b_mid = snap_mid
        .work_requests
        .iter()
        .find(|w| w.request_id == req_b_id)
        .unwrap();
    assert_eq!(
        wr_b_mid.status,
        WorkRequestStatus::Queued as i32,
        "Attempt B must NOT be admitted while Attempt A's in-flight MCP handler has not drained"
    );
    assert!(
        !snap_mid.attempts.iter().any(|a| a.request_id == req_b_id),
        "Attempt B must have zero attempts while Attempt A's MCP handler is still in flight"
    );

    // Release the barrier -> in-flight handler drains cleanly -> Attempt A settles -> Attempt B admits!
    harness.mcp.set_test_hooks(None);
    {
        let (rl, rcv) = &*release_tool;
        *rl.lock().unwrap() = true;
        rcv.notify_all();
    }
    let (inflight_status, inflight_body) = inflight_call.await.unwrap();
    assert_eq!(inflight_status, 200);
    assert_eq!(inflight_body["result"]["isError"], false);

    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &chat_id,
        &att_a_id,
        &[AttemptStatus::Completed],
    )
    .await;

    // Wait for Attempt B to reach WaitingForInput.
    let att_b_id = loop {
        let snap = harness
            .threads
            .get_conversation(&GetConversationRequest {
                workspace_id: ws_id.clone(),
                profile_id: String::new(),
                conversation_id: chat_id.clone(),
                before_item_seq: 0,
                limit: 50,
            })
            .unwrap();
        if let Some(att) = snap.attempts.iter().find(|a| a.request_id == req_b_id)
            && att.status == AttemptStatus::WaitingForInput as i32
        {
            break att.attempt_id.clone();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };

    // Delayed MCP call from Attempt A arriving WHILE Attempt B is active MUST be rejected (403)!
    let (delayed_status, delayed_body) = mcp_post_json(
        mcp_addr,
        &token_a,
        json!({
            "jsonrpc": "2.0",
            "id": 200,
            "method": "tools/call",
            "params": {
                "name": "create_task",
                "arguments": { "title": "Should never be created" }
            }
        }),
    )
    .await;
    assert_eq!(delayed_status, 403);
    assert_eq!(delayed_body["error"]["code"], -32001);
    assert!(
        harness.workspaces.get(&ws_id).unwrap().tasks.is_empty(),
        "delayed Attempt A MCP call must never create a task during Attempt B"
    );

    // Session token still works after Attempt A's clean stop (now bound to Attempt B).
    let (sess_b_status, _) = mcp_post_json(
        mcp_addr,
        &session_lease.token,
        json!({ "jsonrpc": "2.0", "id": 201, "method": "ping" }),
    )
    .await;
    assert_eq!(sess_b_status, 200);

    // Non-clean stop of Attempt B (CancelAttempt) MUST immediately revoke both Attempt B's token
    // AND the session token permanently—even after Attempt C starts!
    let (_url_b, token_b) = harness
        .mcp
        .active_endpoint_for_attempt(&att_b_id)
        .expect("Attempt B MCP token");
    harness
        .threads
        .cancel_attempt(CancelAttemptRequest {
            command_id: "cmd-fence-cancel-b".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            attempt_id: att_b_id.clone(),
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &chat_id,
        &att_b_id,
        &[AttemptStatus::Cancelled],
    )
    .await;

    // Start Attempt C on the same conversation -> old Attempt B token AND revoked session token
    // MUST both stay rejected (403)!
    let hold_c = serde_json::to_string(&ScriptSpec {
        ack_delay_ms: 5,
        requests: vec![ScriptRequest {
            native_request_id: "req-hold-c".to_owned(),
            kind: "permission".to_owned(),
            title: "Hold C".to_owned(),
            detail: "hold".to_owned(),
            options: vec!["approve".to_owned()],
            duplicate_once: false,
            delay_ms: 0,
        }],
        ..ScriptSpec::default()
    })
    .unwrap();
    let enq_c = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-fence-enq-c".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: chat_id.clone(),
            provider_instance_id: scripted_pi,
            model: "scripted".to_owned(),
            effort: String::new(),
            options_json: hold_c,
            prompt: "Attempt C".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let att_c_id = enq_c.attempt.unwrap().attempt_id;
    let snap_c = wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &chat_id,
        &att_c_id,
        &[AttemptStatus::WaitingForInput],
    )
    .await;

    let (old_b_status, _) = mcp_post_json(
        mcp_addr,
        &token_b,
        json!({ "jsonrpc": "2.0", "id": 300, "method": "ping" }),
    )
    .await;
    assert_eq!(old_b_status, 403);

    let (revoked_sess_status, _) = mcp_post_json(
        mcp_addr,
        &session_lease.token,
        json!({ "jsonrpc": "2.0", "id": 301, "method": "ping" }),
    )
    .await;
    assert_eq!(
        revoked_sess_status, 403,
        "session token must remain revoked after non-clean stop even when Attempt C starts"
    );

    // Attempt C's fresh token works cleanly.
    let (_url_c, token_c) = harness
        .mcp
        .active_endpoint_for_attempt(&att_c_id)
        .expect("Attempt C MCP token");
    let (c_status, _) = mcp_post_json(
        mcp_addr,
        &token_c,
        json!({ "jsonrpc": "2.0", "id": 302, "method": "ping" }),
    )
    .await;
    assert_eq!(c_status, 200);

    // Finish Attempt C.
    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-fence-approve-c".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: snap_c.pending_requests[0].runtime_request_id.clone(),
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &chat_id,
        &att_c_id,
        &[AttemptStatus::Completed],
    )
    .await;
    harness.mcp.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn workspace_chat_turn_scoped_repo_refs_and_live_drift_disclosure() {
    let harness = HostHarness::new();
    let mcp_addr = harness.mcp.start().await.expect("start MCP loopback");
    let source_dir = tempfile::tempdir().unwrap();
    let api_src = init_source_repo(source_dir.path(), "api");
    let web_src = init_source_repo(source_dir.path(), "web");
    let shared_src = init_source_repo(source_dir.path(), "shared");
    let main_oid_1 = git_in(&api_src, &["rev-parse", "HEAD"]);

    git_in(&api_src, &["checkout", "-b", "feature-a"]);
    fs::write(api_src.join("feat_a.txt"), "feature a\n").unwrap();
    git_in(&api_src, &["add", "feat_a.txt"]);
    git_in(&api_src, &["commit", "-m", "Feature A"]);
    let feat_a_oid = git_in(&api_src, &["rev-parse", "HEAD"]);
    git_in(&api_src, &["checkout", "main"]);

    let (profile_id, scripted_pi) = create_scripted_profile(&harness);
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-drift-ws".to_owned(),
            profile_id,
            name: "Drift Disclosure WS".to_owned(),
            clone_urls: vec![
                api_src.to_string_lossy().into_owned(),
                web_src.to_string_lossy().into_owned(),
                shared_src.to_string_lossy().into_owned(),
            ],
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;

    let chat = harness
        .threads
        .create_conversation(CreateConversationRequest {
            command_id: "cmd-drift-chat".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            task_id: String::new(),
            parent_conversation_id: String::new(),
            pull_request_id: String::new(),
            kind: ConversationKind::WorkspaceChat as i32,
            title: "Drift chat".to_owned(),
            provider_instance_id: scripted_pi.clone(),
        })
        .unwrap();
    let chat_id = chat.summary.unwrap().conversation_id;

    // Turn 1: starts at main_oid_1, switches `api` to `feature-a` via MCP, then completes.
    let hold_spec = serde_json::to_string(&ScriptSpec {
        ack_delay_ms: 5,
        requests: vec![ScriptRequest {
            native_request_id: "req-drift-t1".to_owned(),
            kind: "permission".to_owned(),
            title: "Hold T1".to_owned(),
            detail: "hold".to_owned(),
            options: vec!["approve".to_owned()],
            duplicate_once: false,
            delay_ms: 0,
        }],
        ..ScriptSpec::default()
    })
    .unwrap();
    let enq1 = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-drift-t1".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: chat_id.clone(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted".to_owned(),
            effort: String::new(),
            options_json: hold_spec,
            prompt: "Inspect feature-a".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let att1_id = enq1.attempt.unwrap().attempt_id;
    let snap1 = wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &chat_id,
        &att1_id,
        &[AttemptStatus::WaitingForInput],
    )
    .await;
    let (_u1, tok1) = harness.mcp.active_endpoint_for_attempt(&att1_id).unwrap();

    let (co_status, co_body) = mcp_post_json(
        mcp_addr,
        &tok1,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "checkout_ref", "arguments": { "repo": "api", "ref": "feature-a" } }
        }),
    )
    .await;
    assert_eq!(co_status, 200);
    assert_eq!(
        co_body["result"]["structuredContent"]["head_oid"],
        feat_a_oid
    );

    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-drift-t1-done".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: snap1.pending_requests[0].runtime_request_id.clone(),
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &chat_id,
        &att1_id,
        &[AttemptStatus::Completed],
    )
    .await;

    // Externally move `<workspace>/repos/api` to `main` with a new commit AND dirty a file!
    let discovery_api = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("repos/api");
    git_in(&discovery_api, &["checkout", "main"]);
    fs::write(discovery_api.join("external_commit.txt"), "external\n").unwrap();
    git_in(&discovery_api, &["add", "external_commit.txt"]);
    git_in(&discovery_api, &["commit", "-m", "External move on main"]);
    let main_oid_2 = git_in(&discovery_api, &["rev-parse", "HEAD"]);
    fs::write(discovery_api.join("local_dirty.txt"), "uncommitted edit\n").unwrap();

    // Run Turn 2 on the same chat (completes immediately on main_oid_2). Verify Turn 1's
    // `workspace_chat_repo_refs` row was NEVER overwritten by external switches or Turn 2!
    let quick_spec = serde_json::to_string(&ScriptSpec {
        ack_delay_ms: 5,
        chunks: vec![ScriptChunk {
            text: "Turn 2 complete".to_owned(),
            delay_ms: 5,
        }],
        ..ScriptSpec::default()
    })
    .unwrap();
    let enq2 = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-drift-t2".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: chat_id.clone(),
            provider_instance_id: scripted_pi,
            model: "scripted".to_owned(),
            effort: String::new(),
            options_json: quick_spec,
            prompt: "Check main".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let att2_id = enq2.attempt.unwrap().attempt_id;
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &chat_id,
        &att2_id,
        &[AttemptStatus::Completed],
    )
    .await;

    // Spawn Task 1 from Turn 1 explicitly -> must pin `api` to `feat_a_oid`, disclose BOTH
    // `head_moved = true` AND `has_uncommitted_changes = true`, carry `initial_prompt`, and
    // replay identically!
    let req_t1 = CreateTaskRequest {
        command_id: "cmd-drift-create-t1".to_owned(),
        workspace_id: ws_id.clone(),
        title: "Task from Turn 1".to_owned(),
        source_chat_id: chat_id.clone(),
        source_attempt_id: att1_id.clone(),
        base_pins: Vec::new(),
        artifact_ids: Vec::new(),
        initial_prompt: "Carry feature-a context into main thread".to_owned(),
    };
    let task1 = harness.workspaces.create_task(req_t1.clone()).unwrap();
    let task1_id = task1.summary.as_ref().unwrap().task_id.clone();
    let task1_api = task1.repos.iter().find(|r| r.repo_name == "api").unwrap();
    assert_eq!(task1_api.base_ref, "feature-a");
    assert_eq!(task1_api.base_oid, feat_a_oid);
    assert_eq!(task1_api.checkout_phase, "ready");

    let task1_api_path = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join(&task1_api.canonical_rel_path);
    assert_eq!(git_in(&task1_api_path, &["rev-parse", "HEAD"]), feat_a_oid);
    assert!(
        !task1_api_path.join("local_dirty.txt").exists(),
        "dirty workspace clone edits must not leak into clean task checkout"
    );

    assert_eq!(task1.drift_disclosures.len(), 1);
    let d1 = &task1.drift_disclosures[0];
    assert_eq!(d1.repo_name, "api");
    assert_eq!(d1.discussed_ref_name, "feature-a");
    assert_eq!(d1.discussed_oid, feat_a_oid);
    assert_eq!(d1.live_ref_name, "main");
    assert_eq!(d1.live_oid, main_oid_2);
    assert!(d1.head_moved);
    assert!(d1.has_uncommitted_changes);
    assert!(d1.summary.contains("feature-a"));
    assert!(d1.summary.contains("uncommitted"));

    // Idempotent replay returns identical task_id AND identical drift disclosures.
    let task1_replay = harness.workspaces.create_task(req_t1).unwrap();
    assert_eq!(task1_replay.summary.unwrap().task_id, task1_id);
    assert_eq!(task1_replay.drift_disclosures.len(), 1);
    assert_eq!(task1_replay.drift_disclosures[0].discussed_oid, feat_a_oid);
    assert_eq!(task1_replay.drift_disclosures[0].live_oid, main_oid_2);

    // Verify `initial_prompt` was seeded cleanly into `task_main`.
    let main_snap = harness
        .threads
        .get_conversation(&GetConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: task1.main_conversation_id.clone(),
            before_item_seq: 0,
            limit: 10,
        })
        .unwrap();
    assert_eq!(main_snap.items.len(), 1);
    assert_eq!(main_snap.items[0].kind, "task_seed");
    assert_eq!(
        main_snap.items[0].content,
        "Carry feature-a context into main thread"
    );

    // Spawn Task 2 with empty `source_attempt_id` (UI "Create Task" referencing latest completed
    // Turn 2) -> pins `api` to `main_oid_2`, discloses dirty working tree (`head_moved == false`),
    // and proves Turn 1's `turn_start_oid == main_oid_1` stayed intact.
    let task2 = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-drift-create-t2".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Task from latest Turn 2".to_owned(),
            source_chat_id: chat_id.clone(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            initial_prompt: String::new(),
        })
        .unwrap();
    let task2_api = task2.repos.iter().find(|r| r.repo_name == "api").unwrap();
    assert_eq!(task2_api.base_ref, "main");
    assert_eq!(task2_api.base_oid, main_oid_2);
    assert_eq!(task2.drift_disclosures.len(), 1);
    assert!(!task2.drift_disclosures[0].head_moved);
    assert!(task2.drift_disclosures[0].has_uncommitted_changes);

    // Explicit `base_pin` with unresolvable ref fails strictly with InvalidArgument.
    let err = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-drift-bad-pin".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Bad pin".to_owned(),
            source_chat_id: chat_id.clone(),
            source_attempt_id: String::new(),
            base_pins: vec![RepoBasePin {
                workspace_repo_id: task2_api.workspace_repo_id.clone(),
                base_ref: "nonexistent-branch-xyz".to_owned(),
            }],
            artifact_ids: Vec::new(),
            initial_prompt: String::new(),
        })
        .unwrap_err();
    assert!(matches!(err, HostError::InvalidArgument(_)));

    // Confirm Turn 1's original `turn_start_oid` and `discussed_oid` are completely unchanged.
    let ws_db = harness.registry.open(&ws_id).unwrap();
    let (t1_start, t1_discussed): (String, String) = ws_db
        .with_conn(|conn| {
            conn.query_row(
                "SELECT wcr.turn_start_oid, wcr.discussed_oid
                 FROM workspace_chat_repo_refs wcr
                 JOIN workspace_repos wr ON wr.workspace_repo_id = wcr.workspace_repo_id
                 WHERE wcr.conversation_id = ?1 AND wcr.attempt_id = ?2 AND wr.repo_name = 'api'",
                rusqlite::params![chat_id, att1_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(Into::into)
        })
        .unwrap();
    assert_eq!(t1_start, main_oid_1);
    assert_eq!(t1_discussed, feat_a_oid);

    harness.mcp.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn m2_5_review_checkout_and_sync_preserve_ignored_local_files() {
    let harness = HostHarness::new();
    let mcp_addr = harness.mcp.start().await.expect("start MCP loopback");
    let source_dir = tempfile::tempdir().unwrap();
    let api_src = init_source_repo(source_dir.path(), "api");
    let web_src = init_source_repo(source_dir.path(), "web");
    let shared_src = init_source_repo(source_dir.path(), "shared");

    // Ignore `local.env` on `main`.
    fs::write(api_src.join(".gitignore"), "local.env\n").unwrap();
    git_in(&api_src, &["add", ".gitignore"]);
    git_in(&api_src, &["commit", "-m", "Ignore local.env"]);
    let base_main_oid = git_in(&api_src, &["rev-parse", "HEAD"]);

    // Create branch `feature/tracked-env` where `local.env` is tracked!
    git_in(&api_src, &["checkout", "-b", "feature/tracked-env"]);
    fs::write(api_src.join("local.env"), "tracked-from-branch\n").unwrap();
    git_in(&api_src, &["add", "-f", "local.env"]);
    git_in(&api_src, &["commit", "-m", "Track local.env on branch"]);
    git_in(&api_src, &["checkout", "main"]);

    let (profile_id, scripted_pi) = create_scripted_profile(&harness);
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ignore-ws".to_owned(),
            profile_id,
            name: "Ignore Protection WS".to_owned(),
            clone_urls: vec![
                api_src.to_string_lossy().into_owned(),
                web_src.to_string_lossy().into_owned(),
                shared_src.to_string_lossy().into_owned(),
            ],
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;

    // Advance upstream `main` with a commit that ALSO tracks `local.env`!
    fs::write(api_src.join("local.env"), "tracked-from-upstream-main\n").unwrap();
    git_in(&api_src, &["add", "-f", "local.env"]);
    git_in(
        &api_src,
        &["commit", "-m", "Track local.env on upstream main"],
    );

    // Write an ignored local `local.env` inside `<workspace>/repos/api`.
    let discovery_api = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("repos/api");
    let local_env = discovery_api.join("local.env");
    fs::write(&local_env, "my-secret-local-env\n").unwrap();

    let chat = harness
        .threads
        .create_conversation(CreateConversationRequest {
            command_id: "cmd-ignore-chat".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            task_id: String::new(),
            parent_conversation_id: String::new(),
            pull_request_id: String::new(),
            kind: ConversationKind::WorkspaceChat as i32,
            title: "Ignore check chat".to_owned(),
            provider_instance_id: scripted_pi.clone(),
        })
        .unwrap();
    let chat_id = chat.summary.unwrap().conversation_id;

    let hold_spec = serde_json::to_string(&ScriptSpec {
        ack_delay_ms: 5,
        requests: vec![ScriptRequest {
            native_request_id: "req-ignore-hold".to_owned(),
            kind: "permission".to_owned(),
            title: "Hold".to_owned(),
            detail: "hold".to_owned(),
            options: vec!["approve".to_owned()],
            duplicate_once: false,
            delay_ms: 0,
        }],
        ..ScriptSpec::default()
    })
    .unwrap();
    let enq = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-ignore-enq".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: chat_id.clone(),
            provider_instance_id: scripted_pi,
            model: "scripted".to_owned(),
            effort: String::new(),
            options_json: hold_spec,
            prompt: "Test ignored file safety".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let att_id = enq.attempt.unwrap().attempt_id;
    let snap = wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &chat_id,
        &att_id,
        &[AttemptStatus::WaitingForInput],
    )
    .await;
    let (_u, token) = harness.mcp.active_endpoint_for_attempt(&att_id).unwrap();

    // `git_status` reports clean because `local.env` is gitignored.
    let (_, gs) = mcp_post_json(
        mcp_addr,
        &token,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "git_status", "arguments": { "repo": "api" } }
        }),
    )
    .await;
    assert_eq!(gs["result"]["structuredContent"]["dirty"], false);

    // 1. `checkout_ref` MUST refuse to overwrite ignored `local.env` (`--no-overwrite-ignore`).
    let (_, co_res) = mcp_post_json(
        mcp_addr,
        &token,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "checkout_ref",
                "arguments": { "repo": "api", "ref": "feature/tracked-env", "tool_call_id": "tc-ign-co" }
            }
        }),
    )
    .await;
    assert_eq!(co_res["result"]["isError"], true);
    assert_eq!(
        co_res["result"]["structuredContent"]["error"]["code"],
        "failed_precondition"
    );
    assert_eq!(
        fs::read_to_string(&local_env).unwrap(),
        "my-secret-local-env\n"
    );
    assert_eq!(
        git_in(&discovery_api, &["rev-parse", "HEAD"]),
        base_main_oid
    );

    // 2. `sync_repo` MUST refuse to overwrite ignored `local.env` (`--no-overwrite-ignore`).
    let (_, sync_res) = mcp_post_json(
        mcp_addr,
        &token,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "sync_repo",
                "arguments": { "repo": "api", "tool_call_id": "tc-ign-sync" }
            }
        }),
    )
    .await;
    assert_eq!(sync_res["result"]["isError"], true);
    assert_eq!(
        sync_res["result"]["structuredContent"]["error"]["code"],
        "failed_precondition"
    );
    assert_eq!(
        fs::read_to_string(&local_env).unwrap(),
        "my-secret-local-env\n"
    );
    assert_eq!(
        git_in(&discovery_api, &["rev-parse", "HEAD"]),
        base_main_oid
    );

    // Finish turn cleanly.
    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-ignore-done".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: snap.pending_requests[0].runtime_request_id.clone(),
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &chat_id,
        &att_id,
        &[AttemptStatus::Completed],
    )
    .await;
    harness.mcp.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn m2_5_review_create_task_reads_discussed_refs_under_repo_locks() {
    use std::sync::{Condvar, Mutex as StdMutex};

    let harness = HostHarness::new();
    let _mcp_addr = harness.mcp.start().await.expect("start MCP loopback");
    let source_dir = tempfile::tempdir().unwrap();
    let api_src = init_source_repo(source_dir.path(), "api");
    let web_src = init_source_repo(source_dir.path(), "web");
    let shared_src = init_source_repo(source_dir.path(), "shared");

    git_in(&api_src, &["checkout", "-b", "feature/concurrent"]);
    fs::write(api_src.join("conc.txt"), "concurrent checkout\n").unwrap();
    git_in(&api_src, &["add", "conc.txt"]);
    git_in(&api_src, &["commit", "-m", "Concurrent branch"]);
    let feature_oid = git_in(&api_src, &["rev-parse", "HEAD"]);
    git_in(&api_src, &["checkout", "main"]);

    let (profile_id, scripted_pi) = create_scripted_profile(&harness);
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-conc-ws".to_owned(),
            profile_id,
            name: "Concurrent Ref WS".to_owned(),
            clone_urls: vec![
                api_src.to_string_lossy().into_owned(),
                web_src.to_string_lossy().into_owned(),
                shared_src.to_string_lossy().into_owned(),
            ],
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let api_repo_id = ws
        .repos
        .iter()
        .find(|r| r.repo_name == "api")
        .unwrap()
        .workspace_repo_id
        .clone();

    let chat = harness
        .threads
        .create_conversation(CreateConversationRequest {
            command_id: "cmd-conc-chat".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            task_id: String::new(),
            parent_conversation_id: String::new(),
            pull_request_id: String::new(),
            kind: ConversationKind::WorkspaceChat as i32,
            title: "Concurrent chat".to_owned(),
            provider_instance_id: scripted_pi.clone(),
        })
        .unwrap();
    let chat_id = chat.summary.unwrap().conversation_id;

    let hold_spec = serde_json::to_string(&ScriptSpec {
        ack_delay_ms: 5,
        requests: vec![ScriptRequest {
            native_request_id: "req-conc-hold".to_owned(),
            kind: "permission".to_owned(),
            title: "Hold".to_owned(),
            detail: "hold".to_owned(),
            options: vec!["approve".to_owned()],
            duplicate_once: false,
            delay_ms: 0,
        }],
        ..ScriptSpec::default()
    })
    .unwrap();
    let enq = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-conc-enq".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: chat_id.clone(),
            provider_instance_id: scripted_pi,
            model: "scripted".to_owned(),
            effort: String::new(),
            options_json: hold_spec,
            prompt: "Explore".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let att_id = enq.attempt.unwrap().attempt_id;
    let snap = wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &chat_id,
        &att_id,
        &[AttemptStatus::WaitingForInput],
    )
    .await;

    // Hold `api`'s `workspace_repo_locks` mutex to simulate a same-attempt `checkout_ref` in
    // progress while `create_task` begins, runs its pre-lock validation, and waits on the lock!
    let lock_acquired = Arc::new((StdMutex::new(false), Condvar::new()));
    let release_lock = Arc::new((StdMutex::new(false), Condvar::new()));
    let lock_thread = {
        let workspaces = Arc::clone(&harness.workspaces);
        let registry = Arc::clone(&harness.registry);
        let ws_id = ws_id.clone();
        let api_repo_id = api_repo_id.clone();
        let chat_id = chat_id.clone();
        let att_id = att_id.clone();
        let discovery_api = harness
            .data_root
            .join("workspaces")
            .join(&ws_id)
            .join("repos/api");
        let feature_oid = feature_oid.clone();
        let lock_acquired = Arc::clone(&lock_acquired);
        let release_lock = Arc::clone(&release_lock);
        thread::spawn(move || {
            workspaces.hold_repo_lock_for_test(&ws_id, &api_repo_id, || {
                {
                    let (l, cv) = &*lock_acquired;
                    *l.lock().unwrap() = true;
                    cv.notify_all();
                }
                {
                    let (rl, rcv) = &*release_lock;
                    let mut g = rl.lock().unwrap();
                    while !*g {
                        g = rcv.wait(g).unwrap();
                    }
                }
                // Simulate same-attempt `checkout_ref` finishing git checkout + updating
                // `workspace_chat_repo_refs` right before releasing `workspace_repo_locks`!
                git_in(
                    &discovery_api,
                    &[
                        "checkout",
                        "-b",
                        "feature/concurrent",
                        "origin/feature/concurrent",
                    ],
                );
                let ws_db = registry.open(&ws_id).unwrap();
                ws_db
                    .with_tx(|tx| {
                        tx.execute(
                            "UPDATE workspace_chat_repo_refs
                             SET discussed_ref_name = 'feature/concurrent',
                                 discussed_oid = ?1,
                                 updated_at_ms = 999999
                             WHERE conversation_id = ?2
                               AND attempt_id = ?3
                               AND workspace_repo_id = ?4",
                            rusqlite::params![feature_oid, chat_id, att_id, api_repo_id],
                        )?;
                        Ok(())
                    })
                    .unwrap();
            });
        })
    };

    // Wait until the repo lock is held.
    tokio::task::spawn_blocking({
        let lock_acquired = Arc::clone(&lock_acquired);
        move || {
            let (l, cv) = &*lock_acquired;
            let mut g = l.lock().unwrap();
            while !*g {
                g = cv.wait(g).unwrap();
            }
        }
    })
    .await
    .unwrap();

    // Launch `create_task` while `workspace_chat_repo_refs` STILL points at `main`!
    let create_task_handle = tokio::task::spawn_blocking({
        let workspaces = Arc::clone(&harness.workspaces);
        let ws_id = ws_id.clone();
        let chat_id = chat_id.clone();
        let att_id = att_id.clone();
        move || {
            workspaces
                .create_task(CreateTaskRequest {
                    command_id: "cmd-conc-create-task".to_owned(),
                    workspace_id: ws_id,
                    title: "Concurrent Task".to_owned(),
                    source_chat_id: chat_id,
                    source_attempt_id: att_id,
                    base_pins: Vec::new(),
                    artifact_ids: Vec::new(),
                    initial_prompt: String::new(),
                })
                .unwrap()
        }
    });

    // Give `create_task` time to finish its pre-lock DB reads and block on `workspace_repo_locks`.
    tokio::time::sleep(Duration::from_millis(80)).await;
    {
        let (rl, rcv) = &*release_lock;
        *rl.lock().unwrap() = true;
        rcv.notify_all();
    }
    lock_thread.join().unwrap();

    let created = create_task_handle.await.unwrap();
    let created_api = created.repos.iter().find(|r| r.repo_name == "api").unwrap();
    assert_eq!(
        created_api.base_ref, "feature/concurrent",
        "create_task must read updated discussed_ref_name under workspace_repo_locks"
    );
    assert_eq!(
        created_api.base_oid, feature_oid,
        "create_task must pin updated discussed_oid under workspace_repo_locks"
    );
    assert!(
        created.drift_disclosures.is_empty(),
        "create_task must not report same-attempt checkout as external drift: {:?}",
        created.drift_disclosures
    );

    // Finish turn cleanly.
    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-conc-done".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: snap.pending_requests[0].runtime_request_id.clone(),
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &chat_id,
        &att_id,
        &[AttemptStatus::Completed],
    )
    .await;
    harness.mcp.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn m2_5_review_concurrent_conflicting_call_ids_leave_losing_repo_unchanged() {
    let harness = HostHarness::new();
    let _mcp_addr = harness.mcp.start().await.expect("start MCP loopback");
    let source_dir = tempfile::tempdir().unwrap();
    let api_src = init_source_repo(source_dir.path(), "api");
    let web_src = init_source_repo(source_dir.path(), "web");
    let shared_src = init_source_repo(source_dir.path(), "shared");
    for src in [&api_src, &web_src] {
        git_in(src, &["checkout", "-qb", "feature/x"]);
        fs::write(src.join("x.txt"), "x\n").unwrap();
        git_in(src, &["add", "x.txt"]);
        git_in(src, &["commit", "-qm", "Feature x"]);
        git_in(src, &["checkout", "-q", "main"]);
    }

    let (profile_id, scripted_pi) = create_scripted_profile(&harness);
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-cmdlock-ws".to_owned(),
            profile_id,
            name: "Command Lock WS".to_owned(),
            clone_urls: vec![
                api_src.to_string_lossy().into_owned(),
                web_src.to_string_lossy().into_owned(),
                shared_src.to_string_lossy().into_owned(),
            ],
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let api_repo_id = ws
        .repos
        .iter()
        .find(|r| r.repo_name == "api")
        .unwrap()
        .workspace_repo_id
        .clone();
    let repos_dir = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("repos");
    let web_before = git_in(&repos_dir.join("web"), &["rev-parse", "HEAD"]);

    let chat = harness
        .threads
        .create_conversation(CreateConversationRequest {
            command_id: "cmd-cmdlock-chat".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            task_id: String::new(),
            parent_conversation_id: String::new(),
            pull_request_id: String::new(),
            kind: ConversationKind::WorkspaceChat as i32,
            title: "Command lock chat".to_owned(),
            provider_instance_id: scripted_pi.clone(),
        })
        .unwrap();
    let chat_id = chat.summary.unwrap().conversation_id;
    let hold_spec = serde_json::to_string(&ScriptSpec {
        ack_delay_ms: 5,
        requests: vec![ScriptRequest {
            native_request_id: "req-cmdlock-hold".to_owned(),
            kind: "permission".to_owned(),
            title: "Hold".to_owned(),
            detail: "hold".to_owned(),
            options: vec!["approve".to_owned()],
            duplicate_once: false,
            delay_ms: 0,
        }],
        ..ScriptSpec::default()
    })
    .unwrap();
    let enq = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-cmdlock-enq".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: chat_id.clone(),
            provider_instance_id: scripted_pi,
            model: "scripted".to_owned(),
            effort: String::new(),
            options_json: hold_spec,
            prompt: "Explore".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let att_id = enq.attempt.unwrap().attempt_id;
    let snap = wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &chat_id,
        &att_id,
        &[AttemptStatus::WaitingForInput],
    )
    .await;

    let shared_command_id = format!("mcp:{att_id}:tc-shared");
    let turn_ctx = WorkspaceChatTurnContext {
        conversation_id: chat_id.clone(),
        attempt_id: att_id.clone(),
    };
    let checkout = |repo: &'static str| {
        let workspaces = Arc::clone(&harness.workspaces);
        let ws_id = ws_id.clone();
        let command_id = shared_command_id.clone();
        let turn_ctx = turn_ctx.clone();
        move || {
            workspaces.workspace_chat_checkout_ref(
                &ws_id,
                repo,
                "feature/x",
                &command_id,
                &turn_ctx,
            )
        }
    };

    // Hold `api`'s repo lock so the first call (api) is stuck mid-operation after claiming the
    // shared command key; the conflicting second call (web) must wait on that key rather than
    // mutate `web` through its own, disjoint repo lock.
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let (held_tx, held_rx) = std::sync::mpsc::channel::<()>();
    let lock_thread = {
        let workspaces = Arc::clone(&harness.workspaces);
        let ws_id = ws_id.clone();
        let api_repo_id = api_repo_id.clone();
        thread::spawn(move || {
            workspaces.hold_repo_lock_for_test(&ws_id, &api_repo_id, || {
                held_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            });
        })
    };
    held_rx.recv().unwrap();

    let api_call = tokio::task::spawn_blocking(checkout("api"));
    tokio::time::sleep(Duration::from_millis(80)).await;
    let web_call = tokio::task::spawn_blocking(checkout("web"));
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(
        !web_call.is_finished(),
        "conflicting call must wait for the in-flight call sharing its command key"
    );
    assert_eq!(
        git_in(&repos_dir.join("web"), &["rev-parse", "HEAD"]),
        web_before
    );

    release_tx.send(()).unwrap();
    lock_thread.join().unwrap();

    let api_out = api_call.await.unwrap().expect("first call wins");
    assert_eq!(api_out.ref_name, "feature/x");
    assert!(!api_out.detached);
    let web_err = web_call
        .await
        .unwrap()
        .expect_err("second call must conflict");
    assert!(
        matches!(web_err, HostError::CommandConflict(_)),
        "unexpected error: {web_err:?}"
    );
    assert_eq!(
        git_in(&repos_dir.join("web"), &["rev-parse", "HEAD"]),
        web_before,
        "losing repository must stay unchanged"
    );
    assert_eq!(
        git_in(&repos_dir.join("web"), &["symbolic-ref", "HEAD"]),
        "refs/heads/main"
    );

    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-cmdlock-done".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: snap.pending_requests[0].runtime_request_id.clone(),
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &chat_id,
        &att_id,
        &[AttemptStatus::Completed],
    )
    .await;
    harness.mcp.shutdown();
}

#[test]
fn m2_5_review_checkout_ref_honors_resolved_local_branch_kind() {
    let root = tempfile::tempdir().unwrap();
    let src = init_source_repo(root.path(), "src");
    git_in(&src, &["checkout", "-qb", "topic"]);
    fs::write(src.join("topic.txt"), "topic\n").unwrap();
    git_in(&src, &["add", "topic.txt"]);
    git_in(&src, &["commit", "-qm", "Topic"]);
    git_in(&src, &["checkout", "-qb", "remote-only"]);
    fs::write(src.join("remote.txt"), "remote\n").unwrap();
    git_in(&src, &["add", "remote.txt"]);
    git_in(&src, &["commit", "-qm", "Remote only"]);
    git_in(&src, &["checkout", "-q", "main"]);

    let clone = root.path().join("clone");
    let out = Command::new("git")
        .args(["clone", "-q"])
        .arg(&src)
        .arg(&clone)
        .output()
        .unwrap();
    assert!(out.status.success());
    git_in(&clone, &["config", "user.name", "Test User"]);
    git_in(&clone, &["config", "user.email", "test@devcroft.local"]);

    // Local branch named like an abbreviated object ID, on a distinct commit.
    git_in(&clone, &["checkout", "-qb", "2026"]);
    fs::write(clone.join("year.txt"), "2026\n").unwrap();
    git_in(&clone, &["add", "year.txt"]);
    git_in(&clone, &["commit", "-qm", "Year branch"]);
    let year_oid = git_in(&clone, &["rev-parse", "HEAD"]);
    // Local branch named like a remote-tracking ref, on a commit distinct from `origin/topic`.
    git_in(&clone, &["checkout", "-qb", "origin/topic", "main"]);
    fs::write(clone.join("local-topic.txt"), "local\n").unwrap();
    git_in(&clone, &["add", "local-topic.txt"]);
    git_in(&clone, &["commit", "-qm", "Local origin/topic"]);
    let local_topic_oid = git_in(&clone, &["rev-parse", "refs/heads/origin/topic"]);
    git_in(&clone, &["checkout", "-q", "main"]);

    let all_oids = git_in(&clone, &["rev-list", "--all"]);
    assert!(
        all_oids.lines().all(|oid| !oid.starts_with("2026")),
        "precondition: no commit abbreviation may match '2026'"
    );

    let symbolic_head = || git_in(&clone, &["symbolic-ref", "-q", "HEAD"]);

    let year = checkout_discovery_repo_ref(&clone, "2026").unwrap();
    assert!(!year.detached, "local branch `2026` must not detach HEAD");
    assert_eq!(year.head_oid, year_oid);
    assert_eq!(symbolic_head(), "refs/heads/2026");

    let full = checkout_discovery_repo_ref(&clone, "refs/heads/main").unwrap();
    assert!(!full.detached);
    assert_eq!(symbolic_head(), "refs/heads/main");

    let local_topic = checkout_discovery_repo_ref(&clone, "origin/topic").unwrap();
    assert!(
        !local_topic.detached,
        "local branch `origin/topic` must not detach HEAD"
    );
    assert_eq!(local_topic.head_oid, local_topic_oid);
    assert_eq!(symbolic_head(), "refs/heads/origin/topic");

    // A remote-only branch requested by bare name creates a tracking branch.
    let remote_only = checkout_discovery_repo_ref(&clone, "remote-only").unwrap();
    assert!(!remote_only.detached);
    assert_eq!(symbolic_head(), "refs/heads/remote-only");
    assert_eq!(
        git_in(&clone, &["rev-parse", "--abbrev-ref", "remote-only@{u}"]),
        "origin/remote-only"
    );

    // An explicit `origin/<branch>` with no same-named local branch inspects it detached.
    let remote_explicit = checkout_discovery_repo_ref(&clone, "origin/remote-only").unwrap();
    assert!(remote_explicit.detached);
    assert_eq!(
        remote_explicit.head_oid,
        git_in(&clone, &["rev-parse", "refs/remotes/origin/remote-only"])
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn m2_5_review_cancel_before_mcp_registration_prevents_fresh_token() {
    use std::sync::{Condvar, Mutex as StdMutex};

    let harness = HostHarness::new();
    let _mcp_addr = harness.mcp.start().await.expect("start MCP loopback");
    let source_dir = tempfile::tempdir().unwrap();
    let api_src = init_source_repo(source_dir.path(), "api");
    let web_src = init_source_repo(source_dir.path(), "web");
    let shared_src = init_source_repo(source_dir.path(), "shared");
    let (profile_id, scripted_pi) = create_scripted_profile(&harness);
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-cancel-reg-ws".to_owned(),
            profile_id,
            name: "Cancel Before MCP Reg WS".to_owned(),
            clone_urls: vec![
                api_src.to_string_lossy().into_owned(),
                web_src.to_string_lossy().into_owned(),
                shared_src.to_string_lossy().into_owned(),
            ],
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;

    let chat = harness
        .threads
        .create_conversation(CreateConversationRequest {
            command_id: "cmd-cancel-reg-chat".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            task_id: String::new(),
            parent_conversation_id: String::new(),
            pull_request_id: String::new(),
            kind: ConversationKind::WorkspaceChat as i32,
            title: "Cancel reg chat".to_owned(),
            provider_instance_id: scripted_pi.clone(),
        })
        .unwrap();
    let chat_id = chat.summary.unwrap().conversation_id;

    // Pause `spawn_dispatched_attempt` right BEFORE `mcp.register_attempt` (at
    // `before_provider_dispatch`) so `cancel_attempt` runs and fences `att_id` BEFORE `att_id`
    // has any token registered.
    let reached_hook = Arc::new((StdMutex::new(None::<String>), Condvar::new()));
    let release_hook = Arc::new((StdMutex::new(false), Condvar::new()));
    harness
        .orchestrator
        .set_test_hooks(Some(Arc::new(OrchestratorTestHooks {
            before_provider_dispatch: Some(Arc::new({
                let reached = Arc::clone(&reached_hook);
                let release = Arc::clone(&release_hook);
                move |att_id: &str| {
                    {
                        let (l, cv) = &*reached;
                        *l.lock().unwrap() = Some(att_id.to_owned());
                        cv.notify_all();
                    }
                    let (rl, rcv) = &*release;
                    let mut g = rl.lock().unwrap();
                    while !*g {
                        g = rcv.wait(g).unwrap();
                    }
                }
            })),
            ..OrchestratorTestHooks::default()
        })));

    let enq_task = tokio::spawn({
        let threads = Arc::clone(&harness.threads);
        let ws_id = ws_id.clone();
        let chat_id = chat_id.clone();
        let scripted_pi = scripted_pi.clone();
        async move {
            threads
                .enqueue_work(EnqueueWorkRequest {
                    command_id: "cmd-cancel-reg-enq".to_owned(),
                    workspace_id: ws_id,
                    profile_id: String::new(),
                    conversation_id: chat_id,
                    provider_instance_id: scripted_pi,
                    model: "scripted".to_owned(),
                    effort: String::new(),
                    options_json: serde_json::to_string(&ScriptSpec {
                        ack_delay_ms: 5,
                        chunks: vec![ScriptChunk {
                            text: "should never run".to_owned(),
                            delay_ms: 5,
                        }],
                        ..ScriptSpec::default()
                    })
                    .unwrap(),
                    prompt: "Cancel before MCP register".to_owned(),
                    target_repos: Vec::new(),
                    anchors_json: "[]".to_owned(),
                    expected_revision: 0,
                })
                .await
                .unwrap()
        }
    });

    let att_id = tokio::task::spawn_blocking({
        let reached = Arc::clone(&reached_hook);
        move || {
            let (l, cv) = &*reached;
            let mut g = l.lock().unwrap();
            loop {
                if let Some(id) = g.clone() {
                    return id;
                }
                g = cv.wait(g).unwrap();
            }
        }
    })
    .await
    .unwrap();

    // Cancel while paused before `mcp.register_attempt`.
    harness
        .threads
        .cancel_attempt(CancelAttemptRequest {
            command_id: "cmd-cancel-reg-cancel".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            attempt_id: att_id.clone(),
        })
        .await
        .unwrap();

    // `att_id` must already be fenced AND must reject any subsequent `register_attempt`!
    assert!(harness.mcp.is_attempt_fenced(&att_id));
    assert!(
        harness
            .mcp
            .register_attempt(McpAttemptContext {
                workspace_id: ws_id.clone(),
                conversation_id: chat_id.clone(),
                conversation_kind: "workspace_chat".to_owned(),
                task_id: None,
                attempt_id: att_id.clone(),
            })
            .is_err(),
        "a cancelled/fenced attempt must never be allowed to register a fresh MCP token"
    );

    // Release dispatch hook -> settles cleanly as Cancelled with zero MCP token minted and zero
    // assistant response produced.
    harness.orchestrator.set_test_hooks(None);
    {
        let (rl, rcv) = &*release_hook;
        *rl.lock().unwrap() = true;
        rcv.notify_all();
    }
    let _ = enq_task.await.unwrap();

    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &chat_id,
        &att_id,
        &[AttemptStatus::Cancelled],
    )
    .await;
    assert!(harness.mcp.active_endpoint_for_attempt(&att_id).is_none());

    harness.mcp.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires live Codex CLI and ~/.codex/auth.json"]
async fn live_codex_workspace_chat_mcp_smoke() {
    let harness = HostHarness::new();
    let _mcp_addr = harness.mcp.start().await.expect("start MCP loopback");
    let source_dir = tempfile::tempdir().unwrap();
    let api_src = init_source_repo(source_dir.path(), "api");
    let web_src = init_source_repo(source_dir.path(), "web");
    let shared_src = init_source_repo(source_dir.path(), "shared");

    git_in(&api_src, &["checkout", "-b", "feature-live-mcp"]);
    fs::write(
        api_src.join("live_mcp.txt"),
        "hello from feature-live-mcp\n",
    )
    .unwrap();
    git_in(&api_src, &["add", "live_mcp.txt"]);
    git_in(&api_src, &["commit", "-m", "Add live mcp marker"]);
    let feature_oid = git_in(&api_src, &["rev-parse", "HEAD"]);
    git_in(&api_src, &["checkout", "main"]);

    let codex_home = harness.data_root.join("live-codex-home");
    fs::create_dir_all(&codex_home).unwrap();
    let home = std::env::var("HOME").expect("HOME set");
    let user_auth = PathBuf::from(&home).join(".codex/auth.json");
    assert!(user_auth.is_file(), "expected ~/.codex/auth.json");
    fs::copy(&user_auth, codex_home.join("auth.json")).unwrap();

    let profile = harness
        .profiles
        .upsert(UpsertProfileRequest {
            command_id: "cmd-live-mcp-prof".to_owned(),
            profile_id: String::new(),
            name: "Live Codex MCP".to_owned(),
            gh_config_dir: String::new(),
            git_author_name: "Devcroft Probe".to_owned(),
            git_author_email: "probe@devcroft.local".to_owned(),
            ssh_command: String::new(),
            instructions_md: "Be very concise and follow MCP tool instructions directly."
                .to_owned(),
            skills_dir: String::new(),
            provider_instances: vec![ProviderInstanceInput {
                provider_instance_id: String::new(),
                provider: ProviderKind::Codex as i32,
                display_name: "Codex Live".to_owned(),
                home_dir: codex_home.to_string_lossy().into_owned(),
                app_data_dir: String::new(),
                shared_default_account: false,
                default_model: String::new(),
                default_effort: "low".to_owned(),
                config_json: r#"{"approval_policy":"never"}"#.to_owned(),
            }],
        })
        .unwrap();
    let codex_pi = profile.provider_instances[0].provider_instance_id.clone();

    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-live-mcp-ws".to_owned(),
            profile_id: profile.profile_id,
            name: "Live MCP WS".to_owned(),
            clone_urls: vec![
                api_src.to_string_lossy().into_owned(),
                web_src.to_string_lossy().into_owned(),
                shared_src.to_string_lossy().into_owned(),
            ],
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;

    let chat = harness
        .threads
        .create_conversation(CreateConversationRequest {
            command_id: "cmd-live-mcp-chat".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            task_id: String::new(),
            parent_conversation_id: String::new(),
            pull_request_id: String::new(),
            kind: ConversationKind::WorkspaceChat as i32,
            title: "Live MCP Exploration".to_owned(),
            provider_instance_id: codex_pi.clone(),
        })
        .unwrap();
    let chat_id = chat.summary.unwrap().conversation_id;

    let enq = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-live-mcp-enq".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: chat_id.clone(),
            provider_instance_id: codex_pi,
            model: String::new(),
            effort: "low".to_owned(),
            options_json: "{}".to_owned(),
            prompt: "Use the devcroft MCP tools to: (1) call checkout_ref on repo 'api' with ref 'feature-live-mcp', and (2) call create_task with title 'Live MCP Task'. Then reply with the created task_id.".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let att_id = enq.attempt.unwrap().attempt_id;

    let deadline = Instant::now() + Duration::from_secs(90);
    let snap = loop {
        let s = harness
            .threads
            .get_conversation(&GetConversationRequest {
                workspace_id: ws_id.clone(),
                profile_id: String::new(),
                conversation_id: chat_id.clone(),
                before_item_seq: 0,
                limit: 50,
            })
            .unwrap();
        if let Some(a) = s.attempts.iter().find(|a| a.attempt_id == att_id)
            && matches!(
                a.status,
                x if x == AttemptStatus::Completed as i32
                    || x == AttemptStatus::Failed as i32
                    || x == AttemptStatus::Cancelled as i32
            )
        {
            break s;
        }
        assert!(Instant::now() < deadline, "live Codex MCP turn timed out");
        tokio::time::sleep(Duration::from_millis(250)).await;
    };
    let att = snap
        .attempts
        .iter()
        .find(|a| a.attempt_id == att_id)
        .unwrap();
    eprintln!(
        "LIVE CODEX MCP RESULT: status={:?}, error='{}', summary='{}'",
        AttemptStatus::try_from(att.status),
        att.error_message,
        att.summary
    );
    assert_eq!(att.status, AttemptStatus::Completed as i32);

    let ws_after = harness.workspaces.get(&ws_id).unwrap();
    assert_eq!(
        ws_after.tasks.len(),
        1,
        "expected Codex to create 1 task via embedded MCP server; got {:?}",
        ws_after.tasks
    );
    let task_id = ws_after.tasks[0].task_id.clone();
    let task = harness
        .workspaces
        .get_task(&GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id,
        })
        .unwrap();
    let api_repo = task.repos.iter().find(|r| r.repo_name == "api").unwrap();
    assert_eq!(api_repo.base_ref, "feature-live-mcp");
    assert_eq!(api_repo.base_oid, feature_oid);

    harness.mcp.shutdown();
}
