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
    checkouts::{
        CheckoutIoLocks, FinalizedCheckpoint, capture_baseline_checkpoint,
        checkout_discovery_repo_ref, finalize_checkpoint_on_disk,
    },
    content::{ContentManager, ContentTestHooks, sha256_hex},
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
    CreateWorkspaceRequest, DeleteProfileRequest, DeleteWorkspaceChatRequest,
    DeleteWorkspaceRequest, EnqueueWorkRequest, FileScope, GetConversationRequest,
    GetTaskDiffRequest, GetTaskRequest, ListArtifactsRequest, ListInboxRequest,
    OpenTerminalRequest, ProviderInstanceInput, ProviderKind, ReadFileRequest,
    RefreshRepoIndexRequest, RemoveWorkspaceRepoRequest, RepoBasePin,
    ResolveUncertainAttemptRequest, RetryAttemptRequest, SaveFileRequest, StartReviewRequest,
    SubscribeEventsRequest, SubscribeInboxRequest, TaskDiffMode, TerminalScope,
    UpdateTaskStateRequest, UpsertArtifactRequest, UpsertProfileRequest, WorkRequestStatus,
    WorkspaceFileRef,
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
    checkout_io_locks: Arc<CheckoutIoLocks>,
    workspaces: Arc<WorkspaceManager>,
    content: Arc<ContentManager>,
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
        let content = ContentManager::new(
            Arc::clone(&registry),
            Arc::clone(&workspaces),
            Arc::clone(&events),
            Arc::clone(&checkout_io_locks),
        );
        let pull_requests = Arc::new(devcroft_next_host::pull_requests::PullRequestManager::new(
            Arc::clone(&registry),
            Arc::clone(&profiles),
            Arc::clone(&inbox),
            Arc::clone(&events),
        ));
        let mcp = McpServer::new(
            Arc::clone(&workspaces),
            Arc::clone(&content),
            devcroft_next_host::wiki::WikiManager::new(data_root.join("wiki"), Arc::clone(&events)),
            Arc::clone(&pull_requests),
        );
        let orchestrator = Orchestrator::new(
            "test-host".to_owned(),
            Arc::clone(&host_db),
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
            checkout_io_locks,
            workspaces,
            content,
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
            checkout_io_locks,
            workspaces,
            content,
            mcp,
            orchestrator,
            threads,
        } = self;
        mcp.shutdown();
        drop((
            threads,
            orchestrator,
            mcp,
            content,
            workspaces,
            checkout_io_locks,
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
                use_managed_github_config: false,
                git_author_name: String::new(),
                git_author_email: String::new(),
                ssh_command: String::new(),
                instructions_md: String::new(),
                skills_dir: String::new(),
                provider_instances: Vec::new(),
                ..Default::default()
            })
            .unwrap()
            .profile_id
    }

    fn create_scripted_profile(&self, name: &str) -> (String, String) {
        let profile = self
            .profiles
            .upsert(UpsertProfileRequest {
                command_id: format!("cmd-scripted-prof-{name}"),
                profile_id: String::new(),
                name: name.to_owned(),
                gh_config_dir: String::new(),
                use_managed_github_config: false,
                git_author_name: String::new(),
                git_author_email: String::new(),
                ssh_command: String::new(),
                instructions_md: String::new(),
                skills_dir: String::new(),
                provider_instances: vec![ProviderInstanceInput {
                    provider_instance_id: String::new(),
                    provider: ProviderKind::Scripted as i32,
                    display_name: "Scripted".to_owned(),
                    default_model: "scripted-1".to_owned(),
                    default_effort: String::new(),
                    config_json: "{}".to_owned(),
                    ..Default::default()
                }],
                ..Default::default()
            })
            .unwrap();
        let pi_id = profile.provider_instances[0].provider_instance_id.clone();
        (profile.profile_id, pi_id)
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

#[tokio::test]
async fn agent_activity_and_global_notifications_are_isolated() {
    let harness = HostHarness::new();
    let mut agent_events = harness
        .inbox
        .subscribe(SubscribeInboxRequest::default())
        .unwrap();
    let mut global_events = harness
        .inbox
        .subscribe(SubscribeInboxRequest {
            global_notifications: true,
            ..Default::default()
        })
        .unwrap();
    harness
        .inbox
        .upsert_live_item(
            "ws",
            "task",
            "conv",
            "runtime_request",
            "request",
            "attention",
            "Approve run",
            "",
        )
        .unwrap();
    harness
        .inbox
        .upsert_live_item(
            "ws",
            "",
            "",
            "pull_request_check",
            "pr",
            "info",
            "PR checks passed",
            "",
        )
        .unwrap();

    for (global_notifications, expected, stream) in [
        (false, "runtime_request", &mut agent_events),
        (true, "pull_request_check", &mut global_events),
    ] {
        let page = harness
            .inbox
            .list(&ListInboxRequest {
                global_notifications,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(page.unread_count, 1);
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].source_kind, expected);
        let event = tokio::time::timeout(Duration::from_secs(1), stream.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let payload: serde_json::Value = serde_json::from_str(&event.payload_json).unwrap();
        assert_eq!(payload["item"]["sourceKind"], expected);
        assert_eq!(payload["unreadCount"], 1);
        assert!(
            tokio::time::timeout(Duration::from_millis(40), stream.next())
                .await
                .is_err()
        );
    }

    let sessions = harness.inbox.list_agent_sessions().unwrap();
    assert_eq!(sessions.attention.len(), 1);
    assert_eq!(sessions.attention[0].source_kind, "runtime_request");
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
            description: String::new(),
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
            before: None,
            global_notifications: false,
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
            before: None,
            global_notifications: false,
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

    let mut clone_progress_phases = Vec::new();
    let evt_ws = loop {
        let evt = tokio::time::timeout(Duration::from_secs(2), host_stream.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        if evt.kind == "workspace_repo_clone_progress" {
            assert_eq!(evt.seq, 0);
            assert_eq!(evt.scope, "host:workspace_clone");
            let payload: serde_json::Value = serde_json::from_str(&evt.payload_json).unwrap();
            assert_eq!(payload["command_id"], "cmd-ws-stream");
            clone_progress_phases.push(payload["phase"].as_str().unwrap().to_owned());
            continue;
        }
        break evt;
    };
    assert_eq!(
        clone_progress_phases,
        vec![
            "cloning",
            "completed",
            "cloning",
            "completed",
            "cloning",
            "completed"
        ]
    );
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
            description: String::new(),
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
            description: String::new(),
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
            delete_artifacts: false,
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
            delete_artifacts: false,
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
    assert_eq!(api_warn.uncommitted_file_count, 1);
    assert_eq!(api_warn.local_only_commit_count, 0);
    let client_warn = confirming
        .warnings
        .iter()
        .find(|w| w.repo_name == "client")
        .unwrap();
    assert_eq!(client_warn.uncommitted_file_count, 0);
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
            delete_artifacts: false,
        })
        .unwrap();
    let arch_confirm_hash = hash_payload(&json!({
        "workspace_id": ws_id,
        "task_id": arch_id,
        "op": "archive",
        "confirm": true,
        "delete_artifacts": false,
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
            delete_artifacts: false,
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
            description: String::new(),
        })
        .unwrap();
    let del_id = task_del.summary.unwrap().task_id;
    let generated = harness
        .content
        .upsert_artifact(UpsertArtifactRequest {
            command_id: "cmd-del-generated-artifact".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Generated task notes".to_owned(),
            mime_type: "text/markdown".to_owned(),
            content: b"# Task notes".to_vec(),
            created_by_conversation_id: task_del.main_conversation_id,
            ..Default::default()
        })
        .unwrap()
        .artifact
        .unwrap();
    let generated_dir = harness
        .registry
        .open(&ws_id)
        .unwrap()
        .workspace_dir()
        .join("artifacts")
        .join(&generated.artifact_id);
    assert!(generated_dir.is_dir());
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
            delete_artifacts: false,
        }),
        Err(HostError::FailedPrecondition(_))
    ));

    let delete_preview = harness
        .workspaces
        .delete_task(CleanupTaskRequest {
            command_id: "cmd-del-confirm".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: del_id.clone(),
            confirm: false,
            delete_artifacts: false,
        })
        .unwrap();
    assert_eq!(
        delete_preview.artifacts[0].artifact_id,
        generated.artifact_id
    );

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
                delete_artifacts: true,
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
    assert!(generated_dir.is_dir());

    // Repair permissions and simulate crash/restart -> recovery finishes deleting the task!
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
    let harness = harness.restart();
    assert!(!del_dir.exists());
    assert!(!generated_dir.exists());
    let artifacts = harness
        .content
        .list_artifacts(&ListArtifactsRequest {
            workspace_id: ws_id.clone(),
            ..Default::default()
        })
        .unwrap();
    assert!(
        !artifacts
            .artifacts
            .iter()
            .any(|a| a.artifact_id == generated.artifact_id)
    );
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
            delete_artifacts: true,
        })
        .unwrap();
    assert!(del_retry.deleted);
    assert_eq!(del_retry.cleanup_phase, "deleted");
}

#[test]
fn concurrent_task_delete_retries_share_the_completed_receipt() {
    let h = HostHarness::new();
    let workspace_id = h
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "concurrent-delete-workspace".into(),
            profile_id: h.create_profile("Work"),
            name: "Concurrent cleanup".into(),
            clone_urls: h.seed_repos(&["api"]),
            ..Default::default()
        })
        .unwrap()
        .summary
        .unwrap()
        .workspace_id;
    let task_id = h
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "concurrent-delete-task".into(),
            workspace_id: workspace_id.clone(),
            title: "Disposable task".into(),
            ..Default::default()
        })
        .unwrap()
        .summary
        .unwrap()
        .task_id;
    let confirmation = CleanupTaskRequest {
        command_id: "delete-concurrent-task".into(),
        workspace_id,
        task_id,
        confirm: true,
        delete_artifacts: true,
    };
    h.workspaces
        .delete_task(CleanupTaskRequest {
            command_id: "preview-concurrent-delete".into(),
            confirm: false,
            delete_artifacts: false,
            ..confirmation.clone()
        })
        .unwrap();
    let start = std::sync::Barrier::new(2);
    thread::scope(|scope| {
        let delete = || {
            start.wait();
            h.workspaces.delete_task(confirmation.clone()).unwrap()
        };
        let first = scope.spawn(delete);
        let second = scope.spawn(delete);
        let response = first.join().unwrap();
        assert!(response.deleted);
        assert_eq!(second.join().unwrap(), response);
    });
}

#[test]
fn workspace_chat_deletion_preserves_created_tasks_and_their_linked_artifacts() {
    let h = HostHarness::new();
    let workspace_id = h
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "chat-deletion-workspace".into(),
            profile_id: h.create_profile("Work"),
            name: "Chat deletion".into(),
            clone_urls: h.seed_repos(&["api"]),
            ..Default::default()
        })
        .unwrap()
        .summary
        .unwrap()
        .workspace_id;
    let conversation_id = h
        .threads
        .create_conversation(CreateConversationRequest {
            command_id: "create-chat-to-delete".into(),
            workspace_id: workspace_id.clone(),
            kind: ConversationKind::WorkspaceChat as i32,
            ..Default::default()
        })
        .unwrap()
        .summary
        .unwrap()
        .conversation_id;
    let publish = |title: &str| {
        h.content
            .upsert_artifact(UpsertArtifactRequest {
                command_id: format!("publish-{title}"),
                workspace_id: workspace_id.clone(),
                title: title.into(),
                mime_type: "text/markdown".into(),
                content: b"# Artifact".to_vec(),
                created_by_conversation_id: conversation_id.clone(),
                ..Default::default()
            })
            .unwrap()
            .artifact
            .unwrap()
    };
    let removable = publish("Disposable notes");
    let linked = publish("Shared plan");
    let task = h
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "task-from-deleted-chat".into(),
            workspace_id: workspace_id.clone(),
            title: "Retained task".into(),
            source_chat_id: conversation_id.clone(),
            artifact_ids: vec![linked.artifact_id.clone()],
            ..Default::default()
        })
        .unwrap();
    let task_id = task.summary.unwrap().task_id;
    let request = DeleteWorkspaceChatRequest {
        command_id: "execute-chat-deletion".into(),
        workspace_id: workspace_id.clone(),
        conversation_id: conversation_id.clone(),
        confirm: true,
        delete_artifacts: true,
    };
    assert!(matches!(
        h.threads.delete_workspace_chat(DeleteWorkspaceChatRequest {
            conversation_id: task.main_conversation_id,
            ..request.clone()
        }),
        Err(HostError::NotFound(_))
    ));
    let ws_db = h.registry.open(&workspace_id).unwrap();
    ws_db.with_tx(|tx| {
        tx.execute(
            "INSERT INTO work_requests (request_id, command_id, conversation_id, source_kind,
             provider_instance_id, model, prompt, status, created_at_ms, updated_at_ms)
             VALUES ('chat-request', 'chat-prompt', ?1, 'user', '', '', 'Chat message', 'running', 1, 1)",
            rusqlite::params![conversation_id],
        )?;
        tx.execute(
            "INSERT INTO attempts (attempt_id, request_id, attempt_no, status, cwd, created_at_ms)
             VALUES ('chat-attempt', 'chat-request', 1, 'running', '', 1)",
            [],
        )?;
        Ok(())
    }).unwrap();
    assert!(matches!(
        h.threads.delete_workspace_chat(request.clone()),
        Err(HostError::FailedPrecondition(_))
    ));
    ws_db
        .with_tx(|tx| {
            tx.execute(
                "UPDATE attempts SET status = 'completed' WHERE attempt_id = 'chat-attempt'",
                [],
            )?;
            tx.execute(
                "UPDATE work_requests SET status = 'completed' WHERE request_id = 'chat-request'",
                [],
            )?;
            Ok(())
        })
        .unwrap();

    let preview = h
        .threads
        .delete_workspace_chat(DeleteWorkspaceChatRequest {
            command_id: "preview-chat-deletion".into(),
            confirm: false,
            delete_artifacts: false,
            ..request.clone()
        })
        .unwrap();
    assert!(!preview.deleted);
    assert_eq!(preview.artifacts.len(), 1);
    assert_eq!(preview.artifacts[0].artifact_id, removable.artifact_id);
    assert!(
        h.threads
            .delete_workspace_chat(request.clone())
            .unwrap()
            .deleted
    );
    assert!(h.threads.delete_workspace_chat(request).unwrap().deleted);
    assert!(matches!(
        h.threads.get_conversation(&GetConversationRequest {
            workspace_id: workspace_id.clone(),
            conversation_id,
            ..Default::default()
        }),
        Err(HostError::NotFound(_))
    ));
    let retained_task = h
        .workspaces
        .get_task(&GetTaskRequest {
            workspace_id: workspace_id.clone(),
            task_id,
        })
        .unwrap();
    assert!(retained_task.summary.unwrap().source_chat_id.is_empty());
    let artifacts = h
        .content
        .list_artifacts(&ListArtifactsRequest {
            workspace_id,
            ..Default::default()
        })
        .unwrap()
        .artifacts;
    assert_eq!(artifacts.len(), 1);
    assert_eq!(artifacts[0].artifact_id, linked.artifact_id);
    assert!(artifacts[0].created_by_conversation_id.is_empty());
    assert!(
        !ws_db
            .workspace_dir()
            .join("artifacts")
            .join(removable.artifact_id)
            .exists()
    );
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
            description: String::new(),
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
            description: String::new(),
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
            description: String::new(),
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
            description: String::new(),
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
            description: String::new(),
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
            delete_artifacts: false,
        })
        .unwrap();
    assert_eq!(preview.cleanup_phase, "confirming");
    assert_eq!(preview.warnings.len(), 1);
    assert_eq!(preview.warnings[0].repo_name, "api");
    assert_eq!(preview.warnings[0].uncommitted_file_count, 0);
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
            delete_artifacts: false,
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
            delete_artifacts: false,
        })
        .unwrap();
    assert_eq!(stash_preview.warnings.len(), 1);
    assert_eq!(stash_preview.warnings[0].repo_name, "api");
    assert_eq!(stash_preview.warnings[0].uncommitted_file_count, 0);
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
            delete_artifacts: false,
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
            delete_artifacts: false,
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
            description: String::new(),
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
            delete_artifacts: false,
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
            delete_artifacts: false,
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
            delete_artifacts: false,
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
                description: String::new(),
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
                delete_artifacts: false,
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
            description: String::new(),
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
            delete_artifacts: false,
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
            delete_artifacts: false,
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
            delete_artifacts: false,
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
            use_managed_github_config: false,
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
                    default_model: "scripted-v1".to_owned(),
                    default_effort: "low".to_owned(),
                    config_json: "{}".to_owned(),
                    ..Default::default()
                },
                ProviderInstanceInput {
                    provider_instance_id: String::new(),
                    provider: ProviderKind::Codex as i32,
                    display_name: "Codex Alt".to_owned(),
                    default_model: "gpt-5.4".to_owned(),
                    default_effort: "medium".to_owned(),
                    config_json: "{}".to_owned(),
                    ..Default::default()
                },
            ],
            ..Default::default()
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
    let (profile_id, scripted_pi, _codex_pi) = create_scripted_and_codex_profile(&harness, "Work");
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
            description: String::new(),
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
            before: None,
            global_notifications: false,
        })
        .unwrap();
    assert!(
        inbox_open
            .items
            .iter()
            .any(|i| i.source_kind == "runtime_request" && i.source_id == rr.runtime_request_id)
    );

    // Unknown provider_instance_id is rejected even on an existing conversation.
    let unknown_provider_err = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-unknown-provider".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv.clone(),
            provider_instance_id: "pi-does-not-exist".to_owned(),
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
    assert!(matches!(
        unknown_provider_err,
        HostError::InvalidArgument(_)
    ));

    // ArchiveTask is blocked while Turn 1 holds locks.
    assert!(matches!(
        harness.workspaces.archive_task(CleanupTaskRequest {
            command_id: "cmd-arch-busy".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            confirm: false,
            delete_artifacts: false,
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
            before: None,
            global_notifications: false,
        })
        .unwrap();
    assert!(
        inbox_after
            .items
            .iter()
            .all(|item| item.source_kind != "uncertain_attempt")
    );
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
            description: String::new(),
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
            description: String::new(),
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
                description: String::new(),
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
            // The ACP leader exited, but the interrupted session never confirmed its PTY stopped.
            tx.execute(
                "INSERT INTO conversations (conversation_id, kind, task_id, parent_conversation_id, title, provider_instance_id, created_at_ms, updated_at_ms)
                 VALUES ('conv-t4-acp', 'task_child', ?1, ?2, 'ACP child', ?3, 1, 1)",
                rusqlite::params![t4_id, t4_conv, scripted_pi],
            )?;
            tx.execute(
                "INSERT INTO work_requests (request_id, command_id, conversation_id, source_kind, provider_instance_id, model, prompt, status, created_at_ms, updated_at_ms)
                 VALUES ('wr-acp-stop', 'cmd-wr-acp-stop', 'conv-t4-acp', 'user', ?1, 'm', 'p', 'running', 1, 1)",
                rusqlite::params![scripted_pi],
            )?;
            tx.execute(
                "INSERT INTO attempts (attempt_id, request_id, attempt_no, status, cwd, locked_repos_json, process_pid, process_start_ms, acknowledged_at_ms, launch_started_at_ms, requires_session_close, created_at_ms)
                 VALUES ('att-acp-stop', 'wr-acp-stop', 1, 'running', ?1, '[\"client\"]', ?2, 1, 2, 1, 1, 1)",
                rusqlite::params![t4_api.with_file_name("client").to_string_lossy(), dead_pid],
            )?;
            tx.execute(
                "UPDATE task_repos SET write_lock_attempt_id = 'att-acp-stop' WHERE task_id = ?1 AND workspace_repo_id = ?2",
                rusqlite::params![t4_id, client_id],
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
    let acp = harness
        .threads
        .get_conversation(&GetConversationRequest {
            workspace_id: ws_id.clone(),
            conversation_id: "conv-t4-acp".into(),
            limit: 20,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(acp.attempts[0].status, AttemptStatus::Uncertain as i32);
    assert!(acp.attempts[0].error_message.contains("shell tools"));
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
            .find(|r| r.repo_name == "client")
            .unwrap()
            .write_lock_attempt_id,
        "att-acp-stop"
    );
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
            description: String::new(),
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
            description: String::new(),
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
            description: String::new(),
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
            description: String::new(),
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
            description: String::new(),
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mcp_artifact_publication_is_atomic_scoped_and_replayable() {
    use tokio::io::AsyncWriteExt;

    let harness = HostHarness::new();
    let addr = harness.mcp.start().await.unwrap();
    let (profile_id, _) = create_scripted_profile(&harness);
    let workspace_id = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "create-mcp-artifact-workspace".to_owned(),
            profile_id,
            name: "MCP Artifacts".to_owned(),
            clone_urls: harness.seed_repos(&["api"]),
            ..Default::default()
        })
        .unwrap()
        .summary
        .unwrap()
        .workspace_id;
    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "create-mcp-artifact-task".to_owned(),
            workspace_id: workspace_id.clone(),
            title: "Produce a report".to_owned(),
            ..Default::default()
        })
        .unwrap();
    let task_id = task.summary.unwrap().task_id;
    let conversation_id = task.main_conversation_id;
    let context = McpAttemptContext {
        provider: "scripted".to_owned(),
        workspace_id: workspace_id.clone(),
        profile_id: None,
        pull_request_id: None,
        conversation_id: conversation_id.clone(),
        conversation_kind: "task_main".to_owned(),
        task_id: Some(task_id.clone()),
        attempt_id: "artifact-attempt-a".to_owned(),
    };
    let lease_a = harness.mcp.register_attempt(context.clone()).unwrap();
    let list = ListArtifactsRequest {
        workspace_id: workspace_id.clone(),
        task_id: task_id.clone(),
        include_archived: false,
    };
    let create = json!({
        "tool_call_id": "publish-report", "title": "Task report", "mime_type": "text/html", "content": "<p>Report</p>",
        "assets": [{"logical_path": "report.css", "mime_type": "text/css", "content_base64": "cHt9"}]
    });
    let call = |id, name, arguments| {
        json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": name, "arguments": arguments}
        })
    };
    let ws = harness.registry.open(&workspace_id).unwrap();
    ws.with_conn(|conn| {
        conn.execute_batch(
            "CREATE TRIGGER fail_produced_link BEFORE INSERT ON task_artifacts
            BEGIN SELECT RAISE(ABORT, 'test link failure'); END;",
        )?;
        Ok(())
    })
    .unwrap();
    let (_, failed) = mcp_post_json(
        addr,
        &lease_a.token,
        call(1, "publish_artifact", create.clone()),
    )
    .await;
    assert_eq!(failed["result"]["isError"], true);
    assert!(
        harness
            .content
            .list_artifacts(&ListArtifactsRequest {
                task_id: String::new(),
                ..list.clone()
            })
            .unwrap()
            .artifacts
            .is_empty()
    );
    ws.with_conn(|conn| {
        conn.execute_batch("DROP TRIGGER fail_produced_link")?;
        Ok(())
    })
    .unwrap();

    // Send the call and close the client before reading the result.
    let body = serde_json::to_vec(&call(2, "publish_artifact", create.clone())).unwrap();
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    stream.write_all(format!("POST /mcp/{} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", lease_a.token, lease_a.token, body.len()).as_bytes()).await.unwrap();
    stream.write_all(&body).await.unwrap();
    stream.shutdown().await.unwrap();
    drop(stream);
    let artifact_id = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(artifact) = harness
                .content
                .list_artifacts(&list)
                .unwrap()
                .artifacts
                .into_iter()
                .next()
            {
                break artifact.artifact_id;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    let (_, replayed) =
        mcp_post_json(addr, &lease_a.token, call(3, "publish_artifact", create)).await;
    let publication = &replayed["result"]["structuredContent"];
    assert_eq!(replayed["result"]["isError"], false);
    assert_eq!(publication["artifact"]["artifact_id"], artifact_id);
    assert_eq!(
        publication["artifact"]["created_by_conversation_id"],
        conversation_id
    );
    assert_eq!(publication["revision"]["rev"], 1);
    assert_eq!(
        publication["revision"]["author"],
        json!({
            "kind": "agent", "conversation_id": conversation_id, "attempt_id": lease_a.attempt_id
        })
    );
    let published_event_count = ws
        .with_conn(|conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM stream_events WHERE kind = 'artifact_published'",
                [],
                |row| row.get::<_, i64>(0),
            )?)
        })
        .unwrap();
    assert_eq!(published_event_count, 1);
    let task = harness
        .workspaces
        .get_task(&GetTaskRequest {
            workspace_id: workspace_id.clone(),
            task_id: task_id.clone(),
        })
        .unwrap();
    assert_eq!(task.artifacts.len(), 1);
    assert_eq!(task.artifacts[0].relation, "produced");

    harness
        .mcp
        .fence_attempt_immediate(&conversation_id, &lease_a.attempt_id, true);
    let lease_b = harness
        .mcp
        .register_attempt(McpAttemptContext {
            attempt_id: "artifact-attempt-b".to_owned(),
            ..context.clone()
        })
        .unwrap();
    let revise = json!({
        "tool_call_id": "publish-report", "artifact_id": artifact_id, "expected_rev": 1,
        "title": "Task report", "mime_type": "text/html", "content": "<p>Revised</p>"
    });
    let (status, fenced) = mcp_post_json(
        addr,
        &lease_a.token,
        call(4, "publish_artifact", revise.clone()),
    )
    .await;
    assert_eq!(status, 403);
    assert_eq!(fenced["error"]["code"], -32001);
    assert_eq!(
        harness.content.list_artifacts(&list).unwrap().artifacts[0].latest_rev,
        1
    );
    let session = harness.mcp.register_session(
        &workspace_id,
        &conversation_id,
        "task_main",
        Some(task_id.clone()),
    );
    let (_, denied) = mcp_post_json(
        addr,
        &session.token,
        call(5, "publish_artifact", revise.clone()),
    )
    .await;
    assert_eq!(denied["error"]["code"], -32601);
    let (_, revised) = mcp_post_json(
        addr,
        &lease_b.token,
        call(6, "publish_artifact", revise.clone()),
    )
    .await;
    assert_eq!(revised["result"]["structuredContent"]["revision"]["rev"], 2);
    assert_eq!(
        revised["result"]["structuredContent"]["revision"]["author"]["attempt_id"],
        lease_b.attempt_id
    );

    let unlinked_id = harness
        .content
        .upsert_artifact(UpsertArtifactRequest {
            command_id: "unrelated-artifact".to_owned(),
            workspace_id: workspace_id.clone(),
            title: "Other report".to_owned(),
            mime_type: "text/html".to_owned(),
            content: b"<p>Other</p>".to_vec(),
            ..Default::default()
        })
        .unwrap()
        .artifact
        .unwrap()
        .artifact_id;
    let review = harness
        .mcp
        .register_attempt(McpAttemptContext {
            conversation_id: "report-review".to_owned(),
            conversation_kind: "task_review".to_owned(),
            attempt_id: "report-review-attempt".to_owned(),
            ..context
        })
        .unwrap();
    let (_, listed) =
        mcp_post_json(addr, &review.token, call(7, "list_artifacts", json!({}))).await;
    let entries = listed["result"]["structuredContent"]["artifacts"]
        .as_array()
        .unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["artifact_id"], artifact_id);
    let (_, read) = mcp_post_json(
        addr,
        &review.token,
        call(
            8,
            "read_artifact",
            json!({"artifact_id": artifact_id, "rev": 1}),
        ),
    )
    .await;
    assert_eq!(
        read["result"]["structuredContent"]["revision"]["content"],
        "<p>Report</p>"
    );
    let (_, asset) = mcp_post_json(
        addr,
        &review.token,
        call(
            9,
            "read_artifact_asset",
            json!({"artifact_id": artifact_id, "rev": 1, "logical_path": "report.css"}),
        ),
    )
    .await;
    assert_eq!(
        asset["result"]["structuredContent"]["content_base64"],
        "cHt9"
    );
    let (_, out_of_scope) = mcp_post_json(
        addr,
        &review.token,
        call(10, "read_artifact", json!({"artifact_id": unlinked_id})),
    )
    .await;
    assert_eq!(
        out_of_scope["result"]["structuredContent"]["error"]["code"],
        "not_found"
    );
    let (_, denied) =
        mcp_post_json(addr, &review.token, call(11, "publish_artifact", revise)).await;
    assert_eq!(denied["error"]["code"], -32601);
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
            use_managed_github_config: false,
            git_author_name: "Test User".to_owned(),
            git_author_email: "test@devcroft.local".to_owned(),
            ssh_command: String::new(),
            instructions_md: String::new(),
            skills_dir: String::new(),
            provider_instances: vec![ProviderInstanceInput {
                provider_instance_id: String::new(),
                provider: ProviderKind::Scripted as i32,
                display_name: "Scripted".to_owned(),
                default_model: "scripted".to_owned(),
                default_effort: String::new(),
                config_json: "{}".to_owned(),
                ..Default::default()
            }],
            ..Default::default()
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
            description: String::new(),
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
            "search_wiki",
            "read_wiki_entry",
            "upsert_wiki_entry",
            "delete_wiki_entry",
            "query_repo_index",
            "refresh_repo_index",
            "git_status",
            "sync_repo",
            "checkout_ref",
            "draft_task",
            "create_task",
            "list_artifacts",
            "read_artifact",
            "read_artifact_asset",
            "publish_artifact",
        ]
    );

    // Register a synthetic `task_main` attempt lease to verify strict tool filtering.
    let task_main_lease = harness
        .mcp
        .register_attempt(McpAttemptContext {
            provider: "scripted".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: None,
            pull_request_id: None,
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
    assert_eq!(
        tm_tools,
        vec![
            "search_wiki",
            "read_wiki_entry",
            "upsert_wiki_entry",
            "delete_wiki_entry",
            "query_repo_index",
            "acquire_repo_write_lock",
            "delegate_child",
            "start_review",
            "list_child_threads",
            "read_child_result",
            "list_artifacts",
            "read_artifact",
            "read_artifact_asset",
            "publish_artifact",
        ]
    );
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
        (
            904,
            "publish_artifact",
            json!({ "title": "Cross-tool reuse must fail", "mime_type": "text/markdown", "content": "# Conflict", "tool_call_id": "tc-sync-1" }),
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
                    "description": "Wire OAuth flow",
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
                    "description": "Wire OAuth flow",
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
    // `head_moved = true` AND `has_uncommitted_changes = true`, carry `description`, and
    // replay identically!
    let req_t1 = CreateTaskRequest {
        command_id: "cmd-drift-create-t1".to_owned(),
        workspace_id: ws_id.clone(),
        title: "Task from Turn 1".to_owned(),
        source_chat_id: chat_id.clone(),
        source_attempt_id: att1_id.clone(),
        base_pins: Vec::new(),
        artifact_ids: Vec::new(),
        description: "Carry feature-a context into main thread".to_owned(),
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

    assert_eq!(
        task1.description,
        "Carry feature-a context into main thread"
    );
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
    assert!(main_snap.items.is_empty());
    assert!(main_snap.work_requests.is_empty());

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
            description: String::new(),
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
            description: String::new(),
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
                    description: String::new(),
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

    let year = checkout_discovery_repo_ref(&clone, "2026", None).unwrap();
    assert!(!year.detached, "local branch `2026` must not detach HEAD");
    assert_eq!(year.head_oid, year_oid);
    assert_eq!(symbolic_head(), "refs/heads/2026");

    let full = checkout_discovery_repo_ref(&clone, "refs/heads/main", None).unwrap();
    assert!(!full.detached);
    assert_eq!(symbolic_head(), "refs/heads/main");

    let local_topic = checkout_discovery_repo_ref(&clone, "origin/topic", None).unwrap();
    assert!(
        !local_topic.detached,
        "local branch `origin/topic` must not detach HEAD"
    );
    assert_eq!(local_topic.head_oid, local_topic_oid);
    assert_eq!(symbolic_head(), "refs/heads/origin/topic");

    // A remote-only branch requested by bare name creates a tracking branch.
    let remote_only = checkout_discovery_repo_ref(&clone, "remote-only", None).unwrap();
    assert!(!remote_only.detached);
    assert_eq!(symbolic_head(), "refs/heads/remote-only");
    assert_eq!(
        git_in(&clone, &["rev-parse", "--abbrev-ref", "remote-only@{u}"]),
        "origin/remote-only"
    );

    // An explicit `origin/<branch>` with no same-named local branch inspects it detached.
    let remote_explicit = checkout_discovery_repo_ref(&clone, "origin/remote-only", None).unwrap();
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
                provider: "scripted".to_owned(),
                workspace_id: ws_id.clone(),
                profile_id: None,
                pull_request_id: None,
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
            use_managed_github_config: false,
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
                default_model: String::new(),
                default_effort: "low".to_owned(),
                config_json: r#"{"approval_policy":"never"}"#.to_owned(),
                ..Default::default()
            }],
            ..Default::default()
        })
        .unwrap();
    let codex_pi = profile.provider_instances[0].provider_instance_id.clone();
    let managed = harness
        .data_root
        .join("profiles")
        .join(&profile.directory_name)
        .join(&codex_pi)
        .join("codex/.codex");
    fs::copy(codex_home.join("auth.json"), managed.join("auth.json")).unwrap();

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

#[test]
fn m2_6_read_save_file_locks_optimistic_hash_idempotency_and_symlink_guards() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let profile_id = harness.create_profile("Work");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-m26-ws".to_owned(),
            profile_id,
            name: "M2.6 Files".to_owned(),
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

    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-m26-task".to_owned(),
            workspace_id: ws_id.clone(),
            title: "M2.6 File Task".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .unwrap();
    let task_id = task.summary.unwrap().task_id;
    let task_api_ref = WorkspaceFileRef {
        workspace_id: ws_id.clone(),
        scope: FileScope::TaskRepo as i32,
        task_id: task_id.clone(),
        workspace_repo_id: api_id.clone(),
        rel_path: "README.md".to_owned(),
    };

    // 1. Read unlocked task file -> writable (`read_only = false`) + accurate sha256.
    let read1 = harness
        .content
        .read_file(&ReadFileRequest {
            file_ref: Some(task_api_ref.clone()),
        })
        .unwrap();
    assert_eq!(read1.content, b"# api\n");
    assert_eq!(read1.content_sha256, sha256_hex(b"# api\n"));
    assert!(!read1.read_only);
    assert!(read1.locked_by_attempt_id.is_empty());
    assert!(read1.locked_by_conversation_id.is_empty());

    // 2. Save with matching expected_content_sha256 -> succeeds, emits `file_saved` event.
    let mut evt_rx = harness.events.subscribe_workspace(&ws_id);
    let save1 = harness
        .content
        .save_file(SaveFileRequest {
            command_id: "cmd-m26-save-1".to_owned(),
            file_ref: Some(task_api_ref.clone()),
            content: b"# api\nedited-v1\n".to_vec(),
            expected_content_sha256: read1.content_sha256.clone(),
        })
        .unwrap();
    assert!(!save1.deduplicated);
    assert_eq!(save1.content_sha256, sha256_hex(b"# api\nedited-v1\n"));
    let evt = evt_rx.try_recv().expect("expected file_saved event");
    assert_eq!(evt.kind, "file_saved");

    // 3. Replaying the exact same command_id + payload deduplicates cleanly despite new disk hash.
    let save1_replay = harness
        .content
        .save_file(SaveFileRequest {
            command_id: "cmd-m26-save-1".to_owned(),
            file_ref: Some(task_api_ref.clone()),
            content: b"# api\nedited-v1\n".to_vec(),
            expected_content_sha256: read1.content_sha256.clone(),
        })
        .unwrap();
    assert!(save1_replay.deduplicated);
    assert_eq!(save1_replay.content_sha256, save1.content_sha256);

    // 4. Reusing command_id with different content -> CommandConflict.
    let conflict = harness
        .content
        .save_file(SaveFileRequest {
            command_id: "cmd-m26-save-1".to_owned(),
            file_ref: Some(task_api_ref.clone()),
            content: b"# api\nother\n".to_vec(),
            expected_content_sha256: save1.content_sha256.clone(),
        })
        .unwrap_err();
    assert!(matches!(conflict, HostError::CommandConflict(_)));

    // 5. Stale expected_content_sha256 -> FailedPrecondition, leaving disk untouched.
    let stale_err = harness
        .content
        .save_file(SaveFileRequest {
            command_id: "cmd-m26-save-stale".to_owned(),
            file_ref: Some(task_api_ref.clone()),
            content: b"# api\nstale-write\n".to_vec(),
            expected_content_sha256: read1.content_sha256.clone(),
        })
        .unwrap_err();
    assert!(
        matches!(stale_err, HostError::FailedPrecondition(ref m) if m.contains("content_sha256_conflict")),
        "unexpected error: {stale_err:?}"
    );
    let after_stale = harness
        .content
        .read_file(&ReadFileRequest {
            file_ref: Some(task_api_ref.clone()),
        })
        .unwrap();
    assert_eq!(after_stale.content, b"# api\nedited-v1\n");

    // 6. Creating a new nested file succeeds when expected_content_sha256 is empty,
    //    and fails with FailedPrecondition when expected_content_sha256 is non-empty.
    let new_file_ref = WorkspaceFileRef {
        workspace_id: ws_id.clone(),
        scope: FileScope::TaskRepo as i32,
        task_id: task_id.clone(),
        workspace_repo_id: api_id.clone(),
        rel_path: "src/nested/new.rs".to_owned(),
    };
    let missing_expected_err = harness
        .content
        .save_file(SaveFileRequest {
            command_id: "cmd-m26-missing-exp".to_owned(),
            file_ref: Some(new_file_ref.clone()),
            content: b"pub fn hi() {}\n".to_vec(),
            expected_content_sha256: read1.content_sha256.clone(),
        })
        .unwrap_err();
    assert!(matches!(
        missing_expected_err,
        HostError::FailedPrecondition(_)
    ));

    let created = harness
        .content
        .save_file(SaveFileRequest {
            command_id: "cmd-m26-create-nested".to_owned(),
            file_ref: Some(new_file_ref.clone()),
            content: b"pub fn hi() {}\n".to_vec(),
            expected_content_sha256: String::new(),
        })
        .unwrap();
    assert_eq!(created.content_sha256, sha256_hex(b"pub fn hi() {}\n"));
    let read_created = harness
        .content
        .read_file(&ReadFileRequest {
            file_ref: Some(new_file_ref),
        })
        .unwrap();
    assert_eq!(read_created.content, b"pub fn hi() {}\n");

    // 7. Workspace-root files: AGENTS.md + repos/api/README.md (by repo_id and by rel_path).
    let agents_ref = WorkspaceFileRef {
        workspace_id: ws_id.clone(),
        scope: FileScope::WorkspaceRoot as i32,
        task_id: String::new(),
        workspace_repo_id: String::new(),
        rel_path: "AGENTS.md".to_owned(),
    };
    harness
        .content
        .save_file(SaveFileRequest {
            command_id: "cmd-m26-agents".to_owned(),
            file_ref: Some(agents_ref.clone()),
            content: b"# Workspace Rules\n".to_vec(),
            expected_content_sha256: String::new(),
        })
        .unwrap();
    let agents_read = harness
        .content
        .read_file(&ReadFileRequest {
            file_ref: Some(agents_ref),
        })
        .unwrap();
    assert_eq!(agents_read.content, b"# Workspace Rules\n");
    assert!(!agents_read.read_only);

    let ws_repo_read = harness
        .content
        .read_file(&ReadFileRequest {
            file_ref: Some(WorkspaceFileRef {
                workspace_id: ws_id.clone(),
                scope: FileScope::WorkspaceRoot as i32,
                task_id: String::new(),
                workspace_repo_id: api_id.clone(),
                rel_path: "README.md".to_owned(),
            }),
        })
        .unwrap();
    assert_eq!(ws_repo_read.content, b"# api\n");

    // 8. Security guards: reject internal workspace paths, `.git`, `..`, and symlinks.
    for bad_rel in [
        format!("tasks/{task_id}/repos/api/README.md"),
        "workspace.db".to_owned(),
        "workspace.db-wal".to_owned(),
        ".devcroft-workspace-creation".to_owned(),
        "../escape.txt".to_owned(),
    ] {
        let err = harness
            .content
            .read_file(&ReadFileRequest {
                file_ref: Some(WorkspaceFileRef {
                    workspace_id: ws_id.clone(),
                    scope: FileScope::WorkspaceRoot as i32,
                    task_id: String::new(),
                    workspace_repo_id: String::new(),
                    rel_path: bad_rel.clone(),
                }),
            })
            .unwrap_err();
        assert!(
            matches!(err, HostError::InvalidArgument(_)),
            "expected InvalidArgument for '{bad_rel}', got {err:?}"
        );
    }
    let git_err = harness
        .content
        .read_file(&ReadFileRequest {
            file_ref: Some(WorkspaceFileRef {
                workspace_id: ws_id.clone(),
                scope: FileScope::TaskRepo as i32,
                task_id: task_id.clone(),
                workspace_repo_id: api_id.clone(),
                rel_path: ".git/config".to_owned(),
            }),
        })
        .unwrap_err();
    assert!(matches!(git_err, HostError::InvalidArgument(_)));

    // Symlink escape inside task repo must be rejected on both ReadFile and SaveFile.
    let outside_secret = harness._temp.path().join("outside-secret.txt");
    fs::write(&outside_secret, b"TOP_SECRET").unwrap();
    let task_api_dir = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("tasks")
        .join(&task_id)
        .join("repos")
        .join("api");
    std::os::unix::fs::symlink(&outside_secret, task_api_dir.join("escape.txt")).unwrap();
    let sym_ref = WorkspaceFileRef {
        workspace_id: ws_id.clone(),
        scope: FileScope::TaskRepo as i32,
        task_id: task_id.clone(),
        workspace_repo_id: api_id.clone(),
        rel_path: "escape.txt".to_owned(),
    };
    assert!(matches!(
        harness
            .content
            .read_file(&ReadFileRequest {
                file_ref: Some(sym_ref.clone()),
            })
            .unwrap_err(),
        HostError::InvalidArgument(_)
    ));
    assert!(matches!(
        harness
            .content
            .save_file(SaveFileRequest {
                command_id: "cmd-m26-sym-write".to_owned(),
                file_ref: Some(sym_ref),
                content: b"OVERWRITTEN".to_vec(),
                expected_content_sha256: String::new(),
            })
            .unwrap_err(),
        HostError::InvalidArgument(_)
    ));
    assert_eq!(fs::read(&outside_secret).unwrap(), b"TOP_SECRET");

    // 9. Entering cleanup_phase = 'confirming' makes task files read-only and blocks SaveFile.
    let preview = harness
        .workspaces
        .archive_task(CleanupTaskRequest {
            command_id: "cmd-m26-arch-preview".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            confirm: false,
            delete_artifacts: false,
        })
        .unwrap();
    assert_eq!(preview.cleanup_phase, "confirming");
    let confirming_read = harness
        .content
        .read_file(&ReadFileRequest {
            file_ref: Some(task_api_ref.clone()),
        })
        .unwrap();
    assert!(confirming_read.read_only);
    let confirming_save = harness
        .content
        .save_file(SaveFileRequest {
            command_id: "cmd-m26-save-confirming".to_owned(),
            file_ref: Some(task_api_ref),
            content: b"blocked".to_vec(),
            expected_content_sha256: confirming_read.content_sha256,
        })
        .unwrap_err();
    assert!(matches!(confirming_save, HostError::FailedPrecondition(_)));
}

#[tokio::test]
async fn m2_6_save_file_vs_admission_checkout_io_lock_serialization() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let (profile_id, pi_id) = harness.create_scripted_profile("Work Scripted");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-m26-race-ws".to_owned(),
            profile_id,
            name: "M2.6 Lock Race".to_owned(),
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

    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-m26-race-task".to_owned(),
            workspace_id: ws_id.clone(),
            title: "M2.6 Race Task".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .unwrap();
    let task_id = task.summary.unwrap().task_id;
    let main_conv_id = task.main_conversation_id;

    let api_readme_ref = WorkspaceFileRef {
        workspace_id: ws_id.clone(),
        scope: FileScope::TaskRepo as i32,
        task_id: task_id.clone(),
        workspace_repo_id: api_id.clone(),
        rel_path: "README.md".to_owned(),
    };
    let initial = harness
        .content
        .read_file(&ReadFileRequest {
            file_ref: Some(api_readme_ref.clone()),
        })
        .unwrap();

    // Direction A: Pause `SaveFile` inside `checkout_io_lock` BEFORE writing to disk,
    // then trigger agent admission concurrently. Admission MUST wait on `checkout_io_lock`
    // and capture `SaveFile`'s exact bytes in its pre-dispatch `before` checkpoint!
    let (entered_tx, entered_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let entered_tx = Arc::new(std::sync::Mutex::new(Some(entered_tx)));
    let release_rx = Arc::new(std::sync::Mutex::new(release_rx));
    harness
        .content
        .set_test_hooks(Some(Arc::new(ContentTestHooks {
            before_save_write: Some(Arc::new(move |_task, _repo, _rel| {
                if let Some(tx) = entered_tx.lock().unwrap().take() {
                    let _ = tx.send(());
                }
                let _ = release_rx.lock().unwrap().recv();
            })),
            ..Default::default()
        })));

    let content_for_save = Arc::clone(&harness.content);
    let save_ref_clone = api_readme_ref.clone();
    let initial_sha = initial.content_sha256.clone();
    let save_handle = thread::spawn(move || {
        content_for_save.save_file(SaveFileRequest {
            command_id: "cmd-m26-race-save".to_owned(),
            file_ref: Some(save_ref_clone),
            content: b"editor-saved-before-agent\n".to_vec(),
            expected_content_sha256: initial_sha,
        })
    });

    entered_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("SaveFile should enter checkout_io_lock");

    // While SaveFile holds `checkout_io_lock`, enqueue a scripted turn that pauses on a
    // permission request and then edits `README.md`.
    let spec = ScriptSpec {
        chunks: vec![ScriptChunk {
            text: "Working on api".to_owned(),
            delay_ms: 5,
        }],
        requests: vec![ScriptRequest {
            native_request_id: "perm-m26-1".to_owned(),
            kind: "permission".to_owned(),
            title: "Allow write".to_owned(),
            detail: "Edit api/README.md".to_owned(),
            options: vec!["allow".to_owned()],
            duplicate_once: false,
            delay_ms: 5,
        }],
        write_files: vec![ScriptFileWrite {
            rel_path: "api/README.md".to_owned(),
            content: "agent-after-editor\n".to_owned(),
        }],
        post_request_chunks: vec![ScriptChunk {
            text: "Updated api/README.md".to_owned(),
            delay_ms: 5,
        }],
        ..Default::default()
    };

    let threads_for_enq = Arc::clone(&harness.threads);
    let ws_id_enq = ws_id.clone();
    let conv_id_enq = main_conv_id.clone();
    let pi_id_enq = pi_id.clone();
    let enq_task = tokio::spawn(async move {
        threads_for_enq
            .enqueue_work(EnqueueWorkRequest {
                command_id: "cmd-m26-race-enq".to_owned(),
                workspace_id: ws_id_enq,
                profile_id: String::new(),
                conversation_id: conv_id_enq,
                provider_instance_id: pi_id_enq,
                model: "scripted-1".to_owned(),
                effort: String::new(),
                options_json: serde_json::to_string(&spec).unwrap(),
                prompt: "Edit api README".to_owned(),
                target_repos: vec!["api".to_owned()],
                anchors_json: "[]".to_owned(),
                expected_revision: 0,
            })
            .await
    });

    // Give admission a moment to block on `checkout_io_lock`, confirm `api` is NOT locked yet!
    tokio::time::sleep(Duration::from_millis(80)).await;
    {
        let ws_db = harness.registry.open(&ws_id).unwrap();
        let lock_holder: Option<String> = ws_db
            .with_conn(|conn| {
                conn.query_row(
                    "SELECT write_lock_attempt_id FROM task_repos
                     WHERE task_id = ?1 AND workspace_repo_id = ?2",
                    rusqlite::params![task_id, api_id],
                    |r| r.get(0),
                )
                .map_err(HostError::from)
            })
            .unwrap();
        assert!(
            lock_holder.is_none(),
            "admission must not acquire write_lock_attempt_id while SaveFile holds checkout_io_lock"
        );
    }

    // Release SaveFile -> completes its write and drops checkout_io_lock -> admission proceeds!
    release_tx.send(()).unwrap();
    let save_res = save_handle.join().unwrap().unwrap();
    harness.content.set_test_hooks(None);
    assert_eq!(
        save_res.content_sha256,
        sha256_hex(b"editor-saved-before-agent\n")
    );

    let enq_resp = enq_task.await.unwrap().unwrap();
    let att_id = enq_resp.attempt.unwrap().attempt_id;

    // Wait for the agent to pause at the permission gate while holding `api`'s write lock.
    let deadline = Instant::now() + Duration::from_secs(5);
    let rr_id = loop {
        let snap = harness
            .threads
            .get_conversation(&GetConversationRequest {
                workspace_id: ws_id.clone(),
                profile_id: String::new(),
                conversation_id: main_conv_id.clone(),
                before_item_seq: 0,
                limit: 50,
            })
            .unwrap();
        if let Some(rr) = snap
            .pending_requests
            .iter()
            .find(|r| r.attempt_id == att_id)
        {
            break rr.runtime_request_id.clone();
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for permission"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };

    // Direction B: While agent holds `api`'s write lock:
    // - ReadFile on `api` succeeds with `read_only = true` + lock owner metadata.
    // - SaveFile on `api` rejects with `FailedPrecondition` (`repo_locked_by_agent`).
    // - SaveFile on workspace-root `AGENTS.md` still succeeds!
    let locked_read = harness
        .content
        .read_file(&ReadFileRequest {
            file_ref: Some(api_readme_ref.clone()),
        })
        .unwrap();
    assert!(locked_read.read_only);
    assert_eq!(locked_read.locked_by_attempt_id, att_id);
    assert_eq!(locked_read.locked_by_conversation_id, main_conv_id);
    assert_eq!(locked_read.content, b"editor-saved-before-agent\n");

    let locked_save = harness
        .content
        .save_file(SaveFileRequest {
            command_id: "cmd-m26-locked-save".to_owned(),
            file_ref: Some(api_readme_ref.clone()),
            content: b"blocked-during-agent\n".to_vec(),
            expected_content_sha256: locked_read.content_sha256.clone(),
        })
        .unwrap_err();
    assert!(
        matches!(locked_save, HostError::FailedPrecondition(ref m) if m.contains("repo_locked_by_agent")),
        "expected repo_locked_by_agent, got {locked_save:?}"
    );

    harness
        .content
        .save_file(SaveFileRequest {
            command_id: "cmd-m26-ws-agents-while-locked".to_owned(),
            file_ref: Some(WorkspaceFileRef {
                workspace_id: ws_id.clone(),
                scope: FileScope::WorkspaceRoot as i32,
                task_id: String::new(),
                workspace_repo_id: String::new(),
                rel_path: "AGENTS.md".to_owned(),
            }),
            content: b"# Still writable\n".to_vec(),
            expected_content_sha256: String::new(),
        })
        .unwrap();

    // Approve permission -> agent writes `agent-after-editor\n` and settles!
    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-m26-answer".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: rr_id,
            decision: "allow".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let snap = harness
            .threads
            .get_conversation(&GetConversationRequest {
                workspace_id: ws_id.clone(),
                profile_id: String::new(),
                conversation_id: main_conv_id.clone(),
                before_item_seq: 0,
                limit: 50,
            })
            .unwrap();
        if snap
            .attempts
            .iter()
            .any(|a| a.attempt_id == att_id && a.status == AttemptStatus::Completed as i32)
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for completion"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Post-release: ReadFile shows unlocked + agent's content; stale hash rejects (protecting
    // unsaved drafts), while fresh hash succeeds!
    let post_read = harness
        .content
        .read_file(&ReadFileRequest {
            file_ref: Some(api_readme_ref.clone()),
        })
        .unwrap();
    assert!(!post_read.read_only);
    assert!(post_read.locked_by_attempt_id.is_empty());
    assert!(post_read.locked_by_conversation_id.is_empty());
    assert_eq!(post_read.content, b"agent-after-editor\n");

    let stale_after_agent = harness
        .content
        .save_file(SaveFileRequest {
            command_id: "cmd-m26-stale-draft".to_owned(),
            file_ref: Some(api_readme_ref.clone()),
            content: b"unsaved-draft\n".to_vec(),
            expected_content_sha256: save_res.content_sha256,
        })
        .unwrap_err();
    assert!(matches!(
        stale_after_agent,
        HostError::FailedPrecondition(ref m) if m.contains("content_sha256_conflict")
    ));

    // Verify the attempt's checkpoint diff goes strictly from `editor-saved-before-agent`
    // to `agent-after-editor` — proving `checkout_io_lock` serialized SaveFile before `before` capture!
    let cp_diff = harness
        .workspaces
        .get_task_diff(&GetTaskDiffRequest {
            workspace_id: ws_id,
            task_id,
            mode: TaskDiffMode::AttemptCheckpoint as i32,
            attempt_id: att_id,
            workspace_repo_id: String::new(),
        })
        .unwrap();
    assert_eq!(cp_diff.repos.len(), 1);
    assert_eq!(cp_diff.repos[0].repo_name, "api");
    assert!(
        cp_diff.repos[0]
            .unified_patch
            .contains("-editor-saved-before-agent")
    );
    assert!(
        cp_diff.repos[0]
            .unified_patch
            .contains("+agent-after-editor")
    );
    assert_eq!(cp_diff.repos[0].lines_added, 1);
    assert_eq!(cp_diff.repos[0].lines_deleted, 1);
    assert!(cp_diff.repos[0].dirty);
}

#[tokio::test]
async fn m2_6_grouped_diffs_against_base_uncommitted_and_attempt_checkpoint() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let (profile_id, pi_id) = harness.create_scripted_profile("Work Scripted");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-m26-diff-ws".to_owned(),
            profile_id,
            name: "M2.6 Diffs".to_owned(),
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

    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-m26-diff-t1".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Task 1".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .unwrap();
    let task_id = task.summary.unwrap().task_id;
    let main_conv_id = task.main_conversation_id;

    let task2 = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-m26-diff-t2".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Task 2".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .unwrap();
    let task2_id = task2.summary.unwrap().task_id;

    // 1. Clean task: all diff modes return empty, GetTask reports unmodified repos.
    let clean_base = harness
        .workspaces
        .get_task_diff(&GetTaskDiffRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            mode: TaskDiffMode::Unspecified as i32,
            attempt_id: String::new(),
            workspace_repo_id: String::new(),
        })
        .unwrap();
    assert_eq!(clean_base.mode, TaskDiffMode::AgainstBase as i32);
    assert!(clean_base.repos.is_empty());

    // 2. Make a committed change in `api`, uncommitted SaveFile + untracked file in `client`,
    //    leave `shared` untouched.
    let api_dir = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("tasks")
        .join(&task_id)
        .join("repos")
        .join("api");
    fs::write(api_dir.join("README.md"), "# api\nline1\nline2\n").unwrap();
    git(&api_dir, &["add", "README.md"]);
    git(
        &api_dir,
        &[
            "-c",
            "user.name=Dev",
            "-c",
            "user.email=dev@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "Manual api commit",
        ],
    );

    harness
        .content
        .save_file(SaveFileRequest {
            command_id: "cmd-m26-diff-client-1".to_owned(),
            file_ref: Some(WorkspaceFileRef {
                workspace_id: ws_id.clone(),
                scope: FileScope::TaskRepo as i32,
                task_id: task_id.clone(),
                workspace_repo_id: client_id.clone(),
                rel_path: "README.md".to_owned(),
            }),
            content: b"# client updated\n".to_vec(),
            expected_content_sha256: String::new(),
        })
        .unwrap();
    harness
        .content
        .save_file(SaveFileRequest {
            command_id: "cmd-m26-diff-client-2".to_owned(),
            file_ref: Some(WorkspaceFileRef {
                workspace_id: ws_id.clone(),
                scope: FileScope::TaskRepo as i32,
                task_id: task_id.clone(),
                workspace_repo_id: client_id.clone(),
                rel_path: "untracked.txt".to_owned(),
            }),
            content: b"hello\nworld\n".to_vec(),
            expected_content_sha256: String::new(),
        })
        .unwrap();

    // AGAINST_BASE auto-discovers `api` (committed, clean) and `client` (uncommitted, dirty),
    // excluding untouched `shared`.
    let against_base = harness
        .workspaces
        .get_task_diff(&GetTaskDiffRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            mode: TaskDiffMode::AgainstBase as i32,
            attempt_id: String::new(),
            workspace_repo_id: String::new(),
        })
        .unwrap();
    let names: Vec<&str> = against_base
        .repos
        .iter()
        .map(|r| r.repo_name.as_str())
        .collect();
    assert_eq!(names, vec!["api", "client"]);
    let api_diff = &against_base.repos[0];
    assert!(!api_diff.dirty);
    assert_ne!(api_diff.base_oid, api_diff.head_oid);
    assert_eq!(api_diff.lines_added, 2);
    assert_eq!(api_diff.lines_deleted, 0);
    assert!(api_diff.unified_patch.contains("+line1"));

    let client_diff = &against_base.repos[1];
    assert!(client_diff.dirty);
    assert_eq!(client_diff.base_oid, client_diff.head_oid);
    assert_eq!(client_diff.lines_added, 3);
    assert_eq!(client_diff.lines_deleted, 1);
    assert!(client_diff.unified_patch.contains("untracked.txt"));

    // GetTask live repo stats match auto-discovered diff state!
    let refreshed_task = harness
        .workspaces
        .get_task(&GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
        })
        .unwrap();
    let tr_api = refreshed_task
        .repos
        .iter()
        .find(|r| r.repo_name == "api")
        .unwrap();
    let tr_client = refreshed_task
        .repos
        .iter()
        .find(|r| r.repo_name == "client")
        .unwrap();
    let tr_shared = refreshed_task
        .repos
        .iter()
        .find(|r| r.repo_name == "shared")
        .unwrap();
    assert!(tr_api.modified && tr_api.lines_added == 2 && tr_api.lines_deleted == 0);
    assert!(tr_client.modified && tr_client.lines_added == 3 && tr_client.lines_deleted == 1);
    assert!(!tr_shared.modified && tr_shared.lines_added == 0 && tr_shared.lines_deleted == 0);

    // UNCOMMITTED returns ONLY `client` (not committed `api`, not untouched `shared`).
    let uncommitted = harness
        .workspaces
        .get_task_diff(&GetTaskDiffRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            mode: TaskDiffMode::Uncommitted as i32,
            attempt_id: String::new(),
            workspace_repo_id: String::new(),
        })
        .unwrap();
    assert_eq!(uncommitted.repos.len(), 1);
    assert_eq!(uncommitted.repos[0].repo_name, "client");
    assert!(uncommitted.repos[0].dirty);

    // Single-repo filtering works for modified and unmodified repos.
    let api_only = harness
        .workspaces
        .get_task_diff(&GetTaskDiffRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            mode: TaskDiffMode::AgainstBase as i32,
            attempt_id: String::new(),
            workspace_repo_id: api_id.clone(),
        })
        .unwrap();
    assert_eq!(api_only.repos.len(), 1);
    assert_eq!(api_only.repos[0].workspace_repo_id, api_id);

    let shared_only = harness
        .workspaces
        .get_task_diff(&GetTaskDiffRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            mode: TaskDiffMode::AgainstBase as i32,
            attempt_id: String::new(),
            workspace_repo_id: shared_id,
        })
        .unwrap();
    assert!(shared_only.repos.is_empty());

    // 3. Run a scripted attempt editing `api/service.rs`, then make an unrelated manual edit
    //    `api/later.txt` afterward. ATTEMPT_CHECKPOINT must isolate ONLY the attempt's edit!
    let spec = ScriptSpec {
        write_files: vec![ScriptFileWrite {
            rel_path: "api/service.rs".to_owned(),
            content: "pub fn serve() -> u32 { 42 }\n".to_owned(),
        }],
        chunks: vec![ScriptChunk {
            text: "Added api/service.rs".to_owned(),
            delay_ms: 5,
        }],
        ..Default::default()
    };
    let enq = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m26-diff-enq".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv_id.clone(),
            provider_instance_id: pi_id,
            model: "scripted-1".to_owned(),
            effort: String::new(),
            options_json: serde_json::to_string(&spec).unwrap(),
            prompt: "Add service.rs".to_owned(),
            target_repos: vec!["api".to_owned()],
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let att_id = enq.attempt.unwrap().attempt_id;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let snap = harness
            .threads
            .get_conversation(&GetConversationRequest {
                workspace_id: ws_id.clone(),
                profile_id: String::new(),
                conversation_id: main_conv_id.clone(),
                before_item_seq: 0,
                limit: 50,
            })
            .unwrap();
        if snap
            .attempts
            .iter()
            .any(|a| a.attempt_id == att_id && a.status == AttemptStatus::Completed as i32)
        {
            break;
        }
        assert!(Instant::now() < deadline, "attempt timed out");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    harness
        .content
        .save_file(SaveFileRequest {
            command_id: "cmd-m26-diff-later".to_owned(),
            file_ref: Some(WorkspaceFileRef {
                workspace_id: ws_id.clone(),
                scope: FileScope::TaskRepo as i32,
                task_id: task_id.clone(),
                workspace_repo_id: api_id,
                rel_path: "later.txt".to_owned(),
            }),
            content: b"after-attempt\n".to_vec(),
            expected_content_sha256: String::new(),
        })
        .unwrap();

    let cp_diff = harness
        .workspaces
        .get_task_diff(&GetTaskDiffRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            mode: TaskDiffMode::AttemptCheckpoint as i32,
            attempt_id: att_id.clone(),
            workspace_repo_id: String::new(),
        })
        .unwrap();
    assert_eq!(cp_diff.repos.len(), 1);
    assert_eq!(cp_diff.repos[0].repo_name, "api");
    assert!(cp_diff.repos[0].unified_patch.contains("service.rs"));
    assert!(!cp_diff.repos[0].unified_patch.contains("later.txt"));
    assert_eq!(cp_diff.repos[0].lines_added, 1);
    assert_eq!(cp_diff.repos[0].lines_deleted, 0);

    // Validation errors on ATTEMPT_CHECKPOINT: missing attempt_id, unknown, wrong task.
    assert!(matches!(
        harness
            .workspaces
            .get_task_diff(&GetTaskDiffRequest {
                workspace_id: ws_id.clone(),
                task_id: task_id.clone(),
                mode: TaskDiffMode::AttemptCheckpoint as i32,
                attempt_id: String::new(),
                workspace_repo_id: String::new(),
            })
            .unwrap_err(),
        HostError::InvalidArgument(_)
    ));
    assert!(matches!(
        harness
            .workspaces
            .get_task_diff(&GetTaskDiffRequest {
                workspace_id: ws_id.clone(),
                task_id: task_id.clone(),
                mode: TaskDiffMode::AttemptCheckpoint as i32,
                attempt_id: "att-nonexistent".to_owned(),
                workspace_repo_id: String::new(),
            })
            .unwrap_err(),
        HostError::NotFound(_)
    ));
    assert!(matches!(
        harness
            .workspaces
            .get_task_diff(&GetTaskDiffRequest {
                workspace_id: ws_id.clone(),
                task_id: task2_id,
                mode: TaskDiffMode::AttemptCheckpoint as i32,
                attempt_id: att_id,
                workspace_repo_id: String::new(),
            })
            .unwrap_err(),
        HostError::InvalidArgument(_)
    ));

    // Archiving removes checkouts -> GetTaskDiff rejects with FailedPrecondition.
    harness
        .workspaces
        .archive_task(CleanupTaskRequest {
            command_id: "cmd-m26-diff-arch-1".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            confirm: false,
            delete_artifacts: false,
        })
        .unwrap();
    harness
        .workspaces
        .archive_task(CleanupTaskRequest {
            command_id: "cmd-m26-diff-arch-2".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            confirm: true,
            delete_artifacts: false,
        })
        .unwrap();
    assert!(matches!(
        harness
            .workspaces
            .get_task_diff(&GetTaskDiffRequest {
                workspace_id: ws_id,
                task_id,
                mode: TaskDiffMode::AgainstBase as i32,
                attempt_id: String::new(),
                workspace_repo_id: String::new(),
            })
            .unwrap_err(),
        HostError::FailedPrecondition(_)
    ));
}

#[tokio::test]
async fn m2_6_review_case_insensitive_symlinks_repo_removal_dirty_checkpoint_and_git_edge_cases() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let (profile_id, pi_id) = harness.create_scripted_profile("Review Scripted");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-m26-rev-ws".to_owned(),
            profile_id,
            name: "M2.6 Review".to_owned(),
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

    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-m26-rev-task".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Review Task".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .unwrap();
    let task_id = task.summary.unwrap().task_id;
    let main_conv_id = task.main_conversation_id;

    // 1. [P0] Case-insensitive bypasses on macOS APFS MUST be rejected.
    for bad_ws_rel in [
        format!("TASKS/{task_id}/repos/api/README.md"),
        "WORKSPACE.DB".to_owned(),
        "Workspace.db-wal".to_owned(),
        "REPOS/api/README.md".to_owned(),
        "repos/API/README.md".to_owned(),
        "ARTIFACTS/a.md".to_owned(),
        "PR-CHECKOUTS/api/1/README.md".to_owned(),
    ] {
        let err = harness
            .content
            .read_file(&ReadFileRequest {
                file_ref: Some(WorkspaceFileRef {
                    workspace_id: ws_id.clone(),
                    scope: FileScope::WorkspaceRoot as i32,
                    task_id: String::new(),
                    workspace_repo_id: String::new(),
                    rel_path: bad_ws_rel.clone(),
                }),
            })
            .unwrap_err();
        assert!(
            matches!(err, HostError::InvalidArgument(_)),
            "expected InvalidArgument for '{bad_ws_rel}', got {err:?}"
        );
    }
    let bad_git_case = harness
        .content
        .read_file(&ReadFileRequest {
            file_ref: Some(WorkspaceFileRef {
                workspace_id: ws_id.clone(),
                scope: FileScope::TaskRepo as i32,
                task_id: task_id.clone(),
                workspace_repo_id: api_id.clone(),
                rel_path: ".GIT/config".to_owned(),
            }),
        })
        .unwrap_err();
    assert!(matches!(bad_git_case, HostError::InvalidArgument(_)));

    // 2. Symlinked intermediate directory must be rejected on both ReadFile and SaveFile.
    let outside_dir = harness._temp.path().join("outside-dir");
    fs::create_dir_all(&outside_dir).unwrap();
    fs::write(outside_dir.join("secret.txt"), b"SECRET").unwrap();
    let ws_dir = harness.data_root.join("workspaces").join(&ws_id);
    let task_api_dir = ws_dir
        .join("tasks")
        .join(&task_id)
        .join("repos")
        .join("api");
    std::os::unix::fs::symlink(&outside_dir, task_api_dir.join("linked_dir")).unwrap();
    let linked_dir_ref = WorkspaceFileRef {
        workspace_id: ws_id.clone(),
        scope: FileScope::TaskRepo as i32,
        task_id: task_id.clone(),
        workspace_repo_id: api_id.clone(),
        rel_path: "linked_dir/secret.txt".to_owned(),
    };
    assert!(matches!(
        harness
            .content
            .read_file(&ReadFileRequest {
                file_ref: Some(linked_dir_ref.clone()),
            })
            .unwrap_err(),
        HostError::InvalidArgument(_)
    ));
    assert!(matches!(
        harness
            .content
            .save_file(SaveFileRequest {
                command_id: "cmd-m26-rev-symdir".to_owned(),
                file_ref: Some(linked_dir_ref),
                content: b"NOPE".to_vec(),
                expected_content_sha256: String::new(),
            })
            .unwrap_err(),
        HostError::InvalidArgument(_)
    ));
    fs::remove_file(task_api_dir.join("linked_dir")).unwrap();

    // 3. [P1 #5] Concurrent SaveFile to AGENTS.md with same expected_content_sha256:
    //    workspace-root lock ensures strictly one wins and the other gets content_sha256_conflict.
    let agents_ref = WorkspaceFileRef {
        workspace_id: ws_id.clone(),
        scope: FileScope::WorkspaceRoot as i32,
        task_id: String::new(),
        workspace_repo_id: String::new(),
        rel_path: "AGENTS.md".to_owned(),
    };
    let initial_agents = harness
        .content
        .save_file(SaveFileRequest {
            command_id: "cmd-m26-rev-agents-init".to_owned(),
            file_ref: Some(agents_ref.clone()),
            content: b"v0\n".to_vec(),
            expected_content_sha256: String::new(),
        })
        .unwrap();
    let c1 = Arc::clone(&harness.content);
    let c2 = Arc::clone(&harness.content);
    let r1 = agents_ref.clone();
    let r2 = agents_ref;
    let sha_a = initial_agents.content_sha256.clone();
    let sha_b = initial_agents.content_sha256;
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let b1 = Arc::clone(&barrier);
    let b2 = Arc::clone(&barrier);
    let h1 = thread::spawn(move || {
        b1.wait();
        c1.save_file(SaveFileRequest {
            command_id: "cmd-m26-rev-agents-c1".to_owned(),
            file_ref: Some(r1),
            content: b"v1-a\n".to_vec(),
            expected_content_sha256: sha_a,
        })
    });
    let h2 = thread::spawn(move || {
        b2.wait();
        c2.save_file(SaveFileRequest {
            command_id: "cmd-m26-rev-agents-c2".to_owned(),
            file_ref: Some(r2),
            content: b"v1-b\n".to_vec(),
            expected_content_sha256: sha_b,
        })
    });
    let res1 = h1.join().unwrap();
    let res2 = h2.join().unwrap();
    assert_eq!(
        usize::from(res1.is_ok()) + usize::from(res2.is_ok()),
        1,
        "exactly one concurrent SaveFile to AGENTS.md with matching expected sha must win: res1={res1:?}, res2={res2:?}"
    );
    let err_res = res1.err().or_else(|| res2.err()).unwrap();
    assert!(matches!(
        err_res,
        HostError::FailedPrecondition(ref m) if m.contains("content_sha256_conflict")
    ));

    // 4. [P1 #2 + P2 #9] Workspace-repo SaveFile idempotency survives RemoveWorkspaceRepo,
    //    and a new SaveFile to a removed repo path NEVER recreates `<ws>/repos/<repo>`!
    let ws_client_file = WorkspaceFileRef {
        workspace_id: ws_id.clone(),
        scope: FileScope::WorkspaceRoot as i32,
        task_id: String::new(),
        workspace_repo_id: String::new(),
        rel_path: "repos/client/note.txt".to_owned(),
    };
    let saved_ws_client = harness
        .content
        .save_file(SaveFileRequest {
            command_id: "cmd-m26-rev-ws-client".to_owned(),
            file_ref: Some(ws_client_file.clone()),
            content: b"before-remove\n".to_vec(),
            expected_content_sha256: String::new(),
        })
        .unwrap();
    harness
        .workspaces
        .remove_repo(RemoveWorkspaceRepoRequest {
            command_id: "cmd-m26-rev-rm-client".to_owned(),
            workspace_id: ws_id.clone(),
            workspace_repo_id: client_id,
        })
        .unwrap();
    assert!(!ws_dir.join("repos").join("client").exists());

    // Idempotent replay of already-committed SaveFile STILL returns deduplicated = true!
    let replayed = harness
        .content
        .save_file(SaveFileRequest {
            command_id: "cmd-m26-rev-ws-client".to_owned(),
            file_ref: Some(ws_client_file.clone()),
            content: b"before-remove\n".to_vec(),
            expected_content_sha256: String::new(),
        })
        .unwrap();
    assert!(replayed.deduplicated);
    assert_eq!(replayed.content_sha256, saved_ws_client.content_sha256);

    // Fresh SaveFile targeting the removed repo fails NotFound and does NOT recreate the dir.
    let fresh_removed = harness
        .content
        .save_file(SaveFileRequest {
            command_id: "cmd-m26-rev-ws-client-2".to_owned(),
            file_ref: Some(ws_client_file),
            content: b"should-not-recreate\n".to_vec(),
            expected_content_sha256: String::new(),
        })
        .unwrap_err();
    assert!(matches!(fresh_removed, HostError::NotFound(_)));
    assert!(
        !ws_dir.join("repos").join("client").exists(),
        "SaveFile must never recreate a removed workspace repository directory"
    );

    // 5. [P1 #3 + P1 #4] TerminalManager symlink `repo_name`, mismatched `cwd`/`repo_name`,
    //    and `WorkspaceRoot` cwd targeting `tasks/` or `<ws>` root must all be rejected!
    std::os::unix::fs::symlink(&outside_dir, ws_dir.join("repos").join("symrepo")).unwrap();
    assert!(matches!(
        harness
            .terminals
            .open(&OpenTerminalRequest {
                scope: TerminalScope::WorkspaceRoot as i32,
                workspace_id: ws_id.clone(),
                task_id: String::new(),
                repo_name: "symrepo".to_owned(),
                cwd: String::new(),
                cols: 80,
                rows: 24,
                command: vec!["/bin/sh".to_owned()],
                label: "sym".to_owned(),
            })
            .unwrap_err(),
        HostError::NotFound(_) | HostError::InvalidArgument(_)
    ));
    std::os::unix::fs::symlink(
        &outside_dir,
        ws_dir
            .join("tasks")
            .join(&task_id)
            .join("repos")
            .join("symtask"),
    )
    .unwrap();
    assert!(matches!(
        harness
            .terminals
            .open(&OpenTerminalRequest {
                scope: TerminalScope::TaskScoped as i32,
                workspace_id: ws_id.clone(),
                task_id: task_id.clone(),
                repo_name: "symtask".to_owned(),
                cwd: String::new(),
                cols: 80,
                rows: 24,
                command: vec!["/bin/sh".to_owned()],
                label: "symtask".to_owned(),
            })
            .unwrap_err(),
        HostError::InvalidArgument(_)
    ));
    fs::remove_file(ws_dir.join("repos").join("symrepo")).unwrap();
    fs::remove_file(
        ws_dir
            .join("tasks")
            .join(&task_id)
            .join("repos")
            .join("symtask"),
    )
    .unwrap();

    // Mismatched explicit `cwd` (`.../repos/api`) vs `repo_name` (`"shared"`):
    assert!(matches!(
        harness
            .terminals
            .open(&OpenTerminalRequest {
                scope: TerminalScope::WorkspaceRoot as i32,
                workspace_id: ws_id.clone(),
                task_id: String::new(),
                repo_name: "shared".to_owned(),
                cwd: ws_dir
                    .join("repos")
                    .join("api")
                    .to_string_lossy()
                    .into_owned(),
                cols: 80,
                rows: 24,
                command: vec!["/bin/sh".to_owned()],
                label: "mismatch".to_owned(),
            })
            .unwrap_err(),
        HostError::InvalidArgument(_)
    ));
    // WorkspaceRoot targeting `tasks/<task_id>/repos/api` or `<ws>` root:
    for bad_ws_cwd in [task_api_dir.clone(), ws_dir.clone()] {
        assert!(matches!(
            harness
                .terminals
                .open(&OpenTerminalRequest {
                    scope: TerminalScope::WorkspaceRoot as i32,
                    workspace_id: ws_id.clone(),
                    task_id: String::new(),
                    repo_name: String::new(),
                    cwd: bad_ws_cwd.to_string_lossy().into_owned(),
                    cols: 80,
                    rows: 24,
                    command: vec!["/bin/sh".to_owned()],
                    label: "bad-cwd".to_owned(),
                })
                .unwrap_err(),
            HostError::InvalidArgument(_)
        ));
    }

    // 6. [P1 #6 + P2 #8] Dirty-start active/unfinalized checkpoint (`after_oid IS NULL`) MUST NOT
    //    surface untouched repos, and root file named `HEAD` + binary + empty untracked + deleted
    //    files must all diff cleanly!
    fs::write(task_api_dir.join("HEAD"), b"file literally named HEAD\n").unwrap();
    fs::write(task_api_dir.join("empty.txt"), b"").unwrap();
    fs::write(task_api_dir.join("blob.bin"), [0u8, 159, 146, 150, 0]).unwrap();
    fs::remove_file(task_api_dir.join("README.md")).unwrap();

    // Against-base and uncommitted both succeed even with a root file named `HEAD`!
    let edge_diff = harness
        .workspaces
        .get_task_diff(&GetTaskDiffRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            mode: TaskDiffMode::Uncommitted as i32,
            attempt_id: String::new(),
            workspace_repo_id: api_id.clone(),
        })
        .unwrap();
    assert_eq!(edge_diff.repos.len(), 1);
    assert!(edge_diff.repos[0].unified_patch.contains("README.md"));
    assert!(edge_diff.repos[0].unified_patch.contains("empty.txt"));
    assert!(edge_diff.repos[0].unified_patch.contains("blob.bin"));
    assert!(edge_diff.repos[0].unified_patch.contains("HEAD"));
    assert_eq!(edge_diff.repos[0].lines_added, 1);
    assert_eq!(edge_diff.repos[0].lines_deleted, 1);

    // Start an attempt on this dirty tree pausing at a permission request BEFORE writing anything.
    // While paused (`after_oid IS NULL`), `ATTEMPT_CHECKPOINT` MUST omit `api` because nothing
    // changed since its dirty-start `before_oid` baseline!
    let spec = ScriptSpec {
        requests: vec![ScriptRequest {
            native_request_id: "perm-dirty-cp".to_owned(),
            kind: "permission".to_owned(),
            title: "Hold".to_owned(),
            detail: "Wait before editing".to_owned(),
            options: vec!["allow".to_owned()],
            duplicate_once: false,
            delay_ms: 5,
        }],
        write_files: vec![ScriptFileWrite {
            rel_path: "api/agent_change.txt".to_owned(),
            content: "new line from agent\n".to_owned(),
        }],
        ..Default::default()
    };
    let enq = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m26-rev-dirty-enq".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv_id.clone(),
            provider_instance_id: pi_id,
            model: "scripted-1".to_owned(),
            effort: String::new(),
            options_json: serde_json::to_string(&spec).unwrap(),
            prompt: "Edit api".to_owned(),
            target_repos: vec!["api".to_owned()],
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let att_id = enq.attempt.unwrap().attempt_id;
    let deadline = Instant::now() + Duration::from_secs(5);
    let rr_id = loop {
        let snap = harness
            .threads
            .get_conversation(&GetConversationRequest {
                workspace_id: ws_id.clone(),
                profile_id: String::new(),
                conversation_id: main_conv_id.clone(),
                before_item_seq: 0,
                limit: 50,
            })
            .unwrap();
        if let Some(rr) = snap
            .pending_requests
            .iter()
            .find(|r| r.attempt_id == att_id)
        {
            break rr.runtime_request_id.clone();
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for permission"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };

    let unfinalized_untouched = harness
        .workspaces
        .get_task_diff(&GetTaskDiffRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            mode: TaskDiffMode::AttemptCheckpoint as i32,
            attempt_id: att_id.clone(),
            workspace_repo_id: String::new(),
        })
        .unwrap();
    assert!(
        unfinalized_untouched.repos.is_empty(),
        "dirty-start unfinalized checkpoint must not report untouched repos; got {:?}",
        unfinalized_untouched.repos
    );

    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-m26-rev-dirty-ans".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: rr_id,
            decision: "allow".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let snap = harness
            .threads
            .get_conversation(&GetConversationRequest {
                workspace_id: ws_id.clone(),
                profile_id: String::new(),
                conversation_id: main_conv_id.clone(),
                before_item_seq: 0,
                limit: 50,
            })
            .unwrap();
        if snap
            .attempts
            .iter()
            .any(|a| a.attempt_id == att_id && a.status == AttemptStatus::Completed as i32)
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for completion"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // 7. [P2 #12] ReadFile on archived task returns FailedPrecondition (not NotFound with host path).
    harness
        .workspaces
        .archive_task(CleanupTaskRequest {
            command_id: "cmd-m26-rev-arch-1".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            confirm: false,
            delete_artifacts: false,
        })
        .unwrap();
    harness
        .workspaces
        .archive_task(CleanupTaskRequest {
            command_id: "cmd-m26-rev-arch-2".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            confirm: true,
            delete_artifacts: false,
        })
        .unwrap();
    let archived_read = harness
        .content
        .read_file(&ReadFileRequest {
            file_ref: Some(WorkspaceFileRef {
                workspace_id: ws_id,
                scope: FileScope::TaskRepo as i32,
                task_id,
                workspace_repo_id: api_id,
                rel_path: "agent_change.txt".to_owned(),
            }),
        })
        .unwrap_err();
    assert!(
        matches!(archived_read, HostError::FailedPrecondition(_)),
        "expected FailedPrecondition for ReadFile on archived task, got {archived_read:?}"
    );
}

#[test]
fn m2_6_art_ynjdsenw_terminal_close_interrupts_post_eof_child_waiter() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let profile_id = harness.create_profile("Term EOF");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ynj-term-ws".to_owned(),
            profile_id,
            name: "Term EOF WS".to_owned(),
            clone_urls: urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;

    // Exact reproduction from art-ynjdsenw: child closes all terminal FDs immediately so the
    // PTY reader reaches EOF while the child continues running (`sleep 5`).
    let term = harness
        .terminals
        .open(&OpenTerminalRequest {
            scope: TerminalScope::WorkspaceRoot as i32,
            workspace_id: ws_id,
            task_id: String::new(),
            repo_name: "api".to_owned(),
            cwd: String::new(),
            cols: 80,
            rows: 24,
            command: vec![
                "/bin/sh".to_owned(),
                "-c".to_owned(),
                "exec 0</dev/null 1>/dev/null 2>/dev/null; sleep 5".to_owned(),
            ],
            label: "eof-sleep".to_owned(),
        })
        .unwrap();

    // Give the shell time to close its FDs so the PTY reader hits EOF and enters wait.
    thread::sleep(Duration::from_millis(300));

    let started = Instant::now();
    assert!(harness.terminals.close(&term.terminal_id));
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(1),
        "close() must interrupt a post-EOF live child promptly instead of waiting for sleep 5; took {elapsed:?}"
    );
}

#[test]
fn m2_6_art_ynjdsenw_save_file_cross_rpc_command_collision_and_post_write_recovery() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let profile_id = harness.create_profile("Save Recovery");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ynj-save-ws".to_owned(),
            profile_id,
            name: "Save Recovery WS".to_owned(),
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
    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-ynj-save-task".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Save Recovery Task".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .unwrap();
    let task_id = task.summary.unwrap().task_id;

    let agents_ref = WorkspaceFileRef {
        workspace_id: ws_id.clone(),
        scope: FileScope::WorkspaceRoot as i32,
        task_id: String::new(),
        workspace_repo_id: String::new(),
        rel_path: "AGENTS.md".to_owned(),
    };

    // Subtest A: Cross-RPC collision AFTER SaveFile reserves `command_id` (inside `before_save_write`):
    // `UpdateTaskState` with the same `command_id` MUST fail with `CommandConflict` while `SaveFile` succeeds.
    let ws_mgr = Arc::clone(&harness.workspaces);
    let ws_id_hook = ws_id.clone();
    let task_id_hook = task_id.clone();
    let competing_result = Arc::new(std::sync::Mutex::new(None));
    let competing_result_hook = Arc::clone(&competing_result);
    harness
        .content
        .set_test_hooks(Some(Arc::new(ContentTestHooks {
            before_save_write: Some(Arc::new(move |_t, _r, _p| {
                let res = ws_mgr.update_task_state(UpdateTaskStateRequest {
                    command_id: "cmd-ynj-collision-a".to_owned(),
                    workspace_id: ws_id_hook.clone(),
                    task_id: task_id_hook.clone(),
                    user_state: "in_progress".to_owned(),
                });
                *competing_result_hook.lock().unwrap() = Some(res);
            })),
            before_save_commit: None,
        })));
    let save_a = harness
        .content
        .save_file(SaveFileRequest {
            command_id: "cmd-ynj-collision-a".to_owned(),
            file_ref: Some(agents_ref.clone()),
            content: b"# owned by save_file\n".to_vec(),
            expected_content_sha256: String::new(),
        })
        .unwrap();
    harness.content.set_test_hooks(None);
    assert_eq!(save_a.content_sha256, sha256_hex(b"# owned by save_file\n"));
    let comp_err = competing_result
        .lock()
        .unwrap()
        .take()
        .unwrap()
        .unwrap_err();
    assert!(
        matches!(comp_err, HostError::CommandConflict(_)),
        "competing RPC sharing command_id after SaveFile reservation must get CommandConflict, got {comp_err:?}"
    );

    // Subtest B: Cross-RPC collision BEFORE SaveFile runs: `UpdateTaskState` claims `cmd-ynj-collision-b`,
    // then `SaveFile` with `cmd-ynj-collision-b` MUST fail with `CommandConflict` WITHOUT mutating disk!
    harness
        .workspaces
        .update_task_state(UpdateTaskStateRequest {
            command_id: "cmd-ynj-collision-b".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            user_state: "in_progress".to_owned(),
        })
        .unwrap();
    let save_b_err = harness
        .content
        .save_file(SaveFileRequest {
            command_id: "cmd-ynj-collision-b".to_owned(),
            file_ref: Some(agents_ref.clone()),
            content: b"# must not be written\n".to_vec(),
            expected_content_sha256: save_a.content_sha256.clone(),
        })
        .unwrap_err();
    assert!(matches!(save_b_err, HostError::CommandConflict(_)));
    let disk_after_b = harness
        .content
        .read_file(&ReadFileRequest {
            file_ref: Some(agents_ref),
        })
        .unwrap();
    assert_eq!(disk_after_b.content, b"# owned by save_file\n");

    // Subtest C: Failure AFTER atomic disk rename, BEFORE receipt commit & `file_saved` event:
    // Retry with the same `command_id` and ORIGINAL `expected_content_sha256` MUST recover cleanly!
    let readme_ref = WorkspaceFileRef {
        workspace_id: ws_id.clone(),
        scope: FileScope::TaskRepo as i32,
        task_id,
        workspace_repo_id: api_id,
        rel_path: "README.md".to_owned(),
    };
    let initial = harness
        .content
        .read_file(&ReadFileRequest {
            file_ref: Some(readme_ref.clone()),
        })
        .unwrap();

    let mut evt_rx = harness.events.subscribe_workspace(&ws_id);
    harness
        .content
        .set_test_hooks(Some(Arc::new(ContentTestHooks {
            before_save_write: None,
            before_save_commit: Some(Arc::new(|_t, _r, _p| {
                Err(HostError::Internal(anyhow::anyhow!(
                    "simulated crash after disk rename"
                )))
            })),
        })));
    let first_err = harness
        .content
        .save_file(SaveFileRequest {
            command_id: "cmd-ynj-post-write-fail".to_owned(),
            file_ref: Some(readme_ref.clone()),
            content: b"# api\nrecovered-bytes\n".to_vec(),
            expected_content_sha256: initial.content_sha256.clone(),
        })
        .unwrap_err();
    assert!(matches!(first_err, HostError::Internal(_)));
    // Disk already has the new bytes, and no `file_saved` event has been emitted yet!
    assert_eq!(
        harness
            .content
            .read_file(&ReadFileRequest {
                file_ref: Some(readme_ref.clone()),
            })
            .unwrap()
            .content,
        b"# api\nrecovered-bytes\n"
    );
    assert!(evt_rx.try_recv().is_err());

    // Clear simulated failure and retry with the ORIGINAL `expected_content_sha256`!
    harness.content.set_test_hooks(None);
    let recovered = harness
        .content
        .save_file(SaveFileRequest {
            command_id: "cmd-ynj-post-write-fail".to_owned(),
            file_ref: Some(readme_ref.clone()),
            content: b"# api\nrecovered-bytes\n".to_vec(),
            expected_content_sha256: initial.content_sha256.clone(),
        })
        .unwrap();
    assert!(!recovered.deduplicated);
    assert_eq!(
        recovered.content_sha256,
        sha256_hex(b"# api\nrecovered-bytes\n")
    );
    let saved_evt = evt_rx.try_recv().expect("expected file_saved on recovery");
    assert_eq!(saved_evt.kind, "file_saved");

    // Subsequent retry deduplicates cleanly and emits no second `file_saved` event.
    let replay = harness
        .content
        .save_file(SaveFileRequest {
            command_id: "cmd-ynj-post-write-fail".to_owned(),
            file_ref: Some(readme_ref),
            content: b"# api\nrecovered-bytes\n".to_vec(),
            expected_content_sha256: initial.content_sha256,
        })
        .unwrap();
    assert!(replay.deduplicated);
    assert!(evt_rx.try_recv().is_err());
}

#[test]
fn m2_6_art_ynjdsenw_preserve_whitespace_in_file_paths() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let profile_id = harness.create_profile("Whitespace Paths");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ynj-ws-path".to_owned(),
            profile_id,
            name: "Whitespace WS".to_owned(),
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
    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-ynj-ws-task".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Whitespace Task".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .unwrap();
    let task_id = task.summary.unwrap().task_id;
    let task_api_dir = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("tasks")
        .join(&task_id)
        .join("repos")
        .join("api");

    fs::write(task_api_dir.join("notes.txt"), b"plain\n").unwrap();
    fs::write(task_api_dir.join(" notes.txt"), b"leading-space\n").unwrap();
    fs::write(task_api_dir.join("notes.txt "), b"trailing-space\n").unwrap();

    let leading_ref = WorkspaceFileRef {
        workspace_id: ws_id.clone(),
        scope: FileScope::TaskRepo as i32,
        task_id: task_id.clone(),
        workspace_repo_id: api_id.clone(),
        rel_path: " notes.txt".to_owned(),
    };
    let read_leading = harness
        .content
        .read_file(&ReadFileRequest {
            file_ref: Some(leading_ref.clone()),
        })
        .unwrap();
    assert_eq!(read_leading.content, b"leading-space\n");
    assert_eq!(read_leading.file_ref.unwrap().rel_path, " notes.txt");

    // Save to `" notes.txt"` using its digest MUST update ONLY `" notes.txt"`, never `notes.txt`!
    harness
        .content
        .save_file(SaveFileRequest {
            command_id: "cmd-ynj-save-leading".to_owned(),
            file_ref: Some(leading_ref),
            content: b"leading-updated\n".to_vec(),
            expected_content_sha256: read_leading.content_sha256,
        })
        .unwrap();
    assert_eq!(
        fs::read(task_api_dir.join("notes.txt")).unwrap(),
        b"plain\n"
    );
    assert_eq!(
        fs::read(task_api_dir.join(" notes.txt")).unwrap(),
        b"leading-updated\n"
    );

    let trailing_ref = WorkspaceFileRef {
        workspace_id: ws_id,
        scope: FileScope::TaskRepo as i32,
        task_id,
        workspace_repo_id: api_id,
        rel_path: "notes.txt ".to_owned(),
    };
    let read_trailing = harness
        .content
        .read_file(&ReadFileRequest {
            file_ref: Some(trailing_ref),
        })
        .unwrap();
    assert_eq!(read_trailing.content, b"trailing-space\n");
    assert_eq!(read_trailing.file_ref.unwrap().rel_path, "notes.txt ");
}

#[test]
fn m2_6_art_ynjdsenw_opposing_staged_and_unstaged_edits_remain_visible() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let profile_id = harness.create_profile("Opposing Staged");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ynj-staged-ws".to_owned(),
            profile_id,
            name: "Opposing Staged WS".to_owned(),
            clone_urls: urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-ynj-staged-task".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Opposing Staged Task".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .unwrap();
    let task_id = task.summary.unwrap().task_id;
    let task_api_dir = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("tasks")
        .join(&task_id)
        .join("repos")
        .join("api");

    // Stage a change to README.md, then restore the working tree back to HEAD bytes
    // without unstaging. Real index still has a staged change that `git commit` would record!
    fs::write(task_api_dir.join("README.md"), b"# api staged change\n").unwrap();
    git(&task_api_dir, &["add", "README.md"]);
    fs::write(task_api_dir.join("README.md"), b"# api\n").unwrap();

    let uncommitted = harness
        .workspaces
        .get_task_diff(&GetTaskDiffRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            mode: TaskDiffMode::Uncommitted as i32,
            attempt_id: String::new(),
            workspace_repo_id: String::new(),
        })
        .unwrap();
    assert_eq!(uncommitted.repos.len(), 1);
    assert_eq!(uncommitted.repos[0].repo_name, "api");
    assert!(uncommitted.repos[0].dirty);
    assert_eq!(uncommitted.repos[0].lines_added, 1);
    assert_eq!(uncommitted.repos[0].lines_deleted, 1);
    assert!(
        uncommitted.repos[0]
            .unified_patch
            .contains("+# api staged change")
    );

    let against_base = harness
        .workspaces
        .get_task_diff(&GetTaskDiffRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            mode: TaskDiffMode::AgainstBase as i32,
            attempt_id: String::new(),
            workspace_repo_id: String::new(),
        })
        .unwrap();
    assert_eq!(against_base.repos.len(), 1);
    assert_eq!(against_base.repos[0].repo_name, "api");
    assert!(against_base.repos[0].dirty);
    assert_eq!(against_base.repos[0].lines_added, 1);
    assert_eq!(against_base.repos[0].lines_deleted, 1);

    let refreshed = harness
        .workspaces
        .get_task(&GetTaskRequest {
            workspace_id: ws_id,
            task_id,
        })
        .unwrap();
    let api_tr = refreshed
        .repos
        .iter()
        .find(|r| r.repo_name == "api")
        .unwrap();
    assert!(api_tr.modified);
    assert_eq!(api_tr.lines_added, 1);
    assert_eq!(api_tr.lines_deleted, 1);
}

#[test]
fn m2_6_art_ynjdsenw_checkpoint_diff_rechecks_finalization_and_pruning_inside_lock() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let (profile_id, pi_id) = harness.create_scripted_profile("Checkpoint Race");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ynj-cp-ws".to_owned(),
            profile_id,
            name: "Checkpoint Race WS".to_owned(),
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
    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-ynj-cp-task".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Checkpoint Race Task".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .unwrap();
    let task_id = task.summary.unwrap().task_id;
    let main_conv_id = task.main_conversation_id;

    let ws_db = harness.registry.open(&ws_id).unwrap();
    let task_repos_dir = ws_db
        .workspace_dir()
        .join("tasks")
        .join(&task_id)
        .join("repos");
    let api_dir = task_repos_dir.join("api");
    let client_dir = task_repos_dir.join("client");
    let api_rel = format!("tasks/{task_id}/repos/api");
    let client_rel = format!("tasks/{task_id}/repos/client");

    // Seed an active work_request + attempt with unfinalized checkpoints (`after_oid = NULL`)
    // on both `api` (will be finalized) and `client` (will be pruned as no-op).
    let req_id = "req-ynj-cp-1";
    let att_id = "att-ynj-cp-1";
    let now = 1_795_000_000_000i64;
    let api_before = capture_baseline_checkpoint(&api_dir, att_id).unwrap();
    let client_before = capture_baseline_checkpoint(&client_dir, att_id).unwrap();
    ws_db
        .with_tx(|tx| {
            tx.execute(
                "INSERT INTO work_requests (
                     request_id, command_id, conversation_id, source_kind, provider_instance_id,
                     model, prompt, status, created_at_ms, updated_at_ms
                 ) VALUES (?1, ?2, ?3, 'user', ?4, 'scripted-1', 'Edit api', 'running', ?5, ?5)",
                rusqlite::params![req_id, "cmd-req-ynj-1", main_conv_id, pi_id, now],
            )?;
            tx.execute(
                "INSERT INTO attempts (
                     attempt_id, request_id, attempt_no, status, cwd, created_at_ms
                 ) VALUES (?1, ?2, 1, 'running', ?3, ?4)",
                rusqlite::params![att_id, req_id, task_repos_dir.to_string_lossy(), now],
            )?;
            Ok(())
        })
        .unwrap();
    ws_db
        .record_attempt_checkpoint_before(
            att_id,
            &api_id,
            &api_rel,
            &api_before.before_ref,
            &api_before.before_oid,
            &api_before.before_head_oid,
        )
        .unwrap();
    ws_db
        .record_attempt_checkpoint_before(
            att_id,
            &client_id,
            &client_rel,
            &client_before.before_ref,
            &client_before.before_oid,
            &client_before.before_head_oid,
        )
        .unwrap();

    // Attempt writes `attempt_file.txt` in `api`; `client` remains untouched.
    fs::write(api_dir.join("attempt_file.txt"), b"from attempt\n").unwrap();

    // Hold `checkout_io_locks` on BOTH `api` and `client` while `GetTaskDiff` starts,
    // completes its outer query (seeing both rows with `after_oid = NULL`), and blocks on the lock!
    let mutexes = harness.checkout_io_locks.repo_io_mutexes(
        &ws_id,
        &task_id,
        &[api_id.clone(), client_id.clone()],
    );
    let guards: Vec<_> = mutexes.iter().map(|m| m.lock().unwrap()).collect();

    let ws_mgr = Arc::clone(&harness.workspaces);
    let ws_id_bg = ws_id.clone();
    let task_id_bg = task_id.clone();
    let diff_handle = thread::spawn(move || {
        ws_mgr.get_task_diff(&GetTaskDiffRequest {
            workspace_id: ws_id_bg,
            task_id: task_id_bg,
            mode: TaskDiffMode::AttemptCheckpoint as i32,
            attempt_id: att_id.to_owned(),
            workspace_repo_id: String::new(),
        })
    });

    // Wait until `get_task_diff` has executed its outer query and is waiting on `checkout_io_lock`.
    thread::sleep(Duration::from_millis(100));

    // Simulate settlement finalizing `api`'s checkpoint and pruning `client`'s no-op row,
    // followed immediately by post-settlement manual edits in BOTH repos!
    let finalized = finalize_checkpoint_on_disk(
        &api_dir,
        att_id,
        &api_before.before_oid,
        &api_before.before_head_oid,
    )
    .unwrap();
    let FinalizedCheckpoint::Changed {
        after_ref,
        after_oid,
        head_oid,
    } = finalized
    else {
        panic!("expected api checkpoint to be changed");
    };
    ws_db
        .record_attempt_checkpoint_after(att_id, &api_id, &after_ref, &after_oid, &head_oid)
        .unwrap();
    ws_db
        .with_tx(|tx| {
            tx.execute(
                "DELETE FROM attempt_checkpoints WHERE attempt_id = ?1 AND workspace_repo_id = ?2",
                rusqlite::params![att_id, client_id],
            )?;
            Ok(())
        })
        .unwrap();
    fs::write(api_dir.join("post_settlement.txt"), b"must not leak\n").unwrap();
    fs::write(client_dir.join("post_prune.txt"), b"must not leak\n").unwrap();

    // Release locks -> waiting `get_task_diff` MUST reload fresh checkpoint state inside the lock!
    drop(guards);

    let resp = diff_handle.join().unwrap().unwrap();
    assert_eq!(
        resp.repos.len(),
        1,
        "pruned client checkpoint must be omitted even when post_prune.txt exists; got {:?}",
        resp.repos
    );
    assert_eq!(resp.repos[0].repo_name, "api");
    assert!(resp.repos[0].unified_patch.contains("attempt_file.txt"));
    assert!(
        !resp.repos[0].unified_patch.contains("post_settlement.txt"),
        "waiting GetTaskDiff must observe finalized after_oid and exclude post-settlement edits"
    );
}

#[test]
fn m2_6_art_89z7j84e_pending_path_save_stays_bound_to_original_repo_id_across_replace() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let profile_id = harness.create_profile("Repo Binding");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-89z-bind-ws".to_owned(),
            profile_id,
            name: "Repo Binding WS".to_owned(),
            clone_urls: urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let orig_client_id = ws
        .repos
        .iter()
        .find(|r| r.repo_name == "client")
        .unwrap()
        .workspace_repo_id
        .clone();
    let ws_dir = harness.data_root.join("workspaces").join(&ws_id);

    // Seed initial `notes.txt` in original `client` repo.
    let client_notes_ref = WorkspaceFileRef {
        workspace_id: ws_id.clone(),
        scope: FileScope::WorkspaceRoot as i32,
        task_id: String::new(),
        workspace_repo_id: String::new(),
        rel_path: "repos/client/notes.txt".to_owned(),
    };
    let seeded = harness
        .content
        .save_file(SaveFileRequest {
            command_id: "cmd-89z-seed-client".to_owned(),
            file_ref: Some(client_notes_ref.clone()),
            content: b"original-bytes\n".to_vec(),
            expected_content_sha256: String::new(),
        })
        .unwrap();

    // Inject failure right after atomic rename on a path-addressed save to `repos/client/notes.txt`.
    harness
        .content
        .set_test_hooks(Some(Arc::new(ContentTestHooks {
            before_save_write: None,
            before_save_commit: Some(Arc::new(|_t, _r, _p| {
                Err(HostError::Internal(anyhow::anyhow!(
                    "simulated post-rename failure"
                )))
            })),
        })));
    let failed = harness
        .content
        .save_file(SaveFileRequest {
            command_id: "cmd-89z-pending-client".to_owned(),
            file_ref: Some(client_notes_ref.clone()),
            content: b"stale-save-bytes\n".to_vec(),
            expected_content_sha256: seeded.content_sha256.clone(),
        })
        .unwrap_err();
    assert!(matches!(failed, HostError::Internal(_)));
    harness.content.set_test_hooks(None);

    // Remove original `client` repo and add a DIFFERENT repo also named `client` whose `notes.txt`
    // happens to have the original pre-save bytes!
    harness
        .workspaces
        .remove_repo(RemoveWorkspaceRepoRequest {
            command_id: "cmd-89z-rm-client".to_owned(),
            workspace_id: ws_id.clone(),
            workspace_repo_id: orig_client_id,
        })
        .unwrap();

    let replacement_seed = harness
        ._temp
        .path()
        .join("replacement-seeds")
        .join("client");
    fs::create_dir_all(&replacement_seed).unwrap();
    git(&replacement_seed, &["init", "-q", "-b", "main"]);
    fs::write(replacement_seed.join("notes.txt"), b"original-bytes\n").unwrap();
    git(&replacement_seed, &["add", "notes.txt"]);
    git(
        &replacement_seed,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "Replacement client seed",
        ],
    );
    harness
        .workspaces
        .add_repo(AddWorkspaceRepoRequest {
            command_id: "cmd-89z-add-replacement".to_owned(),
            workspace_id: ws_id.clone(),
            clone_url: replacement_seed.to_string_lossy().into_owned(),
        })
        .unwrap();

    // Retrying the pending command MUST NOT write into the replacement repo!
    let retry_err = harness
        .content
        .save_file(SaveFileRequest {
            command_id: "cmd-89z-pending-client".to_owned(),
            file_ref: Some(client_notes_ref),
            content: b"stale-save-bytes\n".to_vec(),
            expected_content_sha256: seeded.content_sha256,
        })
        .unwrap_err();
    assert!(
        matches!(retry_err, HostError::NotFound(_)),
        "pending path-addressed save must fail NotFound after original repo removal, got {retry_err:?}"
    );
    assert_eq!(
        fs::read(ws_dir.join("repos").join("client").join("notes.txt")).unwrap(),
        b"original-bytes\n",
        "replacement repository must remain completely untouched"
    );

    // Meanwhile, normal post-rename recovery on an intact path-addressed repo succeeds and
    // preserves the caller's public WorkspaceFileRef representation (`workspace_repo_id == ""`).
    let api_notes_ref = WorkspaceFileRef {
        workspace_id: ws_id,
        scope: FileScope::WorkspaceRoot as i32,
        task_id: String::new(),
        workspace_repo_id: String::new(),
        rel_path: "repos/api/notes.txt".to_owned(),
    };
    harness
        .content
        .set_test_hooks(Some(Arc::new(ContentTestHooks {
            before_save_write: None,
            before_save_commit: Some(Arc::new(|_t, _r, _p| {
                Err(HostError::Internal(anyhow::anyhow!("post-rename fail")))
            })),
        })));
    assert!(
        harness
            .content
            .save_file(SaveFileRequest {
                command_id: "cmd-89z-pending-api".to_owned(),
                file_ref: Some(api_notes_ref.clone()),
                content: b"api-recovered\n".to_vec(),
                expected_content_sha256: String::new(),
            })
            .is_err()
    );
    harness.content.set_test_hooks(None);
    let recovered = harness
        .content
        .save_file(SaveFileRequest {
            command_id: "cmd-89z-pending-api".to_owned(),
            file_ref: Some(api_notes_ref),
            content: b"api-recovered\n".to_vec(),
            expected_content_sha256: String::new(),
        })
        .unwrap();
    let returned_ref = recovered.file_ref.unwrap();
    assert!(returned_ref.workspace_repo_id.is_empty());
    assert_eq!(returned_ref.rel_path, "repos/api/notes.txt");
    assert_eq!(recovered.content_sha256, sha256_hex(b"api-recovered\n"));
}

#[test]
fn m2_6_art_89z7j84e_staged_fallback_uses_literal_pathspecs_for_wildcards() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let profile_id = harness.create_profile("Literal Pathspecs");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-89z-glob-ws".to_owned(),
            profile_id,
            name: "Literal Pathspecs WS".to_owned(),
            clone_urls: urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-89z-glob-task".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Literal Pathspecs Task".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .unwrap();
    let task_id = task.summary.unwrap().task_id;
    let api_dir = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("tasks")
        .join(&task_id)
        .join("repos")
        .join("api");

    // Exact reproduction from art-89z7j84e: track literal `*.txt` and `a.txt`, commit both,
    // stage a one-line replacement in both, then restore ONLY `*.txt` on disk to its HEAD bytes.
    fs::write(api_dir.join("*.txt"), b"glob-base\n").unwrap();
    fs::write(api_dir.join("a.txt"), b"a-base\n").unwrap();
    git(&api_dir, &["add", "--", "*.txt", "a.txt"]);
    git(
        &api_dir,
        &[
            "-c",
            "user.name=Dev",
            "-c",
            "user.email=dev@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "Track literal glob and a.txt",
        ],
    );

    fs::write(api_dir.join("*.txt"), b"glob-staged\n").unwrap();
    fs::write(api_dir.join("a.txt"), b"a-staged\n").unwrap();
    git(&api_dir, &["add", "--", "*.txt", "a.txt"]);
    fs::write(api_dir.join("*.txt"), b"glob-base\n").unwrap();

    let uncommitted = harness
        .workspaces
        .get_task_diff(&GetTaskDiffRequest {
            workspace_id: ws_id,
            task_id,
            mode: TaskDiffMode::Uncommitted as i32,
            attempt_id: String::new(),
            workspace_repo_id: String::new(),
        })
        .unwrap();
    assert_eq!(uncommitted.repos.len(), 1);
    let diff = &uncommitted.repos[0];
    assert!(diff.dirty);
    assert_eq!(diff.lines_added, 2);
    assert_eq!(diff.lines_deleted, 2);
    assert_eq!(
        diff.unified_patch.matches("diff --git ").count(),
        2,
        "expected exactly 2 file diffs (a.txt and *.txt once each):\n{}",
        diff.unified_patch
    );
    assert_eq!(
        diff.unified_patch.matches("+a-staged").count(),
        1,
        "a.txt must appear exactly once (not duplicated via `*.txt` glob):\n{}",
        diff.unified_patch
    );
    assert_eq!(
        diff.unified_patch.matches("+glob-staged").count(),
        1,
        "literal *.txt staged diff must appear once:\n{}",
        diff.unified_patch
    );
}

#[test]
fn m2_6_art_89z7j84e_staged_rename_preserves_both_endpoints_after_worktree_restore() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "client", "shared"]);
    let profile_id = harness.create_profile("Staged Rename");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-89z-ren-ws".to_owned(),
            profile_id,
            name: "Staged Rename WS".to_owned(),
            clone_urls: urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-89z-ren-task".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Staged Rename Task".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .unwrap();
    let task_id = task.summary.unwrap().task_id;
    let api_dir = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("tasks")
        .join(&task_id)
        .join("repos")
        .join("api");

    // Seed `original.txt`, commit it, then stage `git mv original.txt renamed.txt`.
    fs::write(api_dir.join("original.txt"), b"hello rename\n").unwrap();
    git(&api_dir, &["add", "original.txt"]);
    git(
        &api_dir,
        &[
            "-c",
            "user.name=Dev",
            "-c",
            "user.email=dev@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "Add original.txt",
        ],
    );
    git(&api_dir, &["mv", "original.txt", "renamed.txt"]);

    // First check normal staged rename (no opposing worktree restore): no duplication!
    let normal_ren = harness
        .workspaces
        .get_task_diff(&GetTaskDiffRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            mode: TaskDiffMode::Uncommitted as i32,
            attempt_id: String::new(),
            workspace_repo_id: String::new(),
        })
        .unwrap();
    assert_eq!(normal_ren.repos.len(), 1);
    assert_eq!(normal_ren.repos[0].lines_added, 0);
    assert_eq!(normal_ren.repos[0].lines_deleted, 0);
    assert_eq!(
        normal_ren.repos[0]
            .unified_patch
            .matches("rename from original.txt")
            .count(),
        1
    );

    // Exact reproduction from art-89z7j84e: move the file back on disk while leaving the
    // staged rename intact in `.git/index`.
    fs::rename(api_dir.join("renamed.txt"), api_dir.join("original.txt")).unwrap();

    let restored_ren = harness
        .workspaces
        .get_task_diff(&GetTaskDiffRequest {
            workspace_id: ws_id,
            task_id,
            mode: TaskDiffMode::Uncommitted as i32,
            attempt_id: String::new(),
            workspace_repo_id: String::new(),
        })
        .unwrap();
    assert_eq!(restored_ren.repos.len(), 1);
    let diff = &restored_ren.repos[0];
    assert!(diff.dirty);
    assert_eq!(
        diff.lines_added, 0,
        "pure R100 staged rename must report 0 lines added, got patch:\n{}",
        diff.unified_patch
    );
    assert_eq!(diff.lines_deleted, 0);
    assert!(
        diff.unified_patch.contains("rename from original.txt")
            && diff.unified_patch.contains("rename to renamed.txt"),
        "expected full rename patch preserving both endpoints, got:\n{}",
        diff.unified_patch
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn m2_8_delegate_child_queueing_parallel_disjoint_same_repo_and_followup_isolation() {
    use devcroft_next_protocol::v1::{DelegationStatus, WorkRequestSource};

    let harness = HostHarness::new();
    let mcp_addr = harness.mcp.start().await.expect("start MCP loopback");
    let clone_urls = harness.seed_repos(&["api", "web", "shared"]);

    let (profile_id, scripted_pi) = harness.create_scripted_profile("m28-1");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-m28-ws-1".to_owned(),
            profile_id,
            name: "M2.8 Delegation WS".to_owned(),
            clone_urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;

    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-m28-task-1".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Parallel child work".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .unwrap();
    let task_id = task.summary.unwrap().task_id;
    let main_conv_id = task.main_conversation_id.clone();

    // Start `task_main` Turn 1 paused on a permission request so it holds all 3 repo locks while
    // calling `delegate_child` via live HTTP MCP. Also attach `next_wake_options` so the automatic
    // `child_completion_wake` turn completes cleanly without blocking on a default script request.
    let main_options = json!({
        "script_spec": ScriptSpec {
            ack_delay_ms: 5,
            requests: vec![ScriptRequest {
                native_request_id: "req-main-hold".to_owned(),
                kind: "permission".to_owned(),
                title: "Hold main turn".to_owned(),
                detail: "hold open while delegating".to_owned(),
                options: vec!["approve".to_owned()],
                duplicate_once: false,
                delay_ms: 0,
            }],
            post_request_chunks: vec![ScriptChunk {
                text: "Delegated 3 child threads.".to_owned(),
                delay_ms: 0,
            }],
            ..ScriptSpec::default()
        },
        "next_wake_options": {
            "script_spec": ScriptSpec {
                ack_delay_ms: 5,
                chunks: vec![ScriptChunk {
                    text: "Synthesized all child results in Main.".to_owned(),
                    delay_ms: 0,
                }],
                ..ScriptSpec::default()
            }
        }
    })
    .to_string();

    let enq_main = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m28-main-1".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv_id.clone(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted".to_owned(),
            effort: String::new(),
            options_json: main_options,
            prompt: "Coordinate parallel API and Web changes".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let main_att_id = enq_main.attempt.unwrap().attempt_id;
    let main_snap = wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &main_conv_id,
        &main_att_id,
        &[AttemptStatus::WaitingForInput],
    )
    .await;
    let main_rr_id = main_snap.pending_requests[0].runtime_request_id.clone();

    let (_url, main_token) = harness
        .mcp
        .active_endpoint_for_attempt(&main_att_id)
        .expect("task_main MCP token");

    // Verify tool scoping: `task_main` cannot call child-only `report_progress` or `report_blocker`.
    let (_, denied_prog) = mcp_post_json(
        mcp_addr,
        &main_token,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "report_progress", "arguments": { "summary": "nope" } }
        }),
    )
    .await;
    assert_eq!(denied_prog["error"]["code"], -32601);

    // Delegate Child A (api), Child B (web), and Child C (api — contends with Child A).
    let child_a_opts = serde_json::to_string(&ScriptSpec {
        ack_delay_ms: 5,
        write_files_before_requests: vec![ScriptFileWrite {
            rel_path: "api/child_a.txt".to_owned(),
            content: "from child A\nline 2\n".to_owned(),
        }],
        requests: vec![ScriptRequest {
            native_request_id: "req-child-a-hold".to_owned(),
            kind: "permission".to_owned(),
            title: "Approve Child A API patch".to_owned(),
            detail: "Confirm API edit".to_owned(),
            options: vec!["approve".to_owned()],
            duplicate_once: false,
            delay_ms: 0,
        }],
        post_request_chunks: vec![ScriptChunk {
            text: "Child A updated api/child_a.txt".to_owned(),
            delay_ms: 0,
        }],
        ..ScriptSpec::default()
    })
    .unwrap();
    let child_b_opts = serde_json::to_string(&ScriptSpec {
        ack_delay_ms: 5,
        write_files_before_requests: vec![ScriptFileWrite {
            rel_path: "web/child_b.txt".to_owned(),
            content: "from child B\n".to_owned(),
        }],
        requests: vec![ScriptRequest {
            native_request_id: "req-child-b-hold".to_owned(),
            kind: "permission".to_owned(),
            title: "Approve Child B Web patch".to_owned(),
            detail: "Confirm Web edit".to_owned(),
            options: vec!["approve".to_owned()],
            duplicate_once: false,
            delay_ms: 0,
        }],
        post_request_chunks: vec![ScriptChunk {
            text: "Child B updated web/child_b.txt".to_owned(),
            delay_ms: 0,
        }],
        ..ScriptSpec::default()
    })
    .unwrap();
    let child_c_opts = serde_json::to_string(&ScriptSpec {
        ack_delay_ms: 5,
        write_files: vec![ScriptFileWrite {
            rel_path: "api/child_c.txt".to_owned(),
            content: "from child C\n".to_owned(),
        }],
        chunks: vec![ScriptChunk {
            text: "Child C updated api/child_c.txt".to_owned(),
            delay_ms: 0,
        }],
        ..ScriptSpec::default()
    })
    .unwrap();

    let (_, del_a) = mcp_post_json(
        mcp_addr,
        &main_token,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "delegate_child",
                "arguments": {
                    "title": "API worker A",
                    "prompt": "Update API endpoints",
                    "target_repos": ["api"],
                    "options_json": child_a_opts,
                    "batch_id": "b-par",
                    "wake_parent": true,
                    "tool_call_id": "tc-del-a"
                }
            }
        }),
    )
    .await;
    assert_eq!(del_a["result"]["isError"], false, "del_a: {del_a}");
    assert_eq!(del_a["result"]["structuredContent"]["deduplicated"], false);
    assert_eq!(del_a["result"]["structuredContent"]["status"], "queued");
    let child_a_conv = del_a["result"]["structuredContent"]["child_conversation_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let del_a_id = del_a["result"]["structuredContent"]["delegation_id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Idempotent replay of `tc-del-a` must return the exact same delegation with deduplicated=true.
    let (_, del_a_dup) = mcp_post_json(
        mcp_addr,
        &main_token,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "delegate_child",
                "arguments": {
                    "title": "API worker A",
                    "prompt": "Update API endpoints",
                    "target_repos": ["api"],
                    "options_json": child_a_opts,
                    "batch_id": "b-par",
                    "wake_parent": true,
                    "tool_call_id": "tc-del-a"
                }
            }
        }),
    )
    .await;
    assert_eq!(
        del_a_dup["result"]["structuredContent"]["deduplicated"],
        true
    );
    assert_eq!(
        del_a_dup["result"]["structuredContent"]["delegation_id"],
        del_a_id
    );

    // Conflicting payload on same `tool_call_id` -> `command_conflict`.
    let (_, del_a_conflict) = mcp_post_json(
        mcp_addr,
        &main_token,
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "delegate_child",
                "arguments": {
                    "title": "API worker A",
                    "prompt": "DIFFERENT PROMPT",
                    "target_repos": ["api"],
                    "batch_id": "b-par",
                    "tool_call_id": "tc-del-a"
                }
            }
        }),
    )
    .await;
    assert_eq!(del_a_conflict["result"]["isError"], true);
    assert_eq!(
        del_a_conflict["result"]["structuredContent"]["error"]["code"],
        "command_conflict"
    );

    let (_, del_b) = mcp_post_json(
        mcp_addr,
        &main_token,
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "delegate_child",
                "arguments": {
                    "title": "Web worker B",
                    "prompt": "Update Web views",
                    "target_repos": ["web"],
                    "options_json": child_b_opts,
                    "batch_id": "b-par",
                    "wake_parent": true,
                    "tool_call_id": "tc-del-b"
                }
            }
        }),
    )
    .await;
    assert_eq!(del_b["result"]["isError"], false, "del_b: {del_b}");
    let child_b_conv = del_b["result"]["structuredContent"]["child_conversation_id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (_, del_c) = mcp_post_json(
        mcp_addr,
        &main_token,
        json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": {
                "name": "delegate_child",
                "arguments": {
                    "title": "API worker C",
                    "prompt": "Follow-up API change",
                    "target_repos": ["api"],
                    "options_json": child_c_opts,
                    "batch_id": "b-par",
                    "wake_parent": true,
                    "tool_call_id": "tc-del-c"
                }
            }
        }),
    )
    .await;
    assert_eq!(del_c["result"]["isError"], false, "del_c: {del_c}");
    let child_c_conv = del_c["result"]["structuredContent"]["child_conversation_id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Verify NO mid-turn lock handoff: while `task_main` is still running, all 3 children remain
    // queued with 0 attempts, and `task_main` still owns all 3 repo locks!
    let task_mid = harness
        .workspaces
        .get_task(&GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
        })
        .unwrap();
    for repo in &task_mid.repos {
        assert_eq!(
            repo.write_lock_attempt_id, main_att_id,
            "task_main must retain lock on {} mid-turn",
            repo.repo_name
        );
    }
    for cid in [&child_a_conv, &child_b_conv, &child_c_conv] {
        let snap = harness
            .threads
            .get_conversation(&GetConversationRequest {
                workspace_id: ws_id.clone(),
                profile_id: String::new(),
                conversation_id: cid.clone(),
                limit: 50,
                before_item_seq: 0,
            })
            .unwrap();
        assert_eq!(
            snap.attempts.len(),
            0,
            "child {cid} must stay queued mid-turn"
        );
        assert_eq!(
            snap.work_requests[0].status,
            WorkRequestStatus::Queued as i32
        );
    }

    // Verify `list_child_threads` sees all 3 queued children.
    let (_, list_mid) = mcp_post_json(
        mcp_addr,
        &main_token,
        json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": { "name": "list_child_threads", "arguments": { "batch_id": "b-par" } }
        }),
    )
    .await;
    assert_eq!(list_mid["result"]["isError"], false);
    assert_eq!(
        list_mid["result"]["structuredContent"]["children"]
            .as_array()
            .unwrap()
            .len(),
        3
    );

    // Finish `task_main` Turn 1 -> locks release and `schedule_task` admits Child A (`api`) and
    // Child B (`web`) IN PARALLEL while Child C (`api`) stays queued!
    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-m28-main-approve".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: main_rr_id,
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &main_conv_id,
        &main_att_id,
        &[AttemptStatus::Completed],
    )
    .await;

    // Wait for BOTH Child A (`api`) and Child B (`web`) to reach WaitingForInput simultaneously!
    let wait_child_state = |cid: String, expected: AttemptStatus| {
        let threads = Arc::clone(&harness.threads);
        let ws = ws_id.clone();
        async move {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let snap = threads
                    .get_conversation(&GetConversationRequest {
                        workspace_id: ws.clone(),
                        profile_id: String::new(),
                        conversation_id: cid.clone(),
                        limit: 50,
                        before_item_seq: 0,
                    })
                    .unwrap();
                if snap
                    .attempts
                    .last()
                    .is_some_and(|a| a.status == expected as i32)
                {
                    return snap;
                }
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for {cid} -> {expected:?}, got {:?}",
                    snap.attempts
                );
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        }
    };

    let snap_a = wait_child_state(child_a_conv.clone(), AttemptStatus::WaitingForInput).await;
    let snap_b = wait_child_state(child_b_conv.clone(), AttemptStatus::WaitingForInput).await;
    let att_a_id = snap_a.attempts[0].attempt_id.clone();
    let att_b_id = snap_b.attempts[0].attempt_id.clone();
    let rr_a_id = snap_a.pending_requests[0].runtime_request_id.clone();
    let rr_b_id = snap_b.pending_requests[0].runtime_request_id.clone();

    // Confirm disjoint parallel repo locks AND same-repo serialization of Child C.
    let task_parallel = harness
        .workspaces
        .get_task(&GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
        })
        .unwrap();
    let api_lock = &task_parallel
        .repos
        .iter()
        .find(|r| r.repo_name == "api")
        .unwrap()
        .write_lock_attempt_id;
    let web_lock = &task_parallel
        .repos
        .iter()
        .find(|r| r.repo_name == "web")
        .unwrap()
        .write_lock_attempt_id;
    let shared_lock = &task_parallel
        .repos
        .iter()
        .find(|r| r.repo_name == "shared")
        .unwrap()
        .write_lock_attempt_id;
    assert_eq!(api_lock, &att_a_id);
    assert_eq!(web_lock, &att_b_id);
    assert!(shared_lock.is_empty());

    let snap_c_queued = harness
        .threads
        .get_conversation(&GetConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: child_c_conv.clone(),
            limit: 50,
            before_item_seq: 0,
        })
        .unwrap();
    assert_eq!(
        snap_c_queued.attempts.len(),
        0,
        "Child C must stay queued while Child A holds api lock"
    );

    // Confirm pending child approvals surfaced inline in `task_main` + Inbox without waking `task_main`.
    let main_during = harness
        .threads
        .get_conversation(&GetConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv_id.clone(),
            limit: 100,
            before_item_seq: 0,
        })
        .unwrap();
    assert_eq!(main_during.work_requests.len(), 1);
    assert_eq!(main_during.pending_child_request_ids.len(), 2);
    assert!(main_during.pending_child_request_ids.contains(&rr_a_id));
    assert!(main_during.pending_child_request_ids.contains(&rr_b_id));
    assert!(
        main_during
            .items
            .iter()
            .filter(|i| i.kind == "child_approval_needed")
            .count()
            >= 2
    );

    // Confirm `task_child` tool scoping denies `delegate_child` and `list_child_threads`,
    // and record a delegated progress update on Child A so we can verify `read_child_result`
    // scopes progress/messages/blockers strictly to the selected delegated request.
    let (_, child_a_token) = harness
        .mcp
        .active_endpoint_for_attempt(&att_a_id)
        .expect("Child A MCP token");
    let (_, child_denied) = mcp_post_json(
        mcp_addr,
        &child_a_token,
        json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": { "name": "delegate_child", "arguments": { "prompt": "nested" } }
        }),
    )
    .await;
    assert_eq!(child_denied["error"]["code"], -32601);
    let (_, child_a_prog) = mcp_post_json(
        mcp_addr,
        &child_a_token,
        json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "tools/call",
            "params": {
                "name": "report_progress",
                "arguments": {
                    "summary": "Child A delegated progress",
                    "percent": 75,
                    "tool_call_id": "tc-a-prog-1"
                }
            }
        }),
    )
    .await;
    assert_eq!(child_a_prog["result"]["isError"], false);

    // Approve Child A -> Child A completes -> Child C immediately gets `api` and completes!
    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-m28-a-approve".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: rr_a_id,
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_child_state(child_a_conv.clone(), AttemptStatus::Completed).await;
    wait_child_state(child_c_conv.clone(), AttemptStatus::Completed).await;

    // Still NO wake on `task_main` because Child B is still waiting for approval!
    let main_before_b = harness
        .threads
        .get_conversation(&GetConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv_id.clone(),
            limit: 100,
            before_item_seq: 0,
        })
        .unwrap();
    assert_eq!(
        main_before_b.work_requests.len(),
        1,
        "task_main must not wake while Child B is still pending approval"
    );
    assert_eq!(
        main_before_b.pending_child_request_ids,
        vec![rr_b_id.clone()]
    );

    // Approve Child B -> Child B completes -> all 3 delegations in `b-par` succeeded ->
    // `task_main` wakes automatically at `wake_depth = 1` and finishes!
    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-m28-b-approve".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: rr_b_id,
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_child_state(child_b_conv.clone(), AttemptStatus::Completed).await;

    let deadline = Instant::now() + Duration::from_secs(5);
    let main_after_wake = loop {
        let snap = harness
            .threads
            .get_conversation(&GetConversationRequest {
                workspace_id: ws_id.clone(),
                profile_id: String::new(),
                conversation_id: main_conv_id.clone(),
                limit: 100,
                before_item_seq: 0,
            })
            .unwrap();
        if snap.work_requests.len() == 2
            && snap.work_requests[1].status == WorkRequestStatus::Completed as i32
        {
            break snap;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for task_main wake_depth=1 completion, got {:?}",
            snap.work_requests
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    };
    assert_eq!(
        main_after_wake.work_requests[1].source_kind,
        WorkRequestSource::ChildCompletionWake as i32
    );
    assert_eq!(main_after_wake.work_requests[1].wake_depth, 1);
    assert_eq!(
        main_after_wake
            .items
            .iter()
            .filter(|i| i.kind == "child_completed")
            .count(),
        3
    );
    let del_a_record = main_after_wake
        .delegations
        .iter()
        .find(|d| d.delegation_id == del_a_id)
        .unwrap()
        .clone();
    assert_eq!(del_a_record.status, DelegationStatus::Completed as i32);
    assert!(del_a_record.settled_at_ms > 0);

    // Direct user follow-up inside Child A (`source_kind = 'user'`) must run and complete
    // WITHOUT re-settling Child A's delegation, waking `task_main`, or polluting
    // `read_child_result` for the original `del_a_id` with follow-up messages/blockers/progress!
    let followup_opts = serde_json::to_string(&ScriptSpec {
        ack_delay_ms: 5,
        write_files_before_requests: vec![ScriptFileWrite {
            rel_path: "api/followup.txt".to_owned(),
            content: "direct user followup\n".to_owned(),
        }],
        requests: vec![ScriptRequest {
            native_request_id: "req-followup-hold".to_owned(),
            kind: "permission".to_owned(),
            title: "Hold follow-up".to_owned(),
            detail: String::new(),
            options: vec!["approve".to_owned()],
            duplicate_once: false,
            delay_ms: 0,
        }],
        post_request_chunks: vec![ScriptChunk {
            text: "Handled direct user follow-up in Child A.".to_owned(),
            delay_ms: 0,
        }],
        ..ScriptSpec::default()
    })
    .unwrap();
    let followup_enq = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m28-child-a-followup".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: child_a_conv.clone(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted".to_owned(),
            effort: String::new(),
            options_json: followup_opts,
            prompt: "Add a small follow-up tweak in api".to_owned(),
            target_repos: vec!["api".to_owned()],
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let followup_att_id = followup_enq.attempt.unwrap().attempt_id;
    let followup_snap = wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &child_a_conv,
        &followup_att_id,
        &[AttemptStatus::WaitingForInput],
    )
    .await;
    let followup_rr_id = followup_snap.pending_requests[0].runtime_request_id.clone();

    // Emit follow-up progress and blocker during the direct user follow-up turn.
    let (_, followup_tok) = harness
        .mcp
        .active_endpoint_for_attempt(&followup_att_id)
        .expect("follow-up MCP token");
    let (_, fp) = mcp_post_json(
        mcp_addr,
        &followup_tok,
        json!({
            "jsonrpc": "2.0",
            "id": 30,
            "method": "tools/call",
            "params": {
                "name": "report_progress",
                "arguments": { "summary": "Follow-up progress note", "tool_call_id": "tc-fp-1" }
            }
        }),
    )
    .await;
    assert_eq!(fp["result"]["isError"], false);
    let (_, fb) = mcp_post_json(
        mcp_addr,
        &followup_tok,
        json!({
            "jsonrpc": "2.0",
            "id": 31,
            "method": "tools/call",
            "params": {
                "name": "report_blocker",
                "arguments": { "reason": "Unrelated follow-up blocker", "tool_call_id": "tc-fb-1" }
            }
        }),
    )
    .await;
    assert_eq!(fb["result"]["isError"], false);
    assert!(fb["result"]["structuredContent"]["delegation_id"].is_null());

    // Even WHILE the direct user follow-up has a pending approval, `read_child_result` for the
    // original `del_a_id` must NOT surface the follow-up's pending approval!
    let read_mid_followup = harness
        .orchestrator
        .mcp_read_child_result(
            &McpAttemptContext {
                provider: "scripted".to_owned(),
                workspace_id: ws_id.clone(),
                profile_id: None,
                pull_request_id: None,
                conversation_id: main_conv_id.clone(),
                conversation_kind: "task_main".to_owned(),
                task_id: Some(task_id.clone()),
                attempt_id: main_att_id.clone(),
            },
            None,
            Some(&del_a_id),
        )
        .unwrap();
    assert_eq!(
        read_mid_followup["pending_requests"]
            .as_array()
            .unwrap()
            .len(),
        0,
        "follow-up pending approval must not leak into original delegation result"
    );

    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-m28-child-a-followup-ok".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: followup_rr_id,
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &child_a_conv,
        &followup_att_id,
        &[AttemptStatus::Completed],
    )
    .await;

    // Verify Child A's delegation record & `task_main` were completely untouched by the user follow-up.
    let main_after_followup = harness
        .threads
        .get_conversation(&GetConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv_id.clone(),
            limit: 100,
            before_item_seq: 0,
        })
        .unwrap();
    assert_eq!(
        main_after_followup.work_requests.len(),
        2,
        "direct user follow-up in child must NEVER wake task_main"
    );
    assert_eq!(
        main_after_followup
            .items
            .iter()
            .filter(|i| i.kind == "child_completed")
            .count(),
        3,
        "direct user follow-up must not post a duplicate child_completed card"
    );
    let del_a_after = main_after_followup
        .delegations
        .iter()
        .find(|d| d.delegation_id == del_a_id)
        .unwrap();
    assert_eq!(del_a_after.settled_at_ms, del_a_record.settled_at_ms);
    assert_eq!(del_a_after.result_summary, del_a_record.result_summary);

    // Verify `read_child_result` for `del_a_id` stays strictly scoped to the delegated request:
    // its assistant message, progress updates, blockers, and checkpoint diff must reflect ONLY
    // the original delegated work, never replaced or polluted by the direct user follow-up!
    let read_res = harness
        .orchestrator
        .mcp_read_child_result(
            &McpAttemptContext {
                provider: "scripted".to_owned(),
                workspace_id: ws_id.clone(),
                profile_id: None,
                pull_request_id: None,
                conversation_id: main_conv_id.clone(),
                conversation_kind: "task_main".to_owned(),
                task_id: Some(task_id.clone()),
                attempt_id: main_att_id,
            },
            None,
            Some(&del_a_id),
        )
        .unwrap();
    assert_eq!(read_res["child_conversation_id"], child_a_conv);
    assert_eq!(read_res["delegation"]["status"], "completed");
    assert_eq!(read_res["total_lines_added"], 2);
    assert_eq!(read_res["checkpoints"][0]["repo_name"], "api");
    let latest_msg = read_res["latest_assistant_message"].as_str().unwrap();
    assert!(
        latest_msg.contains("Child A updated api/child_a.txt"),
        "expected original delegated message, got: {latest_msg}"
    );
    assert!(
        !latest_msg.contains("Handled direct user follow-up"),
        "direct user follow-up message must never replace delegated result: {latest_msg}"
    );
    let progress_list = read_res["progress_updates"].as_array().unwrap();
    assert_eq!(progress_list.len(), 1);
    assert_eq!(progress_list[0]["summary"], "Child A delegated progress");
    assert_eq!(
        read_res["blockers"].as_array().unwrap().len(),
        0,
        "follow-up blocker must not appear in original delegation result"
    );

    harness.mcp.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn m2_8_progress_blocker_retry_and_nonblocking_acquire_repo_write_lock() {
    use devcroft_next_protocol::v1::DelegationStatus;

    let harness = HostHarness::new();
    let mcp_addr = harness.mcp.start().await.expect("start MCP loopback");
    let clone_urls = harness.seed_repos(&["api", "web", "shared"]);

    let (profile_id, scripted_pi) = harness.create_scripted_profile("m28-2");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-m28-ws-2".to_owned(),
            profile_id,
            name: "M2.8 Blocker Lock WS".to_owned(),
            clone_urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;

    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-m28-task-2".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Blockers and dynamic locks".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .unwrap();
    let task_id = task.summary.unwrap().task_id;
    let main_conv_id = task.main_conversation_id.clone();

    let hold_opts = |req_id: &str, text: &str| {
        serde_json::to_string(&ScriptSpec {
            ack_delay_ms: 5,
            requests: vec![ScriptRequest {
                native_request_id: req_id.to_owned(),
                kind: "permission".to_owned(),
                title: format!("Hold {req_id}"),
                detail: String::new(),
                options: vec!["approve".to_owned()],
                duplicate_once: false,
                delay_ms: 0,
            }],
            post_request_chunks: vec![ScriptChunk {
                text: text.to_owned(),
                delay_ms: 0,
            }],
            ..ScriptSpec::default()
        })
        .unwrap()
    };

    // Start `task_main` and delegate two read-only children in batch `b-blk` (so both can run in
    // parallel and exercise `report_progress`, `report_blocker`, and dynamic `acquire_repo_write_lock`).
    let enq_main = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m28-2-main".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv_id.clone(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted".to_owned(),
            effort: String::new(),
            options_json: hold_opts("req-m28-2-main", "Delegated batch b-blk."),
            prompt: "Delegate two children".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let main_att = enq_main.attempt.unwrap().attempt_id;
    let main_snap = wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &main_conv_id,
        &main_att,
        &[AttemptStatus::WaitingForInput],
    )
    .await;
    let main_rr = main_snap.pending_requests[0].runtime_request_id.clone();
    let (_, main_tok) = harness.mcp.active_endpoint_for_attempt(&main_att).unwrap();

    let (_, d1) = mcp_post_json(
        mcp_addr,
        &main_tok,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "delegate_child",
                "arguments": {
                    "title": "Blocked child",
                    "prompt": "Investigate shared",
                    "target_repos": [],
                    "options_json": hold_opts("req-c1", "Waiting on clarification."),
                    "batch_id": "b-blk",
                    "wake_parent": true,
                    "tool_call_id": "tc-blk-1"
                }
            }
        }),
    )
    .await;
    let c1_conv = d1["result"]["structuredContent"]["child_conversation_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let c1_req_id = d1["result"]["structuredContent"]["child_request_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let del1_id = d1["result"]["structuredContent"]["delegation_id"]
        .as_str()
        .unwrap()
        .to_owned();

    let (_, d2) = mcp_post_json(
        mcp_addr,
        &main_tok,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "delegate_child",
                "arguments": {
                    "title": "Sibling child",
                    "prompt": "Inspect web",
                    "target_repos": [],
                    "options_json": hold_opts("req-c2", "Finished inspecting web."),
                    "batch_id": "b-blk",
                    "wake_parent": true,
                    "tool_call_id": "tc-blk-2"
                }
            }
        }),
    )
    .await;
    let c2_conv = d2["result"]["structuredContent"]["child_conversation_id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Release `task_main` so both children admit in parallel.
    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-m28-2-main-ok".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: main_rr,
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &main_conv_id,
        &main_att,
        &[AttemptStatus::Completed],
    )
    .await;

    let wait_child = |cid: String, status: AttemptStatus| {
        let threads = Arc::clone(&harness.threads);
        let ws = ws_id.clone();
        async move {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let snap = threads
                    .get_conversation(&GetConversationRequest {
                        workspace_id: ws.clone(),
                        profile_id: String::new(),
                        conversation_id: cid.clone(),
                        limit: 50,
                        before_item_seq: 0,
                    })
                    .unwrap();
                if snap
                    .attempts
                    .last()
                    .is_some_and(|a| a.status == status as i32)
                {
                    return snap;
                }
                assert!(Instant::now() < deadline);
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        }
    };

    let c1_snap = wait_child(c1_conv.clone(), AttemptStatus::WaitingForInput).await;
    let c2_snap = wait_child(c2_conv.clone(), AttemptStatus::WaitingForInput).await;
    let c1_att = c1_snap.attempts[0].attempt_id.clone();
    let c2_att = c2_snap.attempts[0].attempt_id.clone();
    let c1_rr = c1_snap.pending_requests[0].runtime_request_id.clone();
    let c2_rr = c2_snap.pending_requests[0].runtime_request_id.clone();
    let (_, c1_tok) = harness.mcp.active_endpoint_for_attempt(&c1_att).unwrap();
    let (_, c2_tok) = harness.mcp.active_endpoint_for_attempt(&c2_att).unwrap();

    // 1. `report_progress` NEVER ends the attempt or settles the delegation.
    let (_, prog1) = mcp_post_json(
        mcp_addr,
        &c1_tok,
        json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": {
                "name": "report_progress",
                "arguments": {
                    "summary": "Halfway through shared inspection",
                    "detail": "Checked Cargo.toml",
                    "percent": 50,
                    "tool_call_id": "tc-prog-1"
                }
            }
        }),
    )
    .await;
    assert_eq!(prog1["result"]["isError"], false);
    assert_eq!(prog1["result"]["structuredContent"]["deduplicated"], false);

    // Replay `tc-prog-1` -> deduplicated; conflicting payload -> command_conflict.
    let (_, prog1_dup) = mcp_post_json(
        mcp_addr,
        &c1_tok,
        json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "tools/call",
            "params": {
                "name": "report_progress",
                "arguments": {
                    "summary": "Halfway through shared inspection",
                    "detail": "Checked Cargo.toml",
                    "percent": 50,
                    "tool_call_id": "tc-prog-1"
                }
            }
        }),
    )
    .await;
    assert_eq!(
        prog1_dup["result"]["structuredContent"]["deduplicated"],
        true
    );

    let c1_after_prog = harness
        .threads
        .get_conversation(&GetConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: c1_conv.clone(),
            limit: 50,
            before_item_seq: 0,
        })
        .unwrap();
    assert_eq!(
        c1_after_prog.attempts[0].status,
        AttemptStatus::WaitingForInput as i32
    );
    assert_eq!(
        c1_after_prog.delegations[0].status,
        DelegationStatus::Active as i32
    );

    // 2. Non-blocking `acquire_repo_write_lock`:
    //    Child 1 dynamically claims `shared` -> acquired + baseline checkpoint + blocks SaveFile.
    let (_, acq1) = mcp_post_json(
        mcp_addr,
        &c1_tok,
        json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "tools/call",
            "params": {
                "name": "acquire_repo_write_lock",
                "arguments": { "repo": "shared", "tool_call_id": "tc-lock-1" }
            }
        }),
    )
    .await;
    assert_eq!(acq1["result"]["isError"], false, "acq1: {acq1}");
    assert_eq!(acq1["result"]["structuredContent"]["status"], "acquired");
    assert_eq!(acq1["result"]["structuredContent"]["already_held"], false);
    assert!(
        acq1["result"]["structuredContent"]["before_oid"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    );

    // Conflicting `tool_call_id` targeting `web` -> `command_conflict` without locking `web`!
    let (_, acq_conflict) = mcp_post_json(
        mcp_addr,
        &c1_tok,
        json!({
            "jsonrpc": "2.0",
            "id": 13,
            "method": "tools/call",
            "params": {
                "name": "acquire_repo_write_lock",
                "arguments": { "repo": "web", "tool_call_id": "tc-lock-1" }
            }
        }),
    )
    .await;
    assert_eq!(acq_conflict["result"]["isError"], true);
    assert_eq!(
        acq_conflict["result"]["structuredContent"]["error"]["code"],
        "command_conflict"
    );

    // Second call with new `tool_call_id` on same repo -> already_held = true.
    let (_, acq1_again) = mcp_post_json(
        mcp_addr,
        &c1_tok,
        json!({
            "jsonrpc": "2.0",
            "id": 14,
            "method": "tools/call",
            "params": {
                "name": "acquire_repo_write_lock",
                "arguments": { "repo": "shared", "tool_call_id": "tc-lock-2" }
            }
        }),
    )
    .await;
    assert_eq!(
        acq1_again["result"]["structuredContent"]["status"],
        "acquired"
    );
    assert_eq!(
        acq1_again["result"]["structuredContent"]["already_held"],
        true
    );

    // Child 2 tries to acquire `shared` -> immediately returns non-blocking `locked_by` naming Child 1!
    let (_, acq2_blocked) = mcp_post_json(
        mcp_addr,
        &c2_tok,
        json!({
            "jsonrpc": "2.0",
            "id": 15,
            "method": "tools/call",
            "params": {
                "name": "acquire_repo_write_lock",
                "arguments": { "repo": "shared", "tool_call_id": "tc-c2-lock-1" }
            }
        }),
    )
    .await;
    assert_eq!(acq2_blocked["result"]["isError"], false);
    assert_eq!(
        acq2_blocked["result"]["structuredContent"]["status"],
        "locked_by"
    );
    assert_eq!(
        acq2_blocked["result"]["structuredContent"]["locked_by"]["attempt_id"],
        c1_att
    );
    assert_eq!(
        acq2_blocked["result"]["structuredContent"]["locked_by"]["conversation_id"],
        c1_conv
    );

    // Editor `SaveFile` on `shared` must be rejected while Child 1 holds the dynamic lock!
    let shared_repo = task.repos.iter().find(|r| r.repo_name == "shared").unwrap();
    let save_err = harness
        .content
        .save_file(SaveFileRequest {
            command_id: "cmd-m28-save-blocked".to_owned(),
            file_ref: Some(WorkspaceFileRef {
                workspace_id: ws_id.clone(),
                scope: FileScope::TaskRepo as i32,
                task_id: task_id.clone(),
                workspace_repo_id: shared_repo.workspace_repo_id.clone(),
                rel_path: "README.md".to_owned(),
            }),
            content: b"blocked save\n".to_vec(),
            expected_content_sha256: String::new(),
        })
        .unwrap_err();
    assert!(matches!(save_err, HostError::FailedPrecondition(_)));

    // Simulate a write inside dynamically locked `shared` so settlement captures an `after` checkpoint.
    let shared_dir = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join(&shared_repo.canonical_rel_path);
    fs::write(
        shared_dir.join("dynamic_lock.txt"),
        "edited under dynamic lock\n",
    )
    .unwrap();

    // 3. Child 1 reports a blocker -> marks delegation `blocked`, posts card to `task_main`,
    //    and upserts `delegation_blocker` into Inbox.
    let (_, blk) = mcp_post_json(
        mcp_addr,
        &c1_tok,
        json!({
            "jsonrpc": "2.0",
            "id": 16,
            "method": "tools/call",
            "params": {
                "name": "report_blocker",
                "arguments": {
                    "reason": "Need product decision on schema v2",
                    "suggested_options": ["Keep v1", "Adopt v2"],
                    "tool_call_id": "tc-blk-report"
                }
            }
        }),
    )
    .await;
    assert_eq!(blk["result"]["isError"], false, "blk: {blk}");
    assert_eq!(blk["result"]["structuredContent"]["delegation_id"], del1_id);
    assert_eq!(blk["result"]["structuredContent"]["status"], "blocked");

    // Finish BOTH Child 1 and Child 2 cleanly:
    // - Child 1's dynamically acquired lock on `shared` MUST be released and checkpoint finalized.
    // - Child 1's delegation MUST STAY `blocked` (never overwritten by `completed`)!
    // - `task_main` MUST NOT auto-wake because batch `b-blk` contains a blocked child!
    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-m28-c1-ok".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: c1_rr,
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-m28-c2-ok".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: c2_rr,
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_child(c1_conv.clone(), AttemptStatus::Completed).await;
    wait_child(c2_conv.clone(), AttemptStatus::Completed).await;

    let task_after = harness
        .workspaces
        .get_task(&GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
        })
        .unwrap();
    assert!(
        task_after
            .repos
            .iter()
            .all(|r| r.write_lock_attempt_id.is_empty()),
        "dynamic lock on shared must release on confirmed stop"
    );
    let diff_cp = harness
        .workspaces
        .get_task_diff(&GetTaskDiffRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            mode: TaskDiffMode::AttemptCheckpoint as i32,
            attempt_id: c1_att.clone(),
            workspace_repo_id: shared_repo.workspace_repo_id.clone(),
        })
        .unwrap();
    assert_eq!(diff_cp.repos.len(), 1);
    assert!(diff_cp.repos[0].unified_patch.contains("dynamic_lock.txt"));

    let main_after = harness
        .threads
        .get_conversation(&GetConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv_id.clone(),
            limit: 100,
            before_item_seq: 0,
        })
        .unwrap();
    assert_eq!(
        main_after.work_requests.len(),
        1,
        "blocked batch must NOT auto-wake task_main"
    );
    assert!(main_after.items.iter().any(|i| i.kind == "child_blocker"));
    let del1 = main_after
        .delegations
        .iter()
        .find(|d| d.delegation_id == del1_id)
        .unwrap();
    assert_eq!(del1.status, DelegationStatus::Blocked as i32);

    let inbox_items = harness
        .inbox
        .list(&ListInboxRequest {
            workspace_id: ws_id.clone(),
            unread_only: false,
            include_resolved: false,
            limit: 50,
            before: None,
            global_notifications: false,
        })
        .unwrap()
        .items;
    assert!(
        inbox_items
            .iter()
            .any(|i| i.source_kind == "delegation_blocker" && i.source_id == del1_id),
        "expected delegation_blocker in Inbox, got {inbox_items:?}"
    );

    // 4. Test failure + RetryAttempt on a delegated child: failure must surface in `task_main` +
    //    Inbox without waking, and `RetryAttempt` must resolve the failure Inbox notice and
    //    complete cleanly without firing a stale batch auto-wake!
    let enq_main2 = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m28-2-main-2".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv_id.clone(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted".to_owned(),
            effort: String::new(),
            options_json: hold_opts("req-m28-2-main-2", "Delegated retry test child."),
            prompt: "Delegate child that initially fails".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let main_att2 = enq_main2.attempt.unwrap().attempt_id;
    let main_snap2 = wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &main_conv_id,
        &main_att2,
        &[AttemptStatus::WaitingForInput],
    )
    .await;
    let main_rr2 = main_snap2.pending_requests[0].runtime_request_id.clone();
    let (_, main_tok2) = harness.mcp.active_endpoint_for_attempt(&main_att2).unwrap();

    let fail_on_deny_opts = serde_json::to_string(&ScriptSpec {
        ack_delay_ms: 5,
        requests: vec![ScriptRequest {
            native_request_id: "req-fail-or-pass".to_owned(),
            kind: "permission".to_owned(),
            title: "Retryable child action".to_owned(),
            detail: String::new(),
            options: vec!["approve".to_owned(), "deny".to_owned()],
            duplicate_once: false,
            delay_ms: 0,
        }],
        post_request_chunks: vec![ScriptChunk {
            text: "Succeeded on retry!".to_owned(),
            delay_ms: 0,
        }],
        ..ScriptSpec::default()
    })
    .unwrap();
    let (_, d_retry) = mcp_post_json(
        mcp_addr,
        &main_tok2,
        json!({
            "jsonrpc": "2.0",
            "id": 20,
            "method": "tools/call",
            "params": {
                "name": "delegate_child",
                "arguments": {
                    "title": "Retryable child",
                    "prompt": "Try risky op",
                    "target_repos": ["api"],
                    "options_json": fail_on_deny_opts,
                    "batch_id": "b-retry",
                    "wake_parent": true,
                    "tool_call_id": "tc-del-retry"
                }
            }
        }),
    )
    .await;
    let retry_conv = d_retry["result"]["structuredContent"]["child_conversation_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let retry_req_id = d_retry["result"]["structuredContent"]["child_request_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let retry_del_id = d_retry["result"]["structuredContent"]["delegation_id"]
        .as_str()
        .unwrap()
        .to_owned();

    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-m28-2-main-2-ok".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: main_rr2,
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &main_conv_id,
        &main_att2,
        &[AttemptStatus::Completed],
    )
    .await;

    // Deny attempt 1 -> child fails -> `delegations.status = 'failed'`, Inbox has `delegation_failed`,
    // no wake on `task_main`.
    let r_snap1 = wait_child(retry_conv.clone(), AttemptStatus::WaitingForInput).await;
    let r_rr1 = r_snap1.pending_requests[0].runtime_request_id.clone();
    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-m28-retry-deny".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: r_rr1,
            decision: "deny".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_child(retry_conv.clone(), AttemptStatus::Failed).await;

    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let inbox_failed = harness
            .inbox
            .list(&ListInboxRequest {
                workspace_id: ws_id.clone(),
                unread_only: false,
                include_resolved: false,
                limit: 50,
                before: None,
                global_notifications: false,
            })
            .unwrap()
            .items;
        if inbox_failed
            .iter()
            .any(|i| i.source_kind == "delegation_failed" && i.source_id == retry_del_id)
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for delegation_failed inbox item, got {inbox_failed:?}"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }

    // Retry attempt 2 and approve -> completes cleanly, resolves `delegation_failed`, updates
    // delegation to `completed`, and does NOT fire a stale batch auto-wake!
    let retried = harness
        .threads
        .retry_attempt(RetryAttemptRequest {
            command_id: "cmd-m28-retry-req".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            request_id: retry_req_id,
        })
        .await
        .unwrap();
    let att2_id = retried.attempt.unwrap().attempt_id;
    let r_snap2 = wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &retry_conv,
        &att2_id,
        &[AttemptStatus::WaitingForInput],
    )
    .await;
    let r_rr2 = r_snap2.pending_requests[0].runtime_request_id.clone();
    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-m28-retry-approve".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: r_rr2,
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &retry_conv,
        &att2_id,
        &[AttemptStatus::Completed],
    )
    .await;

    let main_final = harness
        .threads
        .get_conversation(&GetConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv_id.clone(),
            limit: 100,
            before_item_seq: 0,
        })
        .unwrap();
    assert_eq!(
        main_final.work_requests.len(),
        2,
        "retried child must NOT fire a stale batch auto-wake"
    );
    let retried_del = main_final
        .delegations
        .iter()
        .find(|d| d.delegation_id == retry_del_id)
        .unwrap();
    assert_eq!(retried_del.status, DelegationStatus::Completed as i32);

    let inbox_after_retry = harness
        .inbox
        .list(&ListInboxRequest {
            workspace_id: ws_id.clone(),
            unread_only: false,
            include_resolved: false,
            limit: 50,
            before: None,
            global_notifications: false,
        })
        .unwrap()
        .items;
    assert!(
        !inbox_after_retry
            .iter()
            .any(|i| i.source_kind == "delegation_failed" && i.source_id == retry_del_id),
        "delegation_failed inbox item should be resolved after retry"
    );

    // Restart host and verify `delegation_blocker` for `del1_id` is reconciled cleanly,
    // then verify `RetryAttempt` on the settled blocked request (`c1_req_id`) succeeds, starts
    // attempt #2, resolves the old Inbox blocker, and completes without a stale auto-wake,
    // while retrying a normal completed non-blocked request (`c2`) is still rejected!
    let restarted = harness.restart();
    let inbox_restarted = restarted
        .inbox
        .list(&ListInboxRequest {
            workspace_id: ws_id.clone(),
            unread_only: false,
            include_resolved: false,
            limit: 50,
            before: None,
            global_notifications: false,
        })
        .unwrap()
        .items;
    assert!(
        inbox_restarted
            .iter()
            .any(|i| i.source_kind == "delegation_blocker" && i.source_id == del1_id)
    );

    // Retrying normal completed sibling `c2` (not blocked) must still fail with FailedPrecondition.
    let c2_req_id = restarted
        .threads
        .get_conversation(&GetConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: c2_conv,
            limit: 10,
            before_item_seq: 0,
        })
        .unwrap()
        .work_requests[0]
        .request_id
        .clone();
    let non_blocked_err = restarted
        .threads
        .retry_attempt(RetryAttemptRequest {
            command_id: "cmd-m28-retry-non-blocked-completed".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            request_id: c2_req_id,
        })
        .await
        .unwrap_err();
    assert!(matches!(non_blocked_err, HostError::FailedPrecondition(_)));

    // Retrying the exact settled `c1_req_id` linked to the `blocked` delegation MUST succeed!
    let c1_retried = restarted
        .threads
        .retry_attempt(RetryAttemptRequest {
            command_id: "cmd-m28-retry-blocked-c1".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            request_id: c1_req_id,
        })
        .await
        .unwrap();
    let c1_att2 = c1_retried
        .attempt
        .expect("retry of blocked delegation must admit attempt 2");
    assert_eq!(c1_att2.attempt_no, 2);

    // Old `delegation_blocker` Inbox notice is resolved immediately upon retry.
    let inbox_after_blk_retry = restarted
        .inbox
        .list(&ListInboxRequest {
            workspace_id: ws_id.clone(),
            unread_only: false,
            include_resolved: false,
            limit: 50,
            before: None,
            global_notifications: false,
        })
        .unwrap()
        .items;
    assert!(
        !inbox_after_blk_retry
            .iter()
            .any(|i| i.source_kind == "delegation_blocker" && i.source_id == del1_id),
        "delegation_blocker inbox notice must be resolved after retrying blocked child"
    );

    let c1_snap2 = wait_for_attempt_status_in_harness(
        &restarted,
        &ws_id,
        &c1_conv,
        &c1_att2.attempt_id,
        &[AttemptStatus::WaitingForInput],
    )
    .await;
    let c1_rr2 = c1_snap2.pending_requests[0].runtime_request_id.clone();
    restarted
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-m28-c1-retry-approve".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: c1_rr2,
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &restarted,
        &ws_id,
        &c1_conv,
        &c1_att2.attempt_id,
        &[AttemptStatus::Completed],
    )
    .await;

    let main_after_blk_retry = restarted
        .threads
        .get_conversation(&GetConversationRequest {
            workspace_id: ws_id,
            profile_id: String::new(),
            conversation_id: main_conv_id,
            limit: 100,
            before_item_seq: 0,
        })
        .unwrap();
    assert_eq!(
        main_after_blk_retry.work_requests.len(),
        2,
        "retrying blocked child must NOT fire a stale batch auto-wake"
    );
    let del1_final = main_after_blk_retry
        .delegations
        .iter()
        .find(|d| d.delegation_id == del1_id)
        .unwrap();
    assert_eq!(del1_final.status, DelegationStatus::Completed as i32);
    restarted.mcp.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn m2_8_wake_depth_boundary_1_2_3_allowed_4_skipped_with_inbox_notice_and_cleanup_pause() {
    use devcroft_next_protocol::v1::WorkRequestSource;

    let harness = HostHarness::new();
    let mcp_addr = harness.mcp.start().await.expect("start MCP loopback");
    let clone_urls = harness.seed_repos(&["api"]);

    let (profile_id, scripted_pi) = harness.create_scripted_profile("m28-3");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-m28-ws-3".to_owned(),
            profile_id,
            name: "M2.8 Wake Depth WS".to_owned(),
            clone_urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;

    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-m28-task-3".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Wake depth boundary".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .unwrap();
    let _task_id = task.summary.unwrap().task_id;
    let main_conv_id = task.main_conversation_id.clone();

    let hold_main_spec = |step: usize| {
        json!({
            "script_spec": ScriptSpec {
                ack_delay_ms: 5,
                requests: vec![ScriptRequest {
                    native_request_id: format!("req-wake-hold-{step}"),
                    kind: "permission".to_owned(),
                    title: format!("Hold main depth {step}"),
                    detail: String::new(),
                    options: vec!["approve".to_owned()],
                    duplicate_once: false,
                    delay_ms: 0,
                }],
                post_request_chunks: vec![ScriptChunk {
                    text: format!("Main depth {step} done"),
                    delay_ms: 0,
                }],
                ..ScriptSpec::default()
            }
        })
    };
    // Chain `next_wake_options` so depths 0 -> 1 -> 2 -> 3 each pause on a permission request
    // while delegating the next child batch via live MCP.
    let mut chained_opts = hold_main_spec(3);
    for step in (0..3).rev() {
        let mut obj = hold_main_spec(step);
        obj["next_wake_options"] = chained_opts;
        chained_opts = obj;
    }

    let fast_child_opts = serde_json::to_string(&ScriptSpec {
        ack_delay_ms: 5,
        chunks: vec![ScriptChunk {
            text: "Quick child step complete".to_owned(),
            delay_ms: 0,
        }],
        ..ScriptSpec::default()
    })
    .unwrap();

    harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m28-depth-0".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv_id.clone(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted".to_owned(),
            effort: String::new(),
            options_json: chained_opts.to_string(),
            prompt: "Start chained delegation".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();

    let mut last_child_conv = String::new();
    for depth in 0..=3 {
        // Wait for `task_main` work_request at `depth` to reach `WaitingForInput`.
        let deadline = Instant::now() + Duration::from_secs(5);
        let snap = loop {
            let s = harness
                .threads
                .get_conversation(&GetConversationRequest {
                    workspace_id: ws_id.clone(),
                    profile_id: String::new(),
                    conversation_id: main_conv_id.clone(),
                    limit: 100,
                    before_item_seq: 0,
                })
                .unwrap();
            if s.work_requests.len() == depth + 1
                && s.attempts.len() == depth + 1
                && s.attempts[depth].status == AttemptStatus::WaitingForInput as i32
            {
                break s;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for main depth {depth}, requests={:?}, attempts={:?}",
                s.work_requests,
                s.attempts
            );
            tokio::time::sleep(Duration::from_millis(15)).await;
        };
        assert_eq!(snap.work_requests[depth].wake_depth, depth as i32);
        if depth == 0 {
            assert_eq!(
                snap.work_requests[depth].source_kind,
                WorkRequestSource::User as i32
            );
        } else {
            assert_eq!(
                snap.work_requests[depth].source_kind,
                WorkRequestSource::ChildCompletionWake as i32
            );
        }

        let att_id = snap.attempts[depth].attempt_id.clone();
        let rr_id = snap.pending_requests[0].runtime_request_id.clone();
        let (_, tok) = harness.mcp.active_endpoint_for_attempt(&att_id).unwrap();

        // Delegate one child with `wake_parent = true` at this depth.
        let (_, del) = mcp_post_json(
            mcp_addr,
            &tok,
            json!({
                "jsonrpc": "2.0",
                "id": 100 + depth,
                "method": "tools/call",
                "params": {
                    "name": "delegate_child",
                    "arguments": {
                        "title": format!("Depth {depth} child"),
                        "prompt": format!("Work at depth {depth}"),
                        "target_repos": ["api"],
                        "options_json": fast_child_opts,
                        "batch_id": format!("batch-depth-{depth}"),
                        "wake_parent": true,
                        "tool_call_id": format!("tc-depth-{depth}")
                    }
                }
            }),
        )
        .await;
        assert_eq!(del["result"]["isError"], false, "depth {depth} del: {del}");
        last_child_conv = del["result"]["structuredContent"]["child_conversation_id"]
            .as_str()
            .unwrap()
            .to_owned();

        // Finish main turn -> child runs & settles -> depths 0/1/2 enqueue wakes 1/2/3;
        // depth 3 child completion hits `next_wake_depth = 4 > 3` and skips waking!
        harness
            .threads
            .answer_request(AnswerRequestRequest {
                command_id: format!("cmd-m28-depth-approve-{depth}"),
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
            &main_conv_id,
            &att_id,
            &[AttemptStatus::Completed],
        )
        .await;
    }

    // Wait for the depth-3 child to complete.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let s = harness
            .threads
            .get_conversation(&GetConversationRequest {
                workspace_id: ws_id.clone(),
                profile_id: String::new(),
                conversation_id: last_child_conv.clone(),
                limit: 50,
                before_item_seq: 0,
            })
            .unwrap();
        if s.attempts
            .last()
            .is_some_and(|a| a.status == AttemptStatus::Completed as i32)
        {
            break;
        }
        assert!(Instant::now() < deadline, "depth-3 child did not finish");
        tokio::time::sleep(Duration::from_millis(15)).await;
    }

    // Allow a brief window to ensure no 4th wake is scheduled.
    tokio::time::sleep(Duration::from_millis(80)).await;

    let main_final = harness
        .threads
        .get_conversation(&GetConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv_id.clone(),
            limit: 100,
            before_item_seq: 0,
        })
        .unwrap();
    // Exactly 4 work_requests total: depth 0 (user) + depths 1, 2, 3 (auto wakes). NO depth 4!
    assert_eq!(main_final.work_requests.len(), 4);
    assert_eq!(
        main_final
            .work_requests
            .iter()
            .map(|r| r.wake_depth)
            .collect::<Vec<_>>(),
        vec![0, 1, 2, 3]
    );
    assert!(
        main_final
            .items
            .iter()
            .any(|i| i.kind == "wake_limit_reached"
                && i.content == "Children finished — automatic wake limit reached; review in Main"),
        "expected wake_limit_reached card in task_main, got {:?}",
        main_final.items
    );

    let inbox_items = harness
        .inbox
        .list(&ListInboxRequest {
            workspace_id: ws_id.clone(),
            unread_only: false,
            include_resolved: false,
            limit: 50,
            before: None,
            global_notifications: false,
        })
        .unwrap()
        .items;
    assert!(
        inbox_items.iter().any(|i| {
            i.source_kind == "wake_limit_reached"
                && i.title == "Children finished — automatic wake limit reached; review in Main"
        }),
        "expected wake_limit_reached Inbox notice, got {inbox_items:?}"
    );

    // Cleanup-phase pause: verify a `wake_parent = 1` child settling while `tasks.cleanup_phase != 'active'`
    // NEVER enqueues a parent wake inside the settlement transaction!
    let task2 = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-m28-task-cleanup-wake".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Cleanup pause wake".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .unwrap();
    let t2_id = task2.summary.unwrap().task_id;
    let t2_main = task2.main_conversation_id;
    let t2_enq = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m28-t2-main".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: t2_main.clone(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted".to_owned(),
            effort: String::new(),
            options_json: hold_main_spec(99).to_string(),
            prompt: "Delegate child for cleanup pause test".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let t2_att = t2_enq.attempt.unwrap().attempt_id;
    let t2_snap = wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &t2_main,
        &t2_att,
        &[AttemptStatus::WaitingForInput],
    )
    .await;
    let t2_rr = t2_snap.pending_requests[0].runtime_request_id.clone();
    let (_, t2_tok) = harness.mcp.active_endpoint_for_attempt(&t2_att).unwrap();
    let t2_child_opts = serde_json::to_string(&ScriptSpec {
        ack_delay_ms: 5,
        requests: vec![ScriptRequest {
            native_request_id: "req-t2-child".to_owned(),
            kind: "permission".to_owned(),
            title: "Hold t2 child".to_owned(),
            detail: String::new(),
            options: vec!["approve".to_owned()],
            duplicate_once: false,
            delay_ms: 0,
        }],
        post_request_chunks: vec![ScriptChunk {
            text: "t2 child done".to_owned(),
            delay_ms: 0,
        }],
        ..ScriptSpec::default()
    })
    .unwrap();
    let (_, t2_del) = mcp_post_json(
        mcp_addr,
        &t2_tok,
        json!({
            "jsonrpc": "2.0",
            "id": 200,
            "method": "tools/call",
            "params": {
                "name": "delegate_child",
                "arguments": {
                    "title": "Cleanup race child",
                    "prompt": "Hold then finish during confirming",
                    "target_repos": ["api"],
                    "options_json": t2_child_opts,
                    "batch_id": "b-cleanup",
                    "wake_parent": true,
                    "tool_call_id": "tc-cleanup-1"
                }
            }
        }),
    )
    .await;
    let t2_child_conv = t2_del["result"]["structuredContent"]["child_conversation_id"]
        .as_str()
        .unwrap()
        .to_owned();

    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-m28-t2-main-ok".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: t2_rr,
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &t2_main,
        &t2_att,
        &[AttemptStatus::Completed],
    )
    .await;

    // Wait for t2 child to reach WaitingForInput.
    let deadline = Instant::now() + Duration::from_secs(5);
    let t2_c_snap = loop {
        let s = harness
            .threads
            .get_conversation(&GetConversationRequest {
                workspace_id: ws_id.clone(),
                profile_id: String::new(),
                conversation_id: t2_child_conv.clone(),
                limit: 50,
                before_item_seq: 0,
            })
            .unwrap();
        if s.attempts
            .last()
            .is_some_and(|a| a.status == AttemptStatus::WaitingForInput as i32)
        {
            break s;
        }
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(15)).await;
    };
    let t2_c_rr = t2_c_snap.pending_requests[0].runtime_request_id.clone();

    // Simulate task entering `confirming` cleanup right before the child settles.
    let ws_db = harness.registry.open(&ws_id).unwrap();
    ws_db
        .with_tx(|tx| {
            tx.execute(
                "UPDATE tasks SET cleanup_op = 'archive', cleanup_phase = 'confirming' WHERE task_id = ?1",
                rusqlite::params![t2_id],
            )?;
            Ok(())
        })
        .unwrap();

    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-m28-t2-child-ok".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: t2_c_rr,
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    let t2_c_att = t2_c_snap.attempts[0].attempt_id.clone();
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &t2_child_conv,
        &t2_c_att,
        &[AttemptStatus::Completed],
    )
    .await;
    tokio::time::sleep(Duration::from_millis(60)).await;

    let t2_main_final = harness
        .threads
        .get_conversation(&GetConversationRequest {
            workspace_id: ws_id,
            profile_id: String::new(),
            conversation_id: t2_main,
            limit: 50,
            before_item_seq: 0,
        })
        .unwrap();
    assert_eq!(
        t2_main_final.work_requests.len(),
        1,
        "cleanup_phase != 'active' must prevent automatic parent wake-up"
    );
    harness.mcp.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn m2_8_review_nonblocking_acquire_repo_lock_during_occupied_checkout_io() {
    let harness = HostHarness::new();
    let mcp_addr = harness.mcp.start().await.expect("start MCP loopback");
    let clone_urls = harness.seed_repos(&["api", "web", "shared"]);
    let (profile_id, scripted_pi) = harness.create_scripted_profile("m28-nonblocking");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-m28-nb-ws".to_owned(),
            profile_id,
            name: "M2.8 Nonblocking Lock WS".to_owned(),
            clone_urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;

    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-m28-nb-task".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Nonblocking checkout_io_lock".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .unwrap();
    let task_id = task.summary.unwrap().task_id;
    let shared_repo_id = task
        .repos
        .iter()
        .find(|r| r.repo_name == "shared")
        .unwrap()
        .workspace_repo_id
        .clone();

    let hold_opts = |req_id: &str| {
        serde_json::to_string(&ScriptSpec {
            ack_delay_ms: 5,
            requests: vec![ScriptRequest {
                native_request_id: req_id.to_owned(),
                kind: "permission".to_owned(),
                title: format!("Hold {req_id}"),
                detail: String::new(),
                options: vec!["approve".to_owned()],
                duplicate_once: false,
                delay_ms: 0,
            }],
            ..ScriptSpec::default()
        })
        .unwrap()
    };

    // Spawn two direct `task_child` threads: Child 1 holds `shared`; Child 2 starts read-only.
    let c1_conv = harness
        .threads
        .create_conversation(CreateConversationRequest {
            command_id: "cmd-m28-nb-c1".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            task_id: task_id.clone(),
            parent_conversation_id: task.main_conversation_id.clone(),
            pull_request_id: String::new(),
            kind: ConversationKind::TaskChild as i32,
            title: "Writer on shared".to_owned(),
            provider_instance_id: scripted_pi.clone(),
        })
        .unwrap()
        .summary
        .unwrap()
        .conversation_id;
    let c2_conv = harness
        .threads
        .create_conversation(CreateConversationRequest {
            command_id: "cmd-m28-nb-c2".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            task_id: task_id.clone(),
            parent_conversation_id: task.main_conversation_id.clone(),
            pull_request_id: String::new(),
            kind: ConversationKind::TaskChild as i32,
            title: "Challenger".to_owned(),
            provider_instance_id: scripted_pi.clone(),
        })
        .unwrap()
        .summary
        .unwrap()
        .conversation_id;

    let enq1 = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m28-nb-enq1".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: c1_conv.clone(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted".to_owned(),
            effort: String::new(),
            options_json: hold_opts("req-nb-1"),
            prompt: "Edit shared".to_owned(),
            target_repos: vec!["shared".to_owned()],
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let att1_id = enq1.attempt.unwrap().attempt_id;
    let snap1 = wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &c1_conv,
        &att1_id,
        &[AttemptStatus::WaitingForInput],
    )
    .await;
    let rr1_id = snap1.pending_requests[0].runtime_request_id.clone();

    let enq2 = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m28-nb-enq2".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: c2_conv.clone(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted".to_owned(),
            effort: String::new(),
            options_json: hold_opts("req-nb-2"),
            prompt: "Inspect and try lock".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let att2_id = enq2.attempt.unwrap().attempt_id;
    let snap2 = wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &c2_conv,
        &att2_id,
        &[AttemptStatus::WaitingForInput],
    )
    .await;
    let rr2_id = snap2.pending_requests[0].runtime_request_id.clone();
    let (_, tok2) = harness.mcp.active_endpoint_for_attempt(&att2_id).unwrap();

    // 1. Hold `shared`'s checkout I/O mutex (simulating Child 1 running slow Git checkpoint
    //    finalization during settlement while still holding `write_lock_attempt_id = att1_id`).
    //    `acquire_repo_write_lock("shared")` from Child 2 MUST return IMMEDIATELY BEFORE the
    //    mutex is released with `status = "locked_by"` naming Child 1!
    let repo_mutex = harness
        .checkout_io_locks
        .repo_io_mutexes(&ws_id, &task_id, std::slice::from_ref(&shared_repo_id))
        .into_iter()
        .next()
        .unwrap();
    let guard = repo_mutex.lock().unwrap();
    let (_, locked_resp) = tokio::time::timeout(
        Duration::from_secs(1),
        mcp_post_json(
            mcp_addr,
            &tok2,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "acquire_repo_write_lock",
                    "arguments": { "repo": "shared", "tool_call_id": "tc-nb-while-settling" }
                }
            }),
        ),
    )
    .await
    .expect("acquire_repo_write_lock must return immediately while checkout_io_lock is held");
    assert_eq!(locked_resp["result"]["isError"], false);
    assert_eq!(
        locked_resp["result"]["structuredContent"]["status"],
        "locked_by"
    );
    assert_eq!(
        locked_resp["result"]["structuredContent"]["locked_by"]["attempt_id"],
        att1_id
    );
    assert_eq!(
        locked_resp["result"]["structuredContent"]["locked_by"]["conversation_id"],
        c1_conv
    );
    drop(guard);

    // 2. Finish Child 1 so `shared` is unlocked (`write_lock_attempt_id IS NULL`), then hold the
    //    checkout I/O mutex again (simulating an in-progress `SaveFile` or admission). Calling
    //    `acquire_repo_write_lock("shared")` from Child 2 MUST still return IMMEDIATELY before the
    //    mutex is released with `status = "busy"`!
    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-m28-nb-ok1".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: rr1_id,
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &c1_conv,
        &att1_id,
        &[AttemptStatus::Completed],
    )
    .await;

    let guard2 = repo_mutex.lock().unwrap();
    let (_, busy_resp) = tokio::time::timeout(
        Duration::from_secs(1),
        mcp_post_json(
            mcp_addr,
            &tok2,
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "acquire_repo_write_lock",
                    "arguments": { "repo": "shared", "tool_call_id": "tc-nb-while-savefile" }
                }
            }),
        ),
    )
    .await
    .expect("acquire_repo_write_lock must return busy immediately while checkout_io_lock is held");
    assert_eq!(busy_resp["result"]["isError"], false);
    assert_eq!(busy_resp["result"]["structuredContent"]["status"], "busy");
    drop(guard2);

    // 3. Once the checkout I/O mutex is free, a fresh call acquires `shared` cleanly.
    let (_, acq_resp) = mcp_post_json(
        mcp_addr,
        &tok2,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "acquire_repo_write_lock",
                "arguments": { "repo": "shared", "tool_call_id": "tc-nb-after-release" }
            }
        }),
    )
    .await;
    assert_eq!(acq_resp["result"]["isError"], false);
    assert_eq!(
        acq_resp["result"]["structuredContent"]["status"],
        "acquired"
    );

    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-m28-nb-ok2".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: rr2_id,
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &c2_conv,
        &att2_id,
        &[AttemptStatus::Completed],
    )
    .await;
    harness.mcp.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn m2_8_review_inbox_reconciles_delegation_failed_and_wake_limit_after_crash() {
    let harness = HostHarness::new();
    let mcp_addr = harness.mcp.start().await.expect("start MCP loopback");
    let clone_urls = harness.seed_repos(&["api"]);
    let (profile_id, scripted_pi) = harness.create_scripted_profile("m28-reconcile");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-m28-rec-ws".to_owned(),
            profile_id,
            name: "M2.8 Reconcile WS".to_owned(),
            clone_urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;

    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-m28-rec-task".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Crash reconciliation for failure and wake limit".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .unwrap();
    let task_id = task.summary.unwrap().task_id;
    let main_conv_id = task.main_conversation_id.clone();

    let hold_main = serde_json::to_string(&ScriptSpec {
        ack_delay_ms: 5,
        requests: vec![ScriptRequest {
            native_request_id: "req-rec-main".to_owned(),
            kind: "permission".to_owned(),
            title: "Hold main".to_owned(),
            detail: String::new(),
            options: vec!["approve".to_owned()],
            duplicate_once: false,
            delay_ms: 0,
        }],
        ..ScriptSpec::default()
    })
    .unwrap();
    let enq_main = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m28-rec-main-1".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv_id.clone(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted".to_owned(),
            effort: String::new(),
            options_json: hold_main,
            prompt: "Delegate failing child".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let main_att = enq_main.attempt.unwrap().attempt_id;
    let main_snap = wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &main_conv_id,
        &main_att,
        &[AttemptStatus::WaitingForInput],
    )
    .await;
    let main_rr = main_snap.pending_requests[0].runtime_request_id.clone();
    let (_, main_tok) = harness.mcp.active_endpoint_for_attempt(&main_att).unwrap();

    // Delegate a child that fails on attempt 1 (via fail_message) so `delegations.status = 'failed'`.
    let fail_child_opts = serde_json::to_string(&ScriptSpec {
        ack_delay_ms: 5,
        fail_message: Some("simulated child crash".to_owned()),
        ..ScriptSpec::default()
    })
    .unwrap();
    let (_, del_fail) = mcp_post_json(
        mcp_addr,
        &main_tok,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "delegate_child",
                "arguments": {
                    "title": "Failing child",
                    "prompt": "Trigger failure",
                    "target_repos": ["api"],
                    "options_json": fail_child_opts,
                    "batch_id": "b-rec-fail",
                    "wake_parent": true,
                    "tool_call_id": "tc-rec-fail"
                }
            }
        }),
    )
    .await;
    let fail_child_conv = del_fail["result"]["structuredContent"]["child_conversation_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let fail_req_id = del_fail["result"]["structuredContent"]["child_request_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let fail_del_id = del_fail["result"]["structuredContent"]["delegation_id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Release `task_main` and wait for the delegated child to settle as Failed.
    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-m28-rec-main-ok".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: main_rr,
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &main_conv_id,
        &main_att,
        &[AttemptStatus::Completed],
    )
    .await;

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let s = harness
            .threads
            .get_conversation(&GetConversationRequest {
                workspace_id: ws_id.clone(),
                profile_id: String::new(),
                conversation_id: fail_child_conv.clone(),
                limit: 50,
                before_item_seq: 0,
            })
            .unwrap();
        if s.attempts
            .last()
            .is_some_and(|a| a.status == AttemptStatus::Failed as i32)
        {
            break;
        }
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(15)).await;
    }

    // Also persist a durable `wake_limit_reached` timeline item in `task_main` (as written by
    // depth-4 suppression inside the workspace settlement transaction) WITHOUT projecting it to
    // `host.db.inbox_items`, and DELETE `delegation_failed` from `host.db.inbox_items` —
    // simulating a crash right between the `workspace.db` commit and the `host.db` Inbox upsert!
    let ws_db = harness.registry.open(&ws_id).unwrap();
    ws_db
        .with_tx(|tx| {
            let next_seq: i64 = tx.query_row(
                "SELECT COALESCE(MAX(item_seq), 0) + 1 FROM timeline_items WHERE conversation_id = ?1",
                rusqlite::params![main_conv_id],
                |r| r.get(0),
            )?;
            tx.execute(
                "INSERT INTO timeline_items (
                     item_id, conversation_id, item_seq, role, kind, content,
                     anchors_json, attempt_id, metadata_json, created_at_ms
                 ) VALUES ('item-wake-lim-crash', ?1, ?2, 'system', 'wake_limit_reached',
                           'Children finished — automatic wake limit reached; review in Main',
                           '[]', NULL, ?3, 1700000000000)",
                rusqlite::params![
                    main_conv_id,
                    next_seq,
                    json!({
                        "batch_id": "b-wake-4",
                        "wake_depth": 4,
                        "max_wake_depth": 3,
                        "body": "Batch `b-wake-4` finished after reaching max wake depth.",
                    })
                    .to_string(),
                ],
            )?;
            Ok(())
        })
        .unwrap();
    harness
        .host_db
        .with_tx(|tx| {
            tx.execute(
                "DELETE FROM inbox_items WHERE source_kind IN ('delegation_failed', 'wake_limit_reached')",
                [],
            )?;
            Ok(())
        })
        .unwrap();

    // Restart #1: startup Inbox reconciliation MUST recreate BOTH `delegation_failed` AND
    // `wake_limit_reached` from durable `workspace.db` truth!
    let restarted1 = harness.restart();
    let inbox1 = restarted1
        .inbox
        .list(&ListInboxRequest {
            workspace_id: ws_id.clone(),
            unread_only: false,
            include_resolved: false,
            limit: 50,
            before: None,
            global_notifications: false,
        })
        .unwrap()
        .items;
    assert!(
        inbox1
            .iter()
            .any(|i| i.source_kind == "delegation_failed" && i.source_id == fail_del_id),
        "reconcile_on_startup must recreate missing delegation_failed notice, got {inbox1:?}"
    );
    let expected_wake_source_id = format!("{task_id}:b-wake-4");
    assert!(
        inbox1.iter().any(|i| {
            i.source_kind == "wake_limit_reached"
                && i.source_id == expected_wake_source_id
                && i.title == "Children finished — automatic wake limit reached; review in Main"
        }),
        "reconcile_on_startup must recreate missing wake_limit_reached notice, got {inbox1:?}"
    );

    // Retry the failed child (switch its script options to succeed on attempt 2 so `delegations.status`
    // moves out of `failed`), then simulate a crash after retry committed BEFORE resolving the old
    // `delegation_failed` Inbox item by re-opening `resolved_at_ms = NULL` in `host.db`.
    let ws_db1 = restarted1.registry.open(&ws_id).unwrap();
    ws_db1
        .with_tx(|tx| {
            tx.execute(
                "UPDATE work_requests SET options_json = ?1 WHERE request_id = ?2",
                rusqlite::params![
                    serde_json::to_string(&ScriptSpec {
                        ack_delay_ms: 5,
                        chunks: vec![ScriptChunk {
                            text: "Recovered on retry".to_owned(),
                            delay_ms: 0,
                        }],
                        ..ScriptSpec::default()
                    })
                    .unwrap(),
                    fail_req_id
                ],
            )?;
            Ok(())
        })
        .unwrap();
    let retried = restarted1
        .threads
        .retry_attempt(RetryAttemptRequest {
            command_id: "cmd-m28-rec-retry".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            request_id: fail_req_id,
        })
        .await
        .unwrap();
    let att2_id = retried.attempt.unwrap().attempt_id;
    wait_for_attempt_status_in_harness(
        &restarted1,
        &ws_id,
        &fail_child_conv,
        &att2_id,
        &[AttemptStatus::Completed],
    )
    .await;

    // Simulate crash that left the obsolete `delegation_failed` row unresolved in `host.db`.
    restarted1
        .host_db
        .with_tx(|tx| {
            tx.execute(
                "UPDATE inbox_items SET resolved_at_ms = NULL
                 WHERE source_kind = 'delegation_failed' AND source_id = ?1",
                rusqlite::params![fail_del_id],
            )?;
            Ok(())
        })
        .unwrap();

    // Also send a new user prompt in `task_main`, then simulate crash leaving `wake_limit_reached`
    // unresolved in `host.db` so reconciliation proves it resolves obsolete wake-limit notices too!
    let next_user = restarted1
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m28-rec-main-user-after-limit".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv_id.clone(),
            provider_instance_id: scripted_pi,
            model: "scripted".to_owned(),
            effort: String::new(),
            options_json: serde_json::to_string(&ScriptSpec {
                ack_delay_ms: 5,
                chunks: vec![ScriptChunk {
                    text: "Reviewed in Main".to_owned(),
                    delay_ms: 0,
                }],
                ..ScriptSpec::default()
            })
            .unwrap(),
            prompt: "Thanks, continuing from Main".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let next_att = next_user.attempt.unwrap().attempt_id;
    wait_for_attempt_status_in_harness(
        &restarted1,
        &ws_id,
        &main_conv_id,
        &next_att,
        &[AttemptStatus::Completed],
    )
    .await;

    restarted1
        .host_db
        .with_tx(|tx| {
            tx.execute(
                "UPDATE inbox_items SET resolved_at_ms = NULL
                 WHERE source_kind = 'wake_limit_reached' AND source_id = ?1",
                rusqlite::params![expected_wake_source_id],
            )?;
            Ok(())
        })
        .unwrap();

    // Restart #2: reconciliation MUST resolve BOTH the obsolete `delegation_failed` AND
    // the superseded `wake_limit_reached` Inbox items!
    let restarted2 = restarted1.restart();
    let inbox2 = restarted2
        .inbox
        .list(&ListInboxRequest {
            workspace_id: ws_id,
            unread_only: false,
            include_resolved: false,
            limit: 50,
            before: None,
            global_notifications: false,
        })
        .unwrap()
        .items;
    assert!(
        !inbox2
            .iter()
            .any(|i| i.source_kind == "delegation_failed" && i.source_id == fail_del_id),
        "reconcile_on_startup must resolve stale delegation_failed notice, got {inbox2:?}"
    );
    assert!(
        !inbox2.iter().any(
            |i| i.source_kind == "wake_limit_reached" && i.source_id == expected_wake_source_id
        ),
        "reconcile_on_startup must resolve superseded wake_limit_reached notice, got {inbox2:?}"
    );
    restarted2.mcp.shutdown();
}

#[tokio::test]
async fn m2_9_pinning_matrix_locked_clean_manual_and_dirty_trees() {
    let harness = HostHarness::new();
    let mcp_addr = harness.mcp.start().await.unwrap();
    let urls = harness.seed_repos(&["api", "web", "shared"]);
    let (profile_id, scripted_pi) = create_scripted_profile(&harness);

    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-m29-pin-ws".to_owned(),
            profile_id,
            name: "M2.9 Pinning WS".to_owned(),
            clone_urls: urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-m29-pin-task".to_owned(),
            workspace_id: ws_id.clone(),
            title: "M2.9 Pinning Matrix Task".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .unwrap();
    let task_id = task.summary.unwrap().task_id;
    let main_conv_id = task.main_conversation_id;
    let api_id = task
        .repos
        .iter()
        .find(|r| r.repo_name == "api")
        .unwrap()
        .workspace_repo_id
        .clone();
    let web_id = task
        .repos
        .iter()
        .find(|r| r.repo_name == "web")
        .unwrap()
        .workspace_repo_id
        .clone();
    let shared_id = task
        .repos
        .iter()
        .find(|r| r.repo_name == "shared")
        .unwrap()
        .workspace_repo_id
        .clone();

    let task_root = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("tasks")
        .join(&task_id);
    let api_dir = task_root.join("repos/api");
    let web_dir = task_root.join("repos/web");
    let shared_dir = task_root.join("repos/shared");

    // 1. Complete a canonical checkpoint in `api` via `task_main`.
    let cp1_enq = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m29-pin-cp1".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv_id.clone(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted".to_owned(),
            effort: String::new(),
            options_json: serde_json::to_string(&ScriptSpec {
                ack_delay_ms: 5,
                chunks: vec![ScriptChunk {
                    text: "Wrote api checkpoint".to_owned(),
                    delay_ms: 0,
                }],
                write_files: vec![ScriptFileWrite {
                    rel_path: "api/checkpointed.txt".to_owned(),
                    content: "checkpointed-v1\n".to_owned(),
                }],
                ..ScriptSpec::default()
            })
            .unwrap(),
            prompt: "Write api checkpoint".to_owned(),
            target_repos: vec!["api".to_owned()],
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let cp1_att = cp1_enq.attempt.unwrap().attempt_id;
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &main_conv_id,
        &cp1_att,
        &[AttemptStatus::Completed],
    )
    .await;
    let task_after_cp1 = harness
        .workspaces
        .get_task(&GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
        })
        .unwrap();
    let api_cp1_oid = task_after_cp1
        .repos
        .iter()
        .find(|r| r.repo_name == "api")
        .unwrap()
        .latest_checkpoint_oid
        .clone();
    assert!(!api_cp1_oid.is_empty());

    // 2. Lock `api` with an active paused attempt AND write a half-written file into `api` while
    //    locked — review pinning MUST NEVER inspect live `api`!
    let lock_child = harness
        .threads
        .create_conversation(CreateConversationRequest {
            command_id: "cmd-m29-pin-child".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            task_id: task_id.clone(),
            parent_conversation_id: main_conv_id.clone(),
            pull_request_id: String::new(),
            kind: ConversationKind::TaskChild as i32,
            title: "Hold api lock".to_owned(),
            provider_instance_id: scripted_pi.clone(),
        })
        .unwrap()
        .summary
        .unwrap()
        .conversation_id;
    let lock_enq = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m29-pin-lock-api".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: lock_child.clone(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted".to_owned(),
            effort: String::new(),
            options_json: serde_json::to_string(&ScriptSpec {
                ack_delay_ms: 5,
                requests: vec![ScriptRequest {
                    native_request_id: "hold-api".to_owned(),
                    kind: "permission".to_owned(),
                    title: "Hold api".to_owned(),
                    detail: "Keep api locked during review pin".to_owned(),
                    options: vec!["approve".to_owned()],
                    duplicate_once: false,
                    delay_ms: 0,
                }],
                ..ScriptSpec::default()
            })
            .unwrap(),
            prompt: "Hold api lock".to_owned(),
            target_repos: vec!["api".to_owned()],
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let lock_att = lock_enq.attempt.unwrap().attempt_id;
    let lock_snap = wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &lock_child,
        &lock_att,
        &[AttemptStatus::WaitingForInput],
    )
    .await;
    let lock_rr = lock_snap.pending_requests[0].runtime_request_id.clone();
    fs::write(api_dir.join("HALF_WRITTEN.txt"), "do-not-snapshot-me\n").unwrap();

    // 3. In idle `web`: make a clean manual git commit (`HEAD != base_oid`, clean working tree).
    fs::write(web_dir.join("manual_commit.txt"), "clean-manual-commit\n").unwrap();
    git_in(&web_dir, &["add", "manual_commit.txt"]);
    git_in(&web_dir, &["commit", "-m", "manual terminal commit"]);
    let web_manual_head = git_in(&web_dir, &["rev-parse", "HEAD"]);

    // 4. In idle `shared`: make dirty manual edits (tracked modification + untracked file).
    fs::write(
        shared_dir.join("README.md"),
        "# shared\ndirty-manual-edit\n",
    )
    .unwrap();
    fs::write(
        shared_dir.join("untracked_note.txt"),
        "untracked-manual-file\n",
    )
    .unwrap();

    // 5. Call StartReview RPC (plus verify idempotency & conflict!).
    let started = harness
        .threads
        .start_review(StartReviewRequest {
            command_id: "cmd-m29-start-review-1".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            prompt: "Verify pinned matrix".to_owned(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted".to_owned(),
            effort: "high".to_owned(),
            target_repos: Vec::new(),
        })
        .await
        .unwrap();
    assert!(!started.deduplicated);
    let rev_snap = started.conversation.expect("review snapshot");
    let rev_summary = rev_snap.summary.expect("review summary");
    let rev_conv_id = rev_summary.conversation_id.clone();
    assert_eq!(rev_summary.kind, ConversationKind::TaskReview as i32);

    // Idempotent replay with same command_id returns deduplicated = true.
    let replayed = harness
        .threads
        .start_review(StartReviewRequest {
            command_id: "cmd-m29-start-review-1".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            prompt: "Verify pinned matrix".to_owned(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted".to_owned(),
            effort: "high".to_owned(),
            target_repos: Vec::new(),
        })
        .await
        .unwrap();
    assert!(replayed.deduplicated);
    assert_eq!(
        replayed
            .conversation
            .unwrap()
            .summary
            .unwrap()
            .conversation_id,
        rev_conv_id
    );

    // Same command_id with different prompt returns CommandConflict.
    let conflict = harness
        .threads
        .start_review(StartReviewRequest {
            command_id: "cmd-m29-start-review-1".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            prompt: "Different prompt".to_owned(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted".to_owned(),
            effort: "high".to_owned(),
            target_repos: Vec::new(),
        })
        .await
        .unwrap_err();
    assert!(matches!(conflict, HostError::CommandConflict(_)));

    // Inspect `pinned_refs_json` manifest across all 3 repos.
    let manifest: serde_json::Value = serde_json::from_str(&rev_summary.pinned_refs_json).unwrap();
    let api_pin = &manifest[&api_id];
    assert_eq!(api_pin["repo_name"], "api");
    assert_eq!(api_pin["pinned_oid"], api_cp1_oid);
    assert_eq!(api_pin["locked_at_pin"], true);
    assert_eq!(api_pin["pin_source"], "checkpoint");
    assert_eq!(api_pin["modified"], true);
    assert!(api_pin.get("review_ref").is_none());

    let web_pin = &manifest[&web_id];
    assert_eq!(web_pin["repo_name"], "web");
    assert_eq!(web_pin["pinned_oid"], web_manual_head);
    assert_eq!(web_pin["locked_at_pin"], false);
    assert_eq!(web_pin["dirty"], false);
    assert_eq!(web_pin["pin_source"], "head");
    assert_eq!(web_pin["modified"], true);
    let web_ref = web_pin["review_ref"]
        .as_str()
        .expect("protective web review_ref");
    assert_eq!(web_ref, format!("refs/devcroft/reviews/{rev_conv_id}/web"));
    assert_eq!(git_in(&web_dir, &["rev-parse", web_ref]), web_manual_head);

    let shared_pin = &manifest[&shared_id];
    assert_eq!(shared_pin["repo_name"], "shared");
    assert_eq!(shared_pin["locked_at_pin"], false);
    assert_eq!(shared_pin["dirty"], true);
    assert_eq!(shared_pin["pin_source"], "worktree_snapshot");
    assert_eq!(shared_pin["modified"], true);
    let shared_ref = shared_pin["review_ref"]
        .as_str()
        .expect("dirty shared review_ref");
    assert_eq!(
        shared_ref,
        format!("refs/devcroft/reviews/{rev_conv_id}/shared")
    );
    assert_eq!(
        git_in(&shared_dir, &["rev-parse", shared_ref]),
        shared_pin["pinned_oid"].as_str().unwrap()
    );
    // Canonical `.git/index` in `shared` was NOT dirtied (untracked file still untracked).
    let shared_status = git_in(&shared_dir, &["status", "--porcelain"]);
    assert!(
        shared_status.contains("?? untracked_note.txt"),
        "canonical index must remain untouched, status={shared_status:?}"
    );

    // Review runs immediately with ScriptedProvider's default WorkspaceWrite approval pause —
    // inspect the live disposable snapshot AND exercise MCP `tools/list` + `read_task_diff`!
    let rev_att = rev_snap.attempts[0].attempt_id.clone();
    let rev_paused = wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &rev_conv_id,
        &rev_att,
        &[AttemptStatus::WaitingForInput],
    )
    .await;
    let rev_rr = rev_paused.pending_requests[0].runtime_request_id.clone();

    let snapshot_dir = task_root.join("review-snapshots").join(&rev_conv_id);
    assert!(snapshot_dir.is_dir());
    assert_eq!(
        fs::read_to_string(snapshot_dir.join("api/checkpointed.txt")).unwrap(),
        "checkpointed-v1\n"
    );
    assert!(
        !snapshot_dir.join("api/HALF_WRITTEN.txt").exists(),
        "locked repo's half-written file must NEVER leak into review snapshot"
    );
    assert_eq!(
        fs::read_to_string(snapshot_dir.join("web/manual_commit.txt")).unwrap(),
        "clean-manual-commit\n"
    );
    assert_eq!(
        fs::read_to_string(snapshot_dir.join("shared/README.md")).unwrap(),
        "# shared\ndirty-manual-edit\n"
    );
    assert_eq!(
        fs::read_to_string(snapshot_dir.join("shared/untracked_note.txt")).unwrap(),
        "untracked-manual-file\n"
    );

    // Verify `task_review` holds NO canonical repo write locks and wrote NO attempt_checkpoints.
    let task_during_rev = harness
        .workspaces
        .get_task(&GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
        })
        .unwrap();
    assert_eq!(
        task_during_rev
            .repos
            .iter()
            .find(|r| r.repo_name == "web")
            .unwrap()
            .write_lock_attempt_id,
        ""
    );
    assert_eq!(
        task_during_rev
            .repos
            .iter()
            .find(|r| r.repo_name == "shared")
            .unwrap()
            .write_lock_attempt_id,
        ""
    );
    let ws_db = harness.registry.open(&ws_id).unwrap();
    assert!(ws_db.list_attempt_checkpoints(&rev_att).unwrap().is_empty());

    // Exercise MCP `tools/list` and `read_task_diff` on the live `task_review` attempt!
    let (_, rev_tok) = harness.mcp.active_endpoint_for_attempt(&rev_att).unwrap();
    let (_, rev_tools_body) = mcp_post_json(
        mcp_addr,
        &rev_tok,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }),
    )
    .await;
    let rev_tool_names: Vec<&str> = rev_tools_body["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        rev_tool_names,
        vec![
            "search_wiki",
            "read_wiki_entry",
            "upsert_wiki_entry",
            "delete_wiki_entry",
            "read_task_diff",
            "list_artifacts",
            "read_artifact",
            "read_artifact_asset"
        ]
    );

    let (diff_status, diff_body) = mcp_post_json(
        mcp_addr,
        &rev_tok,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "read_task_diff", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(diff_status, 200);
    assert_eq!(diff_body["result"]["isError"], false);
    let diff_sc = &diff_body["result"]["structuredContent"];
    let diff_repos = diff_sc["repos"].as_array().unwrap();
    assert_eq!(diff_repos.len(), 3);
    let api_diff = diff_repos.iter().find(|r| r["repo_name"] == "api").unwrap();
    assert!(
        api_diff["unified_patch"]
            .as_str()
            .unwrap()
            .contains("checkpointed-v1")
    );
    assert!(
        !api_diff["unified_patch"]
            .as_str()
            .unwrap()
            .contains("HALF_WRITTEN")
    );
    let web_diff = diff_repos.iter().find(|r| r["repo_name"] == "web").unwrap();
    assert!(
        web_diff["unified_patch"]
            .as_str()
            .unwrap()
            .contains("clean-manual-commit")
    );
    let shared_diff = diff_repos
        .iter()
        .find(|r| r["repo_name"] == "shared")
        .unwrap();
    assert!(
        shared_diff["unified_patch"]
            .as_str()
            .unwrap()
            .contains("untracked-manual-file")
    );

    // Approve & finish the review turn -> snapshot working dir MUST be deleted while review refs
    // remain intact and `task_main` receives `review_started` + `review_completed` cards!
    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-m29-rev-ans".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: rev_rr,
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &rev_conv_id,
        &rev_att,
        &[AttemptStatus::Completed],
    )
    .await;

    assert!(
        !snapshot_dir.exists(),
        "disposable review snapshot working dir must be deleted after confirmed stop"
    );
    // Review refs are RETAINED until task archive/delete!
    assert_eq!(git_in(&web_dir, &["rev-parse", web_ref]), web_manual_head);
    assert_eq!(
        git_in(&shared_dir, &["rev-parse", shared_ref]),
        shared_pin["pinned_oid"].as_str().unwrap()
    );

    let main_after = harness
        .threads
        .get_conversation(&GetConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv_id.clone(),
            limit: 50,
            before_item_seq: 0,
        })
        .unwrap();
    assert!(main_after.items.iter().any(|i| i.kind == "review_started"));
    assert!(
        main_after
            .items
            .iter()
            .any(|i| i.kind == "review_completed")
    );

    // Release the paused child holding `api`.
    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-m29-lock-ans".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: lock_rr,
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &lock_child,
        &lock_att,
        &[AttemptStatus::Completed],
    )
    .await;

    // Subcheck: locked repo with NO prior completed checkpoint pins strictly to `base_oid`!
    let task2 = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-m29-pin-task2".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Locked without checkpoint".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .unwrap();
    let task2_id = task2.summary.unwrap().task_id;
    let task2_main = task2.main_conversation_id;
    let task2_api = task2
        .repos
        .iter()
        .find(|r| r.repo_name == "api")
        .unwrap()
        .clone();
    let t2_lock = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m29-t2-lock".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: task2_main.clone(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted".to_owned(),
            effort: String::new(),
            options_json: serde_json::to_string(&ScriptSpec {
                ack_delay_ms: 5,
                requests: vec![ScriptRequest {
                    native_request_id: "t2-hold".to_owned(),
                    kind: "permission".to_owned(),
                    title: "Hold".to_owned(),
                    detail: "Hold".to_owned(),
                    options: vec!["approve".to_owned()],
                    duplicate_once: false,
                    delay_ms: 0,
                }],
                ..ScriptSpec::default()
            })
            .unwrap(),
            prompt: "Hold task2".to_owned(),
            target_repos: vec!["api".to_owned()],
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let t2_att = t2_lock.attempt.unwrap().attempt_id;
    let t2_snap = wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &task2_main,
        &t2_att,
        &[AttemptStatus::WaitingForInput],
    )
    .await;
    let t2_rr = t2_snap.pending_requests[0].runtime_request_id.clone();

    let rev2 = harness
        .threads
        .start_review(StartReviewRequest {
            command_id: "cmd-m29-rev2".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task2_id.clone(),
            prompt: "Review locked without checkpoint".to_owned(),
            provider_instance_id: scripted_pi,
            model: "scripted".to_owned(),
            effort: String::new(),
            target_repos: vec!["api".to_owned()],
        })
        .await
        .unwrap();
    let rev2_snap = rev2.conversation.unwrap();
    let rev2_sum = rev2_snap.summary.unwrap();
    let rev2_manifest: serde_json::Value =
        serde_json::from_str(&rev2_sum.pinned_refs_json).unwrap();
    assert_eq!(
        rev2_manifest[&task2_api.workspace_repo_id]["pinned_oid"],
        task2_api.base_oid
    );
    assert_eq!(
        rev2_manifest[&task2_api.workspace_repo_id]["pin_source"],
        "base"
    );
    assert_eq!(
        rev2_manifest[&task2_api.workspace_repo_id]["locked_at_pin"],
        true
    );
    assert_eq!(
        rev2_manifest[&task2_api.workspace_repo_id]["modified"],
        false
    );
    assert_eq!(
        rev2_manifest[&task2_api.workspace_repo_id]["targeted"],
        true
    );
    // Unchanged sibling repos are STILL present in manifest for full-layout builds (`../shared`)!
    assert_eq!(rev2_manifest.as_object().unwrap().len(), 3);

    // Cleanly cancel rev2 and finish task2_main.
    harness
        .threads
        .cancel_attempt(CancelAttemptRequest {
            command_id: "cmd-m29-rev2-cancel".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            attempt_id: rev2_snap.attempts[0].attempt_id.clone(),
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &rev2_sum.conversation_id,
        &rev2_snap.attempts[0].attempt_id,
        &[AttemptStatus::Cancelled],
    )
    .await;
    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-m29-t2-ans".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: t2_rr,
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &task2_main,
        &t2_att,
        &[AttemptStatus::Completed],
    )
    .await;

    // Protective review refs on clean `web`/`shared` in task2 must NOT trigger false cleanup
    // local-commit warnings when archiving task2!
    let warn_check = harness
        .workspaces
        .archive_task(CleanupTaskRequest {
            command_id: "cmd-m29-t2-arch-1".to_owned(),
            workspace_id: ws_id,
            task_id: task2_id,
            confirm: false,
            delete_artifacts: false,
        })
        .unwrap();
    assert!(
        warn_check.warnings.is_empty(),
        "refs/devcroft/reviews/* must not cause false local-commit cleanup warnings, got {:?}",
        warn_check.warnings
    );

    harness.mcp.shutdown();
}

#[tokio::test]
async fn m2_9_followup_rematerialization_after_canonical_drift_and_gc_protection() {
    let harness = HostHarness::new();
    let mcp_addr = harness.mcp.start().await.unwrap();
    let urls = harness.seed_repos(&["api", "web", "shared"]);
    let (profile_id, scripted_pi) = create_scripted_profile(&harness);

    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-m29-fup-ws".to_owned(),
            profile_id,
            name: "M2.9 Followup WS".to_owned(),
            clone_urls: urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-m29-fup-task".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Follow-up rematerialization".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .unwrap();
    let task_id = task.summary.unwrap().task_id;
    let task_root = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("tasks")
        .join(&task_id);
    let api_dir = task_root.join("repos/api");
    let web_dir = task_root.join("repos/web");
    let web_base_oid = task
        .repos
        .iter()
        .find(|r| r.repo_name == "web")
        .unwrap()
        .base_oid
        .clone();

    // Clean manual commit in `web` + dirty edit in `api`.
    fs::write(web_dir.join("feature.txt"), "original-manual-commit-v1\n").unwrap();
    git_in(&web_dir, &["add", "feature.txt"]);
    git_in(&web_dir, &["commit", "-m", "manual v1"]);
    fs::write(api_dir.join("dirty.txt"), "original-dirty-v1\n").unwrap();

    // Turn 1: start review and let it complete.
    let started = harness
        .threads
        .start_review(StartReviewRequest {
            command_id: "cmd-m29-fup-start".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            prompt: "Initial review pass".to_owned(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted".to_owned(),
            effort: String::new(),
            target_repos: Vec::new(),
        })
        .await
        .unwrap();
    let rev_snap = started.conversation.unwrap();
    let rev_conv_id = rev_snap.summary.unwrap().conversation_id;
    let att1_id = rev_snap.attempts[0].attempt_id.clone();
    let paused1 = wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &rev_conv_id,
        &att1_id,
        &[AttemptStatus::WaitingForInput],
    )
    .await;
    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-m29-fup-ans1".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: paused1.pending_requests[0].runtime_request_id.clone(),
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &rev_conv_id,
        &att1_id,
        &[AttemptStatus::Completed],
    )
    .await;

    let snapshot_dir = task_root.join("review-snapshots").join(&rev_conv_id);
    assert!(!snapshot_dir.exists());

    // Now heavily mutate canonical `web` (reset back to base + new commit + aggressive git gc)
    // and revert/replace `api` — ONLY `refs/devcroft/reviews/<conv_id>/*` retain the pinned trees!
    git_in(&web_dir, &["reset", "--hard", &web_base_oid]);
    fs::write(web_dir.join("feature.txt"), "completely-rewritten-v2\n").unwrap();
    git_in(&web_dir, &["add", "feature.txt"]);
    git_in(&web_dir, &["commit", "-m", "rewritten v2"]);
    git_in(&web_dir, &["gc", "--prune=now"]);

    fs::remove_file(api_dir.join("dirty.txt")).unwrap();
    fs::write(api_dir.join("different.txt"), "post-review-api-change\n").unwrap();
    git_in(&api_dir, &["gc", "--prune=now"]);

    // EnqueueWork with non-empty `target_repos` on `task_review` must be rejected.
    let bad_target = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m29-fup-bad-target".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: rev_conv_id.clone(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted".to_owned(),
            effort: String::new(),
            options_json: "{}".to_owned(),
            prompt: "Should reject target_repos".to_owned(),
            target_repos: vec!["api".to_owned()],
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap_err();
    assert!(matches!(bad_target, HostError::InvalidArgument(_)));

    // Turn 2: follow-up prompt on `task_review` MUST cleanly re-materialize the EXACT original
    // pinned manifest (including `web` v1, `api` dirty v1, and sibling `shared`)!
    let fup = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m29-fup-turn2".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: rev_conv_id.clone(),
            provider_instance_id: scripted_pi,
            model: "scripted".to_owned(),
            effort: String::new(),
            options_json: serde_json::to_string(&ScriptSpec {
                ack_delay_ms: 5,
                requests: vec![ScriptRequest {
                    native_request_id: "fup-pause".to_owned(),
                    kind: "permission".to_owned(),
                    title: "Hold Turn 2".to_owned(),
                    detail: "Inspect rematerialized snapshot".to_owned(),
                    options: vec!["approve".to_owned()],
                    duplicate_once: false,
                    delay_ms: 0,
                }],
                write_files: vec![ScriptFileWrite {
                    rel_path: "api/reviewer_scratch.txt".to_owned(),
                    content: "disposable-build-artifact\n".to_owned(),
                }],
                ..ScriptSpec::default()
            })
            .unwrap(),
            prompt: "Double check web and api".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let att2_id = fup.attempt.unwrap().attempt_id;
    let paused2 = wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &rev_conv_id,
        &att2_id,
        &[AttemptStatus::WaitingForInput],
    )
    .await;

    assert!(snapshot_dir.is_dir());
    assert_eq!(
        fs::read_to_string(snapshot_dir.join("web/feature.txt")).unwrap(),
        "original-manual-commit-v1\n"
    );
    assert_eq!(
        fs::read_to_string(snapshot_dir.join("api/dirty.txt")).unwrap(),
        "original-dirty-v1\n"
    );
    assert!(!snapshot_dir.join("api/different.txt").exists());
    assert!(snapshot_dir.join("shared/README.md").is_file());

    // `read_task_diff` on Turn 2 still returns the original pinned diff!
    let (_, rev_tok2) = harness.mcp.active_endpoint_for_attempt(&att2_id).unwrap();
    let (_, diff2) = mcp_post_json(
        mcp_addr,
        &rev_tok2,
        json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "tools/call",
            "params": { "name": "read_task_diff", "arguments": { "repo": "web" } }
        }),
    )
    .await;
    assert_eq!(diff2["result"]["isError"], false);
    assert!(
        diff2["result"]["structuredContent"]["repos"][0]["unified_patch"]
            .as_str()
            .unwrap()
            .contains("original-manual-commit-v1")
    );

    // Finish Turn 2 -> reviewer scratch file never touched canonical `api/`, and snapshot dir is
    // removed again!
    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-m29-fup-ans2".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: paused2.pending_requests[0].runtime_request_id.clone(),
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &rev_conv_id,
        &att2_id,
        &[AttemptStatus::Completed],
    )
    .await;

    assert!(!snapshot_dir.exists());
    assert!(!api_dir.join("reviewer_scratch.txt").exists());
    harness.mcp.shutdown();
}

#[tokio::test]
async fn m2_9_startup_orphan_reconciliation_and_uncertain_review_retention() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "web", "shared"]);
    let (profile_id, scripted_pi) = create_scripted_profile(&harness);

    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-m29-rec-ws".to_owned(),
            profile_id,
            name: "M2.9 Recovery WS".to_owned(),
            clone_urls: urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-m29-rec-task".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Orphan & uncertain review recovery".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .unwrap();
    let task_id = task.summary.unwrap().task_id;
    let task_root = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("tasks")
        .join(&task_id);
    fs::write(task_root.join("repos/api/edit.txt"), "dirty-for-review\n").unwrap();

    // Start a review and let it pause, then simulate host crash before PID persistence (forcing
    // recovery into `uncertain` so its snapshot dir MUST be retained across restart!).
    let started = harness
        .threads
        .start_review(StartReviewRequest {
            command_id: "cmd-m29-rec-start".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            prompt: "Uncertain review".to_owned(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted".to_owned(),
            effort: String::new(),
            target_repos: Vec::new(),
        })
        .await
        .unwrap();
    let rev_snap = started.conversation.unwrap();
    let rev_conv_id = rev_snap.summary.unwrap().conversation_id;
    let rev_att_id = rev_snap.attempts[0].attempt_id.clone();
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &rev_conv_id,
        &rev_att_id,
        &[AttemptStatus::WaitingForInput],
    )
    .await;

    let live_snap_dir = task_root.join("review-snapshots").join(&rev_conv_id);
    assert!(live_snap_dir.is_dir());

    // Plant two orphaned directories under `review-snapshots/`: an abandoned conversation snapshot
    // and an interrupted `.snapshot-staging` directory.
    let orphan_conv_dir = task_root
        .join("review-snapshots")
        .join("conv-orphaned-review");
    let orphan_staging_dir = task_root
        .join("review-snapshots")
        .join(".snapshot-interrupted-123");
    fs::create_dir_all(&orphan_conv_dir).unwrap();
    fs::write(orphan_conv_dir.join("stale.txt"), "orphan\n").unwrap();
    fs::create_dir_all(&orphan_staging_dir).unwrap();
    fs::write(orphan_staging_dir.join("partial.txt"), "staging\n").unwrap();

    // Simulate host crash while the review attempt is `running` with unknown PID -> restart
    // recovers it as `uncertain`, retains `live_snap_dir`, and sweeps BOTH orphan directories!
    let ws_db = harness.registry.open(&ws_id).unwrap();
    ws_db
        .with_tx(|tx| {
            tx.execute(
                "UPDATE attempts SET status = 'running', process_pid = NULL WHERE attempt_id = ?1",
                rusqlite::params![rev_att_id],
            )?;
            Ok(())
        })
        .unwrap();

    let restarted = harness.restart();
    let after_restart = restarted
        .threads
        .get_conversation(&GetConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: rev_conv_id.clone(),
            limit: 50,
            before_item_seq: 0,
        })
        .unwrap();
    assert_eq!(
        after_restart.attempts[0].status,
        AttemptStatus::Uncertain as i32
    );
    assert!(
        !orphan_conv_dir.exists(),
        "startup orphan reconciliation must remove orphaned review snapshot dirs"
    );
    assert!(
        !orphan_staging_dir.exists(),
        "startup orphan reconciliation must remove interrupted .snapshot-* staging dirs"
    );
    assert!(
        live_snap_dir.is_dir(),
        "uncertain review attempt must retain its snapshot dir until ResolveUncertainAttempt"
    );

    // ResolveUncertainAttempt removes `live_snap_dir`, retains `refs/devcroft/reviews/*`, and
    // lets a follow-up review turn re-materialize cleanly!
    restarted
        .threads
        .resolve_uncertain_attempt(ResolveUncertainAttemptRequest {
            command_id: "cmd-m29-rec-resolve".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            attempt_id: rev_att_id,
            resolution: "interrupted".to_owned(),
            note: "confirmed dead".to_owned(),
        })
        .await
        .unwrap();
    assert!(
        !live_snap_dir.exists(),
        "ResolveUncertainAttempt must remove the uncertain review snapshot dir"
    );

    let rev_ref = format!("refs/devcroft/reviews/{rev_conv_id}/api");
    assert!(!git_in(&task_root.join("repos/api"), &["rev-parse", &rev_ref]).is_empty());

    let fup = restarted
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m29-rec-fup".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: rev_conv_id.clone(),
            provider_instance_id: scripted_pi,
            model: "scripted".to_owned(),
            effort: String::new(),
            options_json: serde_json::to_string(&ScriptSpec {
                ack_delay_ms: 5,
                chunks: vec![ScriptChunk {
                    text: "Follow-up after uncertain resolution".to_owned(),
                    delay_ms: 0,
                }],
                ..ScriptSpec::default()
            })
            .unwrap(),
            prompt: "Follow-up after resolve".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let att2_id = fup.attempt.unwrap().attempt_id;
    wait_for_attempt_status_in_harness(
        &restarted,
        &ws_id,
        &rev_conv_id,
        &att2_id,
        &[AttemptStatus::Completed],
    )
    .await;
    assert!(!live_snap_dir.exists());
    restarted.mcp.shutdown();
}

#[tokio::test]
async fn m2_9_mcp_start_review_from_task_main_runs_in_parallel_with_zero_impl_history() {
    let harness = HostHarness::new();
    let mcp_addr = harness.mcp.start().await.unwrap();
    let urls = harness.seed_repos(&["api", "web", "shared"]);
    let (profile_id, scripted_pi) = create_scripted_profile(&harness);

    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-m29-mcp-ws".to_owned(),
            profile_id,
            name: "M2.9 MCP WS".to_owned(),
            clone_urls: urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-m29-mcp-task".to_owned(),
            workspace_id: ws_id.clone(),
            title: "MCP Start Review".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .unwrap();
    let main_conv_id = task.main_conversation_id;

    // Seed `task_main` with a secret implementation message that MUST NEVER leak into `task_review`.
    let main_enq = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m29-mcp-main1".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv_id.clone(),
            provider_instance_id: scripted_pi,
            model: "scripted".to_owned(),
            effort: String::new(),
            options_json: serde_json::to_string(&ScriptSpec {
                ack_delay_ms: 5,
                requests: vec![ScriptRequest {
                    native_request_id: "main-hold-mcp".to_owned(),
                    kind: "permission".to_owned(),
                    title: "Hold main".to_owned(),
                    detail: "Wait while MCP start_review runs".to_owned(),
                    options: vec!["approve".to_owned()],
                    duplicate_once: false,
                    delay_ms: 0,
                }],
                ..ScriptSpec::default()
            })
            .unwrap(),
            prompt: "IMPL_SECRET_HISTORY_DO_NOT_LEAK".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let main_att = main_enq.attempt.unwrap().attempt_id;
    let main_snap = wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &main_conv_id,
        &main_att,
        &[AttemptStatus::WaitingForInput],
    )
    .await;
    let main_rr = main_snap.pending_requests[0].runtime_request_id.clone();
    let (_, main_tok) = harness.mcp.active_endpoint_for_attempt(&main_att).unwrap();

    // Call `start_review` via MCP while `task_main` is STILL active (holding all locks)!
    let review_opts = serde_json::to_string(&ScriptSpec {
        ack_delay_ms: 5,
        chunks: vec![ScriptChunk {
            text: "Independent parallel review finished cleanly.".to_owned(),
            delay_ms: 0,
        }],
        ..ScriptSpec::default()
    })
    .unwrap();
    let (status, body) = mcp_post_json(
        mcp_addr,
        &main_tok,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "start_review",
                "arguments": {
                    "title": "Parallel Security Review",
                    "prompt": "Check api invariants",
                    "target_repos": ["api"],
                    "options_json": review_opts,
                    "tool_call_id": "tc-m29-rev-1"
                }
            }
        }),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["result"]["isError"], false);
    let sc = &body["result"]["structuredContent"];
    let rev_conv_id = sc["review_conversation_id"].as_str().unwrap().to_owned();
    let rev_att_id = sc["attempt_id"].as_str().unwrap().to_owned();
    assert_eq!(sc["deduplicated"], false);

    // Replay same `tool_call_id` -> deduplicated = true.
    let (_, replay_body) = mcp_post_json(
        mcp_addr,
        &main_tok,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "start_review",
                "arguments": {
                    "title": "Parallel Security Review",
                    "prompt": "Check api invariants",
                    "target_repos": ["api"],
                    "options_json": review_opts,
                    "tool_call_id": "tc-m29-rev-1"
                }
            }
        }),
    )
    .await;
    assert_eq!(replay_body["result"]["isError"], false);
    assert_eq!(
        replay_body["result"]["structuredContent"]["deduplicated"],
        true
    );

    // Conflicting arguments with same `tool_call_id` -> command_conflict!
    let (_, conflict_body) = mcp_post_json(
        mcp_addr,
        &main_tok,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "start_review",
                "arguments": {
                    "title": "Different Review",
                    "prompt": "Different prompt",
                    "tool_call_id": "tc-m29-rev-1"
                }
            }
        }),
    )
    .await;
    assert_eq!(conflict_body["result"]["isError"], true);
    assert_eq!(
        conflict_body["result"]["structuredContent"]["error"]["code"],
        "command_conflict"
    );

    // Review MUST complete IN PARALLEL while `task_main` is STILL paused on approval!
    let rev_done = wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &rev_conv_id,
        &rev_att_id,
        &[AttemptStatus::Completed],
    )
    .await;
    assert!(
        !rev_done
            .items
            .iter()
            .any(|item| item.content.contains("IMPL_SECRET_HISTORY_DO_NOT_LEAK")),
        "task_review must start with zero implementation history"
    );
    let main_still_waiting = harness
        .threads
        .get_conversation(&GetConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv_id.clone(),
            limit: 50,
            before_item_seq: 0,
        })
        .unwrap();
    assert_eq!(
        main_still_waiting.attempts[0].status,
        AttemptStatus::WaitingForInput as i32
    );

    // Release `task_main` cleanly.
    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-m29-mcp-main-ans".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: main_rr,
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &main_conv_id,
        &main_att,
        &[AttemptStatus::Completed],
    )
    .await;
    harness.mcp.shutdown();
}

#[tokio::test]
async fn m2_9_review_start_review_drop_and_recoverable_prep_failure_resume_admission() {
    use std::sync::mpsc;

    let harness = HostHarness::new();
    let mcp_addr = harness.mcp.start().await.unwrap();
    let urls = harness.seed_repos(&["api", "web", "shared"]);
    let (profile_id, scripted_pi) = create_scripted_profile(&harness);

    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-m29-rev-p2-ws".to_owned(),
            profile_id,
            name: "M2.9 Retry Admission WS".to_owned(),
            clone_urls: urls,
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-m29-rev-p2-task".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Retry admission task".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .unwrap();
    let task_id = task.summary.unwrap().task_id;
    let main_conv_id = task.main_conversation_id;
    let task_root = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("tasks")
        .join(&task_id);

    // Subtest A: Drop the StartReview RPC future while its blocking worker is active ->
    // host-owned execution still finishes persisting AND admitting the review, and retrying with
    // the exact same command_id returns the admitted review cleanly!
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel::<()>();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let entered_tx = Arc::new(std::sync::Mutex::new(Some(entered_tx)));
    let release_rx = Arc::new(std::sync::Mutex::new(Some(release_rx)));
    harness
        .orchestrator
        .set_test_hooks(Some(Arc::new(OrchestratorTestHooks {
            inside_start_review_worker: Some(Arc::new(move |cmd_id| {
                if cmd_id == "cmd-m29-drop-rpc" {
                    if let Some(tx) = entered_tx.lock().unwrap().take() {
                        let _ = tx.send(());
                    }
                    if let Some(rx) = release_rx.lock().unwrap().take() {
                        let _ = rx.recv_timeout(Duration::from_secs(5));
                    }
                }
            })),
            ..OrchestratorTestHooks::default()
        })));

    let threads_for_drop = Arc::clone(&harness.threads);
    let drop_req = StartReviewRequest {
        command_id: "cmd-m29-drop-rpc".to_owned(),
        workspace_id: ws_id.clone(),
        task_id: task_id.clone(),
        prompt: "Drop mid-pinning".to_owned(),
        provider_instance_id: scripted_pi.clone(),
        model: "scripted".to_owned(),
        effort: String::new(),
        target_repos: Vec::new(),
    };
    let rpc_handle = tokio::spawn(async move { threads_for_drop.start_review(drop_req).await });

    // Wait until the blocking worker is actively executing, then abort/drop the caller RPC task!
    tokio::time::timeout(Duration::from_secs(5), entered_rx)
        .await
        .expect("start_review worker should enter hook")
        .expect("hook channel closed unexpectedly");
    rpc_handle.abort();
    let _ = rpc_handle.await;

    // Release the worker and clear hooks.
    release_tx.send(()).unwrap();
    harness.orchestrator.set_test_hooks(None);

    // Retry with the exact same `command_id` -> deduplicated = true AND review is admitted (NOT stranded)!
    let retried_after_drop = harness
        .threads
        .start_review(StartReviewRequest {
            command_id: "cmd-m29-drop-rpc".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            prompt: "Drop mid-pinning".to_owned(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted".to_owned(),
            effort: String::new(),
            target_repos: Vec::new(),
        })
        .await
        .unwrap();
    assert!(retried_after_drop.deduplicated);
    let drop_conv = retried_after_drop.conversation.unwrap();
    let drop_conv_id = drop_conv.summary.unwrap().conversation_id;
    assert!(
        !drop_conv.attempts.is_empty(),
        "dropped StartReview must not strand review in queued"
    );
    let drop_att_id = drop_conv.attempts[0].attempt_id.clone();
    let drop_paused = wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &drop_conv_id,
        &drop_att_id,
        &[AttemptStatus::WaitingForInput],
    )
    .await;
    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-m29-drop-ans".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: drop_paused.pending_requests[0].runtime_request_id.clone(),
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &drop_conv_id,
        &drop_att_id,
        &[AttemptStatus::Completed],
    )
    .await;

    // Subtest B: Recoverable snapshot-preparation failure on gRPC `StartReview` ->
    // first call fails honestly (leaving the review persisted as `queued`), then after repairing
    // the filesystem, retrying the EXACT SAME `command_id` resumes admission and succeeds!
    let snapshots_parent = task_root.join("review-snapshots");
    if snapshots_parent.exists() {
        fs::remove_dir_all(&snapshots_parent).unwrap();
    }
    fs::write(&snapshots_parent, "block-directory-creation\n").unwrap();

    let prep_err = harness
        .threads
        .start_review(StartReviewRequest {
            command_id: "cmd-m29-prep-fail-rpc".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            prompt: "Recoverable prep failure".to_owned(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted".to_owned(),
            effort: String::new(),
            target_repos: Vec::new(),
        })
        .await
        .unwrap_err();
    assert!(
        matches!(prep_err, HostError::FailedPrecondition(_)),
        "expected FailedPrecondition on snapshot prep failure, got {prep_err:?}"
    );

    // Repair filesystem and retry with the EXACT SAME `command_id`!
    fs::remove_file(&snapshots_parent).unwrap();
    let recovered_rpc = harness
        .threads
        .start_review(StartReviewRequest {
            command_id: "cmd-m29-prep-fail-rpc".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            prompt: "Recoverable prep failure".to_owned(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted".to_owned(),
            effort: String::new(),
            target_repos: Vec::new(),
        })
        .await
        .unwrap();
    assert!(recovered_rpc.deduplicated);
    let rec_conv = recovered_rpc.conversation.unwrap();
    let rec_conv_id = rec_conv.summary.unwrap().conversation_id;
    assert_eq!(
        rec_conv.attempts.len(),
        1,
        "retrying StartReview after prep repair MUST resume admission of the queued request"
    );
    let rec_att_id = rec_conv.attempts[0].attempt_id.clone();
    let rec_paused = wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &rec_conv_id,
        &rec_att_id,
        &[AttemptStatus::WaitingForInput],
    )
    .await;
    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-m29-prep-rpc-ans".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: rec_paused.pending_requests[0].runtime_request_id.clone(),
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &rec_conv_id,
        &rec_att_id,
        &[AttemptStatus::Completed],
    )
    .await;

    // Subtest C: Same recoverable preparation failure on MCP `start_review` ->
    // first call returns `isError: true` (never silently swallowing prep errors), and retrying
    // with the EXACT SAME `tool_call_id` after repair resumes admission and succeeds!
    let main_enq = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m29-prep-mcp-main".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv_id.clone(),
            provider_instance_id: scripted_pi,
            model: "scripted".to_owned(),
            effort: String::new(),
            options_json: serde_json::to_string(&ScriptSpec {
                ack_delay_ms: 5,
                requests: vec![ScriptRequest {
                    native_request_id: "hold-mcp-prep".to_owned(),
                    kind: "permission".to_owned(),
                    title: "Hold".to_owned(),
                    detail: "Hold".to_owned(),
                    options: vec!["approve".to_owned()],
                    duplicate_once: false,
                    delay_ms: 0,
                }],
                ..ScriptSpec::default()
            })
            .unwrap(),
            prompt: "Hold main for MCP prep failure retry".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let main_att = main_enq.attempt.unwrap().attempt_id;
    let main_paused = wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &main_conv_id,
        &main_att,
        &[AttemptStatus::WaitingForInput],
    )
    .await;
    let (_, main_tok) = harness.mcp.active_endpoint_for_attempt(&main_att).unwrap();

    if snapshots_parent.exists() {
        fs::remove_dir_all(&snapshots_parent).unwrap();
    }
    fs::write(&snapshots_parent, "block-mcp-snapshot\n").unwrap();

    let review_opts = serde_json::to_string(&ScriptSpec {
        ack_delay_ms: 5,
        chunks: vec![ScriptChunk {
            text: "MCP review recovered on retry".to_owned(),
            delay_ms: 0,
        }],
        ..ScriptSpec::default()
    })
    .unwrap();
    let (_, mcp_fail) = mcp_post_json(
        mcp_addr,
        &main_tok,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "start_review",
                "arguments": {
                    "prompt": "MCP prep failure test",
                    "options_json": review_opts,
                    "tool_call_id": "tc-m29-prep-fail-mcp"
                }
            }
        }),
    )
    .await;
    assert_eq!(
        mcp_fail["result"]["isError"], true,
        "MCP start_review must propagate snapshot prep errors instead of swallowing them"
    );

    // Repair filesystem and retry the EXACT SAME `tool_call_id`!
    fs::remove_file(&snapshots_parent).unwrap();
    let (_, mcp_retry) = mcp_post_json(
        mcp_addr,
        &main_tok,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "start_review",
                "arguments": {
                    "prompt": "MCP prep failure test",
                    "options_json": review_opts,
                    "tool_call_id": "tc-m29-prep-fail-mcp"
                }
            }
        }),
    )
    .await;
    assert_eq!(mcp_retry["result"]["isError"], false);
    let sc = &mcp_retry["result"]["structuredContent"];
    assert_eq!(sc["deduplicated"], true);
    let mcp_rev_conv = sc["review_conversation_id"].as_str().unwrap().to_owned();
    let mcp_rev_att = sc["attempt_id"]
        .as_str()
        .expect("MCP start_review retry must admit and return attempt_id")
        .to_owned();
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &mcp_rev_conv,
        &mcp_rev_att,
        &[AttemptStatus::Completed],
    )
    .await;

    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-m29-prep-mcp-main-ans".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: main_paused.pending_requests[0].runtime_request_id.clone(),
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &main_conv_id,
        &main_att,
        &[AttemptStatus::Completed],
    )
    .await;
    harness.mcp.shutdown();
}

#[tokio::test]
async fn m2_9_review_pending_sibling_from_add_workspace_repo_during_root_writable_turn() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api", "web", "shared"]);
    let (profile_id, scripted_pi) = create_scripted_profile(&harness);

    // Create workspace with 2 repos (`api`, `web`) first; `shared` will be added while a
    // root-writable `task_main` turn is active!
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-m29-pend-ws".to_owned(),
            profile_id,
            name: "M2.9 Pending Sibling WS".to_owned(),
            clone_urls: urls[..2].to_vec(),
            routing_rules_json: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = harness
        .workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-m29-pend-task".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Pending sibling task".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .unwrap();
    let task_id = task.summary.unwrap().task_id;
    let main_conv_id = task.main_conversation_id;

    // Start a live root-writable `task_main` turn (holds locks on all current repos).
    let main_enq = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m29-pend-main".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv_id.clone(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted".to_owned(),
            effort: String::new(),
            options_json: serde_json::to_string(&ScriptSpec {
                ack_delay_ms: 5,
                requests: vec![ScriptRequest {
                    native_request_id: "pend-hold".to_owned(),
                    kind: "permission".to_owned(),
                    title: "Hold root lease".to_owned(),
                    detail: "Keep root lease active while AddWorkspaceRepo defers shared"
                        .to_owned(),
                    options: vec!["approve".to_owned()],
                    duplicate_once: false,
                    delay_ms: 0,
                }],
                ..ScriptSpec::default()
            })
            .unwrap(),
            prompt: "Hold root lease".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let main_att = main_enq.attempt.unwrap().attempt_id;
    let main_paused = wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &main_conv_id,
        &main_att,
        &[AttemptStatus::WaitingForInput],
    )
    .await;

    // AddWorkspaceRepo(`shared`) while root-writable turn is active -> `shared` stays `pending`!
    harness
        .workspaces
        .add_repo(AddWorkspaceRepoRequest {
            command_id: "cmd-m29-pend-add-shared".to_owned(),
            workspace_id: ws_id.clone(),
            clone_url: urls[2].clone(),
        })
        .unwrap();
    let task_during = harness
        .workspaces
        .get_task(&GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
        })
        .unwrap();
    assert_eq!(
        task_during
            .repos
            .iter()
            .find(|r| r.repo_name == "shared")
            .unwrap()
            .checkout_phase,
        "pending"
    );

    // Starting a review while sibling `shared` is still `pending` MUST fail cleanly — both with
    // no explicit targets AND when targeting only `api` — rather than persisting a partial manifest!
    for (cmd_id, targets) in [
        ("cmd-m29-pend-rev-all", Vec::new()),
        ("cmd-m29-pend-rev-api", vec!["api".to_owned()]),
    ] {
        let err = harness
            .threads
            .start_review(StartReviewRequest {
                command_id: cmd_id.to_owned(),
                workspace_id: ws_id.clone(),
                task_id: task_id.clone(),
                prompt: "Should reject while sibling pending".to_owned(),
                provider_instance_id: scripted_pi.clone(),
                model: "scripted".to_owned(),
                effort: String::new(),
                target_repos: targets,
            })
            .await
            .unwrap_err();
        assert!(
            matches!(err, HostError::FailedPrecondition(_)),
            "StartReview must reject while sibling checkout is pending, got {err:?}"
        );
    }

    // Confirm zero partial `task_review` conversations were persisted!
    let task_no_partial = harness
        .workspaces
        .get_task(&GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
        })
        .unwrap();
    assert!(task_no_partial.review_conversations.is_empty());

    // Finish the root-writable `task_main` turn -> `shared` auto-materializes to `ready`!
    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-m29-pend-main-ans".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: main_paused.pending_requests[0].runtime_request_id.clone(),
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &main_conv_id,
        &main_att,
        &[AttemptStatus::Completed],
    )
    .await;

    // Now calling `StartReview` (even reusing the same command_id!) succeeds and includes ALL 3
    // repositories (`api`, `web`, AND `shared`) in `pinned_refs_json` and the snapshot!
    let started = harness
        .threads
        .start_review(StartReviewRequest {
            command_id: "cmd-m29-pend-rev-api".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            prompt: "Full layout after pending sibling materialized".to_owned(),
            provider_instance_id: scripted_pi,
            model: "scripted".to_owned(),
            effort: String::new(),
            target_repos: vec!["api".to_owned()],
        })
        .await
        .unwrap();
    assert!(!started.deduplicated);
    let rev_snap = started.conversation.unwrap();
    let rev_sum = rev_snap.summary.unwrap();
    let manifest: serde_json::Value = serde_json::from_str(&rev_sum.pinned_refs_json).unwrap();
    let mut repo_names: Vec<&str> = manifest
        .as_object()
        .unwrap()
        .values()
        .map(|v| v["repo_name"].as_str().unwrap())
        .collect();
    repo_names.sort();
    assert_eq!(repo_names, vec!["api", "shared", "web"]);

    let rev_att = rev_snap.attempts[0].attempt_id.clone();
    let rev_paused = wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &rev_sum.conversation_id,
        &rev_att,
        &[AttemptStatus::WaitingForInput],
    )
    .await;
    let snapshot_dir = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("tasks")
        .join(&task_id)
        .join("review-snapshots")
        .join(&rev_sum.conversation_id);
    assert!(snapshot_dir.join("api/README.md").is_file());
    assert!(snapshot_dir.join("web/README.md").is_file());
    assert!(snapshot_dir.join("shared/README.md").is_file());

    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-m29-pend-rev-ans".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: rev_paused.pending_requests[0].runtime_request_id.clone(),
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &rev_sum.conversation_id,
        &rev_att,
        &[AttemptStatus::Completed],
    )
    .await;
    harness.mcp.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mcp_wiki_tools_snapshot_external_edits_and_fence_writes() {
    let harness = HostHarness::new();
    let addr = harness.mcp.start().await.unwrap();
    let context = McpAttemptContext {
        provider: "scripted".into(),
        workspace_id: "ws-wiki".into(),
        profile_id: None,
        pull_request_id: None,
        task_id: Some("task-wiki".into()),
        conversation_id: "conv-wiki".into(),
        conversation_kind: "task_review".into(),
        attempt_id: "attempt-wiki".into(),
    };
    let lease = harness.mcp.register_attempt(context.clone()).unwrap();
    let call = |id: u32, name: &str, arguments: serde_json::Value| {
        json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": { "name": name, "arguments": arguments }
        })
    };
    let save = json!({ "slug": "welcome", "source": "# Welcome\nagent addition\n", "tool_call_id": "save" });
    let (_, initial) = mcp_post_json(addr, &lease.token, call(1, "search_wiki", json!({}))).await;
    assert_eq!(initial["result"]["isError"], false, "{initial}");
    let root = harness.data_root.join("wiki");
    fs::write(root.join("entries/welcome.md"), "# External draft\n").unwrap();

    let (_, result) = mcp_post_json(
        addr,
        &lease.token,
        call(2, "upsert_wiki_entry", save.clone()),
    )
    .await;
    assert_eq!(result["result"]["isError"], false, "{result}");
    let edit = &result["result"]["structuredContent"];
    let output = |args: &[&str]| {
        let result = Command::new("git")
            .current_dir(&root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout).unwrap()
    };
    assert_eq!(
        output(&["show", "HEAD^:entries/welcome.md"]),
        "# External draft\n"
    );
    assert!(
        output(&["show", "-s", "--format=%B", "HEAD^"]).contains("Devcroft-Author-Kind: external")
    );
    let trailers = output(&["show", "-s", "--format=%B", "HEAD"]);
    for trailer in [
        "Devcroft-Author-Kind: agent",
        "Devcroft-Provider: scripted",
        "Devcroft-Workspace-Id: ws-wiki",
        "Devcroft-Task-Id: task-wiki",
        "Devcroft-Conversation-Id: conv-wiki",
        "Devcroft-Attempt-Id: attempt-wiki",
    ] {
        assert!(trailers.contains(trailer), "{trailer} absent in {trailers}");
    }
    let (_, replay) = mcp_post_json(addr, &lease.token, call(3, "upsert_wiki_entry", save)).await;
    let replay = &replay["result"]["structuredContent"];
    assert_eq!(replay["deduplicated"], true);
    assert_eq!(replay["commit_oid"], edit["commit_oid"]);
    let (_, read) = mcp_post_json(
        addr,
        &lease.token,
        call(4, "read_wiki_entry", json!({ "slug": "welcome" })),
    )
    .await;
    assert_eq!(
        read["result"]["structuredContent"]["source"],
        "# Welcome\nagent addition\n"
    );
    fs::write(root.join("entries/welcome.md"), "# External update\n").unwrap();
    let (_, deleted) = mcp_post_json(
        addr,
        &lease.token,
        call(5, "delete_wiki_entry", json!({ "slug": "welcome" })),
    )
    .await;
    assert_eq!(deleted["result"]["isError"], false, "{deleted}");
    assert!(!root.join("entries/welcome.md").exists());
    assert_eq!(
        output(&["show", "HEAD^:entries/welcome.md"]),
        "# External update\n"
    );

    for kind in [
        "workspace_chat",
        "task_main",
        "task_child",
        "task_review",
        "general",
        "pr_review",
    ] {
        let names = devcroft_next_host::mcp::allowed_tool_names(kind);
        for tool in [
            "search_wiki",
            "read_wiki_entry",
            "upsert_wiki_entry",
            "delete_wiki_entry",
        ] {
            assert!(names.contains(&tool), "{kind} does not have {tool}");
        }
    }
    harness
        .mcp
        .fence_attempt_immediate(&context.conversation_id, &context.attempt_id, false);
    let (status, _) = mcp_post_json(
        addr,
        &lease.token,
        call(6, "delete_wiki_entry", json!({ "slug": "welcome" })),
    )
    .await;
    assert!(matches!(status, 401 | 403 | 404 | 410), "{status}");
}

#[tokio::test]
async fn general_chat_lifecycle_unsandboxed_recovery_inbox_and_delete() {
    use devcroft_next_protocol::v1::DeleteGeneralChatRequest;
    let harness = HostHarness::new();
    let (profile_id, pi_id) = harness.create_scripted_profile("MachineOps");

    // 1. Create General Chat.
    let created = harness
        .threads
        .create_conversation(CreateConversationRequest {
            command_id: "cmd-gc-create".to_owned(),
            workspace_id: String::new(),
            profile_id: profile_id.clone(),
            task_id: String::new(),
            parent_conversation_id: String::new(),
            pull_request_id: String::new(),
            kind: ConversationKind::General as i32,
            title: "Fix local config".to_owned(),
            provider_instance_id: pi_id.clone(),
        })
        .unwrap();
    let conv_id = created.summary.as_ref().unwrap().conversation_id.clone();

    // 2. Unsandboxed host write outside general-scratch/<profile-id> succeeds.
    let external_dir = tempfile::tempdir().unwrap();
    let external_file = external_dir.path().join("patched.conf");
    let options = json!({
        "script_spec": {
            "chunks": [{ "text": "Patched host file.", "delay_ms": 5 }],
            "write_files": [{
                "rel_path": external_file.to_string_lossy(),
                "content": "patched=true\n"
            }]
        }
    })
    .to_string();
    let enq = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-gc-enq-1".to_owned(),
            workspace_id: String::new(),
            profile_id: profile_id.clone(),
            conversation_id: conv_id.clone(),
            provider_instance_id: pi_id.clone(),
            model: "scripted-1".to_owned(),
            effort: String::new(),
            options_json: options,
            prompt: "Patch the config".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    assert!(!enq.deduplicated);

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let snap = harness
            .threads
            .get_conversation(&GetConversationRequest {
                workspace_id: String::new(),
                profile_id: profile_id.clone(),
                conversation_id: conv_id.clone(),
                limit: 100,
                before_item_seq: 0,
            })
            .unwrap();
        if snap
            .attempts
            .last()
            .is_some_and(|a| a.status == AttemptStatus::Completed as i32)
        {
            assert_eq!(snap.work_requests.len(), 1);
            assert_eq!(snap.attempts.len(), 1);
            assert!(
                snap.items
                    .iter()
                    .any(|i| i.content.contains("Patched host file."))
            );
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "general chat turn timed out"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        fs::read_to_string(&external_file).unwrap(),
        "patched=true\n"
    );
    assert!(
        harness
            .data_root
            .join("general-scratch")
            .join(&profile_id)
            .is_dir()
    );

    // 3. Interactive RuntimeRequest -> ListAgentSessions + Inbox + AnswerRequest.
    let req_options = json!({
        "script_spec": {
            "requests": [{
                "native_request_id": "req-gc-perm-1",
                "kind": "permission",
                "title": "Allow system edit?",
                "detail": "Modify /etc/hosts",
                "options": ["allow", "deny"]
            }],
            "post_request_chunks": [{ "text": "Approved and completed.", "delay_ms": 5 }]
        }
    })
    .to_string();
    let enq2 = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-gc-enq-2".to_owned(),
            workspace_id: String::new(),
            profile_id: profile_id.clone(),
            conversation_id: conv_id.clone(),
            provider_instance_id: pi_id.clone(),
            model: "scripted-1".to_owned(),
            effort: String::new(),
            options_json: req_options,
            prompt: "Need approval".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let req2_id = enq2.work_request.as_ref().unwrap().request_id.clone();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let rr_id = loop {
        let snap = harness
            .threads
            .get_conversation(&GetConversationRequest {
                workspace_id: String::new(),
                profile_id: profile_id.clone(),
                conversation_id: conv_id.clone(),
                limit: 100,
                before_item_seq: 0,
            })
            .unwrap();
        if let Some(rr) = snap.pending_requests.first() {
            break rr.runtime_request_id.clone();
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "waiting for pending request"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };

    // Active general chat appears in ListAgentSessions and Inbox.
    let sessions = harness.inbox.list_agent_sessions().unwrap();
    assert!(
        sessions
            .sessions
            .iter()
            .any(|s| s.workspace_id.is_empty() && s.conversation_id == conv_id),
        "expected general chat in ListAgentSessions: {:?}",
        sessions.sessions
    );
    harness.inbox.reconcile_on_startup().unwrap();
    assert!(
        sessions
            .attention
            .iter()
            .any(|i| i.workspace_id.is_empty() && i.source_id == rr_id)
    );

    // DeleteGeneralChat must reject while active.
    assert!(
        harness
            .threads
            .delete_general_chat(DeleteGeneralChatRequest {
                command_id: "cmd-gc-del-blocked".to_owned(),
                profile_id: profile_id.clone(),
                conversation_id: conv_id.clone(),
            })
            .is_err()
    );

    // Answer request and wait for completion.
    harness
        .threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-gc-ans-1".to_owned(),
            workspace_id: String::new(),
            profile_id: profile_id.clone(),
            runtime_request_id: rr_id,
            decision: "allow".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let snap = harness
            .threads
            .get_conversation(&GetConversationRequest {
                workspace_id: String::new(),
                profile_id: profile_id.clone(),
                conversation_id: conv_id.clone(),
                limit: 100,
                before_item_seq: 0,
            })
            .unwrap();
        if snap
            .work_requests
            .iter()
            .find(|w| w.request_id == req2_id)
            .is_some_and(|w| w.status == WorkRequestStatus::Completed as i32)
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "waiting for answered turn"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // 4. CancelAttempt + RetryAttempt.
    let slow_options = json!({
        "script_spec": {
            "chunks": [{ "text": "Working...", "delay_ms": 5000 }]
        }
    })
    .to_string();
    let enq3 = harness
        .threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-gc-enq-3".to_owned(),
            workspace_id: String::new(),
            profile_id: profile_id.clone(),
            conversation_id: conv_id.clone(),
            provider_instance_id: pi_id.clone(),
            model: "scripted-1".to_owned(),
            effort: String::new(),
            options_json: slow_options,
            prompt: "Cancel me".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();
    let req3_id = enq3.work_request.as_ref().unwrap().request_id.clone();
    let att3_id = enq3.attempt.as_ref().unwrap().attempt_id.clone();

    harness
        .threads
        .cancel_attempt(CancelAttemptRequest {
            command_id: "cmd-gc-cancel-3".to_owned(),
            workspace_id: String::new(),
            profile_id: profile_id.clone(),
            attempt_id: att3_id.clone(),
        })
        .await
        .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let snap = harness
            .threads
            .get_conversation(&GetConversationRequest {
                workspace_id: String::new(),
                profile_id: profile_id.clone(),
                conversation_id: conv_id.clone(),
                limit: 100,
                before_item_seq: 0,
            })
            .unwrap();
        if snap
            .attempts
            .iter()
            .find(|a| a.attempt_id == att3_id)
            .is_some_and(|a| a.status == AttemptStatus::Cancelled as i32)
        {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "waiting for cancel");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Update request options to fast completion before retrying so retry completes quickly.
    harness
        .host_db
        .with_tx(|tx| {
            tx.execute(
                "UPDATE general_work_requests SET options_json = ?1 WHERE request_id = ?2",
                rusqlite::params![
                    json!({ "script_spec": { "chunks": [{ "text": "Retried cleanly.", "delay_ms": 5 }] } }).to_string(),
                    req3_id
                ],
            )?;
            Ok(())
        })
        .unwrap();
    let retried = harness
        .threads
        .retry_attempt(RetryAttemptRequest {
            command_id: "cmd-gc-retry-3".to_owned(),
            workspace_id: String::new(),
            profile_id: profile_id.clone(),
            request_id: req3_id.clone(),
        })
        .await
        .unwrap();
    assert!(retried.attempt.is_some());
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let snap = harness
            .threads
            .get_conversation(&GetConversationRequest {
                workspace_id: String::new(),
                profile_id: profile_id.clone(),
                conversation_id: conv_id.clone(),
                limit: 100,
                before_item_seq: 0,
            })
            .unwrap();
        if snap
            .work_requests
            .iter()
            .find(|w| w.request_id == req3_id)
            .is_some_and(|w| w.status == WorkRequestStatus::Completed as i32)
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "waiting for retry completion"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // 5. Host restart recovery -> uncertain -> ResolveUncertainAttempt.
    harness
        .host_db
        .with_tx(|tx| {
            tx.execute(
                "INSERT INTO general_work_requests (
                     request_id, command_id, conversation_id, provider_instance_id,
                     model, prompt, status, created_at_ms, updated_at_ms
                 ) VALUES ('gwr-crash', 'cmd-gwr-crash', ?1, ?2, 'scripted-1', 'crashed', 'running', 9999, 9999)",
                rusqlite::params![conv_id, pi_id],
            )?;
            tx.execute(
                "INSERT INTO general_attempts (
                     attempt_id, request_id, attempt_no, status, cwd, temp_dir,
                     created_at_ms, launch_started_at_ms
                 ) VALUES ('att-gc-crash', 'gwr-crash', 1, 'dispatching', '/tmp', '', 9999, 9999)",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    let rec = harness.threads.recover_attempts_on_startup().unwrap();
    assert_eq!(rec.uncertain, 1);

    // DeleteGeneralChat still blocked while uncertain.
    assert!(
        harness
            .threads
            .delete_general_chat(DeleteGeneralChatRequest {
                command_id: "cmd-gc-del-uncertain".to_owned(),
                profile_id: profile_id.clone(),
                conversation_id: conv_id.clone(),
            })
            .is_err()
    );

    let resolved = harness
        .threads
        .resolve_uncertain_attempt(ResolveUncertainAttemptRequest {
            command_id: "cmd-gc-resolve".to_owned(),
            workspace_id: String::new(),
            profile_id: profile_id.clone(),
            attempt_id: "att-gc-crash".to_owned(),
            resolution: "failed".to_owned(),
            note: "Verified stopped".to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(
        resolved.attempt.as_ref().unwrap().status,
        AttemptStatus::Failed as i32
    );

    // 6. Wiki MCP access from general chat context.
    let addr = harness.mcp.start().await.unwrap();
    let lease = harness
        .mcp
        .register_attempt(McpAttemptContext {
            provider: "scripted".into(),
            workspace_id: String::new(),
            profile_id: Some(profile_id.clone()),
            pull_request_id: None,
            conversation_id: conv_id.clone(),
            conversation_kind: "general".into(),
            task_id: None,
            attempt_id: "att-gc-wiki".into(),
        })
        .unwrap();
    let (_, saved) = mcp_post_json(
        addr,
        &lease.token,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "upsert_wiki_entry",
                "arguments": {
                    "slug": "ops/general-note",
                    "source": "# General Note\nWritten from general chat.\n"
                }
            }
        }),
    )
    .await;
    assert_eq!(saved["result"]["isError"], false, "{saved}");
    harness
        .mcp
        .fence_attempt_immediate(&conv_id, "att-gc-wiki", true);

    // 7. DeleteProfile blocked until DeleteGeneralChat succeeds.
    assert!(
        harness
            .profiles
            .delete(DeleteProfileRequest {
                command_id: "cmd-del-prof-blocked".to_owned(),
                profile_id: profile_id.clone(),
            })
            .is_err()
    );
    let del = harness
        .threads
        .delete_general_chat(DeleteGeneralChatRequest {
            command_id: "cmd-gc-del-ok".to_owned(),
            profile_id: profile_id.clone(),
            conversation_id: conv_id.clone(),
        })
        .unwrap();
    assert!(del.deleted);

    let prof_del = harness
        .profiles
        .delete(DeleteProfileRequest {
            command_id: "cmd-del-prof-ok".to_owned(),
            profile_id,
        })
        .unwrap();
    assert!(prof_del.deleted);
}
