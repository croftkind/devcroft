use crate::support;

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use devcroft_agent_runtime::{
    ScriptChunk, ScriptFileWrite, ScriptRequest, ScriptSpec, process_start_time_ms,
};
use devcroft_host::{
    checkouts::{
        CheckoutIoLocks, FinalizedCheckpoint, capture_baseline_checkpoint,
        finalize_checkpoint_on_disk,
    },
    content::{ContentManager, ContentTestHooks, sha256_hex},
    db::{EventBus, HostDb, WORKSPACE_CREATION_MARKER, WorkspaceRegistry},
    error::HostError,
    inbox::InboxManager,
    mcp::{McpAttemptContext, McpServer, McpTestHooks},
    orchestrator::{Orchestrator, OrchestratorTestHooks},
    profiles::ProfileManager,
    terminal::TerminalManager,
    threads::ThreadManager,
    workspaces::WorkspaceManager,
};
use devcroft_protocol::v1::{
    AddWorkspaceRepoRequest, AnswerRequestRequest, AttemptStatus, CancelAttemptRequest,
    CleanupSessionRequest, ConversationKind, CreateConversationRequest, CreateTaskRequest,
    CreateWorkspaceRequest, DeleteProfileRequest, DeleteWorkspaceRequest, EnqueueWorkRequest,
    FileScope, GetConversationRequest, GetSessionDiffRequest, GetSessionRequest,
    ListArtifactsRequest, ListInboxRequest, OpenTerminalRequest, ProviderInstanceInput,
    ProviderKind, ReadFileRequest, RefreshRepoIndexRequest, RemoveWorkspaceRepoRequest,
    RenameSessionRequest, ResolveUncertainAttemptRequest, RetryAttemptRequest, SaveFileRequest,
    SessionDiffMode, StartReviewRequest, SubscribeEventsRequest, SubscribeInboxRequest,
    TerminalScope, UpsertArtifactRequest, UpsertProfileRequest, WorkRequestStatus,
    WorkspaceFileRef,
};
use serde_json::json;
use tokio_stream::StreamExt;

#[test]
fn task_images_are_deduplicated_and_workspace_scoped() {
    use devcroft_protocol::v1::{GetTaskImageRequest, PutTaskImageRequest};
    let harness = HostHarness::new();
    let profile_id = harness.create_profile("Images");
    let workspace = |name: &str| {
        harness
            .workspaces
            .create(CreateWorkspaceRequest {
                command_id: name.into(),
                profile_id: profile_id.clone(),
                clone_urls: harness.seed_repos(&[name]),
                name: name.into(),
                ..Default::default()
            })
            .unwrap()
            .summary
            .unwrap()
            .workspace_id
    };
    let workspace_id = workspace("Screenshots");
    let other = workspace("Other");
    let tasks =
        devcroft_host::tasks::TaskManager::new(harness.registry.clone(), harness.events.clone());
    let content = b"\x89PNG\r\n\x1a\nexample".to_vec();
    let put = |content| {
        tasks.put_task_image(PutTaskImageRequest {
            workspace_id: workspace_id.clone(),
            content,
        })
    };
    assert!(put(vec![0; 10]).is_err());
    let image = put(content.clone()).unwrap();
    assert_eq!(put(content.clone()).unwrap(), image);
    let get = |workspace_id| {
        tasks.get_task_image(GetTaskImageRequest {
            workspace_id,
            name: image.name.clone(),
        })
    };
    assert!(get(other).is_err());
    let loaded = get(workspace_id).unwrap();
    assert_eq!(loaded.mime_type, "image/png");
    assert_eq!(loaded.content, content);
}

#[test]
fn done_tasks_follow_completion_order_across_edits_and_reopening() {
    use devcroft_host::tasks::TaskManager;
    use devcroft_protocol::v1::{ListTasksRequest, UpdateTaskRequest};

    let harness = HostHarness::new();
    let workspace_id = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "task-order".into(),
            profile_id: harness.create_profile("Tasks"),
            name: "Tasks".into(),
            clone_urls: harness.seed_repos(&["api"]),
            ..Default::default()
        })
        .unwrap()
        .summary
        .unwrap()
        .workspace_id;
    let tasks = TaskManager::new(harness.registry.clone(), harness.events.clone());
    let create = |title: &str, status: &str| {
        tasks
            .create_task(CreateTaskRequest {
                workspace_id: workspace_id.clone(),
                title: title.into(),
                status: status.into(),
                ..Default::default()
            })
            .unwrap()
            .summary
            .unwrap()
            .task_id
    };
    let update = |id: &str, status: &str| {
        tasks
            .update_task(UpdateTaskRequest {
                workspace_id: workspace_id.clone(),
                task_id: id.into(),
                status: Some(status.into()),
                description: Some("Edited".into()),
                ..Default::default()
            })
            .unwrap();
    };
    let list = |status: &str| {
        tasks
            .list_tasks(ListTasksRequest {
                workspace_id: workspace_id.clone(),
                status: status.into(),
                ..Default::default()
            })
            .unwrap()
            .tasks
            .into_iter()
            .map(|t| t.task_id)
            .collect::<Vec<_>>()
    };

    let first = create("First", "done");
    let second = create("Second", "todo");
    let third = create("Third", "todo");
    // Separate transitions by more than the storage clock's millisecond resolution.
    thread::sleep(Duration::from_millis(5));
    update(&second, "done");
    update(&first, "done");
    assert_eq!(list(""), [third.clone(), second.clone(), first.clone()]);
    update(&first, "todo");
    assert_eq!(list("todo"), [first.clone(), third]);
    thread::sleep(Duration::from_millis(5));
    update(&first, "done");
    assert_eq!(list("done"), [first, second]);
}

#[tokio::test]
async fn task_hierarchy_progress_and_review_comments_follow_session_links() {
    use devcroft_host::tasks::TaskManager;
    use devcroft_protocol::v1::{
        ArchiveTaskRequest, DeleteTaskRequest, GetTaskRequest, LinkSessionTaskRequest,
        ListTasksRequest, UnlinkSessionTaskRequest, UpdateTaskRequest,
    };

    let harness = HostHarness::new();
    let workspace_id = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "task-lifecycle-workspace".into(),
            profile_id: harness.create_profile("Tasks"),
            name: "Tasks".into(),
            clone_urls: harness.seed_repos(&["api"]),
            ..Default::default()
        })
        .unwrap()
        .summary
        .unwrap()
        .workspace_id;
    let db = harness.registry.open(&workspace_id).unwrap();
    let session_id = "task-review-session";
    support::seed_idle_session(db.workspace_dir(), &workspace_id, session_id, "Task review");
    let review = "task-review-thread";
    db.with_tx(|conn| {
        conn.execute(
            "INSERT INTO main.conversations
                (conversation_id, kind, session_id, title, created_at_ms, updated_at_ms)
             VALUES (?1, 'session_review', ?2, 'Review', 1, 1)",
            (review, session_id),
        )?;
        Ok(())
    })
    .unwrap();
    let tasks = TaskManager::new(harness.registry.clone(), harness.events.clone());
    let parent_request = CreateTaskRequest {
        workspace_id: workspace_id.clone(),
        title: "Implement checkout".into(),
        description: "- [x] Design\n- [ ] Ship\n\n`- [x] Example`".into(),
        ..Default::default()
    };
    let parent = tasks
        .create_task(parent_request.clone())
        .unwrap()
        .summary
        .unwrap();
    let child = tasks
        .create_task(CreateTaskRequest {
            workspace_id: workspace_id.clone(),
            parent_task_id: parent.task_id.clone(),
            title: "Write tests".into(),
            description: "Cover account limits".into(),
            status: "done".into(),
            ..Default::default()
        })
        .unwrap()
        .summary
        .unwrap();
    assert_eq!(child.task_number, parent.task_number + 1);
    assert!(matches!(
        tasks.update_task(UpdateTaskRequest {
            workspace_id: workspace_id.clone(),
            task_id: parent.task_id.clone(),
            parent_task_id: Some(child.task_id.clone()),
            ..Default::default()
        }),
        Err(HostError::InvalidArgument(_))
    ));
    let lookup = GetTaskRequest {
        workspace_id: workspace_id.clone(),
        task_id: parent.task_id.clone(),
    };
    let detail = tasks.get_task(lookup.clone()).unwrap();
    assert_eq!(detail.subtasks[0].task_id, child.task_id);
    assert_eq!(detail.subtasks[0].description, "Cover account limits");
    let progress = detail.summary.unwrap().progress.unwrap();
    assert_eq!((progress.checklist_done, progress.checklist_total), (1, 2));
    assert_eq!((progress.subtask_done, progress.subtask_total), (1, 1));

    let addr = harness.mcp.start().await.unwrap();
    let review_lease = harness
        .mcp
        .register_attempt(McpAttemptContext {
            provider: "scripted".into(),
            workspace_id: workspace_id.clone(),
            session_id: Some(session_id.into()),
            conversation_id: review.into(),
            conversation_kind: "session_review".into(),
            attempt_id: "task-review-attempt".into(),
            ..Default::default()
        })
        .unwrap();
    let comment = |id| {
        json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {
                "name": "add_task_comment", "arguments": {"task_id": parent.task_id, "body": "Reviewed"}
            }
        })
    };
    let (_, unlinked) = mcp_post_json(addr, &review_lease.token, comment(1)).await;
    assert_eq!(unlinked["result"]["isError"], true);
    assert!(
        tasks
            .link_session_task(LinkSessionTaskRequest {
                workspace_id: workspace_id.clone(),
                session_id: session_id.into(),
                task_id: parent.task_id.clone(),
            })
            .unwrap()
            .linked
    );
    let (_, linked) = mcp_post_json(addr, &review_lease.token, comment(2)).await;
    assert_eq!(linked["result"]["isError"], false, "{linked}");
    let detail = tasks.get_task(lookup.clone()).unwrap();
    assert_eq!(detail.comments[0].conversation_id, review);
    assert_eq!(
        detail
            .summary
            .unwrap()
            .progress
            .unwrap()
            .active_session_count,
        1
    );
    assert!(
        tasks
            .unlink_session_task(UnlinkSessionTaskRequest {
                workspace_id: workspace_id.clone(),
                session_id: session_id.into(),
                task_id: parent.task_id.clone(),
            })
            .unwrap()
            .unlinked
    );
    let (_, unlinked_again) = mcp_post_json(addr, &review_lease.token, comment(3)).await;
    assert_eq!(unlinked_again["result"]["isError"], true);

    tasks
        .archive_task(ArchiveTaskRequest {
            workspace_id: workspace_id.clone(),
            task_id: child.task_id.clone(),
            archived: true,
        })
        .unwrap();
    let query = ListTasksRequest {
        workspace_id: workspace_id.clone(),
        query: format!("#{}", child.task_number),
        ..Default::default()
    };
    assert!(tasks.list_tasks(query.clone()).unwrap().tasks.is_empty());
    let archived = tasks
        .list_tasks(ListTasksRequest {
            include_archived: true,
            ..query
        })
        .unwrap();
    assert_eq!(archived.tasks[0].task_id, child.task_id);
    let progress = tasks
        .get_task(lookup)
        .unwrap()
        .summary
        .unwrap()
        .progress
        .unwrap();
    assert_eq!(progress.subtask_total, 0);
    assert_eq!(progress.session_count, 0);
    assert!(
        tasks
            .delete_task(DeleteTaskRequest {
                workspace_id: workspace_id.clone(),
                task_id: parent.task_id,
            })
            .unwrap()
            .deleted
    );
    assert!(matches!(
        tasks.get_task(GetTaskRequest {
            workspace_id,
            task_id: child.task_id,
        }),
        Err(HostError::NotFound(_))
    ));
    harness.mcp.shutdown();
}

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
    fn session_with_checkouts(
        &self,
        workspace_id: String,
        session_id: String,
        title: String,
    ) -> devcroft_protocol::v1::Session {
        let repos = support::seed_idle_session(
            &self.registry.workspace_dir(&workspace_id).unwrap(),
            &workspace_id,
            &session_id,
            &title,
        );
        self.workspaces
            .checkout_session_repos(devcroft_protocol::v1::CheckoutSessionReposRequest {
                workspace_id,
                session_id,
                repos,
            })
            .unwrap()
    }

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
        let pull_requests = Arc::new(devcroft_host::pull_requests::PullRequestManager::new(
            Arc::clone(&registry),
            Arc::clone(&profiles),
            Arc::clone(&inbox),
            Arc::clone(&events),
        ));
        let mcp = McpServer::new(
            Arc::clone(&workspaces),
            Arc::clone(&content),
            devcroft_host::wiki::WikiManager::new(data_root.join("wiki"), Arc::clone(&events)),
            Arc::clone(&pull_requests),
            Arc::new(devcroft_host::tasks::TaskManager::new(
                Arc::clone(&registry),
                Arc::clone(&events),
            )),
        );
        let orchestrator = Orchestrator::new(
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
        reopened.orchestrator.recover_attempts_on_startup().unwrap();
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
fn p1_workspace_deletion_intent_survives_partial_removal() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api"]);
    let profile_id = harness.create_profile("Work");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ws-del-test".to_owned(),
            profile_id,
            name: "Delete Me".to_owned(),
            clone_urls: urls,
            accent_color: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let ws_dir = harness.data_root.join("workspaces").join(&ws_id);

    // Simulate interruption after host.db recorded deletion intent (before ws_dir finished
    // removing, leaving workspace.db and repos intact with no marker file inside ws_dir).
    harness
        .host_db
        .with_tx(|tx| {
            tx.execute(
                "INSERT INTO workspace_deletions (workspace_id, created_at_ms)
                 VALUES (?1, 1)",
                rusqlite::params![ws_id],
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

    // Restart: recovery removes ws_dir.
    let harness = harness.restart();
    assert!(!ws_dir.exists());
    assert!(harness.workspaces.list("").unwrap().is_empty());
}

#[test]
fn p2_unpublished_workspace_directory_is_cleaned_up() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api"]);
    let profile_id = harness.create_profile("Work");

    // Crash before the transaction publishing this workspace commits.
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
    // Unpublished directory must not be exposed before recovery.
    assert!(harness.workspaces.list("").unwrap().is_empty());

    // After restart, recovery cleans up the unpublished workspace because the workspace was never published.
    let harness = harness.restart();
    assert!(!orphan_dir.exists());
    assert!(harness.workspaces.list("").unwrap().is_empty());

    // Retrying CreateWorkspace with the same command_id creates exactly one workspace.
    let req = CreateWorkspaceRequest {
        command_id: "cmd-ws-create-retry".to_owned(),
        profile_id,
        name: "Published".to_owned(),
        clone_urls: urls,
        accent_color: String::new(),
    };
    harness.workspaces.create(req).unwrap();
    assert_eq!(harness.workspaces.list("").unwrap().len(), 1);
}

#[test]
fn p2_profile_deletion_coordinated_with_concurrent_workspace_creation() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api"]);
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
            accent_color: String::new(),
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
        assert_eq!(payload["item"]["source_kind"], expected);
        assert_eq!(payload["unread_count"], 1);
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
            accent_color: String::new(),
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
    assert_eq!(evt_ws.seq, 3);

    // Subscribe after workspace creation on the shared sequence, then perform task CRUD
    // followed by conversation creation and verify every event arrives live in strict seq order.
    let mut ws_stream = harness
        .threads
        .subscribe_events(SubscribeEventsRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            scope: "*".to_owned(),
            after_seq: evt_ws.seq,
        })
        .unwrap();

    let tasks = devcroft_host::tasks::TaskManager::new(
        Arc::clone(&harness.registry),
        Arc::clone(&harness.events),
    );
    let task_id = tasks
        .create_task(devcroft_protocol::v1::CreateTaskRequest {
            workspace_id: ws_id.clone(),
            title: "Track events".into(),
            ..Default::default()
        })
        .unwrap()
        .summary
        .unwrap()
        .task_id;
    tasks
        .update_task(devcroft_protocol::v1::UpdateTaskRequest {
            workspace_id: ws_id.clone(),
            task_id,
            status: Some("in_progress".into()),
            ..Default::default()
        })
        .unwrap();
    harness.session_with_checkouts(ws_id, "stream-session".into(), "Stream session".into());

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
    assert_eq!(e2.kind, "task_updated");
    assert_eq!(e3.kind, "session_checkout_changed");
    assert_eq!(e1.seq, evt_ws.seq + 1);
    assert_eq!(e2.seq, e1.seq + 1);
    assert_eq!(e3.seq, e2.seq + 1);
}

#[test]
fn p2_delete_workspace_retry_resumes_pending_cleanup() {
    use std::os::unix::fs::PermissionsExt;

    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api"]);
    let profile_id = harness.create_profile("Work");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ws-del-retry".to_owned(),
            profile_id,
            name: "Retry Delete WS".to_owned(),
            clone_urls: urls,
            accent_color: String::new(),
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
    let urls = harness.seed_repos(&["api"]);
    let prof_a = harness.create_profile("ProfileA");
    let prof_b = harness.create_profile("ProfileB");

    let ws_a = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ws-a".to_owned(),
            profile_id: prof_a,
            name: "WS A".to_owned(),
            clone_urls: urls.clone(),
            accent_color: String::new(),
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
            accent_color: String::new(),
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
    harness
        .host_db
        .with_tx(|tx| {
            tx.execute(
                "INSERT INTO workspace_deletions (workspace_id, created_at_ms)
                 VALUES (?1, 1)",
                rusqlite::params![ws_a],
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

    // Even BEFORE recovery runs, DeleteProfile(prof_b) MUST see committed ws-b and reject!
    let pre_recovery_del = harness
        .profiles
        .delete(DeleteProfileRequest {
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
        .delete(DeleteProfileRequest { profile_id: prof_b })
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
            accent_color: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;

    // Create two tasks: one to archive, one to delete.
    let task_arch = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-task-arch".to_owned(),
        "Session to archive".to_owned(),
    );
    let arch_id = task_arch.summary.unwrap().session_id;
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
                    "INSERT INTO main.artifacts (artifact_id, title, mime_type, created_at_ms, updated_at_ms)
                     VALUES ('art-1', 'Design Doc', 'text/markdown', 1, 1)",
                    [],
                )?;
                tx.execute(
                    "INSERT INTO main.session_artifacts (session_id, artifact_id, relation, created_at_ms)
                     VALUES (?1, 'art-1', 'produced', 1)",
                    rusqlite::params![arch_id],
                )?;
                tx.execute(
                    "INSERT INTO main.pull_requests (
                         pull_request_id, workspace_repo_id, pr_number, title, author, state,
                         base_ref, head_ref, base_oid, head_oid, watched, session_id, synced_at_ms
                     ) VALUES ('pr-1', ?1, 42, 'Auth PR', 'alice', 'open', 'main', 'feat', 'aaa', 'bbb', 1, ?2, 1)",
                    rusqlite::params![api_repo_id, arch_id],
                )?;
                tx.execute(
                    "INSERT INTO main.timeline_items (item_id, conversation_id, item_seq, role, kind, content, created_at_ms)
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
        .rename_session(RenameSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: arch_id.clone(),
            title: "done".to_owned(),
        })
        .unwrap();
    assert_eq!(done.summary.unwrap().title, "done");
    let arch_dir = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("sessions")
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
            scope: TerminalScope::SessionScoped as i32,
            workspace_id: ws_id.clone(),
            session_id: arch_id.clone(),
            repo_name: "api".to_owned(),
            cwd: String::new(),
            cols: 80,
            rows: 24,
            command: vec!["/bin/sh".to_owned(), "-c".to_owned(), "sleep 30".to_owned()],
            label: "task-term".to_owned(),
        })
        .unwrap();
    assert!(matches!(
        harness
            .workspaces
            .inspect_session_cleanup(GetSessionRequest {
                workspace_id: ws_id.clone(),
                session_id: arch_id.clone(),
            }),
        Err(HostError::FailedPrecondition(_))
    ));
    harness.terminals.close(&term.terminal_id);

    // Inspection reports warnings without changing the session.
    let confirming = harness
        .workspaces
        .inspect_session_cleanup(GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: arch_id.clone(),
        })
        .unwrap();
    assert!(confirming.cleanup_op.is_empty());
    assert_eq!(confirming.cleanup_phase, "active");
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

    // The session stays active across restart.
    let harness = harness.restart();
    let rolled_back = harness
        .workspaces
        .get_session(&GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: arch_id.clone(),
        })
        .unwrap();
    assert_eq!(
        rolled_back.summary.as_ref().unwrap().cleanup_phase,
        "active"
    );
    assert_eq!(rolled_back.summary.as_ref().unwrap().cleanup_op, "");

    harness
        .workspaces
        .archive_session(CleanupSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: arch_id.clone(),
            delete_artifacts: false,
        })
        .unwrap();
    let harness = harness.restart();
    assert!(!arch_dir.exists());
    let archived = harness
        .workspaces
        .get_session(&GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: arch_id.clone(),
        })
        .unwrap();
    assert_eq!(archived.summary.as_ref().unwrap().cleanup_phase, "archived");
    assert_eq!(archived.summary.as_ref().unwrap().cleanup_op, "archive");
    assert_eq!(archived.main_conversation_id, arch_main_conv);
    assert_eq!(
        harness
            .content
            .list_artifacts(&ListArtifactsRequest {
                workspace_id: ws_id.clone(),
                session_id: arch_id.clone(),
                ..Default::default()
            })
            .unwrap()
            .artifacts
            .len(),
        1
    );
    assert_eq!(archived.pull_requests.len(), 1);

    let arch_retry = harness
        .workspaces
        .archive_session(CleanupSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: arch_id,
            delete_artifacts: false,
        })
        .unwrap();
    assert_eq!(arch_retry.cleanup_phase, "archived");
    assert!(!arch_retry.deleted);

    // Now test interrupted DeleteTask AND permission-retry DeleteTask!
    let task_del = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-task-del".to_owned(),
        "Session to delete".to_owned(),
    );
    let del_id = task_del.summary.unwrap().session_id;
    let generated = harness
        .content
        .upsert_artifact(UpsertArtifactRequest {
            workspace_id: ws_id.clone(),
            title: "Generated task notes".to_owned(),
            mime_type: "text/markdown".to_owned(),
            content: b"# Session notes".to_vec(),
            created_by_conversation_id: task_del.main_conversation_id.clone(),
            ..Default::default()
        })
        .unwrap()
        .artifact
        .unwrap();
    let retained = harness
        .content
        .upsert_artifact(UpsertArtifactRequest {
            workspace_id: ws_id.clone(),
            title: "Task plan".to_owned(),
            mime_type: "text/markdown".to_owned(),
            content: b"# Plan".to_vec(),
            created_by_conversation_id: task_del.main_conversation_id,
            ..Default::default()
        })
        .unwrap()
        .artifact
        .unwrap();
    let task_manager =
        devcroft_host::tasks::TaskManager::new(harness.registry.clone(), harness.events.clone());
    let linked_task = task_manager
        .create_task(CreateTaskRequest {
            workspace_id: ws_id.clone(),
            title: "Keep the plan".to_owned(),
            session_ids: vec![del_id.clone()],
            artifact_ids: vec![retained.artifact_id.clone()],
            ..Default::default()
        })
        .unwrap()
        .summary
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
        .join("sessions")
        .join(&del_id);

    let delete_preview = harness
        .workspaces
        .inspect_session_cleanup(GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: del_id.clone(),
        })
        .unwrap();
    assert_eq!(delete_preview.artifacts.len(), 1);
    assert_eq!(
        delete_preview.artifacts[0].artifact_id,
        generated.artifact_id
    );

    // A failed removal can be retried directly.
    let locked = del_dir.join("locked");
    fs::create_dir_all(&locked).unwrap();
    fs::write(locked.join("stuck.txt"), "x").unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();

    assert!(
        harness
            .workspaces
            .delete_session(CleanupSessionRequest {
                workspace_id: ws_id.clone(),
                session_id: del_id.clone(),
                delete_artifacts: true,
            })
            .is_err()
    );
    let stuck_task = harness
        .workspaces
        .get_session(&GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: del_id.clone(),
        })
        .unwrap();
    assert_eq!(stuck_task.summary.as_ref().unwrap().cleanup_phase, "active");
    assert_eq!(stuck_task.summary.as_ref().unwrap().cleanup_op, "");
    assert!(generated_dir.is_dir());

    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
    let harness = harness.restart();
    assert!(generated_dir.is_dir());
    harness
        .workspaces
        .delete_session(CleanupSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: del_id.clone(),
            delete_artifacts: true,
        })
        .unwrap();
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
    let task_manager =
        devcroft_host::tasks::TaskManager::new(harness.registry.clone(), harness.events.clone());
    let task = task_manager
        .get_task(devcroft_protocol::v1::GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: linked_task.task_id,
        })
        .unwrap();
    assert!(task.sessions.is_empty());
    assert_eq!(task.artifacts[0].artifact_id, retained.artifact_id);
    assert!(matches!(
        harness.workspaces.get_session(&GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: del_id.clone(),
        }),
        Err(HostError::NotFound(_))
    ));
}

#[test]
fn session_pinning_survives_restart_without_changing_activity_and_clears_on_archive() {
    let h = HostHarness::new();
    let workspace_id = h
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "pin-workspace".into(),
            profile_id: h.create_profile("Work"),
            name: "Pins".into(),
            clone_urls: h.seed_repos(&["api"]),
            ..Default::default()
        })
        .unwrap()
        .summary
        .unwrap()
        .workspace_id;
    let original = h
        .session_with_checkouts(
            workspace_id.clone(),
            "pin-session".into(),
            "Important".into(),
        )
        .summary
        .unwrap();
    assert!(!original.pinned);
    let request = |pinned| devcroft_protocol::v1::SetSessionPinnedRequest {
        workspace_id: workspace_id.clone(),
        session_id: original.session_id.clone(),
        pinned,
    };
    assert!(
        h.workspaces
            .set_session_pinned(request(true))
            .unwrap()
            .pinned
    );
    let h = h.restart();
    let stored = h.workspaces.get(&workspace_id).unwrap().sessions.remove(0);
    assert!(stored.pinned);
    assert_eq!(stored.updated_at_ms, original.updated_at_ms);
    assert!(
        !h.workspaces
            .set_session_pinned(request(false))
            .unwrap()
            .pinned
    );
    h.workspaces.set_session_pinned(request(true)).unwrap();
    h.workspaces
        .archive_session(CleanupSessionRequest {
            workspace_id: workspace_id.clone(),
            session_id: original.session_id.clone(),
            delete_artifacts: false,
        })
        .unwrap();
    assert!(!h.workspaces.get(&workspace_id).unwrap().sessions[0].pinned);
    assert!(matches!(
        h.workspaces.set_session_pinned(request(true)),
        Err(HostError::FailedPrecondition(_))
    ));
}

#[test]
fn only_one_concurrent_delete_removes_the_session() {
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
    let session_id = h
        .session_with_checkouts(
            workspace_id.clone(),
            "concurrent-delete-session".into(),
            "Disposable session".into(),
        )
        .summary
        .unwrap()
        .session_id;
    let confirmation = CleanupSessionRequest {
        workspace_id,
        session_id,
        delete_artifacts: true,
    };
    let start = std::sync::Barrier::new(2);
    thread::scope(|scope| {
        let delete = || {
            start.wait();
            h.workspaces.delete_session(confirmation.clone())
        };
        let first = scope.spawn(delete);
        let second = scope.spawn(delete);
        let response = first.join().unwrap();
        let other = second.join().unwrap();
        assert_ne!(response.is_ok(), other.is_ok());
        assert!(matches!(
            response.err().or_else(|| other.err()),
            Some(HostError::NotFound(_))
        ));
    });
}

#[test]
fn m2_2_cleanup_warnings_cover_other_local_branches_and_exclude_checkpoints() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api"]);
    let profile_id = harness.create_profile("Work");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ws-branches".to_owned(),
            profile_id,
            name: "Branches WS".to_owned(),
            clone_urls: urls,
            accent_color: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;

    let task = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-task-branches".to_owned(),
        "Other local branch task".to_owned(),
    );
    let session_id = task.summary.unwrap().session_id;
    let task_branch = task.repos[0].branch_name.clone();
    let api_dir = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("sessions")
        .join(&session_id)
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
        .inspect_session_cleanup(GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
        })
        .unwrap();
    assert_eq!(preview.cleanup_phase, "active");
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
        .inspect_session_cleanup(GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
        })
        .unwrap();
    assert_eq!(clean_preview.cleanup_phase, "active");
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
        .inspect_session_cleanup(GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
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
        .inspect_session_cleanup(GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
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
        .inspect_session_cleanup(GetSessionRequest {
            workspace_id: ws_id,
            session_id,
        })
        .unwrap();
    assert_eq!(tag_preview.warnings.len(), 1);
    assert_eq!(tag_preview.warnings[0].local_only_commit_count, 1);
}

#[test]
fn inspection_allows_terminals_and_archive_rechecks_them() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api"]);
    let profile_id = harness.create_profile("Work");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ws-fence".to_owned(),
            profile_id,
            name: "Fence WS".to_owned(),
            clone_urls: urls,
            accent_color: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;

    let task = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-task-fence".to_owned(),
        "Fence task".to_owned(),
    );
    let session_id = task.summary.unwrap().session_id;

    let preview = harness
        .workspaces
        .inspect_session_cleanup(GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
        })
        .unwrap();
    assert_eq!(preview.cleanup_phase, "active");
    let blocked_term = harness.terminals.open(&OpenTerminalRequest {
        scope: TerminalScope::SessionScoped as i32,
        workspace_id: ws_id.clone(),
        session_id: session_id.clone(),
        repo_name: "api".to_owned(),
        cwd: String::new(),
        cols: 80,
        rows: 24,
        command: vec!["/bin/sh".to_owned(), "-c".to_owned(), "sleep 30".to_owned()],
        label: "blocked".to_owned(),
    });
    let term = blocked_term.unwrap();
    assert!(matches!(
        harness.workspaces.archive_session(CleanupSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
            delete_artifacts: false
        }),
        Err(HostError::FailedPrecondition(_))
    ));
    harness.terminals.close(&term.terminal_id);
    let confirmed = harness
        .workspaces
        .archive_session(CleanupSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
            delete_artifacts: false,
        })
        .unwrap();
    assert_eq!(confirmed.cleanup_phase, "archived");

    // Archived task also rejects task-scoped terminals.
    assert!(matches!(
        harness.terminals.open(&OpenTerminalRequest {
            scope: TerminalScope::SessionScoped as i32,
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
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
    for round in 0..3 {
        let race_task = harness.session_with_checkouts(
            ws_id.clone(),
            format!("cmd-race-task-{round}"),
            format!("Race task {round}"),
        );
        let race_task_id = race_task.summary.unwrap().session_id;
        let barrier = Arc::new(std::sync::Barrier::new(2));

        let b1 = Arc::clone(&barrier);
        let ws1 = Arc::clone(&harness.workspaces);
        let ws_id1 = ws_id.clone();
        let tid1 = race_task_id.clone();
        let t_cleanup = std::thread::spawn(move || {
            b1.wait();
            ws1.archive_session(CleanupSessionRequest {
                workspace_id: ws_id1,
                session_id: tid1,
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
                scope: TerminalScope::SessionScoped as i32,
                workspace_id: ws_id2,
                session_id: tid2,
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
                assert_eq!(resp.cleanup_phase, "archived");
                assert!(
                    !harness
                        .terminals
                        .has_active_for_session(&ws_id, &race_task_id)
                );
            }
            (Err(HostError::FailedPrecondition(_)), Ok(info)) => {
                let phase = harness
                    .workspaces
                    .get_session(&GetSessionRequest {
                        workspace_id: ws_id.clone(),
                        session_id: race_task_id.clone(),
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
    let urls = harness.seed_repos(&["api"]);
    let profile_id = harness.create_profile("Work");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ws-explicit-cwd".to_owned(),
            profile_id,
            name: "Explicit Cwd WS".to_owned(),
            clone_urls: urls,
            accent_color: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;

    let task = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-task-explicit-cwd".to_owned(),
        "Explicit cwd terminal task".to_owned(),
    );
    let session_id = task.summary.unwrap().session_id;
    let api_dir = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("sessions")
        .join(&session_id)
        .join("repos/api");

    // 1. Open terminal using ONLY `cwd` (Unspecified scope, empty workspace_id/session_id) with a
    //    delayed file writer -> MUST be tracked as belonging to the task and block cleanup!
    let writer_term = harness
        .terminals
        .open(&OpenTerminalRequest {
            scope: TerminalScope::Unspecified as i32,
            workspace_id: String::new(),
            session_id: String::new(),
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
    assert_eq!(writer_term.session_id, session_id);
    assert_eq!(writer_term.scope, TerminalScope::SessionScoped as i32);
    assert!(
        harness
            .terminals
            .has_active_for_session(&ws_id, &session_id)
    );
    assert!(matches!(
        harness
            .workspaces
            .inspect_session_cleanup(GetSessionRequest {
                workspace_id: ws_id.clone(),
                session_id: session_id.clone(),
            }),
        Err(HostError::FailedPrecondition(_))
    ));

    // 2. Closing the terminal MUST terminate and reap the child process before returning, so the
    //    delayed writer never creates `new-after-close.txt` after cleanup preview!
    assert!(harness.terminals.close(&writer_term.terminal_id));
    assert!(
        !harness
            .terminals
            .has_active_for_session(&ws_id, &session_id)
    );

    let preview = harness
        .workspaces
        .inspect_session_cleanup(GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
        })
        .unwrap();
    assert_eq!(preview.cleanup_phase, "active");
    assert!(preview.warnings.is_empty());

    // Wait past the killed writer's 0.3s delay and confirm no late file was created.
    std::thread::sleep(std::time::Duration::from_millis(450));
    assert!(
        !api_dir.join("new-after-close.txt").exists(),
        "closed terminal child must be terminated before close() returns"
    );

    // Confirm archive -> explicit `cwd` into the archived task also fails with FailedPrecondition.
    let archived = harness
        .workspaces
        .archive_session(CleanupSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
            delete_artifacts: false,
        })
        .unwrap();
    assert_eq!(archived.cleanup_phase, "archived");
    assert!(matches!(
        harness.terminals.open(&OpenTerminalRequest {
            scope: TerminalScope::Unspecified as i32,
            workspace_id: String::new(),
            session_id: String::new(),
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
    let urls = harness.seed_repos(&["api", "shared"]);
    let profile_id = harness.create_profile("Work");

    for round in 0..3 {
        let ws = harness
            .workspaces
            .create(CreateWorkspaceRequest {
                command_id: format!("cmd-ws-conc-idx-{round}"),
                profile_id: profile_id.clone(),
                name: format!("Concurrent Index WS {round}"),
                clone_urls: urls.clone(),
                accent_color: String::new(),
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
                workspace_id: ws_id1,
            })
        });

        let b2 = Arc::clone(&barrier);
        let ws2 = Arc::clone(&harness.workspaces);
        let ws_id2 = ws_id.clone();
        let t_remove = std::thread::spawn(move || {
            b2.wait();
            ws2.remove_repo(RemoveWorkspaceRepoRequest {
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

fn create_scripted_and_codex_profile(
    harness: &HostHarness,
    name: &str,
) -> (String, String, String) {
    let profile = harness
        .profiles
        .upsert(UpsertProfileRequest {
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
) -> devcroft_protocol::v1::ConversationSnapshot {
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
) -> devcroft_protocol::v1::ConversationSnapshot {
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
            accent_color: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-task-24-lease".to_owned(),
        "Direct session_main work".to_owned(),
    );
    let session_id = task.summary.unwrap().session_id;
    let main_conv = task.main_conversation_id;

    let task_repos_dir = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("sessions")
        .join(&session_id)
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
            content: "hello from session_main\n".to_owned(),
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
    let resp1 = harness
        .orchestrator
        .enqueue_work(req1.clone())
        .await
        .unwrap();
    assert!(!resp1.deduplicated);
    let replay = harness
        .orchestrator
        .enqueue_work(req1.clone())
        .await
        .unwrap();
    assert!(replay.deduplicated);
    assert_eq!(
        replay.work_request.unwrap().request_id,
        resp1.work_request.unwrap().request_id
    );
    assert_eq!(
        replay.user_item.unwrap().item_id,
        resp1.user_item.unwrap().item_id
    );
    let conflict = EnqueueWorkRequest {
        prompt: "Changed".into(),
        ..req1.clone()
    };
    assert!(matches!(
        harness.orchestrator.enqueue_work(conflict).await,
        Err(HostError::CommandConflict(_))
    ));
    let att1 = resp1.attempt.expect("turn 1 admitted immediately");
    assert_eq!(att1.attempt_no, 1);
    assert_eq!(att1.locked_repos, vec!["api", "client", "shared"]);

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
        .get_session(&GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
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
        .orchestrator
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
        harness
            .workspaces
            .inspect_session_cleanup(GetSessionRequest {
                workspace_id: ws_id.clone(),
                session_id: session_id.clone(),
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
        .orchestrator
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

    // Answer Turn 1's permission request.
    let ans_req = AnswerRequestRequest {
        workspace_id: ws_id.clone(),
        profile_id: String::new(),
        runtime_request_id: rr.runtime_request_id.clone(),
        decision: "approve".to_owned(),
        answer_json: "{}".to_owned(),
    };
    let ans_resp = harness
        .orchestrator
        .answer_request(ans_req.clone())
        .await
        .unwrap();
    assert!(!ans_resp.deduplicated);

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
        "hello from session_main\n"
    );

    // Scratch dir deleted after confirmed stop.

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
        .get_session(&GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id,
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
            accent_color: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-task-24-locks".to_owned(),
        "Lock contention".to_owned(),
    );
    let session_id = task.summary.unwrap().session_id;
    let main_conv = task.main_conversation_id;

    // Create two session_child conversations.
    let child_a = harness
        .threads
        .create_conversation(CreateConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            session_id: session_id.clone(),
            parent_conversation_id: main_conv.clone(),
            pull_request_id: String::new(),
            kind: ConversationKind::SessionChild as i32,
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
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            session_id: session_id.clone(),
            parent_conversation_id: main_conv.clone(),
            pull_request_id: String::new(),
            kind: ConversationKind::SessionChild as i32,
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
        .orchestrator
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
        .orchestrator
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

    // Direct `session_main` prompt (empty target_repos) while Child A holds `api`:
    // MUST default to read-only mode at `<task-root>/repos` (`locked_repos = []`) and run immediately!
    let main_ro_spec = ScriptSpec {
        chunks: vec![ScriptChunk {
            text: "Inspected read-only while child works.".to_owned(),
            delay_ms: 5,
        }],
        ..Default::default()
    };
    let main_ro = harness
        .orchestrator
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
    let main_ro_att = main_ro.attempt.expect("session_main admitted read-only");
    assert!(main_ro_att.locked_repos.is_empty());
    wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &main_conv,
        &main_ro_att.attempt_id,
        &[AttemptStatus::Completed],
    )
    .await;

    // Explicit non-overlapping subset `target_repos = ["client"]` on `session_main` while Child A
    // holds `api`: acquires `client` directly and writes in parallel!
    let main_client_spec = ScriptSpec {
        write_files: vec![ScriptFileWrite {
            rel_path: "client/main_parallel.txt".to_owned(),
            content: "parallel-client\n".to_owned(),
        }],
        ..Default::default()
    };
    let main_client = harness
        .orchestrator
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
    let main_client_att = main_client.attempt.expect("session_main subset admitted");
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
        .orchestrator
        .answer_request(AnswerRequestRequest {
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
        .join("sessions")
        .join(&session_id)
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
            accent_color: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-task-24-cancel".to_owned(),
        "Cancel & Retry".to_owned(),
    );
    let session_id = task.summary.unwrap().session_id;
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
        .orchestrator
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
        .orchestrator
        .cancel_attempt(CancelAttemptRequest {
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
        workspace_id: ws_id.clone(),
        profile_id: String::new(),
        request_id: wr1.request_id.clone(),
    };
    let retry_resp = harness
        .orchestrator
        .retry_attempt(retry_req.clone())
        .await
        .unwrap();
    assert!(!retry_resp.deduplicated);
    let att2 = retry_resp.attempt.expect("retry attempt admitted");
    assert_eq!(att2.attempt_no, 2);
    assert_ne!(att2.attempt_id, att1.attempt_id);

    let wait2 = wait_for_attempt_status_in_harness(
        &harness,
        &ws_id,
        &main_conv,
        &att2.attempt_id,
        &[AttemptStatus::WaitingForInput],
    )
    .await;
    harness
        .orchestrator
        .answer_request(AnswerRequestRequest {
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
        .orchestrator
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
        .get_session(&GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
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
            .orchestrator
            .retry_attempt(RetryAttemptRequest {
                workspace_id: ws_id.clone(),
                profile_id: String::new(),
                request_id: unc_wr.request_id.clone(),
            })
            .await,
        Err(HostError::FailedPrecondition(_))
    ));

    // ResolveUncertainAttempt releases locks, finalizes checkpoint for `client`, and resolves Inbox!
    let resolved = harness
        .orchestrator
        .resolve_uncertain_attempt(ResolveUncertainAttemptRequest {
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
        .get_session(&GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id,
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
            accent_color: String::new(),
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
        let t = harness.session_with_checkouts(
            ws_id.clone(),
            format!("cmd-matrix-task-{idx}"),
            format!("Matrix Session {idx}"),
        );
        tasks.push((t.summary.unwrap().session_id, t.main_conversation_id));
    }

    let ws_dir = harness.data_root.join("workspaces").join(&ws_id);
    let ws_db = harness.registry.open(&ws_id).unwrap();

    // Session 1: Unspawned `dispatching` (process_pid IS NULL, acknowledged_at_ms IS NULL).
    let (t1_id, t1_conv) = &tasks[0];
    let t1_api = ws_dir.join("sessions").join(t1_id).join("repos/api");
    let cp_t1 = capture_baseline_checkpoint(&t1_api, "att-unspawned").unwrap();
    ws_db
        .with_tx(|tx| {
            tx.execute(
                "INSERT INTO main.work_requests (request_id, command_id, conversation_id, source_kind, provider_instance_id, model, prompt, status, created_at_ms, updated_at_ms)
                 VALUES ('wr-unspawned', 'cmd-wr-unsp', ?1, 'user', ?2, 'm', 'p', 'running', 1, 1)",
                rusqlite::params![t1_conv, scripted_pi],
            )?;
            tx.execute(
                "INSERT INTO main.attempts (attempt_id, request_id, attempt_no, status, cwd, locked_repos_json, created_at_ms)
                 VALUES ('att-unspawned', 'wr-unspawned', 1, 'dispatching', ?1, '[\"api\"]', 1)",
                rusqlite::params![t1_api.parent().unwrap().to_string_lossy()],
            )?;
            tx.execute(
                "UPDATE main.session_repos SET write_lock_attempt_id = 'att-unspawned' WHERE session_id = ?1 AND workspace_repo_id = ?2",
                rusqlite::params![t1_id, api_id],
            )?;
            tx.execute(
                "INSERT INTO main.attempt_checkpoints (attempt_id, workspace_repo_id, canonical_rel_path, before_ref, before_oid, before_head_oid, created_at_ms)
                 VALUES ('att-unspawned', ?1, ?2, ?3, ?4, ?5, 1)",
                rusqlite::params![api_id, format!("sessions/{t1_id}/repos/api"), cp_t1.before_ref, cp_t1.before_oid, cp_t1.before_head_oid],
            )?;
            Ok(())
        })
        .unwrap();

    // Session 2: Dirty-start crash with confirmed-dead PID (`running` -> `interrupted` + exact before/after diff)
    //         AND a `cancelling` attempt on a child conversation with confirmed-dead PID (`cancelling` -> `cancelled`).
    let (t2_id, t2_conv) = &tasks[1];
    let t2_repos = ws_dir.join("sessions").join(t2_id).join("repos");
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
                "INSERT INTO main.work_requests (request_id, command_id, conversation_id, source_kind, provider_instance_id, model, prompt, status, created_at_ms, updated_at_ms)
                 VALUES ('wr-dead-dirty', 'cmd-wr-dd', ?1, 'user', ?2, 'm', 'p', 'running', 1, 1)",
                rusqlite::params![t2_conv, scripted_pi],
            )?;
            tx.execute(
                "INSERT INTO main.attempts (attempt_id, request_id, attempt_no, status, cwd, locked_repos_json, process_pid, process_start_ms, acknowledged_at_ms, created_at_ms)
                 VALUES ('att-dead-dirty', 'wr-dead-dirty', 1, 'running', ?1, '[\"api\",\"client\"]', ?2, 1, 2, 1)",
                rusqlite::params![t2_repos.to_string_lossy(), dead_pid],
            )?;
            tx.execute(
                "UPDATE main.session_repos SET write_lock_attempt_id = 'att-dead-dirty' WHERE session_id = ?1 AND workspace_repo_id IN (?2, ?3)",
                rusqlite::params![t2_id, api_id, client_id],
            )?;
            tx.execute(
                "INSERT INTO main.attempt_checkpoints (attempt_id, workspace_repo_id, canonical_rel_path, before_ref, before_oid, before_head_oid, created_at_ms)
                 VALUES ('att-dead-dirty', ?1, ?2, ?3, ?4, ?5, 1),
                        ('att-dead-dirty', ?6, ?7, ?8, ?9, ?10, 1)",
                rusqlite::params![
                    api_id, format!("sessions/{t2_id}/repos/api"), cp_t2_api.before_ref, cp_t2_api.before_oid, cp_t2_api.before_head_oid,
                    client_id, format!("sessions/{t2_id}/repos/client"), cp_t2_client.before_ref, cp_t2_client.before_oid, cp_t2_client.before_head_oid,
                ],
            )?;
            // Second conversation in Session 2 in `cancelling` with dead PID on `shared`.
            tx.execute(
                "INSERT INTO main.conversations (conversation_id, kind, session_id, parent_conversation_id, title, provider_instance_id, created_at_ms, updated_at_ms)
                 VALUES ('conv-t2-cancelling', 'session_child', ?1, ?2, 'Cancelling child', ?3, 1, 1)",
                rusqlite::params![t2_id, t2_conv, scripted_pi],
            )?;
            tx.execute(
                "INSERT INTO main.work_requests (request_id, command_id, conversation_id, source_kind, provider_instance_id, model, prompt, status, created_at_ms, updated_at_ms)
                 VALUES ('wr-dead-cancel', 'cmd-wr-dc', 'conv-t2-cancelling', 'user', ?1, 'm', 'p', 'running', 1, 1)",
                rusqlite::params![scripted_pi],
            )?;
            tx.execute(
                "INSERT INTO main.attempts (attempt_id, request_id, attempt_no, status, cwd, locked_repos_json, process_pid, process_start_ms, acknowledged_at_ms, created_at_ms)
                 VALUES ('att-dead-cancel', 'wr-dead-cancel', 1, 'cancelling', ?1, '[\"shared\"]', ?2, 1, 2, 1)",
                rusqlite::params![t2_repos.join("shared").to_string_lossy(), dead_pid],
            )?;
            tx.execute(
                "UPDATE main.session_repos SET write_lock_attempt_id = 'att-dead-cancel' WHERE session_id = ?1 AND workspace_repo_id = ?2",
                rusqlite::params![t2_id, shared_id],
            )?;
            Ok(())
        })
        .unwrap();

    // Session 3: Live surviving subprocess in its own process group -> MUST become `uncertain` and
    //         RETAIN lock until `ResolveUncertainAttempt` terminates it!
    let (t3_id, t3_conv) = &tasks[2];
    let t3_api = ws_dir.join("sessions").join(t3_id).join("repos/api");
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
                "INSERT INTO main.work_requests (request_id, command_id, conversation_id, source_kind, provider_instance_id, model, prompt, status, created_at_ms, updated_at_ms)
                 VALUES ('wr-alive', 'cmd-wr-alive', ?1, 'user', ?2, 'm', 'p', 'running', 1, 1)",
                rusqlite::params![t3_conv, scripted_pi],
            )?;
            tx.execute(
                "INSERT INTO main.attempts (attempt_id, request_id, attempt_no, status, cwd, locked_repos_json, process_pid, process_start_ms, acknowledged_at_ms, created_at_ms)
                 VALUES ('att-alive', 'wr-alive', 1, 'running', ?1, '[\"api\"]', ?2, ?3, 2, 1)",
                rusqlite::params![t3_api.to_string_lossy(), sleeper_pid as i64, sleeper_start_ms],
            )?;
            tx.execute(
                "UPDATE main.session_repos SET write_lock_attempt_id = 'att-alive' WHERE session_id = ?1 AND workspace_repo_id = ?2",
                rusqlite::params![t3_id, api_id],
            )?;
            tx.execute(
                "INSERT INTO main.attempt_checkpoints (attempt_id, workspace_repo_id, canonical_rel_path, before_ref, before_oid, before_head_oid, created_at_ms)
                 VALUES ('att-alive', ?1, ?2, ?3, ?4, ?5, 1)",
                rusqlite::params![api_id, format!("sessions/{t3_id}/repos/api"), cp_t3.before_ref, cp_t3.before_oid, cp_t3.before_head_oid],
            )?;
            Ok(())
        })
        .unwrap();

    // Session 4: Dead PID, but `.git` removed so checkpoint reconciliation FAILS -> MUST become `uncertain` & retain lock!
    let (t4_id, t4_conv) = &tasks[3];
    let t4_api = ws_dir.join("sessions").join(t4_id).join("repos/api");
    let cp_t4 = capture_baseline_checkpoint(&t4_api, "att-ckpt-fail").unwrap();
    fs::remove_dir_all(t4_api.join(".git")).unwrap();
    ws_db
        .with_tx(|tx| {
            tx.execute(
                "INSERT INTO main.work_requests (request_id, command_id, conversation_id, source_kind, provider_instance_id, model, prompt, status, created_at_ms, updated_at_ms)
                 VALUES ('wr-ckpt-fail', 'cmd-wr-cf', ?1, 'user', ?2, 'm', 'p', 'running', 1, 1)",
                rusqlite::params![t4_conv, scripted_pi],
            )?;
            tx.execute(
                "INSERT INTO main.attempts (attempt_id, request_id, attempt_no, status, cwd, locked_repos_json, process_pid, process_start_ms, acknowledged_at_ms, created_at_ms)
                 VALUES ('att-ckpt-fail', 'wr-ckpt-fail', 1, 'running', ?1, '[\"api\"]', ?2, 1, 2, 1)",
                rusqlite::params![t4_api.to_string_lossy(), dead_pid],
            )?;
            tx.execute(
                "UPDATE main.session_repos SET write_lock_attempt_id = 'att-ckpt-fail' WHERE session_id = ?1 AND workspace_repo_id = ?2",
                rusqlite::params![t4_id, api_id],
            )?;
            tx.execute(
                "INSERT INTO main.attempt_checkpoints (attempt_id, workspace_repo_id, canonical_rel_path, before_ref, before_oid, before_head_oid, created_at_ms)
                 VALUES ('att-ckpt-fail', ?1, ?2, ?3, ?4, ?5, 1)",
                rusqlite::params![api_id, format!("sessions/{t4_id}/repos/api"), cp_t4.before_ref, cp_t4.before_oid, cp_t4.before_head_oid],
            )?;
            // The ACP leader exited, but the interrupted session never confirmed its PTY stopped.
            tx.execute(
                "INSERT INTO main.conversations (conversation_id, kind, session_id, parent_conversation_id, title, provider_instance_id, created_at_ms, updated_at_ms)
                 VALUES ('conv-t4-acp', 'session_child', ?1, ?2, 'ACP child', ?3, 1, 1)",
                rusqlite::params![t4_id, t4_conv, scripted_pi],
            )?;
            tx.execute(
                "INSERT INTO main.work_requests (request_id, command_id, conversation_id, source_kind, provider_instance_id, model, prompt, status, created_at_ms, updated_at_ms)
                 VALUES ('wr-acp-stop', 'cmd-wr-acp-stop', 'conv-t4-acp', 'user', ?1, 'm', 'p', 'running', 1, 1)",
                rusqlite::params![scripted_pi],
            )?;
            tx.execute(
                "INSERT INTO main.attempts (attempt_id, request_id, attempt_no, status, cwd, locked_repos_json, process_pid, process_start_ms, acknowledged_at_ms, launch_started_at_ms, requires_session_close, created_at_ms)
                 VALUES ('att-acp-stop', 'wr-acp-stop', 1, 'running', ?1, '[\"client\"]', ?2, 1, 2, 1, 1, 1)",
                rusqlite::params![t4_api.with_file_name("client").to_string_lossy(), dead_pid],
            )?;
            tx.execute(
                "UPDATE main.session_repos SET write_lock_attempt_id = 'att-acp-stop' WHERE session_id = ?1 AND workspace_repo_id = ?2",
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
            .get_session(&GetSessionRequest {
                workspace_id: ws_id.clone(),
                session_id: t1_id,
            })
            .unwrap()
            .repos
            .iter()
            .all(|r| r.write_lock_attempt_id.is_empty())
    );

    // Verify Row 2 & Row 3: dead PID dirty-start -> `interrupted` with exact before/after diff;
    // untouched `client` pruned; `cancelling` with dead PID -> `cancelled`; all Session 2 locks released!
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
            .get_session(&GetSessionRequest {
                workspace_id: ws_id.clone(),
                session_id: t2_id,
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
        .get_session(&GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: t3_id.clone(),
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
        .get_session(&GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: t4_id,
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

    // Resolve Session 3's alive uncertain attempt -> kills sleeper process group and releases lock!
    let res_alive = harness
        .orchestrator
        .resolve_uncertain_attempt(ResolveUncertainAttemptRequest {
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
            .get_session(&GetSessionRequest {
                workspace_id: ws_id,
                session_id: t3_id,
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
            accent_color: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-rev-p1-task".to_owned(),
        "Launch boundary crash".to_owned(),
    );
    let session_id = task.summary.unwrap().session_id;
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
        .orchestrator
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
        .get_session(&GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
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
        .orchestrator
        .resolve_uncertain_attempt(ResolveUncertainAttemptRequest {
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
    let urls = harness.seed_repos(&["api"]);
    let (profile_id, scripted_pi, _) =
        create_scripted_and_codex_profile(&harness, "Review-P1-Drop");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-rev-drop-ws".to_owned(),
            profile_id,
            name: "Dropped Future WS".to_owned(),
            clone_urls: urls,
            accent_color: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-rev-drop-task".to_owned(),
        "Drop enqueue future mid-admission".to_owned(),
    );
    let session_id = task.summary.unwrap().session_id;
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

    let orchestrator = Arc::clone(&harness.orchestrator);
    let ws_id_req = ws_id.clone();
    let conv_req = main_conv.clone();
    let enqueue_handle = tokio::spawn(async move {
        orchestrator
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
        .join("sessions")
        .join(&session_id)
        .join("repos/api/HOST_OWNED.txt");
    assert_eq!(
        fs::read_to_string(&api_file).unwrap(),
        "dispatched-despite-drop\n"
    );
    assert!(
        harness
            .workspaces
            .get_session(&GetSessionRequest {
                workspace_id: ws_id,
                session_id,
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
    let urls = harness.seed_repos(&["api"]);
    let (profile_id, scripted_pi, _) =
        create_scripted_and_codex_profile(&harness, "Review-P2-CancelRace");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-rev-cancel-ws".to_owned(),
            profile_id,
            name: "Cancel Race WS".to_owned(),
            clone_urls: urls,
            accent_color: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-rev-cancel-task".to_owned(),
        "Cancel vs runtime registration race".to_owned(),
    );
    let session_id = task.summary.unwrap().session_id;
    let main_conv = task.main_conversation_id;
    let api_dir = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("sessions")
        .join(&session_id)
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

    let orchestrator_enq = Arc::clone(&harness.orchestrator);
    let ws_id_enq = ws_id.clone();
    let conv_enq = main_conv.clone();
    let pi_enq = scripted_pi.clone();
    let enq_task = tokio::spawn(async move {
        orchestrator_enq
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
        .orchestrator
        .cancel_attempt(CancelAttemptRequest {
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

    let orchestrator_b = Arc::clone(&harness.orchestrator);
    let ws_id_b = ws_id.clone();
    let conv_b = main_conv.clone();
    let enq_b = tokio::spawn(async move {
        orchestrator_b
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
        .orchestrator
        .cancel_attempt(CancelAttemptRequest {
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
            .get_session(&GetSessionRequest {
                workspace_id: ws_id,
                session_id,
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
            accent_color: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-rev2-p1-task".to_owned(),
        "Watchdog vs handle install race".to_owned(),
    );
    let session_id = task.summary.unwrap().session_id;
    let main_conv = task.main_conversation_id;
    let api_dir = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("sessions")
        .join(&session_id)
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
            force_kill_wait_ms: Some(150),
            resolve_wait_ms: Some(100),
            ..Default::default()
        })));

    // Keep the provider alive while the test deliberately withholds its handle.
    // Force-kill wakes the delay immediately, even on a busy test runner.
    let opts1 = json!({
        "cancel_grace_ms": 30,
        "script_spec": ScriptSpec {
            ack_delay_ms: 5,
            chunks: vec![ScriptChunk {
                text: "slow write".to_owned(),
                delay_ms: 10_000,
            }],
            write_files: vec![ScriptFileWrite {
                rel_path: "api/late.txt".to_owned(),
                content: "late-write-must-not-happen\n".to_owned(),
            }],
            ..Default::default()
        }
    });

    let orchestrator_enq1 = Arc::clone(&harness.orchestrator);
    let ws_id_enq1 = ws_id.clone();
    let conv_enq1 = main_conv.clone();
    let pi_enq1 = scripted_pi.clone();
    let enq1_task = tokio::spawn(async move {
        orchestrator_enq1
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

    // An answer delivered before the runtime handle exists must remain retryable.
    let db = harness.registry.open(&ws_id).unwrap();
    db.with_tx(|tx| {
        tx.execute(
            "INSERT INTO main.runtime_requests(runtime_request_id, attempt_id, conversation_id,
            native_request_id, kind, status, title, detail, created_at_ms)
            VALUES ('early-answer', ?1, ?2, 'early', 'question', 'pending', 'Question', '', 1)",
            rusqlite::params![att1_id, main_conv],
        )?;
        Ok(())
    })
    .unwrap();
    let answer = harness
        .orchestrator
        .answer_request(AnswerRequestRequest {
            workspace_id: ws_id.clone(),
            runtime_request_id: "early-answer".into(),
            decision: "approve".into(),
            ..Default::default()
        })
        .await;
    let still_pending = db.with_conn(|conn| Ok(conn.query_row(
        "SELECT status='pending' AND resolved_at_ms IS NULL FROM runtime_requests WHERE runtime_request_id='early-answer'",
        [], |r| r.get::<_,bool>(0))?)).unwrap();
    assert!(matches!(answer, Err(HostError::FailedPrecondition(_))));
    assert!(still_pending);

    harness
        .orchestrator
        .cancel_attempt(CancelAttemptRequest {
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
        .orchestrator
        .resolve_uncertain_attempt(ResolveUncertainAttemptRequest {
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
        .get_session(&GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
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
        .orchestrator
        .resolve_uncertain_attempt(ResolveUncertainAttemptRequest {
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
            force_kill_wait_ms: Some(150),
            resolve_wait_ms: Some(100),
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
    let orchestrator_enq2 = Arc::clone(&harness.orchestrator);
    let ws_id_enq2 = ws_id.clone();
    let conv_enq2 = main_conv.clone();
    let enq2_task = tokio::spawn(async move {
        orchestrator_enq2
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
        .orchestrator
        .cancel_attempt(CancelAttemptRequest {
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
        .orchestrator
        .resolve_uncertain_attempt(ResolveUncertainAttemptRequest {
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
        .orchestrator
        .resolve_uncertain_attempt(ResolveUncertainAttemptRequest {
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
            .get_session(&GetSessionRequest {
                workspace_id: ws_id,
                session_id,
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
    let urls = harness.seed_repos(&["api"]);
    let (profile_id, scripted_pi, _) =
        create_scripted_and_codex_profile(&harness, "Review2-P2-EnqueueAttemptFilter");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-rev2-p2-ws".to_owned(),
            profile_id,
            name: "Enqueue Attempt Filter WS".to_owned(),
            clone_urls: urls,
            accent_color: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-rev2-p2-task".to_owned(),
        "Filter admitted attempt by request_id".to_owned(),
    );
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
    let orchestrator_a = Arc::clone(&harness.orchestrator);
    let ws_a = ws_id.clone();
    let conv_a = main_conv.clone();
    let pi_a = scripted_pi.clone();
    let opts_a = opts.clone();
    let enq_a_task = tokio::spawn(async move {
        orchestrator_a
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
        .orchestrator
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
            profile_id: profile_id.clone(),
            name: "MCP Artifacts".to_owned(),
            clone_urls: harness.seed_repos(&["api"]),
            ..Default::default()
        })
        .unwrap()
        .summary
        .unwrap()
        .workspace_id;
    // Topic discovery crosses session boundaries, but never workspace boundaries.
    let other_workspace = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "other-mcp-artifact-workspace".into(),
            profile_id,
            name: "Other workspace".into(),
            clone_urls: harness.seed_repos(&["unrelated"]),
            ..Default::default()
        })
        .unwrap()
        .summary
        .unwrap()
        .workspace_id;
    harness
        .content
        .upsert_artifact(UpsertArtifactRequest {
            workspace_id: other_workspace,
            title: "Private design".into(),
            mime_type: "text/markdown".into(),
            topic: Some("Private topic".into()),
            ..Default::default()
        })
        .unwrap();
    let task = harness.session_with_checkouts(
        workspace_id.clone(),
        "create-mcp-artifact-task".to_owned(),
        "Produce a report".to_owned(),
    );
    let session_id = task.summary.unwrap().session_id;
    let conversation_id = task.main_conversation_id;
    let context = McpAttemptContext {
        provider: "scripted".to_owned(),
        workspace_id: workspace_id.clone(),
        profile_id: None,
        pull_request_id: None,
        conversation_id: conversation_id.clone(),
        conversation_kind: "session_main".to_owned(),
        session_id: Some(session_id.clone()),
        attempt_id: "artifact-attempt-a".to_owned(),
        ..Default::default()
    };
    let lease_a = harness.mcp.register_attempt(context.clone()).unwrap();
    let list = ListArtifactsRequest {
        workspace_id: workspace_id.clone(),
        session_id: session_id.clone(),
        include_archived: false,
    };
    let create = json!({
        "tool_call_id": "publish-report", "topic": "  Design   reviews ", "title": "Session report", "mime_type": "text/html", "content": "<p>Report</p>",
        "assets": [
            {"logical_path": "report.css", "mime_type": "text/css", "content_base64": "cHt9"},
            {"logical_path": "img/chart.png", "mime_type": "image/png", "content_base64": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aG1sAAAAASUVORK5CYII="}
        ]
    });
    let call = |id, name, arguments| {
        json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": name, "arguments": arguments}
        })
    };
    let ws = harness.registry.open(&workspace_id).unwrap();
    ws.with_tx(|conn| {
        conn.execute_batch(
            "CREATE TRIGGER fail_produced_link BEFORE INSERT ON main.session_artifacts
            BEGIN SELECT RAISE(ABORT, 'test link failure'); END;",
        )?;
        Ok(())
    })
    .unwrap();
    let (_, failed) = mcp_post_json(
        addr,
        &lease_a.token,
        call(1, "create_artifact", create.clone()),
    )
    .await;
    assert_eq!(failed["result"]["isError"], true);
    assert!(
        harness
            .content
            .list_artifacts(&ListArtifactsRequest {
                session_id: String::new(),
                ..list.clone()
            })
            .unwrap()
            .artifacts
            .is_empty()
    );
    ws.with_tx(|conn| {
        conn.execute_batch("DROP TRIGGER fail_produced_link")?;
        Ok(())
    })
    .unwrap();

    // Send the call and close the client before reading the result.
    let body = serde_json::to_vec(&call(2, "create_artifact", create.clone())).unwrap();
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
        mcp_post_json(addr, &lease_a.token, call(3, "create_artifact", create)).await;
    let publication = &replayed["result"]["structuredContent"];
    assert_eq!(replayed["result"]["isError"], false);
    assert_eq!(publication["artifact"]["artifact_id"], artifact_id);
    assert_eq!(
        publication["artifact"]["created_by_conversation_id"],
        conversation_id
    );
    assert_eq!(publication["revision"]["rev"], 1);
    let assets = &publication["revision"]["assets"];
    assert_eq!(
        assets[0]["chat_markdown"],
        format!("![chart.png](devcroft:artifact/{artifact_id}/1/img/chart.png)")
    );
    assert!(assets[1].get("chat_markdown").is_none());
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
    let linked = harness
        .content
        .list_artifacts(&ListArtifactsRequest {
            workspace_id: workspace_id.clone(),
            session_id: session_id.clone(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(linked.artifacts.len(), 1);
    assert_eq!(linked.artifacts[0].artifact_id, artifact_id);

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
        "title": "Session report", "mime_type": "text/html", "content": "<p>Revised</p>"
    });
    let (status, fenced) = mcp_post_json(
        addr,
        &lease_a.token,
        call(4, "update_artifact", revise.clone()),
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
        "session_main",
        Some(session_id.clone()),
    );
    let (_, denied) = mcp_post_json(
        addr,
        &session.token,
        call(5, "update_artifact", revise.clone()),
    )
    .await;
    assert_eq!(denied["error"]["code"], -32601);
    let (_, revised) = mcp_post_json(
        addr,
        &lease_b.token,
        call(6, "update_artifact", revise.clone()),
    )
    .await;
    assert_eq!(revised["result"]["structuredContent"]["revision"]["rev"], 2);
    assert_eq!(
        revised["result"]["structuredContent"]["revision"]["author"]["attempt_id"],
        lease_b.attempt_id
    );

    let restore = json!({"artifact_id":artifact_id,"rev":1,"expected_rev":2});
    let other = harness
        .mcp
        .register_attempt(McpAttemptContext {
            session_id: Some("another-session".into()),
            conversation_id: "other-conversation".into(),
            attempt_id: "other-attempt".into(),
            ..context.clone()
        })
        .unwrap();
    let (_, denial) = mcp_post_json(
        addr,
        &other.token,
        call(14, "restore_artifact_revision", restore.clone()),
    )
    .await;
    assert_eq!(denial["result"]["isError"], true);
    let (_, restored) = mcp_post_json(
        addr,
        &lease_b.token,
        call(15, "restore_artifact_revision", restore),
    )
    .await;
    let revision = &restored["result"]["structuredContent"]["revision"];
    assert_eq!(revision["rev"], 3);
    assert_eq!(revision["author"]["kind"], "agent");
    assert_eq!(revision["assets"][1], assets[1]);
    assert_eq!(
        revision["assets"][0]["chat_markdown"],
        format!("![chart.png](devcroft:artifact/{artifact_id}/3/img/chart.png)")
    );
    let unlinked_id = harness
        .content
        .upsert_artifact(UpsertArtifactRequest {
            workspace_id: workspace_id.clone(),
            title: "Other report".to_owned(),
            topic: Some("design REVIEWS".into()),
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
            conversation_kind: "session_review".to_owned(),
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
    assert_eq!(entries[0]["topic"], "Design reviews");
    let (_, topics) = mcp_post_json(
        addr,
        &review.token,
        call(70, "list_artifact_topics", json!({})),
    )
    .await;
    assert_eq!(
        topics["result"]["structuredContent"],
        json!({
            "topics": [{"name":"Design reviews","artifact_count":2}]
        })
    );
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
    let (_, denied) = mcp_post_json(addr, &review.token, call(11, "update_artifact", revise)).await;
    assert_eq!(denied["error"]["code"], -32601);

    let root = ws
        .workspace_dir()
        .join("sessions")
        .join(&session_id)
        .join("repos");
    let pixel = [0x89, b'P', b'N', b'G', 0xff];
    fs::write(root.join("chart.png"), pixel).unwrap();
    fs::write(root.join("bad.jpg"), pixel).unwrap();
    fs::write(root.join("big.png"), vec![0; 2 * 1024 * 1024 + 1]).unwrap();
    fs::create_dir(root.join("folder.png")).unwrap();
    std::os::unix::fs::symlink(ws.workspace_dir(), root.join("escape")).unwrap();
    fs::write(ws.workspace_dir().join("private.png"), pixel).unwrap();
    for (i, path) in [
        "../repos/chart.png",
        "escape/private.png",
        "bad.jpg",
        "big.png",
        "folder.png",
        "/tmp/private.png",
    ]
    .iter()
    .enumerate()
    {
        let (_, invalid) = mcp_post_json(
            addr,
            &lease_b.token,
            call(
                20 + i as i32,
                "create_artifact",
                json!({
                    "title":"Invalid","mime_type":"image/png","file_path":path
                }),
            ),
        )
        .await;
        assert_eq!(invalid["result"]["isError"], true, "{path}: {invalid}");
    }
    let (_, image) = mcp_post_json(addr,&lease_b.token,call(30,"create_artifact",json!({
        "title":"Chart","mime_type":"image/png","file_path":"chart.png",
        "assets":[{"logical_path":"copy.png","mime_type":"image/png","file_path":root.join("chart.png")}]
    }))).await;
    let id = image["result"]["structuredContent"]["artifact"]["artifact_id"]
        .as_str()
        .unwrap();
    assert_eq!(
        image["result"]["structuredContent"]["revision"]["chat_markdown"],
        format!("![Chart](devcroft:artifact/{id}/1)")
    );
    let (_, updated) = mcp_post_json(addr,&lease_b.token,call(31,"update_artifact",json!({
        "artifact_id":id,"expected_rev":1,"title":"Chart","mime_type":"image/png","content_base64":"/w=="
    }))).await;
    assert_eq!(updated["result"]["structuredContent"]["revision"]["rev"], 2);
    let (_, original) = mcp_post_json(
        addr,
        &lease_b.token,
        call(32, "read_artifact", json!({"artifact_id":id,"rev":1})),
    )
    .await;
    assert_eq!(
        original["result"]["structuredContent"]["revision"]["content_base64"],
        "iVBOR/8="
    );
    assert_eq!(
        original["result"]["structuredContent"]["revision"]["assets"][0]["size_bytes"],
        5
    );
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
            accent_color: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;

    let chat_id = harness
        .session_with_checkouts(ws_id.clone(), "fence-session".into(), "MCP session".into())
        .main_conversation_id;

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
        .orchestrator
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
        .orchestrator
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
    let session_lease = harness.mcp.register_session(
        &ws_id,
        &chat_id,
        "session_main",
        Some("fence-session".into()),
    );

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
        .orchestrator
        .answer_request(AnswerRequestRequest {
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
    let tasks =
        devcroft_host::tasks::TaskManager::new(harness.registry.clone(), harness.events.clone());
    assert!(
        tasks
            .list_tasks(devcroft_protocol::v1::ListTasksRequest {
                workspace_id: ws_id.clone(),
                ..Default::default()
            })
            .unwrap()
            .tasks
            .is_empty(),
        "delayed Attempt A MCP call must never create a task during Attempt B"
    );

    // Even a clean stop cannot rebind a session credential to Attempt B.
    let (sess_b_status, _) = mcp_post_json(
        mcp_addr,
        &session_lease.token,
        json!({ "jsonrpc": "2.0", "id": 201, "method": "ping" }),
    )
    .await;
    assert_eq!(sess_b_status, 403);

    // Non-clean stop of Attempt B (CancelAttempt) MUST immediately revoke both Attempt B's token
    // AND the session token permanently—even after Attempt C starts!
    let (_url_b, token_b) = harness
        .mcp
        .active_endpoint_for_attempt(&att_b_id)
        .expect("Attempt B MCP token");
    harness
        .orchestrator
        .cancel_attempt(CancelAttemptRequest {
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
        .orchestrator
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
        .orchestrator
        .answer_request(AnswerRequestRequest {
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
            accent_color: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;

    let chat_id = harness
        .session_with_checkouts(
            ws_id.clone(),
            "mcp-start-cancel-session".into(),
            "MCP session".into(),
        )
        .main_conversation_id;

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
        let orchestrator = Arc::clone(&harness.orchestrator);
        let ws_id = ws_id.clone();
        let chat_id = chat_id.clone();
        let scripted_pi = scripted_pi.clone();
        async move {
            orchestrator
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
        .orchestrator
        .cancel_attempt(CancelAttemptRequest {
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
                conversation_kind: "session_main".to_owned(),
                session_id: None,
                attempt_id: att_id.clone(),
                ..Default::default()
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

#[test]
fn m2_6_read_save_file_locks_optimistic_hash_and_symlink_guards() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api"]);
    let profile_id = harness.create_profile("Work");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-m26-ws".to_owned(),
            profile_id,
            name: "M2.6 Files".to_owned(),
            clone_urls: urls,
            accent_color: String::new(),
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

    let task = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-m26-task".to_owned(),
        "M2.6 File Session".to_owned(),
    );
    let session_id = task.summary.unwrap().session_id;
    let task_api_ref = WorkspaceFileRef {
        workspace_id: ws_id.clone(),
        scope: FileScope::SessionRepo as i32,
        session_id: session_id.clone(),
        workspace_repo_id: api_id.clone(),
        rel_path: "README.md".to_owned(),
    };

    let large = harness
        .registry
        .open(&ws_id)
        .unwrap()
        .workspace_dir()
        .join(&task.repos[0].canonical_rel_path)
        .join("large.bin");
    fs::File::create(&large)
        .unwrap()
        .set_len(5 * 1024 * 1024)
        .unwrap();
    let result = harness.content.read_file(&ReadFileRequest {
        file_ref: Some(WorkspaceFileRef {
            rel_path: "large.bin".into(),
            ..task_api_ref.clone()
        }),
    });
    assert!(matches!(result, Err(HostError::FailedPrecondition(_))));
    fs::remove_file(large).unwrap();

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
            file_ref: Some(task_api_ref.clone()),
            content: b"# api\nedited-v1\n".to_vec(),
            expected_content_sha256: read1.content_sha256.clone(),
        })
        .unwrap();

    assert_eq!(save1.content_sha256, sha256_hex(b"# api\nedited-v1\n"));
    let evt = evt_rx.try_recv().expect("expected file_saved event");
    assert_eq!(evt.kind, "file_saved");

    // 5. Stale expected_content_sha256 -> FailedPrecondition, leaving disk untouched.
    let stale_err = harness
        .content
        .save_file(SaveFileRequest {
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
        scope: FileScope::SessionRepo as i32,
        session_id: session_id.clone(),
        workspace_repo_id: api_id.clone(),
        rel_path: "src/nested/new.rs".to_owned(),
    };
    let missing_expected_err = harness
        .content
        .save_file(SaveFileRequest {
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
        session_id: String::new(),
        workspace_repo_id: String::new(),
        rel_path: "AGENTS.md".to_owned(),
    };
    harness
        .content
        .save_file(SaveFileRequest {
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
                session_id: String::new(),
                workspace_repo_id: api_id.clone(),
                rel_path: "README.md".to_owned(),
            }),
        })
        .unwrap();
    assert_eq!(ws_repo_read.content, b"# api\n");

    // 8. Security guards: reject internal workspace paths, `.git`, `..`, and symlinks.
    for bad_rel in [
        format!("sessions/{session_id}/repos/api/README.md"),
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
                    session_id: String::new(),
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
                scope: FileScope::SessionRepo as i32,
                session_id: session_id.clone(),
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
        .join("sessions")
        .join(&session_id)
        .join("repos")
        .join("api");
    std::os::unix::fs::symlink(&outside_secret, task_api_dir.join("escape.txt")).unwrap();
    let sym_ref = WorkspaceFileRef {
        workspace_id: ws_id.clone(),
        scope: FileScope::SessionRepo as i32,
        session_id: session_id.clone(),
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
                file_ref: Some(sym_ref),
                content: b"OVERWRITTEN".to_vec(),
                expected_content_sha256: String::new(),
            })
            .unwrap_err(),
        HostError::InvalidArgument(_)
    ));
    assert_eq!(fs::read(&outside_secret).unwrap(), b"TOP_SECRET");

    // Inspection leaves editor buffers writable.
    let preview = harness
        .workspaces
        .inspect_session_cleanup(GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
        })
        .unwrap();
    assert_eq!(preview.cleanup_phase, "active");
    let confirming_read = harness
        .content
        .read_file(&ReadFileRequest {
            file_ref: Some(task_api_ref.clone()),
        })
        .unwrap();
    assert!(!confirming_read.read_only);
    harness
        .content
        .save_file(SaveFileRequest {
            file_ref: Some(task_api_ref),
            content: b"blocked".to_vec(),
            expected_content_sha256: confirming_read.content_sha256,
        })
        .unwrap();
}

#[tokio::test]
async fn m2_6_save_file_vs_admission_checkout_io_lock_serialization() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api"]);
    let (profile_id, pi_id) = harness.create_scripted_profile("Work Scripted");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-m26-race-ws".to_owned(),
            profile_id,
            name: "M2.6 Lock Race".to_owned(),
            clone_urls: urls,
            accent_color: String::new(),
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

    let task = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-m26-race-task".to_owned(),
        "M2.6 Race Session".to_owned(),
    );
    let session_id = task.summary.unwrap().session_id;
    let main_conv_id = task.main_conversation_id;

    let api_readme_ref = WorkspaceFileRef {
        workspace_id: ws_id.clone(),
        scope: FileScope::SessionRepo as i32,
        session_id: session_id.clone(),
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

    let orchestrator_for_enq = Arc::clone(&harness.orchestrator);
    let ws_id_enq = ws_id.clone();
    let conv_id_enq = main_conv_id.clone();
    let pi_id_enq = pi_id.clone();
    let enq_task = tokio::spawn(async move {
        orchestrator_for_enq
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
                    "SELECT write_lock_attempt_id FROM session_repos
                     WHERE session_id = ?1 AND workspace_repo_id = ?2",
                    rusqlite::params![session_id, api_id],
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
            file_ref: Some(WorkspaceFileRef {
                workspace_id: ws_id.clone(),
                scope: FileScope::WorkspaceRoot as i32,
                session_id: String::new(),
                workspace_repo_id: String::new(),
                rel_path: "AGENTS.md".to_owned(),
            }),
            content: b"# Still writable\n".to_vec(),
            expected_content_sha256: String::new(),
        })
        .unwrap();

    // Approve permission -> agent writes `agent-after-editor\n` and settles!
    harness
        .orchestrator
        .answer_request(AnswerRequestRequest {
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
        .get_session_diff(&GetSessionDiffRequest {
            workspace_id: ws_id,
            session_id,
            mode: SessionDiffMode::AttemptCheckpoint as i32,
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
            accent_color: String::new(),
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

    let task = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-m26-diff-t1".to_owned(),
        "Session 1".to_owned(),
    );
    let session_id = task.summary.unwrap().session_id;
    let main_conv_id = task.main_conversation_id;

    let task2 = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-m26-diff-t2".to_owned(),
        "Session 2".to_owned(),
    );
    let task2_id = task2.summary.unwrap().session_id;

    // 1. Clean task: all diff modes return empty, GetTask reports unmodified repos.
    let clean_base = harness
        .workspaces
        .get_session_diff(&GetSessionDiffRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
            mode: SessionDiffMode::Unspecified as i32,
            attempt_id: String::new(),
            workspace_repo_id: String::new(),
        })
        .unwrap();
    assert_eq!(clean_base.mode, SessionDiffMode::AgainstBase as i32);
    assert!(clean_base.repos.is_empty());

    // 2. Make a committed change in `api`, uncommitted SaveFile + untracked file in `client`,
    //    leave `shared` untouched.
    let api_dir = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("sessions")
        .join(&session_id)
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
            file_ref: Some(WorkspaceFileRef {
                workspace_id: ws_id.clone(),
                scope: FileScope::SessionRepo as i32,
                session_id: session_id.clone(),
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
            file_ref: Some(WorkspaceFileRef {
                workspace_id: ws_id.clone(),
                scope: FileScope::SessionRepo as i32,
                session_id: session_id.clone(),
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
        .get_session_diff(&GetSessionDiffRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
            mode: SessionDiffMode::AgainstBase as i32,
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
        .get_session(&GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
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
        .get_session_diff(&GetSessionDiffRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
            mode: SessionDiffMode::Uncommitted as i32,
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
        .get_session_diff(&GetSessionDiffRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
            mode: SessionDiffMode::AgainstBase as i32,
            attempt_id: String::new(),
            workspace_repo_id: api_id.clone(),
        })
        .unwrap();
    assert_eq!(api_only.repos.len(), 1);
    assert_eq!(api_only.repos[0].workspace_repo_id, api_id);

    let shared_only = harness
        .workspaces
        .get_session_diff(&GetSessionDiffRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
            mode: SessionDiffMode::AgainstBase as i32,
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
        .orchestrator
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
            file_ref: Some(WorkspaceFileRef {
                workspace_id: ws_id.clone(),
                scope: FileScope::SessionRepo as i32,
                session_id: session_id.clone(),
                workspace_repo_id: api_id,
                rel_path: "later.txt".to_owned(),
            }),
            content: b"after-attempt\n".to_vec(),
            expected_content_sha256: String::new(),
        })
        .unwrap();

    let cp_diff = harness
        .workspaces
        .get_session_diff(&GetSessionDiffRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
            mode: SessionDiffMode::AttemptCheckpoint as i32,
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
            .get_session_diff(&GetSessionDiffRequest {
                workspace_id: ws_id.clone(),
                session_id: session_id.clone(),
                mode: SessionDiffMode::AttemptCheckpoint as i32,
                attempt_id: String::new(),
                workspace_repo_id: String::new(),
            })
            .unwrap_err(),
        HostError::InvalidArgument(_)
    ));
    assert!(matches!(
        harness
            .workspaces
            .get_session_diff(&GetSessionDiffRequest {
                workspace_id: ws_id.clone(),
                session_id: session_id.clone(),
                mode: SessionDiffMode::AttemptCheckpoint as i32,
                attempt_id: "att-nonexistent".to_owned(),
                workspace_repo_id: String::new(),
            })
            .unwrap_err(),
        HostError::NotFound(_)
    ));
    assert!(matches!(
        harness
            .workspaces
            .get_session_diff(&GetSessionDiffRequest {
                workspace_id: ws_id.clone(),
                session_id: task2_id,
                mode: SessionDiffMode::AttemptCheckpoint as i32,
                attempt_id: att_id,
                workspace_repo_id: String::new(),
            })
            .unwrap_err(),
        HostError::InvalidArgument(_)
    ));

    // Archiving removes checkouts -> GetTaskDiff rejects with FailedPrecondition.
    harness
        .workspaces
        .inspect_session_cleanup(GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
        })
        .unwrap();
    harness
        .workspaces
        .archive_session(CleanupSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
            delete_artifacts: false,
        })
        .unwrap();
    assert!(matches!(
        harness
            .workspaces
            .get_session_diff(&GetSessionDiffRequest {
                workspace_id: ws_id,
                session_id,
                mode: SessionDiffMode::AgainstBase as i32,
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
            accent_color: String::new(),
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

    let task = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-m26-rev-task".to_owned(),
        "Review Session".to_owned(),
    );
    let session_id = task.summary.unwrap().session_id;
    let main_conv_id = task.main_conversation_id;

    // 1. [P0] Case-insensitive bypasses on macOS APFS MUST be rejected.
    for bad_ws_rel in [
        format!("SESSIONS/{session_id}/repos/api/README.md"),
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
                    session_id: String::new(),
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
                scope: FileScope::SessionRepo as i32,
                session_id: session_id.clone(),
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
        .join("sessions")
        .join(&session_id)
        .join("repos")
        .join("api");
    std::os::unix::fs::symlink(&outside_dir, task_api_dir.join("linked_dir")).unwrap();
    let linked_dir_ref = WorkspaceFileRef {
        workspace_id: ws_id.clone(),
        scope: FileScope::SessionRepo as i32,
        session_id: session_id.clone(),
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
        session_id: String::new(),
        workspace_repo_id: String::new(),
        rel_path: "AGENTS.md".to_owned(),
    };
    let initial_agents = harness
        .content
        .save_file(SaveFileRequest {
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
            file_ref: Some(r1),
            content: b"v1-a\n".to_vec(),
            expected_content_sha256: sha_a,
        })
    });
    let h2 = thread::spawn(move || {
        b2.wait();
        c2.save_file(SaveFileRequest {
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

    let ws_client_file = WorkspaceFileRef {
        workspace_id: ws_id.clone(),
        scope: FileScope::WorkspaceRoot as i32,
        session_id: String::new(),
        workspace_repo_id: String::new(),
        rel_path: "repos/client/note.txt".to_owned(),
    };
    harness
        .content
        .save_file(SaveFileRequest {
            file_ref: Some(ws_client_file.clone()),
            content: b"before-remove\n".to_vec(),
            expected_content_sha256: String::new(),
        })
        .unwrap();
    harness
        .workspaces
        .remove_repo(RemoveWorkspaceRepoRequest {
            workspace_id: ws_id.clone(),
            workspace_repo_id: client_id,
        })
        .unwrap();
    assert!(!ws_dir.join("repos").join("client").exists());

    // Fresh SaveFile targeting the removed repo fails NotFound and does NOT recreate the dir.
    let fresh_removed = harness
        .content
        .save_file(SaveFileRequest {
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
                session_id: String::new(),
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
            .join("sessions")
            .join(&session_id)
            .join("repos")
            .join("symtask"),
    )
    .unwrap();
    assert!(matches!(
        harness
            .terminals
            .open(&OpenTerminalRequest {
                scope: TerminalScope::SessionScoped as i32,
                workspace_id: ws_id.clone(),
                session_id: session_id.clone(),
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
            .join("sessions")
            .join(&session_id)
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
                session_id: String::new(),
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
    // WorkspaceRoot targeting `tasks/<session_id>/repos/api` or `<ws>` root:
    for bad_ws_cwd in [task_api_dir.clone(), ws_dir.clone()] {
        assert!(matches!(
            harness
                .terminals
                .open(&OpenTerminalRequest {
                    scope: TerminalScope::WorkspaceRoot as i32,
                    workspace_id: ws_id.clone(),
                    session_id: String::new(),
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
        .get_session_diff(&GetSessionDiffRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
            mode: SessionDiffMode::Uncommitted as i32,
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
        .orchestrator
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
        .get_session_diff(&GetSessionDiffRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
            mode: SessionDiffMode::AttemptCheckpoint as i32,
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
        .orchestrator
        .answer_request(AnswerRequestRequest {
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
        .inspect_session_cleanup(GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
        })
        .unwrap();
    harness
        .workspaces
        .archive_session(CleanupSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
            delete_artifacts: false,
        })
        .unwrap();
    let archived_read = harness
        .content
        .read_file(&ReadFileRequest {
            file_ref: Some(WorkspaceFileRef {
                workspace_id: ws_id,
                scope: FileScope::SessionRepo as i32,
                session_id,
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
    let urls = harness.seed_repos(&["api"]);
    let profile_id = harness.create_profile("Term EOF");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ynj-term-ws".to_owned(),
            profile_id,
            name: "Term EOF WS".to_owned(),
            clone_urls: urls,
            accent_color: String::new(),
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
            session_id: String::new(),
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
fn m2_6_art_ynjdsenw_preserve_whitespace_in_file_paths() {
    let harness = HostHarness::new();
    let urls = harness.seed_repos(&["api"]);
    let profile_id = harness.create_profile("Whitespace Paths");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ynj-ws-path".to_owned(),
            profile_id,
            name: "Whitespace WS".to_owned(),
            clone_urls: urls,
            accent_color: String::new(),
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
    let task = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-ynj-ws-task".to_owned(),
        "Whitespace Session".to_owned(),
    );
    let session_id = task.summary.unwrap().session_id;
    let task_api_dir = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("sessions")
        .join(&session_id)
        .join("repos")
        .join("api");

    fs::write(task_api_dir.join("notes.txt"), b"plain\n").unwrap();
    fs::write(task_api_dir.join(" notes.txt"), b"leading-space\n").unwrap();
    fs::write(task_api_dir.join("notes.txt "), b"trailing-space\n").unwrap();

    let leading_ref = WorkspaceFileRef {
        workspace_id: ws_id.clone(),
        scope: FileScope::SessionRepo as i32,
        session_id: session_id.clone(),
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
        scope: FileScope::SessionRepo as i32,
        session_id,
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
    let urls = harness.seed_repos(&["api"]);
    let profile_id = harness.create_profile("Opposing Staged");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ynj-staged-ws".to_owned(),
            profile_id,
            name: "Opposing Staged WS".to_owned(),
            clone_urls: urls,
            accent_color: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-ynj-staged-task".to_owned(),
        "Opposing Staged Session".to_owned(),
    );
    let session_id = task.summary.unwrap().session_id;
    let task_api_dir = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("sessions")
        .join(&session_id)
        .join("repos")
        .join("api");

    // Stage a change to README.md, then restore the working tree back to HEAD bytes
    // without unstaging. Real index still has a staged change that `git commit` would record!
    fs::write(task_api_dir.join("README.md"), b"# api staged change\n").unwrap();
    git(&task_api_dir, &["add", "README.md"]);
    fs::write(task_api_dir.join("README.md"), b"# api\n").unwrap();

    let uncommitted = harness
        .workspaces
        .get_session_diff(&GetSessionDiffRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
            mode: SessionDiffMode::Uncommitted as i32,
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
        .get_session_diff(&GetSessionDiffRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
            mode: SessionDiffMode::AgainstBase as i32,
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
        .get_session(&GetSessionRequest {
            workspace_id: ws_id,
            session_id,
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
            accent_color: String::new(),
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
    let task = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-ynj-cp-task".to_owned(),
        "Checkpoint Race Session".to_owned(),
    );
    let session_id = task.summary.unwrap().session_id;
    let main_conv_id = task.main_conversation_id;

    let ws_db = harness.registry.open(&ws_id).unwrap();
    let task_repos_dir = ws_db
        .workspace_dir()
        .join("sessions")
        .join(&session_id)
        .join("repos");
    let api_dir = task_repos_dir.join("api");
    let client_dir = task_repos_dir.join("client");
    let api_rel = format!("sessions/{session_id}/repos/api");
    let client_rel = format!("sessions/{session_id}/repos/client");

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
                "INSERT INTO main.work_requests (
                     request_id, command_id, conversation_id, source_kind, provider_instance_id,
                     model, prompt, status, created_at_ms, updated_at_ms
                 ) VALUES (?1, ?2, ?3, 'user', ?4, 'scripted-1', 'Edit api', 'running', ?5, ?5)",
                rusqlite::params![req_id, "cmd-req-ynj-1", main_conv_id, pi_id, now],
            )?;
            tx.execute(
                "INSERT INTO main.attempts (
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
        &session_id,
        &[api_id.clone(), client_id.clone()],
    );
    let guards: Vec<_> = mutexes.iter().map(|m| m.lock().unwrap()).collect();

    let ws_mgr = Arc::clone(&harness.workspaces);
    let ws_id_bg = ws_id.clone();
    let task_id_bg = session_id.clone();
    let diff_handle = thread::spawn(move || {
        ws_mgr.get_session_diff(&GetSessionDiffRequest {
            workspace_id: ws_id_bg,
            session_id: task_id_bg,
            mode: SessionDiffMode::AttemptCheckpoint as i32,
            attempt_id: att_id.to_owned(),
            workspace_repo_id: String::new(),
        })
    });

    // Wait until `get_session_diff` has executed its outer query and is waiting on `checkout_io_lock`.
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
                "DELETE FROM main.attempt_checkpoints WHERE attempt_id = ?1 AND workspace_repo_id = ?2",
                rusqlite::params![att_id, client_id],
            )?;
            Ok(())
        })
        .unwrap();
    fs::write(api_dir.join("post_settlement.txt"), b"must not leak\n").unwrap();
    fs::write(client_dir.join("post_prune.txt"), b"must not leak\n").unwrap();

    // Release locks -> waiting `get_session_diff` MUST reload fresh checkpoint state inside the lock!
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
fn m2_6_art_89z7j84e_explicit_repo_save_stays_bound_to_original_repo_id_across_replace() {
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
            accent_color: String::new(),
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
        session_id: String::new(),
        workspace_repo_id: String::new(),
        rel_path: "repos/client/notes.txt".to_owned(),
    };
    let seeded = harness
        .content
        .save_file(SaveFileRequest {
            file_ref: Some(client_notes_ref.clone()),
            content: b"original-bytes\n".to_vec(),
            expected_content_sha256: String::new(),
        })
        .unwrap();

    // Remove original `client` repo and add a DIFFERENT repo also named `client` whose `notes.txt`
    // happens to have the original pre-save bytes!
    harness
        .workspaces
        .remove_repo(RemoveWorkspaceRepoRequest {
            workspace_id: ws_id.clone(),
            workspace_repo_id: orig_client_id.clone(),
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
            workspace_id: ws_id.clone(),
            clone_url: replacement_seed.to_string_lossy().into_owned(),
        })
        .unwrap();

    // A stable repo ID prevents stale editor buffers writing to a replacement checkout.
    let client_notes_ref = WorkspaceFileRef {
        workspace_repo_id: orig_client_id,
        rel_path: "notes.txt".into(),
        ..client_notes_ref
    };
    let retry_err = harness
        .content
        .save_file(SaveFileRequest {
            file_ref: Some(client_notes_ref),
            content: b"stale-save-bytes\n".to_vec(),
            expected_content_sha256: seeded.content_sha256,
        })
        .unwrap_err();
    assert!(
        matches!(retry_err, HostError::NotFound(_)),
        "save by removed repo ID must fail NotFound after original repo removal, got {retry_err:?}"
    );
    assert_eq!(
        fs::read(ws_dir.join("repos").join("client").join("notes.txt")).unwrap(),
        b"original-bytes\n",
        "replacement repository must remain completely untouched"
    );

    let api_notes_ref = WorkspaceFileRef {
        workspace_id: ws_id,
        scope: FileScope::WorkspaceRoot as i32,
        session_id: String::new(),
        workspace_repo_id: String::new(),
        rel_path: "repos/api/notes.txt".to_owned(),
    };
    let recovered = harness
        .content
        .save_file(SaveFileRequest {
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
    let urls = harness.seed_repos(&["api"]);
    let profile_id = harness.create_profile("Literal Pathspecs");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-89z-glob-ws".to_owned(),
            profile_id,
            name: "Literal Pathspecs WS".to_owned(),
            clone_urls: urls,
            accent_color: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-89z-glob-task".to_owned(),
        "Literal Pathspecs Session".to_owned(),
    );
    let session_id = task.summary.unwrap().session_id;
    let api_dir = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("sessions")
        .join(&session_id)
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
        .get_session_diff(&GetSessionDiffRequest {
            workspace_id: ws_id,
            session_id,
            mode: SessionDiffMode::Uncommitted as i32,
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
    let urls = harness.seed_repos(&["api"]);
    let profile_id = harness.create_profile("Staged Rename");
    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-89z-ren-ws".to_owned(),
            profile_id,
            name: "Staged Rename WS".to_owned(),
            clone_urls: urls,
            accent_color: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-89z-ren-task".to_owned(),
        "Staged Rename Session".to_owned(),
    );
    let session_id = task.summary.unwrap().session_id;
    let api_dir = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("sessions")
        .join(&session_id)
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
        .get_session_diff(&GetSessionDiffRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
            mode: SessionDiffMode::Uncommitted as i32,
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
        .get_session_diff(&GetSessionDiffRequest {
            workspace_id: ws_id,
            session_id,
            mode: SessionDiffMode::Uncommitted as i32,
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
    use devcroft_protocol::v1::{DelegationStatus, WorkRequestSource};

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
            accent_color: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;

    let task = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-m28-task-1".to_owned(),
        "Parallel child work".to_owned(),
    );
    let session_id = task.summary.unwrap().session_id;
    let main_conv_id = task.main_conversation_id.clone();

    // Start `session_main` Turn 1 paused on a permission request so it holds all 3 repo locks while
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
        .orchestrator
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
        .expect("session_main MCP token");

    // Verify tool scoping: `session_main` cannot call child-only `report_progress` or `report_blocker`.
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

    // Verify NO mid-turn lock handoff: while `session_main` is still running, all 3 children remain
    // queued with 0 attempts, and `session_main` still owns all 3 repo locks!
    let task_mid = harness
        .workspaces
        .get_session(&GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
        })
        .unwrap();
    for repo in &task_mid.repos {
        assert_eq!(
            repo.write_lock_attempt_id, main_att_id,
            "session_main must retain lock on {} mid-turn",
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

    // Finish `session_main` Turn 1 -> locks release and `schedule_task` admits Child A (`api`) and
    // Child B (`web`) IN PARALLEL while Child C (`api`) stays queued!
    harness
        .orchestrator
        .answer_request(AnswerRequestRequest {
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
        .get_session(&GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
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

    // Confirm pending child approvals surfaced inline in `session_main` + Inbox without waking `session_main`.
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

    // Confirm `session_child` tool scoping denies `delegate_child` and `list_child_threads`,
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
        .orchestrator
        .answer_request(AnswerRequestRequest {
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

    // Still NO wake on `session_main` because Child B is still waiting for approval!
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
        "session_main must not wake while Child B is still pending approval"
    );
    assert_eq!(
        main_before_b.pending_child_request_ids,
        vec![rr_b_id.clone()]
    );

    // Approve Child B -> Child B completes -> all 3 delegations in `b-par` succeeded ->
    // `session_main` wakes automatically at `wake_depth = 1` and finishes!
    harness
        .orchestrator
        .answer_request(AnswerRequestRequest {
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
            "timed out waiting for session_main wake_depth=1 completion, got {:?}",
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
    // WITHOUT re-settling Child A's delegation, waking `session_main`, or polluting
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
        .orchestrator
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
                conversation_kind: "session_main".to_owned(),
                session_id: Some(session_id.clone()),
                attempt_id: main_att_id.clone(),
                ..Default::default()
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
        .orchestrator
        .answer_request(AnswerRequestRequest {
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

    // Verify Child A's delegation record & `session_main` were completely untouched by the user follow-up.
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
        "direct user follow-up in child must NEVER wake session_main"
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
                conversation_kind: "session_main".to_owned(),
                session_id: Some(session_id.clone()),
                attempt_id: main_att_id,
                ..Default::default()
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

    super::support::assert_screenshot_followup(
        &harness.orchestrator,
        &harness.threads,
        &ws_id,
        &child_a_conv,
        &scripted_pi,
    )
    .await;
    harness.mcp.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn m2_8_progress_blocker_retry_and_nonblocking_acquire_repo_write_lock() {
    use devcroft_protocol::v1::DelegationStatus;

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
            accent_color: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;

    let task = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-m28-task-2".to_owned(),
        "Blockers and dynamic locks".to_owned(),
    );
    let session_id = task.summary.unwrap().session_id;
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

    // Start `session_main` and delegate two read-only children in batch `b-blk` (so both can run in
    // parallel and exercise `report_progress`, `report_blocker`, and dynamic `acquire_repo_write_lock`).
    let enq_main = harness
        .orchestrator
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

    for (i, selection) in [
        json!({"brief_source_ids":["src"]}),
        json!({"share_context":"yes"}),
        json!({"share_context":false,"brief_source_ids":["src"]}),
    ]
    .iter()
    .enumerate()
    {
        let mut args = selection.clone();
        args["prompt"] = json!("work");
        let (_,rejected)=mcp_post_json(mcp_addr,&main_tok,json!({"jsonrpc":"2.0","id":200+i,"method":"tools/call","params":{"name":"delegate_child","arguments":args}})).await;
        assert_eq!(rejected["result"]["isError"], true, "{rejected}");
        assert!(rejected.to_string().contains("share_context"));
    }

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

    // Release `session_main` so both children admit in parallel.
    harness
        .orchestrator
        .answer_request(AnswerRequestRequest {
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

    // Active children can search only their own completed history. Neither the assignment
    // in flight, a guessed sibling item ID, nor a parent item is eligible here.
    for (token, other) in [(&c1_tok, &c2_snap), (&c2_tok, &c1_snap)] {
        let (_, tools) = mcp_post_json(
            mcp_addr,
            token,
            json!({"jsonrpc":"2.0","id":301,"method":"tools/list"}),
        )
        .await;
        assert!(
            tools["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["name"] == "search_conversation_history")
        );
        let (_,result)=mcp_post_json(mcp_addr,token,json!({"jsonrpc":"2.0","id":302,"method":"tools/call","params":{"name":"search_conversation_history","arguments":{"item_ids":[other.items[0].item_id,main_snap.items[0].item_id]}}})).await;
        assert_eq!(
            result["result"]["structuredContent"]["matches"],
            json!([]),
            "{result}"
        );
    }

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
            file_ref: Some(WorkspaceFileRef {
                workspace_id: ws_id.clone(),
                scope: FileScope::SessionRepo as i32,
                session_id: session_id.clone(),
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

    // 3. Child 1 reports a blocker -> marks delegation `blocked`, posts card to `session_main`,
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
    // - `session_main` MUST NOT auto-wake because batch `b-blk` contains a blocked child!
    harness
        .orchestrator
        .answer_request(AnswerRequestRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: c1_rr,
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    harness
        .orchestrator
        .answer_request(AnswerRequestRequest {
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
        .get_session(&GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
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
        .get_session_diff(&GetSessionDiffRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
            mode: SessionDiffMode::AttemptCheckpoint as i32,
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
        "blocked batch must NOT auto-wake session_main"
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

    // 4. Test failure + RetryAttempt on a delegated child: failure must surface in `session_main` +
    //    Inbox without waking, and `RetryAttempt` must resolve the failure Inbox notice and
    //    complete cleanly without firing a stale batch auto-wake!
    let enq_main2 = harness
        .orchestrator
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

    let (_,found)=mcp_post_json(mcp_addr,&main_tok2,json!({"jsonrpc":"2.0","id":303,"method":"tools/call","params":{"name":"search_conversation_history","arguments":{"item_ids":[main_snap.items[0].item_id,c1_snap.items[0].item_id]}}})).await;
    assert_eq!(
        found["result"]["structuredContent"]["matches"][0]["item_id"], main_snap.items[0].item_id,
        "{found}"
    );
    assert_eq!(
        found["result"]["structuredContent"]["matches"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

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
        .orchestrator
        .answer_request(AnswerRequestRequest {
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
    // no wake on `session_main`.
    let r_snap1 = wait_child(retry_conv.clone(), AttemptStatus::WaitingForInput).await;
    let r_rr1 = r_snap1.pending_requests[0].runtime_request_id.clone();
    harness
        .orchestrator
        .answer_request(AnswerRequestRequest {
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
        .orchestrator
        .retry_attempt(RetryAttemptRequest {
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
        .orchestrator
        .answer_request(AnswerRequestRequest {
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
        .orchestrator
        .retry_attempt(RetryAttemptRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            request_id: c2_req_id,
        })
        .await
        .unwrap_err();
    assert!(matches!(non_blocked_err, HostError::FailedPrecondition(_)));

    // Retrying the exact settled `c1_req_id` linked to the `blocked` delegation MUST succeed!
    let c1_retried = restarted
        .orchestrator
        .retry_attempt(RetryAttemptRequest {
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
        .orchestrator
        .answer_request(AnswerRequestRequest {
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
    use devcroft_protocol::v1::WorkRequestSource;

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
            accent_color: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;

    let task = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-m28-task-3".to_owned(),
        "Wake depth boundary".to_owned(),
    );
    let _task_id = task.summary.unwrap().session_id;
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
        .orchestrator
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
        // Wait for `session_main` work_request at `depth` to reach `WaitingForInput`.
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
            .orchestrator
            .answer_request(AnswerRequestRequest {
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
        "expected wake_limit_reached card in session_main, got {:?}",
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
    let task2 = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-m28-task-cleanup-wake".to_owned(),
        "Cleanup pause wake".to_owned(),
    );
    let t2_id = task2.summary.unwrap().session_id;
    let t2_main = task2.main_conversation_id;
    let t2_enq = harness
        .orchestrator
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
        .orchestrator
        .answer_request(AnswerRequestRequest {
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
                "UPDATE main.sessions SET cleanup_op = 'archive', cleanup_phase = 'archived' WHERE session_id = ?1",
                rusqlite::params![t2_id],
            )?;
            Ok(())
        })
        .unwrap();

    harness
        .orchestrator
        .answer_request(AnswerRequestRequest {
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
            accent_color: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;

    let task = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-m28-nb-task".to_owned(),
        "Nonblocking checkout_io_lock".to_owned(),
    );
    let session_id = task.summary.unwrap().session_id;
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

    // Spawn two direct `session_child` threads: Child 1 holds `shared`; Child 2 starts read-only.
    let c1_conv = harness
        .threads
        .create_conversation(CreateConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            session_id: session_id.clone(),
            parent_conversation_id: task.main_conversation_id.clone(),
            pull_request_id: String::new(),
            kind: ConversationKind::SessionChild as i32,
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
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            session_id: session_id.clone(),
            parent_conversation_id: task.main_conversation_id.clone(),
            pull_request_id: String::new(),
            kind: ConversationKind::SessionChild as i32,
            title: "Challenger".to_owned(),
            provider_instance_id: scripted_pi.clone(),
        })
        .unwrap()
        .summary
        .unwrap()
        .conversation_id;

    let enq1 = harness
        .orchestrator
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
        .orchestrator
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
        .repo_io_mutexes(&ws_id, &session_id, std::slice::from_ref(&shared_repo_id))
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
        .orchestrator
        .answer_request(AnswerRequestRequest {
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
        .orchestrator
        .answer_request(AnswerRequestRequest {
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
            accent_color: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;

    let task = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-m28-rec-task".to_owned(),
        "Crash reconciliation for failure and wake limit".to_owned(),
    );
    let session_id = task.summary.unwrap().session_id;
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
        .orchestrator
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

    // Release `session_main` and wait for the delegated child to settle as Failed.
    harness
        .orchestrator
        .answer_request(AnswerRequestRequest {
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

    // Also persist a durable `wake_limit_reached` timeline item in `session_main` (as written by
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
                "INSERT INTO main.timeline_items (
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
    let expected_wake_source_id = format!("{session_id}:b-wake-4");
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
                "UPDATE main.work_requests SET options_json = ?1 WHERE request_id = ?2",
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
        .orchestrator
        .retry_attempt(RetryAttemptRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            request_id: fail_req_id,
        })
        .await
        .unwrap();
    let retry_request = retried.work_request.unwrap();
    let retried_snapshot = wait_for_request_status_in_harness(
        &restarted1,
        &ws_id,
        &fail_child_conv,
        &retry_request.request_id,
        &[WorkRequestStatus::Completed],
    )
    .await;
    assert!(retried_snapshot.attempts.iter().any(|attempt| {
        attempt.request_id == retry_request.request_id
            && attempt.attempt_no == 2
            && attempt.status == AttemptStatus::Completed as i32
    }));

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

    // Also send a new user prompt in `session_main`, then simulate crash leaving `wake_limit_reached`
    // unresolved in `host.db` so reconciliation proves it resolves obsolete wake-limit notices too!
    let next_user = restarted1
        .orchestrator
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
    wait_for_request_status_in_harness(
        &restarted1,
        &ws_id,
        &main_conv_id,
        &next_user.work_request.unwrap().request_id,
        &[WorkRequestStatus::Completed],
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
            accent_color: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-m29-pin-task".to_owned(),
        "M2.9 Pinning Matrix Session".to_owned(),
    );
    let session_id = task.summary.unwrap().session_id;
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
        .join("sessions")
        .join(&session_id);
    let api_dir = task_root.join("repos/api");
    let web_dir = task_root.join("repos/web");
    let shared_dir = task_root.join("repos/shared");

    // 1. Complete a canonical checkpoint in `api` via `session_main`.
    let cp1_enq = harness
        .orchestrator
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
        .get_session(&GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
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
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            session_id: session_id.clone(),
            parent_conversation_id: main_conv_id.clone(),
            pull_request_id: String::new(),
            kind: ConversationKind::SessionChild as i32,
            title: "Hold api lock".to_owned(),
            provider_instance_id: scripted_pi.clone(),
        })
        .unwrap()
        .summary
        .unwrap()
        .conversation_id;
    let lock_enq = harness
        .orchestrator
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

    // 5. Call StartReview RPC.
    let started = harness
        .orchestrator
        .start_review(StartReviewRequest {
            command_id: "cmd-m29-start-review-1".to_owned(),
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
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
    assert_eq!(rev_summary.kind, ConversationKind::SessionReview as i32);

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
    // inspect the live disposable snapshot AND exercise MCP `tools/list` + `read_session_diff`!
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

    // Verify `session_review` holds NO canonical repo write locks and wrote NO attempt_checkpoints.
    let task_during_rev = harness
        .workspaces
        .get_session(&GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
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

    // Exercise MCP `tools/list` and `read_session_diff` on the live `session_review` attempt!
    let (_, rev_tok) = harness.mcp.active_endpoint_for_attempt(&rev_att).unwrap();
    let (_, rev_tools_body) = mcp_post_json(
        mcp_addr,
        &rev_tok,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }),
    )
    .await;
    let (_,denied)=mcp_post_json(mcp_addr,&rev_tok,json!({"jsonrpc":"2.0","id":304,"method":"tools/call","params":{"name":"search_conversation_history","arguments":{"query":"history"}}})).await;
    assert!(denied.get("error").is_some(), "{denied}");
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
            "attach_screenshot",
            "read_media",
            "list_tasks",
            "get_task",
            "add_task_comment",
            "read_session_diff",
            "list_artifact_topics",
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
            "params": { "name": "read_session_diff", "arguments": {} }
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
    // remain intact and `session_main` receives `review_started` + `review_completed` cards!
    harness
        .orchestrator
        .answer_request(AnswerRequestRequest {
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
        .orchestrator
        .answer_request(AnswerRequestRequest {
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
    let task2 = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-m29-pin-task2".to_owned(),
        "Locked without checkpoint".to_owned(),
    );
    let task2_id = task2.summary.unwrap().session_id;
    let task2_main = task2.main_conversation_id;
    let task2_api = task2
        .repos
        .iter()
        .find(|r| r.repo_name == "api")
        .unwrap()
        .clone();
    let t2_lock = harness
        .orchestrator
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
        .orchestrator
        .start_review(StartReviewRequest {
            command_id: "cmd-m29-rev2".to_owned(),
            workspace_id: ws_id.clone(),
            session_id: task2_id.clone(),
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
        .orchestrator
        .cancel_attempt(CancelAttemptRequest {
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
        .orchestrator
        .answer_request(AnswerRequestRequest {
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
        .inspect_session_cleanup(GetSessionRequest {
            workspace_id: ws_id,
            session_id: task2_id,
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
            accent_color: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-m29-fup-task".to_owned(),
        "Follow-up rematerialization".to_owned(),
    );
    let session_id = task.summary.unwrap().session_id;
    let task_root = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("sessions")
        .join(&session_id);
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
        .orchestrator
        .start_review(StartReviewRequest {
            command_id: "cmd-m29-fup-start".to_owned(),
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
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
        .orchestrator
        .answer_request(AnswerRequestRequest {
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

    // EnqueueWork with non-empty `target_repos` on `session_review` must be rejected.
    let bad_target = harness
        .orchestrator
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

    // Turn 2: follow-up prompt on `session_review` MUST cleanly re-materialize the EXACT original
    // pinned manifest (including `web` v1, `api` dirty v1, and sibling `shared`)!
    let fup = harness
        .orchestrator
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

    // `read_session_diff` on Turn 2 still returns the original pinned diff!
    let (_, rev_tok2) = harness.mcp.active_endpoint_for_attempt(&att2_id).unwrap();
    let (_, diff2) = mcp_post_json(
        mcp_addr,
        &rev_tok2,
        json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "tools/call",
            "params": { "name": "read_session_diff", "arguments": { "repo": "web" } }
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
        .orchestrator
        .answer_request(AnswerRequestRequest {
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
    let urls = harness.seed_repos(&["api"]);
    let (profile_id, scripted_pi) = create_scripted_profile(&harness);

    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-m29-rec-ws".to_owned(),
            profile_id,
            name: "M2.9 Recovery WS".to_owned(),
            clone_urls: urls,
            accent_color: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-m29-rec-task".to_owned(),
        "Orphan & uncertain review recovery".to_owned(),
    );
    let session_id = task.summary.unwrap().session_id;
    let task_root = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("sessions")
        .join(&session_id);
    fs::write(task_root.join("repos/api/edit.txt"), "dirty-for-review\n").unwrap();

    // Start a review and let it pause, then simulate host crash before PID persistence (forcing
    // recovery into `uncertain` so its snapshot dir MUST be retained across restart!).
    let started = harness
        .orchestrator
        .start_review(StartReviewRequest {
            command_id: "cmd-m29-rec-start".to_owned(),
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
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
                "UPDATE main.attempts SET status = 'running', process_pid = NULL WHERE attempt_id = ?1",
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
        .orchestrator
        .resolve_uncertain_attempt(ResolveUncertainAttemptRequest {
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
        .orchestrator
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
    let urls = harness.seed_repos(&["api"]);
    let (profile_id, scripted_pi) = create_scripted_profile(&harness);

    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-m29-mcp-ws".to_owned(),
            profile_id,
            name: "M2.9 MCP WS".to_owned(),
            clone_urls: urls,
            accent_color: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-m29-mcp-task".to_owned(),
        "MCP Start Review".to_owned(),
    );
    let main_conv_id = task.main_conversation_id;

    // Seed `session_main` with a secret implementation message that MUST NEVER leak into `session_review`.
    let main_enq = harness
        .orchestrator
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m29-mcp-main1".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv_id.clone(),
            provider_instance_id: scripted_pi.clone(),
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

    // Call `start_review` via MCP while `session_main` is STILL active (holding all locks)!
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

    // Review MUST complete IN PARALLEL while `session_main` is STILL paused on approval!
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
        "session_review must start with zero implementation history"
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

    // Release `session_main` cleanly.
    harness
        .orchestrator
        .answer_request(AnswerRequestRequest {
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
    super::support::assert_screenshot_followup(
        &harness.orchestrator,
        &harness.threads,
        &ws_id,
        &rev_conv_id,
        &scripted_pi,
    )
    .await;
    harness.mcp.shutdown();
}

#[tokio::test]
async fn m2_9_review_start_review_drop_and_recoverable_prep_failure_resume_admission() {
    use std::sync::mpsc;

    let harness = HostHarness::new();
    let mcp_addr = harness.mcp.start().await.unwrap();
    let urls = harness.seed_repos(&["api"]);
    let (profile_id, scripted_pi) = create_scripted_profile(&harness);

    let ws = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-m29-rev-p2-ws".to_owned(),
            profile_id,
            name: "M2.9 Retry Admission WS".to_owned(),
            clone_urls: urls,
            accent_color: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = harness.session_with_checkouts(
        ws_id.clone(),
        "cmd-m29-rev-p2-task".to_owned(),
        "Retry admission task".to_owned(),
    );
    let session_id = task.summary.unwrap().session_id;
    let main_conv_id = task.main_conversation_id;
    let task_root = harness
        .data_root
        .join("workspaces")
        .join(&ws_id)
        .join("sessions")
        .join(&session_id);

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

    let orchestrator_for_drop = Arc::clone(&harness.orchestrator);
    let drop_req = StartReviewRequest {
        command_id: "cmd-m29-drop-rpc".to_owned(),
        workspace_id: ws_id.clone(),
        session_id: session_id.clone(),
        prompt: "Drop mid-pinning".to_owned(),
        provider_instance_id: scripted_pi.clone(),
        model: "scripted".to_owned(),
        effort: String::new(),
        target_repos: Vec::new(),
    };
    let rpc_handle =
        tokio::spawn(async move { orchestrator_for_drop.start_review(drop_req).await });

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
        .orchestrator
        .start_review(StartReviewRequest {
            command_id: "cmd-m29-drop-rpc".to_owned(),
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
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
        .orchestrator
        .answer_request(AnswerRequestRequest {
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
        .orchestrator
        .start_review(StartReviewRequest {
            command_id: "cmd-m29-prep-fail-rpc".to_owned(),
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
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
        .orchestrator
        .start_review(StartReviewRequest {
            command_id: "cmd-m29-prep-fail-rpc".to_owned(),
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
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
        .orchestrator
        .answer_request(AnswerRequestRequest {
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
        .orchestrator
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
        .orchestrator
        .answer_request(AnswerRequestRequest {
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mcp_wiki_tools_snapshot_external_edits_and_fence_writes() {
    let harness = HostHarness::new();
    let addr = harness.mcp.start().await.unwrap();
    let context = McpAttemptContext {
        provider: "scripted".into(),
        workspace_id: "ws-wiki".into(),
        profile_id: None,
        pull_request_id: None,
        session_id: Some("task-wiki".into()),
        conversation_id: "conv-wiki".into(),
        conversation_kind: "session_review".into(),
        attempt_id: "attempt-wiki".into(),
        ..Default::default()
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
        "Devcroft-Session-Id: task-wiki",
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
        "session_main",
        "session_child",
        "session_review",
        "general",
        "pr_review",
    ] {
        let names = devcroft_host::mcp::allowed_tool_names(kind);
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
    use devcroft_protocol::v1::DeleteGeneralChatRequest;
    let harness = HostHarness::new();
    let (profile_id, pi_id) = harness.create_scripted_profile("MachineOps");

    // 1. Create General Chat.
    let created = harness
        .threads
        .create_conversation(CreateConversationRequest {
            workspace_id: String::new(),
            profile_id: profile_id.clone(),
            session_id: String::new(),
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
        .orchestrator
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
        .orchestrator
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
                profile_id: profile_id.clone(),
                conversation_id: conv_id.clone(),
            })
            .is_err()
    );

    // Answer request and wait for completion.
    harness
        .orchestrator
        .answer_request(AnswerRequestRequest {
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
        .orchestrator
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
        .orchestrator
        .cancel_attempt(CancelAttemptRequest {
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
                "UPDATE main.work_requests SET options_json = ?1 WHERE request_id = ?2",
                rusqlite::params![
                    json!({ "script_spec": { "chunks": [{ "text": "Retried cleanly.", "delay_ms": 5 }] } }).to_string(),
                    req3_id
                ],
            )?;
            Ok(())
        })
        .unwrap();
    let retried = harness
        .orchestrator
        .retry_attempt(RetryAttemptRequest {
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
                "INSERT INTO main.work_requests (
                     request_id, command_id, conversation_id, provider_instance_id,
                     model, prompt, status, created_at_ms, updated_at_ms
                 ) VALUES ('gwr-crash', 'cmd-gwr-crash', ?1, ?2, 'scripted-1', 'crashed', 'running', 9999, 9999)",
                rusqlite::params![conv_id, pi_id],
            )?;
            tx.execute(
                "INSERT INTO main.attempts (
                     attempt_id, request_id, attempt_no, status, cwd,
                     created_at_ms, launch_started_at_ms
                 ) VALUES ('att-gc-crash', 'gwr-crash', 1, 'dispatching', '/tmp', 9999, 9999)",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    let rec = harness.orchestrator.recover_attempts_on_startup().unwrap();
    assert_eq!(rec.uncertain, 1);

    // DeleteGeneralChat still blocked while uncertain.
    assert!(
        harness
            .threads
            .delete_general_chat(DeleteGeneralChatRequest {
                profile_id: profile_id.clone(),
                conversation_id: conv_id.clone(),
            })
            .is_err()
    );

    let resolved = harness
        .orchestrator
        .resolve_uncertain_attempt(ResolveUncertainAttemptRequest {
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
            session_id: None,
            attempt_id: "att-gc-wiki".into(),
            ..Default::default()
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
                profile_id: profile_id.clone(),
            })
            .is_err()
    );
    let del = harness
        .threads
        .delete_general_chat(DeleteGeneralChatRequest {
            profile_id: profile_id.clone(),
            conversation_id: conv_id.clone(),
        })
        .unwrap();
    assert!(del.deleted);

    let prof_del = harness
        .profiles
        .delete(DeleteProfileRequest { profile_id })
        .unwrap();
    assert!(prof_del.deleted);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lazy_session_first_turn_checks_out_and_checkpoints_repos_and_keeps_linked_tasks() {
    use devcroft_protocol::v1::{CreateSessionRequest, CreateTaskRequest, GetTaskRequest};

    let harness = HostHarness::new();
    let addr = harness.mcp.start().await.unwrap();
    let (profile_id, provider_id) = harness.create_scripted_profile("Lazy sessions");
    let workspace = harness
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "create-workspace".into(),
            profile_id,
            name: "Lazy session test".into(),
            clone_urls: harness.seed_repos(&["api", "web"]),
            ..Default::default()
        })
        .unwrap();
    let workspace_id = workspace.summary.unwrap().workspace_id;
    let tasks = devcroft_host::tasks::TaskManager::new(
        Arc::clone(&harness.registry),
        Arc::clone(&harness.events),
    );
    let task = tasks
        .create_task(CreateTaskRequest {
            workspace_id: workspace_id.clone(),
            title: "Ship the API".into(),
            description: "- [x] Design\n- [ ] Implement".into(),
            ..Default::default()
        })
        .unwrap()
        .summary
        .unwrap();
    assert_eq!(task.task_number, 1);
    let task_id = task.task_id;
    assert_eq!(task.progress.unwrap().checklist_done, 1);

    let request = CreateSessionRequest {
        command_id: "first-prompt".into(),
        workspace_id: workspace_id.clone(),
        initial_prompt: "Implement the API".into(),
        task_ids: vec![task_id.clone()],
        provider_instance_id: provider_id.clone(),
        options_json: serde_json::to_string(&ScriptSpec {
            requests: vec![ScriptRequest {
                native_request_id: "hold".into(),
                kind: "permission".into(),
                title: "Hold first turn".into(),
                detail: String::new(),
                options: vec!["approve".into()],
                duplicate_once: false,
                delay_ms: 0,
            }],
            ..Default::default()
        })
        .unwrap(),
        ..Default::default()
    };
    let mut rejected = request.clone();
    rejected.task_ids.push("missing-task".into());
    assert!(matches!(
        harness.orchestrator.create_session(rejected).await,
        Err(HostError::NotFound(_))
    ));
    assert!(
        harness
            .workspaces
            .get(&workspace_id)
            .unwrap()
            .sessions
            .is_empty()
    );

    let session = harness
        .orchestrator
        .create_session(request.clone())
        .await
        .unwrap();
    let session_id = session.summary.unwrap().session_id;
    let conversation_id = session.main_conversation_id;
    assert!(session.repos.is_empty());
    assert_eq!(session.linked_tasks.len(), 1);
    assert_eq!(session.linked_tasks[0].task_id, task_id);
    assert!(session.linked_tasks[0].implementation);
    let snapshot = harness
        .threads
        .get_conversation(&GetConversationRequest {
            workspace_id: workspace_id.clone(),
            conversation_id: conversation_id.clone(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(snapshot.work_requests.len(), 1);
    let attempt = snapshot.attempts.first().unwrap().attempt_id.clone();
    let snapshot = wait_for_attempt_status_in_harness(
        &harness,
        &workspace_id,
        &conversation_id,
        &attempt,
        &[AttemptStatus::WaitingForInput],
    )
    .await;
    let ws = harness.registry.open(&workspace_id).unwrap();
    let repos_dir = ws
        .workspace_dir()
        .join("sessions")
        .join(&session_id)
        .join("repos");
    assert_eq!(
        Path::new(&snapshot.attempts[0].cwd),
        repos_dir.canonicalize().unwrap()
    );
    assert_eq!(fs::read_dir(&repos_dir).unwrap().count(), 0);
    let (_, token) = harness.mcp.active_endpoint_for_attempt(&attempt).unwrap();
    let (_, result) = mcp_post_json(addr, &token, json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
            "name": "checkout_repo", "arguments": {"repos": ["api"], "branch_name": "feature/lazy-api"}
        }
    })).await;
    assert_eq!(result["result"]["isError"], false, "{result}");
    let checkout = &result["result"]["structuredContent"]["repos"][0];
    assert_eq!(checkout["write_lock"]["status"], "acquired");
    assert_eq!(checkout["branch_name"], "feature/lazy-api");
    assert!(repos_dir.join("api/README.md").is_file());
    fs::write(repos_dir.join("api/IMPLEMENTED.txt"), "done").unwrap();

    let mut second_id = String::new();
    for id in [4, 5] {
        let (_, response) = mcp_post_json(addr, &token, json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {
                "name": "checkout_repo", "arguments": {"repos": ["api"], "branch_name": "feature/second"}
            }
        })).await;
        assert_eq!(response["result"]["isError"], false, "{response}");
        let second = &response["result"]["structuredContent"]["repos"][0];
        assert_eq!(second["source_repo_id"], checkout["workspace_repo_id"]);
        assert_ne!(second["workspace_repo_id"], checkout["workspace_repo_id"]);
        assert_eq!(second["branch_name"], "feature/second");
        let path = Path::new(second["path"].as_str().unwrap());
        assert!(path.join("README.md").is_file());
        assert!(!path.join("IMPLEMENTED.txt").exists());
        if id == 4 {
            second_id = second["workspace_repo_id"].as_str().unwrap().to_owned();
            fs::write(path.join("SECOND.txt"), "separate").unwrap();
        } else {
            assert_eq!(second["workspace_repo_id"], second_id);
            assert!(path.join("SECOND.txt").exists());
        }
    }
    let repos = ws.list_session_repos(&session_id).unwrap();
    assert_eq!(repos.len(), 2);
    assert!(
        repos
            .iter()
            .all(|r| r.write_lock_attempt_id.as_deref() == Some(&attempt))
    );

    let (_, comment) = mcp_post_json(addr, &token, json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {
            "name": "add_task_comment", "arguments": {"task_id": task_id, "body": "Started implementation"}
        }
    })).await;
    assert_eq!(comment["result"]["isError"], false, "{comment}");
    let (_, delegated) = mcp_post_json(addr, &token, json!({
        "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {
            "name": "delegate_child", "arguments": {
                "prompt": "Check the web repo", "target_repos": ["web"], "provider_instance_id": provider_id
            }
        }
    })).await;
    assert_eq!(delegated["result"]["isError"], false, "{delegated}");
    assert!(repos_dir.join("web/README.md").is_file());
    harness
        .orchestrator
        .answer_request(AnswerRequestRequest {
            workspace_id: workspace_id.clone(),
            runtime_request_id: snapshot.pending_requests[0].runtime_request_id.clone(),
            decision: "approve".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &harness,
        &workspace_id,
        &conversation_id,
        &attempt,
        &[AttemptStatus::Completed],
    )
    .await;
    let diff = harness
        .workspaces
        .get_session_diff(&GetSessionDiffRequest {
            workspace_id: workspace_id.clone(),
            session_id: session_id.clone(),
            attempt_id: attempt,
            mode: SessionDiffMode::AttemptCheckpoint as i32,
            ..Default::default()
        })
        .unwrap();
    assert!(
        diff.repos
            .iter()
            .any(|repo| repo.unified_patch.contains("IMPLEMENTED.txt"))
    );
    let second = diff
        .repos
        .iter()
        .find(|r| r.workspace_repo_id == second_id)
        .unwrap();
    assert!(second.unified_patch.contains("SECOND.txt"));
    assert!(!second.unified_patch.contains("IMPLEMENTED.txt"));
    let task = tasks
        .get_task(GetTaskRequest {
            workspace_id,
            task_id,
        })
        .unwrap();
    assert_eq!(task.sessions[0].session_id, session_id);
    assert!(task.sessions[0].implementation);
    let follow_up = tasks
        .create_task(CreateTaskRequest {
            workspace_id: task.summary.unwrap().workspace_id,
            title: "Follow up".into(),
            session_ids: vec![session_id],
            ..Default::default()
        })
        .unwrap();
    assert!(!follow_up.sessions[0].implementation);
    assert_eq!(task.comments[0].author_kind, "agent");
    assert_eq!(task.comments[0].conversation_id, conversation_id);
    harness.mcp.shutdown();
}

fn background_fixture(h: &HostHarness, task: serde_json::Value) -> EnqueueWorkRequest {
    let (profile_id, provider_instance_id) = create_scripted_profile(h);
    let workspace_id = h
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "bg-ws".into(),
            profile_id,
            name: "background".into(),
            clone_urls: h.seed_repos(&["api"]),
            ..Default::default()
        })
        .unwrap()
        .summary
        .unwrap()
        .workspace_id;
    let conversation_id = h
        .session_with_checkouts(
            workspace_id.clone(),
            "bg-session".into(),
            "Background".into(),
        )
        .main_conversation_id;
    EnqueueWorkRequest {
        workspace_id,
        conversation_id,
        provider_instance_id,
        command_id: "bg-turn".into(),
        model: "scripted".into(),
        prompt: "launch".into(),
        options_json: json!({
            "approval_policy":"never",
            "script_spec":{"chunks":[{"text":"launched"}],"background_tasks":[task]}
        })
        .to_string(),
        anchors_json: "[]".into(),
        ..Default::default()
    }
}

#[tokio::test]
async fn background_owner_holds_checkpoint_and_editor_lock_through_delayed_write() {
    let h = HostHarness::new();
    let req = background_fixture(
        &h,
        json!({"task_id":"check","delay_ms":150,"write_files":[{"rel_path":"api/late.txt","content":"late"}],"proactive_text":"check finished"}),
    );
    let ws = &req.workspace_id;
    let c = &req.conversation_id;
    let owner = h
        .orchestrator
        .enqueue_work(req.clone())
        .await
        .unwrap()
        .attempt
        .unwrap()
        .attempt_id;
    let snap =
        wait_for_attempt_status_in_harness(&h, ws, c, &owner, &[AttemptStatus::BackgroundRunning])
            .await;
    assert_eq!(snap.summary.unwrap().active_background_task_count, 1);
    assert_eq!(snap.background_tasks[0].task_id, "check");
    assert_eq!(snap.work_requests[0].owner_attempt_id, owner);
    let db = h.registry.open(ws).unwrap();
    let before = db.list_attempt_checkpoints(&owner).unwrap().remove(0);
    assert!(before.after_oid.is_none());
    let repo = db.list_session_repos("bg-session").unwrap().remove(0);
    assert_eq!(repo.write_lock_attempt_id.as_ref(), Some(&owner));
    assert!(
        h.content
            .save_file(SaveFileRequest {
                file_ref: Some(WorkspaceFileRef {
                    scope: FileScope::SessionRepo as i32,
                    workspace_id: ws.clone(),
                    session_id: "bg-session".into(),
                    workspace_repo_id: repo.workspace_repo_id,
                    rel_path: "README.md".into()
                }),
                expected_content_sha256: sha256_hex(b"# api\n"),
                content: b"edit".to_vec()
            })
            .is_err()
    );
    let sibling = h
        .threads
        .create_conversation(CreateConversationRequest {
            workspace_id: ws.clone(),
            session_id: "bg-session".into(),
            parent_conversation_id: c.clone(),
            provider_instance_id: req.provider_instance_id.clone(),
            title: "sibling".into(),
            kind: ConversationKind::SessionChild as i32,
            ..Default::default()
        })
        .unwrap()
        .summary
        .unwrap()
        .conversation_id;
    let child = h
        .orchestrator
        .enqueue_work(EnqueueWorkRequest {
            command_id: "bg-other-writer".into(),
            conversation_id: sibling.clone(),
            options_json: json!({"chunks":[{"text":"child"}]}).to_string(),
            target_repos: vec!["api".into()],
            ..req.clone()
        })
        .await
        .unwrap();
    assert!(child.attempt.is_none());
    let child_request = child.work_request.unwrap();
    assert_eq!(child_request.status, WorkRequestStatus::Queued as i32);
    let snap =
        wait_for_attempt_status_in_harness(&h, ws, c, &owner, &[AttemptStatus::Completed]).await;
    assert_eq!(snap.attempts.len(), 1);
    assert_eq!(snap.work_requests.len(), 2);
    assert_eq!(
        snap.work_requests[1].source_kind,
        devcroft_protocol::v1::WorkRequestSource::ProviderProactive as i32
    );
    let options: serde_json::Value =
        serde_json::from_str(&snap.work_requests[1].options_json).unwrap();
    assert_eq!(options["trigger_task_id"], "check");
    assert!(snap.work_requests.iter().all(|r|r.owner_attempt_id==owner && r.status==WorkRequestStatus::Completed as i32));
    assert_eq!(snap.items.iter().filter(|i| i.role == "user").count(), 1);
    assert_eq!(
        snap.items.iter().filter(|i| i.role == "assistant").count(),
        2
    );
    let after = db.list_attempt_checkpoints(&owner).unwrap().remove(0);
    assert_eq!(before.before_oid, after.before_oid);
    wait_for_request_status_in_harness(
        &h,
        ws,
        &sibling,
        &child_request.request_id,
        &[WorkRequestStatus::Completed],
    )
    .await;
    assert!(after.after_oid.is_some());
    assert!(
        db.list_session_repos("bg-session").unwrap()[0]
            .write_lock_attempt_id
            .is_none()
    );
}

#[tokio::test]
async fn background_idle_denies_list_and_mutation_then_reopens_same_owner() {
    let h = HostHarness::new();
    let addr = h.mcp.start().await.unwrap();
    let req = background_fixture(
        &h,
        json!({"task_id":"ping","delay_ms":150,"mcp_call":{"name":"create_task","arguments":{"title":"denied"}},"proactive_text":"done"}),
    );
    let owner = h
        .orchestrator
        .enqueue_work(req.clone())
        .await
        .unwrap()
        .attempt
        .unwrap()
        .attempt_id;
    let ws = &req.workspace_id;
    let c = &req.conversation_id;
    wait_for_attempt_status_in_harness(&h, ws, c, &owner, &[AttemptStatus::BackgroundRunning])
        .await;
    let (_, token) = h.mcp.active_endpoint_for_attempt(&owner).unwrap();
    for method in ["tools/list", "tools/call"] {
        let (status,_)=mcp_post_json(addr,&token,json!({"jsonrpc":"2.0","id":1,"method":method,"params":{"name":"create_task","arguments":{"title":"blocked"}}})).await;
        assert_eq!(status, 403);
    }
    let snap =
        wait_for_attempt_status_in_harness(&h, ws, c, &owner, &[AttemptStatus::Completed]).await;
    assert_eq!(snap.work_requests.len(), 2);
    assert!(h.mcp.active_endpoint_for_attempt(&owner).is_none());
    assert_eq!(
        h.registry
            .open(ws)
            .unwrap()
            .with_conn(|conn| Ok(
                conn.query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get::<_, i64>(0))?
            ))
            .unwrap(),
        0
    );
    h.mcp.shutdown();
}

#[tokio::test]
async fn background_compatible_user_turn_and_autonomous_result_share_one_owner() {
    let h = HostHarness::new();
    let mut req = background_fixture(
        &h,
        json!({"task_id":"progress","delay_ms":150,"proactive_text":"autonomous"}),
    );
    let mut spec: serde_json::Value = serde_json::from_str(&req.options_json).unwrap();
    spec["script_spec"]["ack_delay_ms"] = json!(250);
    req.options_json = spec.to_string();
    let addr = h.mcp.start().await.unwrap();
    let ws = &req.workspace_id;
    let c = &req.conversation_id;
    let owner = h
        .orchestrator
        .enqueue_work(req.clone())
        .await
        .unwrap()
        .attempt
        .unwrap()
        .attempt_id;
    let (_, token) = h.mcp.active_endpoint_for_attempt(&owner).unwrap();
    let (_,resp)=mcp_post_json(addr,&token,json!({"id":1,"jsonrpc":"2.0","method":"tools/call","params":{
        "name":"attach_screenshot","arguments":{"content_base64":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="}
    }})).await;
    assert_eq!(resp["result"]["isError"], false, "{resp}");
    let unused = resp["result"]["structuredContent"]["media_id"]
        .as_str()
        .unwrap();
    wait_for_attempt_status_in_harness(&h, ws, c, &owner, &[AttemptStatus::BackgroundRunning])
        .await;
    let with_image = format!("reply ![one](devcroft:media/{unused})");
    let response = h
        .orchestrator
        .enqueue_work(EnqueueWorkRequest {
            command_id: "follow".into(),
            prompt: "follow".into(),
            options_json: json!({"approval_policy":"never","chunks":[{"text":with_image}]})
                .to_string(),
            ..req.clone()
        })
        .await
        .unwrap();
    let snap = wait_for_request_status_in_harness(
        &h,
        ws,
        c,
        &response.work_request.unwrap().request_id,
        &[WorkRequestStatus::Completed],
    )
    .await;
    assert_eq!(snap.work_requests[1].owner_attempt_id, owner);
    let snap =
        wait_for_attempt_status_in_harness(&h, ws, c, &owner, &[AttemptStatus::Completed]).await;
    assert_eq!(snap.attempts.len(), 1);
    let replies = snap
        .items
        .iter()
        .filter(|i| i.role == "assistant")
        .collect::<Vec<_>>();
    assert_eq!(replies.len(), 3);
    for (index, reply) in replies.iter().enumerate() {
        assert_eq!(reply.attempt_id, owner);
        assert_eq!(reply.content.contains(unused), index == 1);
        assert!(!reply.metadata_json.contains(unused) && !reply.anchors_json.contains(unused));
    }
    assert_eq!(
        snap.items
            .iter()
            .filter(|i| i.role == "assistant")
            .map(|i| i.content.as_str())
            .collect::<Vec<_>>(),
        vec!["launched", &with_image, "autonomous"]
    );
}

#[tokio::test]
async fn uncertain_followup_resolves_the_active_request() {
    let h = HostHarness::new();
    let mut req = background_fixture(&h, json!({"task_id":"long","delay_ms":30000}));
    let mut options: serde_json::Value = serde_json::from_str(&req.options_json).unwrap();
    options["script_spec"]["emit_stop_unconfirmed"] = json!(true);
    req.options_json = options.to_string();
    let ws = &req.workspace_id;
    let c = &req.conversation_id;
    let owner = h
        .orchestrator
        .enqueue_work(req.clone())
        .await
        .unwrap()
        .attempt
        .unwrap()
        .attempt_id;
    wait_for_attempt_status_in_harness(&h, ws, c, &owner, &[AttemptStatus::BackgroundRunning])
        .await;

    let follow = h
        .orchestrator
        .enqueue_work(EnqueueWorkRequest {
            command_id: "bg-follow-stop".into(),
            prompt: "long turn".into(),
            options_json:
                json!({"approval_policy":"never","chunks":[{"text":"long","delay_ms":30000}]})
                    .to_string(),
            ..req.clone()
        })
        .await
        .unwrap()
        .work_request
        .unwrap()
        .request_id;
    wait_for_request_status_in_harness(&h, ws, c, &follow, &[WorkRequestStatus::Running]).await;
    h.orchestrator
        .cancel_attempt(CancelAttemptRequest {
            workspace_id: ws.clone(),
            attempt_id: owner.clone(),
            ..Default::default()
        })
        .await
        .unwrap();
    let snap =
        wait_for_attempt_status_in_harness(&h, ws, c, &owner, &[AttemptStatus::Uncertain]).await;
    assert_eq!(
        snap.work_requests[0].status,
        WorkRequestStatus::Completed as i32
    );
    assert_eq!(
        snap.work_requests[1].status,
        WorkRequestStatus::Uncertain as i32
    );
    h.orchestrator
        .resolve_uncertain_attempt(ResolveUncertainAttemptRequest {
            workspace_id: ws.clone(),
            attempt_id: owner,
            resolution: "cancelled".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let snap =
        wait_for_request_status_in_harness(&h, ws, c, &follow, &[WorkRequestStatus::Cancelled])
            .await;
    assert_eq!(
        snap.work_requests[0].status,
        WorkRequestStatus::Completed as i32
    );
    let (_, events) = h
        .registry
        .open(ws)
        .unwrap()
        .replay_events(&format!("conversation:{c}"), 0)
        .unwrap();
    let resolved = events
        .iter()
        .find(|e| e.kind == "attempt_uncertain_resolved")
        .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&resolved.payload_json).unwrap()["request_id"],
        follow
    );
}

#[tokio::test]
async fn background_cleanup_rejected_and_unconfirmed_stop_retains_locks() {
    let h = HostHarness::new();
    let mut req = background_fixture(&h, json!({"task_id":"long","delay_ms":30000}));
    let mut options: serde_json::Value = serde_json::from_str(&req.options_json).unwrap();
    options["script_spec"]["emit_stop_unconfirmed"] = json!(true);
    req.options_json = options.to_string();
    let ws = &req.workspace_id;
    let c = &req.conversation_id;
    let owner = h
        .orchestrator
        .enqueue_work(req.clone())
        .await
        .unwrap()
        .attempt
        .unwrap()
        .attempt_id;
    wait_for_attempt_status_in_harness(&h, ws, c, &owner, &[AttemptStatus::BackgroundRunning])
        .await;
    assert!(
        h.workspaces
            .delete(DeleteWorkspaceRequest {
                workspace_id: ws.clone(),
            })
            .is_err()
    );
    assert!(
        h.workspaces
            .archive_session(CleanupSessionRequest {
                workspace_id: ws.clone(),
                session_id: "bg-session".into(),
                ..Default::default()
            })
            .is_err()
    );
    h.orchestrator
        .cancel_attempt(CancelAttemptRequest {
            workspace_id: ws.clone(),

            attempt_id: owner.clone(),
            ..Default::default()
        })
        .await
        .unwrap();
    let snap =
        wait_for_attempt_status_in_harness(&h, ws, c, &owner, &[AttemptStatus::Uncertain]).await;
    assert_eq!(
        snap.work_requests[0].status,
        WorkRequestStatus::Completed as i32
    );
    assert_eq!(
        h.registry
            .open(ws)
            .unwrap()
            .list_session_repos("bg-session")
            .unwrap()[0]
            .write_lock_attempt_id
            .as_ref(),
        Some(&owner)
    );
}

#[tokio::test]
async fn background_general_chat_has_visible_update_and_delete_fence() {
    use devcroft_protocol::v1::DeleteGeneralChatRequest;
    let h = HostHarness::new();
    let (profile_id, provider_instance_id) = create_scripted_profile(&h);
    let c = h
        .threads
        .create_conversation(CreateConversationRequest {
            profile_id: profile_id.clone(),
            kind: ConversationKind::General as i32,
            provider_instance_id: provider_instance_id.clone(),
            title: "check".into(),
            ..Default::default()
        })
        .unwrap()
        .summary
        .unwrap()
        .conversation_id;
    let req=EnqueueWorkRequest{profile_id:profile_id.clone(),conversation_id:c.clone(),provider_instance_id,command_id:"general-launch".into(),prompt:"go".into(),model:"scripted".into(),anchors_json:"[]".into(),options_json:json!({
        "chunks":[{"text":"running"}],
        "background_tasks":[{"task_id":"general-task","delay_ms":120,"proactive_text":"complete"}]
    }).to_string(),..Default::default()};
    let owner = h
        .orchestrator
        .enqueue_work(req)
        .await
        .unwrap()
        .attempt
        .unwrap()
        .attempt_id;
    let idle =
        wait_for_attempt_status_in_harness(&h, "", &c, &owner, &[AttemptStatus::BackgroundRunning])
            .await;
    assert_eq!(idle.background_tasks.len(), 1);
    assert!(
        h.threads
            .delete_general_chat(DeleteGeneralChatRequest {
                profile_id,
                conversation_id: c.clone()
            })
            .is_err()
    );
    let snap =
        wait_for_attempt_status_in_harness(&h, "", &c, &owner, &[AttemptStatus::Completed]).await;
    assert_eq!(snap.work_requests.len(), 2);
    assert_eq!(snap.work_requests[1].owner_attempt_id, owner);
    assert_eq!(snap.items.last().unwrap().content, "complete");
    h.inbox.reconcile_on_startup().unwrap();
    let title = h
        .host_db
        .with_conn(|db| {
            Ok(db.query_row(
                "SELECT title FROM inbox_items WHERE source_id=?1",
                [owner],
                |r| r.get::<_, String>(0),
            )?)
        })
        .unwrap();
    assert_eq!(title, "Background update");
}

#[tokio::test]
async fn background_recovery_keeps_unknown_owners_and_releases_confirmed_dead() {
    let dead_pid = 99_999_999i64;
    for pid in [None, Some(dead_pid), Some(i64::from(std::process::id()))] {
        let h = HostHarness::new();
        let req = background_fixture(&h, json!({}));
        let db = h.registry.open(&req.workspace_id).unwrap();
        db.with_tx(|tx| {
            tx.execute(
                "INSERT INTO main.work_requests(request_id,command_id,conversation_id,source_kind,
                 provider_instance_id,model,prompt,status,created_at_ms,updated_at_ms)
                 VALUES('r','cmd',?1,'user',?2,'scripted','go','completed',1,2)",
                [&req.conversation_id, &req.provider_instance_id],
            )?;
            tx.execute(
                "INSERT INTO main.attempts(attempt_id,request_id,attempt_no,status,cwd,
                 created_at_ms,launch_started_at_ms,process_pid)
                 VALUES('owner','r',1,'background_running','/tmp',1,2,?1)",
                [pid],
            )?;
            tx.execute(
                "UPDATE main.session_repos SET write_lock_attempt_id='owner'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
        drop(db);
        let h = h.restart();
        let expected = if pid != Some(dead_pid) {
            AttemptStatus::Uncertain
        } else {
            AttemptStatus::Interrupted
        };
        let snap = wait_for_attempt_status_in_harness(
            &h,
            &req.workspace_id,
            &req.conversation_id,
            "owner",
            &[expected],
        )
        .await;
        assert_eq!(
            snap.work_requests[0].status,
            WorkRequestStatus::Completed as i32
        );
        assert_eq!(
            h.registry
                .open(&req.workspace_id)
                .unwrap()
                .list_session_repos("bg-session")
                .unwrap()[0]
                .write_lock_attempt_id
                .is_some(),
            pid != Some(dead_pid)
        );
    }
}

#[tokio::test]
async fn background_pending_wake_cannot_publish_or_use_mcp_before_admission() {
    for deny in [true, false] {
        let h = HostHarness::new();
        let addr = h.mcp.start().await.unwrap();
        let req = background_fixture(
            &h,
            json!({"task_id":"wake","delay_ms":100,"proactive_text":"autonomous"}),
        );
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        h.orchestrator
            .set_test_hooks(Some(Arc::new(OrchestratorTestHooks {
                proactive_admission: Some((entered.clone(), release.clone())),
                ..Default::default()
            })));
        let owner = h
            .orchestrator
            .enqueue_work(req.clone())
            .await
            .unwrap()
            .attempt
            .unwrap()
            .attempt_id;
        tokio::time::timeout(Duration::from_secs(5), entered.notified())
            .await
            .unwrap();
        let ws = &req.workspace_id;
        let c = &req.conversation_id;
        let (_, token) = h.mcp.active_endpoint_for_attempt(&owner).unwrap();
        let (status, _) = mcp_post_json(
            addr,
            &token,
            json!({"jsonrpc":"2.0","id":11,"method":"tools/list"}),
        )
        .await;
        assert_eq!(status, 403);
        let queued = h
            .orchestrator
            .enqueue_work(EnqueueWorkRequest {
                command_id: "race".into(),
                prompt: "second".into(),
                options_json: json!({"chunks":[{"text":"second reply"}]}).to_string(),
                ..req.clone()
            })
            .await
            .unwrap()
            .work_request
            .unwrap();
        assert_eq!(queued.status, WorkRequestStatus::Queued as i32);
        let idle = wait_for_attempt_status_in_harness(
            &h,
            ws,
            c,
            &owner,
            &[AttemptStatus::BackgroundRunning],
        )
        .await;
        assert!(!idle.items.iter().any(|i| i.content == "autonomous"));
        if deny {
            h.orchestrator
                .cancel_attempt(CancelAttemptRequest {
                    workspace_id: ws.clone(),
                    attempt_id: owner.clone(),
                    ..Default::default()
                })
                .await
                .unwrap();
        }
        release.notify_one();
        let snap = wait_for_request_status_in_harness(
            &h,
            ws,
            c,
            &queued.request_id,
            &[WorkRequestStatus::Completed],
        )
        .await;
        assert_eq!(
            snap.items
                .iter()
                .filter(|i| i.content == "autonomous")
                .count(),
            usize::from(!deny)
        );
        assert_eq!(
            snap.items
                .iter()
                .filter(|i| i.content == "second reply")
                .count(),
            1
        );
        h.mcp.shutdown();
    }
}

#[tokio::test]
async fn background_chain_denies_sixth_wake() {
    let h = HostHarness::new();
    let mut req = background_fixture(&h, json!({}));
    let tasks:Vec<_>=(1..=6).map(|i|json!({"task_id":format!("task-{i}"),"delay_ms":i*30,"proactive_text":format!("update-{i}")})).collect();
    req.options_json =
        json!({"approval_policy":"never","chunks":[{"text":"started"}],"background_tasks":tasks})
            .to_string();
    let owner = h
        .orchestrator
        .enqueue_work(req.clone())
        .await
        .unwrap()
        .attempt
        .unwrap()
        .attempt_id;
    let snap = wait_for_attempt_status_in_harness(
        &h,
        &req.workspace_id,
        &req.conversation_id,
        &owner,
        &[AttemptStatus::Failed],
    )
    .await;
    assert_eq!(snap.work_requests.len(), 6);
    assert!(
        snap.work_requests
            .iter()
            .all(|r| r.status == WorkRequestStatus::Completed as i32)
    );
    assert!(!snap.items.iter().any(|i| i.content == "update-6"));
}

#[tokio::test]
async fn background_incompatible_policy_waits_for_a_new_execution_owner() {
    let h = HostHarness::new();
    let req = background_fixture(
        &h,
        json!({"task_id":"check","delay_ms":150,"proactive_text":"finished"}),
    );
    let owner = h
        .orchestrator
        .enqueue_work(req.clone())
        .await
        .unwrap()
        .attempt
        .unwrap()
        .attempt_id;
    let ws = &req.workspace_id;
    let c = &req.conversation_id;
    wait_for_attempt_status_in_harness(&h, ws, c, &owner, &[AttemptStatus::BackgroundRunning])
        .await;
    let queued = h
        .orchestrator
        .enqueue_work(EnqueueWorkRequest {
            command_id: "other-policy".into(),
            prompt: "after".into(),
            options_json: json!({"approval_policy":"on-request","chunks":[{"text":"separate"}]})
                .to_string(),
            ..req.clone()
        })
        .await
        .unwrap()
        .work_request
        .unwrap();
    let snap = wait_for_request_status_in_harness(
        &h,
        ws,
        c,
        &queued.request_id,
        &[WorkRequestStatus::Completed],
    )
    .await;
    assert_eq!(snap.attempts.len(), 2);
    let second = snap
        .attempts
        .iter()
        .find(|a| a.request_id == queued.request_id)
        .unwrap();
    assert_ne!(second.attempt_id, owner);
    assert_eq!(snap.items.last().unwrap().content, "separate");
}

#[test]
fn unified_database_scopes_reads_writes_and_cascades_workspace_deletion() {
    use devcroft_host::tasks::TaskManager;
    let harness = HostHarness::new();
    let profile = harness.create_profile("Isolation");
    let urls = harness.seed_repos(&["api"]);
    let tasks = TaskManager::new(harness.registry.clone(), harness.events.clone());
    let create = |name: &str| {
        let ws = harness
            .workspaces
            .create(CreateWorkspaceRequest {
                name: name.into(),
                command_id: name.into(),
                profile_id: profile.clone(),
                clone_urls: urls.clone(),
                ..Default::default()
            })
            .unwrap()
            .summary
            .unwrap()
            .workspace_id;
        let task = tasks
            .create_task(CreateTaskRequest {
                workspace_id: ws.clone(),
                title: name.into(),
                ..Default::default()
            })
            .unwrap()
            .summary
            .unwrap();
        assert_eq!(task.task_number, 1);
        let db = harness.registry.open(&ws).unwrap();
        assert!(!db.workspace_dir().join("workspace.db").exists());
        (ws, db, task.task_id)
    };
    let (a, db_a, task_a) = create("Alpha");
    let (_, db_b, task_b) = create("Beta");
    db_a.with_tx(|tx| {
        assert_eq!(
            tx.execute("DELETE FROM main.tasks WHERE task_id=?1", [&task_b])?,
            0
        );
        assert_eq!(
            tx.query_row("SELECT task_id FROM tasks", [], |r| r.get::<_, String>(0))?,
            task_a
        );
        Ok(())
    })
    .unwrap();
    harness
        .workspaces
        .delete(DeleteWorkspaceRequest {
            workspace_id: a.clone(),
        })
        .unwrap();
    assert!(!db_a.workspace_dir().exists());
    harness
        .host_db
        .with_conn(|conn| {
            for table in ["tasks", "workspace_repos", "stream_events"] {
                assert_eq!(
                    conn.query_row(
                        &format!("SELECT COUNT(*) FROM main.{table} WHERE workspace_id=?1"),
                        [&a],
                        |r| r.get::<_, i64>(0)
                    )?,
                    0
                );
            }
            assert!(!conn.prepare("PRAGMA foreign_key_check")?.exists([])?);
            Ok(())
        })
        .unwrap();
    db_b.with_conn(|conn| {
        assert_eq!(
            conn.query_row("SELECT task_id FROM tasks", [], |r| r.get::<_, String>(0))?,
            task_b
        );
        Ok(())
    })
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn screenshots_are_transactional_scoped_and_replayable() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use devcroft_protocol::v1::{CancelQueuedWorkRequest, CreateSessionRequest};
    let host = HostHarness::new();
    let addr = host.mcp.start().await.unwrap();
    let (profile_id, provider_instance_id) = host.create_scripted_profile("Screenshots");
    let workspace_id = host
        .workspaces
        .create(CreateWorkspaceRequest {
            command_id: "screenshots".into(),
            profile_id,
            name: "Images".into(),
            clone_urls: host.seed_repos(&["api"]),
            ..Default::default()
        })
        .unwrap()
        .summary
        .unwrap()
        .workspace_id;
    let db = host.registry.open(&workspace_id).unwrap();
    let root = db.workspace_dir();
    let media = root.join(".devcroft-media");
    let source = host.data_root.join("capture.png");
    let bytes=STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=").unwrap();
    let anchors_json =
        json!([{"kind":"file_attachment","path":source,"name":"capture.png"}]).to_string();
    let request = CreateSessionRequest {
        command_id: "image-only".into(),
        workspace_id: workspace_id.clone(),
        provider_instance_id: provider_instance_id.clone(),
        anchors_json,
        options_json: serde_json::to_string(&ScriptSpec {
            requests: vec![ScriptRequest {
                native_request_id: "hold".into(),
                kind: "permission".into(),
                title: "Hold".into(),
                detail: String::new(),
                options: vec!["approve".into()],
                duplicate_once: false,
                delay_ms: 0,
            }],
            ..Default::default()
        })
        .unwrap(),
        ..Default::default()
    };
    for invalid in [b"not an image".to_vec(), vec![0; 12 * 1024 * 1024 + 1]] {
        fs::write(&source, invalid).unwrap();
        assert!(
            host.orchestrator
                .create_session(request.clone())
                .await
                .is_err()
        );
    }
    fs::write(&source, &bytes).unwrap();
    db.with_tx(|tx| {
        tx.execute_batch(
            "CREATE TEMP TRIGGER reject_after_media BEFORE INSERT ON main.work_requests
            WHEN EXISTS (SELECT 1 FROM main.conversation_media)
            BEGIN SELECT RAISE(ABORT,'injected after media insert'); END;",
        )?;
        Ok(())
    })
    .unwrap();
    let err = host
        .orchestrator
        .create_session(request.clone())
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("injected after media insert"),
        "{err}"
    );
    db.with_tx(|tx| {
        tx.execute_batch("DROP TRIGGER reject_after_media")?;
        assert!(!tx.prepare("SELECT 1 FROM conversation_media")?.exists([])?);
        Ok(())
    })
    .unwrap();
    assert_eq!(fs::read_dir(&media).unwrap().count(), 0);
    let session = host
        .orchestrator
        .create_session(request.clone())
        .await
        .unwrap();
    let conversation_id = session.main_conversation_id;
    let summary = session.summary.unwrap();
    assert_eq!(summary.title, "Screenshot");
    let session_id = summary.session_id;
    fs::remove_file(&source).unwrap();
    assert_eq!(
        host.orchestrator
            .create_session(request)
            .await
            .unwrap()
            .main_conversation_id,
        conversation_id
    );
    let snap = host
        .threads
        .get_conversation(&GetConversationRequest {
            workspace_id: workspace_id.clone(),
            conversation_id: conversation_id.clone(),
            ..Default::default()
        })
        .unwrap();
    let user = snap.items.iter().find(|i| i.role == "user").unwrap();
    assert!(user.content.is_empty());
    assert_eq!(user.anchors_json, snap.work_requests[0].anchors_json);
    let mut anchors: serde_json::Value = serde_json::from_str(&user.anchors_json).unwrap();
    assert_eq!(anchors[0]["kind"], "media");
    let id = anchors[0]["media_id"].as_str().unwrap().to_owned();
    let path = media.join(format!("{id}.png"));
    assert_eq!(fs::read(&path).unwrap(), bytes);
    let attempt = snap.attempts[0].attempt_id.clone();
    wait_for_attempt_status_in_harness(
        &host,
        &workspace_id,
        &conversation_id,
        &attempt,
        &[AttemptStatus::WaitingForInput],
    )
    .await;
    let (_, token) = host.mcp.active_endpoint_for_attempt(&attempt).unwrap();
    let call = |id: u64, name: &str, args: serde_json::Value| json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}});
    let repos = root.join("sessions").join(&session_id).join("repos");
    let scratch = repos
        .parent()
        .unwrap()
        .join(".devcroft-scratch")
        .join(&conversation_id);
    fs::write(repos.join("shot.png"), &bytes).unwrap();
    fs::write(scratch.join("private.png"), &bytes).unwrap();
    std::os::unix::fs::symlink(&scratch, repos.join("escape")).unwrap();
    for (n, file) in ["/tmp/capture.png", "../shot.png", "escape/private.png"]
        .iter()
        .enumerate()
    {
        let (_, resp) = mcp_post_json(
            addr,
            &token,
            call(
                n as u64 + 10,
                "attach_screenshot",
                json!({"file_path":file}),
            ),
        )
        .await;
        assert_eq!(resp["result"]["isError"], true, "{resp}");
    }
    let args = json!({"file_path":"shot.png","caption":"a]\\[\nb","tool_call_id":"stable"});
    let (_, resp) = mcp_post_json(addr, &token, call(1, "attach_screenshot", args.clone())).await;
    assert_eq!(resp["result"]["isError"], false, "{resp}");
    let result = &resp["result"]["structuredContent"];
    let agent_id = result["media_id"].as_str().unwrap();
    assert_eq!(
        result["chat_markdown"],
        format!(r"![a\]\\\[ b](devcroft:media/{agent_id})")
    );
    fs::remove_file(repos.join("shot.png")).unwrap();
    host.mcp.clear_recent_calls();
    let (_, again) = mcp_post_json(addr, &token, call(2, "attach_screenshot", args)).await;
    assert_eq!(again["result"]["structuredContent"], *result);
    host.mcp.clear_recent_calls();
    let (_, conflict) = mcp_post_json(
        addr,
        &token,
        call(
            3,
            "attach_screenshot",
            json!({"file_path":"other.png","tool_call_id":"stable"}),
        ),
    )
    .await;
    assert_eq!(conflict["result"]["isError"], true);
    let (_, private) = mcp_post_json(
        addr,
        &token,
        call(
            4,
            "attach_screenshot",
            json!({"file_path":scratch.join("private.png")}),
        ),
    )
    .await;
    assert_eq!(private["result"]["isError"], false, "{private}");
    let raw = format!("data:image/png;base64,{}", STANDARD.encode(&bytes));
    let public = format!("opaque-{}", sha256_hex(raw.as_bytes()));
    let attach = |id, key: &str| {
        let mut request = call(
            id,
            "attach_screenshot",
            json!({"file_path":scratch.join("private.png")}),
        );
        request["params"]["_meta"] = json!({"tool_call_id":key});
        request
    };
    let (_, first) = mcp_post_json(addr, &token, attach(21, &raw)).await;
    let first_id = first["result"]["structuredContent"]["media_id"]
        .as_str()
        .unwrap();
    let stored: String = db
        .with_conn(|conn| {
            Ok(conn.query_row(
                "SELECT tool_call_id FROM conversation_media WHERE media_id = ?1",
                [first_id],
                |row| row.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(stored, public);
    let (_, distinct) = mcp_post_json(addr, &token, attach(22, &public)).await;
    assert_eq!(distinct["result"]["isError"], false);
    assert_ne!(
        distinct["result"]["structuredContent"]["media_id"],
        first_id
    );
    host.mcp.clear_recent_calls();
    let (_, replay) = mcp_post_json(addr, &token, attach(23, &raw)).await;
    assert_eq!(replay["result"]["structuredContent"]["media_id"], first_id);
    let (_, read) =
        mcp_post_json(addr, &token, call(5, "read_media", json!({"media_id":id}))).await;
    assert_eq!(read["result"]["content"][0]["type"], "image");
    assert_eq!(
        read.to_string().matches(&STANDARD.encode(&bytes)).count(),
        1
    );
    assert_eq!(read["result"]["structuredContent"]["media_id"], id);
    // The ACP stdio adapter must forward exactly the same native block.
    let mut bridge = tokio::process::Command::new(env!("CARGO_BIN_EXE_devcroft-host"))
        .arg("mcp-stdio")
        .env(
            "DEVCROFT_MCP_BRIDGE_ENDPOINT",
            format!("http://{addr}/mcp/{token}"),
        )
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use tokio::io::AsyncWriteExt;
    let frame = format!("{}\n", call(5, "read_media", json!({"media_id":id})));
    bridge
        .stdin
        .take()
        .unwrap()
        .write_all(frame.as_bytes())
        .await
        .unwrap();
    let response = bridge.wait_with_output().await.unwrap();
    assert!(response.status.success());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&response.stdout).unwrap(),
        read
    );
    anchors[0]["name"] = json!("spoofed");
    let mut next = EnqueueWorkRequest {
        workspace_id: workspace_id.clone(),
        conversation_id: conversation_id.clone(),
        provider_instance_id,
        command_id: "edit".into(),
        anchors_json: anchors.to_string(),
        ..Default::default()
    };
    let edited = host
        .orchestrator
        .enqueue_work(next.clone())
        .await
        .unwrap()
        .work_request
        .unwrap();
    assert_eq!(edited.anchors_json, user.anchors_json);
    host.orchestrator
        .cancel_queued_work(CancelQueuedWorkRequest {
            workspace_id: workspace_id.clone(),
            request_id: edited.request_id.clone(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(
        host.orchestrator
            .retry_attempt(RetryAttemptRequest {
                workspace_id: workspace_id.clone(),
                request_id: edited.request_id,
                ..Default::default()
            })
            .await
            .is_err()
    );
    anchors[0]["media_id"] = json!(agent_id);
    next.command_id = "reject-agent".into();
    next.anchors_json = anchors.to_string();
    assert!(host.orchestrator.enqueue_work(next).await.is_err());
    assert_eq!(fs::read_dir(&media).unwrap().count(), 5);
    host.orchestrator
        .cancel_attempt(CancelAttemptRequest {
            workspace_id: workspace_id.clone(),
            attempt_id: attempt.clone(),
            ..Default::default()
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &host,
        &workspace_id,
        &conversation_id,
        &attempt,
        &[AttemptStatus::Cancelled],
    )
    .await;
    let cleanup = CleanupSessionRequest {
        workspace_id,
        session_id,
        delete_artifacts: false,
    };
    host.workspaces.archive_session(cleanup.clone()).unwrap();
    assert!(path.exists());
    host.workspaces.delete_session(cleanup).unwrap();
    assert_eq!(fs::read_dir(&media).unwrap().count(), 0);
}

#[tokio::test]
async fn admission_rejects_redirected_roots_for_every_conversation_kind() {
    let h = HostHarness::new();
    let req = background_fixture(&h, json!({"task_id":"unused"}));
    let ws = &req.workspace_id;
    let db = h.registry.open(ws).unwrap();
    let root = db.workspace_dir();
    let profile = db.profile_id().unwrap().unwrap();
    let target = root.join("repos");
    db.with_tx(|tx|{
        tx.execute_batch("INSERT INTO main.pull_requests(pull_request_id,workspace_repo_id,pr_number,title,author,state,base_ref,head_ref,base_oid,head_oid,synced_at_ms)
        SELECT 'pr',workspace_repo_id,42,'Title','author','open','main','head','abc','def',1 FROM workspace_repos LIMIT 1;
        INSERT INTO main.conversations(conversation_id,kind,session_id,pull_request_id,created_at_ms,updated_at_ms) VALUES
            ('child','session_child','bg-session',NULL,1,1),('review','session_review','bg-session',NULL,1,1),('pr-chat','pr_review',NULL,'pr',1,1)")?;
        tx.execute("UPDATE main.conversations SET pinned_refs_json=?1,snapshot_rel_path='sessions/bg-session/review-snapshots/review' WHERE conversation_id='review'",
            [json!({"api":{"repo_name":"api","canonical_rel_path":"sessions/bg-session/repos/api","base_oid":"abc","pinned_oid":"def","modified":false}}).to_string()])?;
        Ok(())
    }).unwrap();
    let general = h
        .threads
        .create_conversation(CreateConversationRequest {
            profile_id: profile.clone(),
            kind: ConversationKind::General as i32,
            provider_instance_id: req.provider_instance_id.clone(),
            title: "Alias".into(),
            ..Default::default()
        })
        .unwrap()
        .summary
        .unwrap()
        .conversation_id;
    for (conversation, dir) in [
        (
            req.conversation_id.as_str(),
            root.join("sessions/bg-session/repos"),
        ),
        ("child", root.join("sessions/bg-session/repos")),
        ("pr-chat", root.join("pr-checkouts/api/42")),
        (
            "review",
            root.join("sessions/bg-session/review-snapshots/review"),
        ),
        (&general, h.data_root.join("general-scratch").join(&profile)),
    ] {
        let scope = if conversation == general { "" } else { ws };
        fs::create_dir_all(dir.parent().unwrap()).unwrap();
        let saved = dir.with_extension("saved");
        if dir.exists() {
            fs::rename(&dir, &saved).unwrap();
        }
        let other_profile = h.data_root.join("general-scratch/other-profile");
        let redirect = if conversation == general {
            fs::create_dir_all(&other_profile).unwrap();
            &other_profile
        } else {
            &target
        };
        std::os::unix::fs::symlink(redirect, &dir).unwrap();
        let err = h
            .orchestrator
            .enqueue_work(EnqueueWorkRequest {
                command_id: format!("alias-{conversation}"),
                workspace_id: scope.to_owned(),
                conversation_id: conversation.into(),
                options_json: "{}".into(),
                ..req.clone()
            })
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("os error"),
            "{conversation}: {err}"
        );
        let snap = h
            .threads
            .get_conversation(&GetConversationRequest {
                workspace_id: scope.into(),
                conversation_id: conversation.into(),
                profile_id: if scope.is_empty() {
                    profile.clone()
                } else {
                    String::new()
                },
                ..Default::default()
            })
            .unwrap();
        assert!(snap.attempts.is_empty());
        assert_eq!(
            snap.work_requests[0].status,
            WorkRequestStatus::Queued as i32
        );
        fs::remove_file(&dir).unwrap();
        if saved.exists() {
            fs::rename(&saved, &dir).unwrap();
        }
    }
}

#[tokio::test]
async fn queued_review_grants_wait_for_admission_and_cancel_preserves_previous_grants() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let h = HostHarness::new();
    let req = background_fixture(&h, json!({"task_id":"unused"}));
    let ws = &req.workspace_id;
    let db = h.registry.open(ws).unwrap();
    let src = h.data_root.join("screen.png");
    fs::write(&src,STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=").unwrap()).unwrap();
    let first=h.orchestrator.enqueue_work(EnqueueWorkRequest{
        options_json:json!({"chunks":[{"text":"done"}]}).to_string(),
        anchors_json:json!([{"kind":"file_attachment","name":"a.png","path":src},{"kind":"file_attachment","name":"b.png","path":src}]).to_string(),..req.clone()
    }).await.unwrap();
    wait_for_attempt_status_in_harness(
        &h,
        ws,
        &req.conversation_id,
        &first.attempt.unwrap().attempt_id,
        &[AttemptStatus::Completed],
    )
    .await;
    let files: serde_json::Value =
        serde_json::from_str(&first.work_request.unwrap().anchors_json).unwrap();
    let a = files[0]["media_id"].as_str().unwrap();
    let b = files[1]["media_id"].as_str().unwrap();
    let review = h
        .orchestrator
        .start_review(StartReviewRequest {
            command_id: "grant-review".into(),
            workspace_id: ws.clone(),
            session_id: "bg-session".into(),
            prompt: format!("inspect devcroft:media/{a}"),
            provider_instance_id: req.provider_instance_id.clone(),
            model: "scripted".into(),
            ..Default::default()
        })
        .await
        .unwrap()
        .conversation
        .unwrap();
    let id = review.summary.unwrap().conversation_id;
    let attempt = &review.attempts[0].attempt_id;
    wait_for_attempt_status_in_harness(&h, ws, &id, attempt, &[AttemptStatus::WaitingForInput])
        .await;
    let grants = || {
        db.with_conn(|c| {
            Ok(
                c.prepare("SELECT media_id FROM review_media WHERE conversation_id=?1")?
                    .query_map([&id], |r| r.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?,
            )
        })
        .unwrap()
    };
    assert_eq!(grants(), [a]);
    let followup = EnqueueWorkRequest {
        command_id: "later-review".into(),
        conversation_id: id.clone(),
        prompt: format!("devcroft:media/{b} ").repeat(1000),
        options_json: "{}".into(),
        ..req.clone()
    };
    let queued = h
        .orchestrator
        .enqueue_work(followup.clone())
        .await
        .unwrap()
        .work_request
        .unwrap();
    assert_eq!(queued.status, WorkRequestStatus::Queued as i32);
    assert_eq!(grants(), [a]);
    h.orchestrator
        .cancel_queued_work(devcroft_protocol::v1::CancelQueuedWorkRequest {
            request_id: queued.request_id,
            workspace_id: ws.clone(),
            ..Default::default()
        })
        .await
        .unwrap();
    // A lost response replay reports cancellation without scheduling or admitting work.
    let replay = h.orchestrator.enqueue_work(followup).await.unwrap();
    assert!(replay.deduplicated);
    assert!(replay.user_item.is_none() && replay.attempt.is_none());
    let cancelled = replay.work_request.unwrap();
    assert_eq!(cancelled.status, WorkRequestStatus::Cancelled as i32);
    assert!(cancelled.cancelled_while_queued);
    assert_eq!(grants(), [a]);
    h.orchestrator
        .cancel_attempt(CancelAttemptRequest {
            workspace_id: ws.clone(),
            attempt_id: attempt.clone(),
            ..Default::default()
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(&h, ws, &id, attempt, &[AttemptStatus::Cancelled]).await;
}

#[tokio::test]
async fn split_image_payloads_and_proactive_ids_are_redacted_while_prose_is_preserved() {
    let h = HostHarness::new();
    let secret = "U0VOVElORUxfUEFZTE9BRF9MRUFL";
    let media_ref = "devcroft:media/med-0123456789abcdef0123456789abcdef";
    let prose = "When using data:image/png;base64, include the comma";
    let task_id_payload = json!({"content_base64": secret}).to_string();
    let req = background_fixture(
        &h,
        json!({
            "task_id": task_id_payload,
            "delay_ms": 20,
            "proactive_text": format!("{prose} | See data:image/png;base64,{secret} and {media_ref}")
        }),
    );
    let ws = &req.workspace_id;
    let conv_id = &req.conversation_id;
    let mut live_rx = h.events.subscribe_workspace(ws);

    let first = h
        .orchestrator
        .enqueue_work(EnqueueWorkRequest {
            command_id: "split-redact".into(),
            options_json: json!({
                "chunks": [
                    {"text": format!("{prose}\n{{\"type\":\"image\",\"mimeType\":\"image/png\",\"da")},
                    {"text": format!("ta\":\"{secret}\"}} and {media_ref}")}
                ],
                "background_tasks": [{
                    "task_id": task_id_payload,
                    "delay_ms": 20,
                    "proactive_text": format!("Proactive: {{\"type\":\"image\",\"data\":\"{secret}\"}} {prose}")
                }]
            })
            .to_string(),
            ..req.clone()
        })
        .await
        .unwrap();
    let attempt_id = first.attempt.unwrap().attempt_id;
    wait_for_attempt_status_in_harness(&h, ws, conv_id, &attempt_id, &[AttemptStatus::Completed])
        .await;

    // 1. Live event stream must never have carried the secret payload.
    let mut saw_delta = false;
    while let Ok(evt) = live_rx.try_recv() {
        assert!(
            !evt.payload_json.contains(secret),
            "live event {} leaked secret: {}",
            evt.kind,
            evt.payload_json
        );
        if evt.kind == "text_delta" {
            saw_delta = true;
        }
    }
    assert!(saw_delta, "expected streamed text_delta events");

    // 2. Persisted SQLite tables (`timeline_items`, `work_requests`) must be clean.
    let db = h.registry.open(ws).unwrap();
    db.with_conn(|conn| {
        let mut stmt = conn.prepare(
            "SELECT content, metadata_json FROM timeline_items WHERE conversation_id = ?1",
        )?;
        let rows: Vec<(String, String)> = stmt
            .query_map([conv_id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let combined: String = rows
            .iter()
            .map(|(c, m)| format!("{c}\n{m}"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!combined.contains(secret), "timeline_items leaked secret: {combined}");
        assert!(combined.contains(prose), "prose was erased: {combined}");
        assert!(combined.contains(media_ref), "media ref was erased: {combined}");

        let mut wr_stmt = conn.prepare(
            "SELECT options_json FROM work_requests WHERE conversation_id = ?1 AND source_kind = 'provider_proactive'",
        )?;
        let proactive_opts: Vec<String> = wr_stmt
            .query_map([conv_id], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        assert!(!proactive_opts.is_empty(), "expected proactive work request");
        for opt in &proactive_opts {
            assert!(!opt.contains(secret), "proactive options_json leaked secret: {opt}");
        }
        Ok(())
    })
    .unwrap();

    // 3. Reloaded conversation snapshot (items, attempts, background tasks, live trace,
    // and proactive work requests — excluding the test's own scripted input options_json)
    // must be clean and preserve prose & media refs.
    let snap = h
        .threads
        .get_conversation(&GetConversationRequest {
            workspace_id: ws.clone(),
            conversation_id: conv_id.clone(),
            limit: 50,
            ..Default::default()
        })
        .unwrap();
    let mut rendered = format!(
        "{:?}\n{:?}\n{:?}\n{:?}\n{}",
        snap.summary, snap.items, snap.attempts, snap.background_tasks, snap.live_trace_json
    );
    for wr in &snap.work_requests {
        if wr.command_id != "split-redact" {
            rendered.push_str(&format!("\n{wr:?}"));
        }
    }
    assert!(
        !rendered.contains(secret),
        "snapshot leaked secret: {rendered}"
    );
    assert!(rendered.contains(prose), "snapshot lost prose");
    assert!(rendered.contains(media_ref), "snapshot lost media ref");
}

#[tokio::test]
async fn cancelling_queued_retry_preserves_admitted_history_and_is_idempotent() {
    use devcroft_protocol::v1::CancelQueuedWorkRequest;
    let h = HostHarness::new();
    let req = background_fixture(&h, json!({"task_id": "unused"}));
    let ws = &req.workspace_id;
    let conv_id = &req.conversation_id;

    // 1. Run an initial request that fails so it becomes retryable with admitted history.
    let first = h
        .orchestrator
        .enqueue_work(EnqueueWorkRequest {
            command_id: "initial-fail".into(),
            prompt: "Original admitted prompt".into(),
            options_json: json!({
                "chunks": [{"text": "partial before failure"}],
                "fail_message": "boom"
            })
            .to_string(),
            ..req.clone()
        })
        .await
        .unwrap();
    let req_id = first.work_request.unwrap().request_id;
    let attempt_id = first.attempt.unwrap().attempt_id;
    wait_for_attempt_status_in_harness(&h, ws, conv_id, &attempt_id, &[AttemptStatus::Failed])
        .await;

    // 2. Start a blocking turn so the manual retry stays queued.
    let blocker = h
        .orchestrator
        .enqueue_work(EnqueueWorkRequest {
            command_id: "blocker".into(),
            prompt: "Hold conversation".into(),
            options_json: json!({
                "requests": [{"native_request_id": "hold", "title": "Hold"}]
            })
            .to_string(),
            ..req.clone()
        })
        .await
        .unwrap();
    let blocker_attempt = blocker.attempt.unwrap().attempt_id;
    wait_for_attempt_status_in_harness(
        &h,
        ws,
        conv_id,
        &blocker_attempt,
        &[AttemptStatus::WaitingForInput],
    )
    .await;

    // 3. Requeue the previously admitted failed request via RetryAttempt.
    let retried = h
        .orchestrator
        .retry_attempt(RetryAttemptRequest {
            workspace_id: ws.clone(),
            request_id: req_id.clone(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(
        retried.work_request.unwrap().status,
        WorkRequestStatus::Queued as i32
    );

    // 4. Cancel the queued retry; user timeline item from attempt 1 must survive.
    let cancelled = h
        .orchestrator
        .cancel_queued_work(CancelQueuedWorkRequest {
            workspace_id: ws.clone(),
            request_id: req_id.clone(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(!cancelled.deduplicated);
    assert_eq!(
        cancelled.work_request.unwrap().status,
        WorkRequestStatus::Cancelled as i32
    );

    // 5. Repeating CancelQueuedWork is idempotent (deduplicated: true).
    let replay = h
        .orchestrator
        .cancel_queued_work(CancelQueuedWorkRequest {
            workspace_id: ws.clone(),
            request_id: req_id.clone(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(replay.deduplicated);
    assert_eq!(
        replay.work_request.unwrap().status,
        WorkRequestStatus::Cancelled as i32
    );

    // 6. Original user timeline item is preserved and the request remains retryable.
    let snap = h
        .threads
        .get_conversation(&GetConversationRequest {
            workspace_id: ws.clone(),
            conversation_id: conv_id.clone(),
            limit: 50,
            ..Default::default()
        })
        .unwrap();
    assert!(
        snap.items
            .iter()
            .any(|item| item.role == "user" && item.content == "Original admitted prompt"),
        "cancelling queued retry must preserve previously admitted user timeline item"
    );

    let retried_again = h
        .orchestrator
        .retry_attempt(RetryAttemptRequest {
            workspace_id: ws.clone(),
            request_id: req_id.clone(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(
        retried_again.work_request.unwrap().status,
        WorkRequestStatus::Queued as i32
    );

    // Clean up active blocker.
    h.orchestrator
        .cancel_queued_work(CancelQueuedWorkRequest {
            workspace_id: ws.clone(),
            request_id: req_id,
            ..Default::default()
        })
        .await
        .unwrap();
    h.orchestrator
        .cancel_attempt(CancelAttemptRequest {
            workspace_id: ws.clone(),
            attempt_id: blocker_attempt.clone(),
            ..Default::default()
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &h,
        ws,
        conv_id,
        &blocker_attempt,
        &[AttemptStatus::Cancelled],
    )
    .await;
}

#[tokio::test]
async fn host_managed_fresh_claude_compact_preserves_handoff_for_next_ordinary_turn() {
    use std::os::unix::fs::PermissionsExt;

    let h = HostHarness::new();
    let base_req = background_fixture(&h, json!({"task_id": "unused"}));
    let ws = &base_req.workspace_id;
    let conv_id = &base_req.conversation_id;

    // Seed a completed historical turn using the scripted provider so the conversation
    // has prior timeline history without a Claude native session.
    let prior = h
        .orchestrator
        .enqueue_work(EnqueueWorkRequest {
            command_id: "prior-history".into(),
            prompt: "Historical context marker ALPHA_HANDOFF_42".into(),
            options_json: json!({"chunks": [{"text": "Noted ALPHA_HANDOFF_42"}]}).to_string(),
            ..base_req.clone()
        })
        .await
        .unwrap();
    let prior_attempt = prior.attempt.unwrap().attempt_id;
    wait_for_attempt_status_in_harness(
        &h,
        ws,
        conv_id,
        &prior_attempt,
        &[AttemptStatus::Completed],
    )
    .await;

    // Add a Claude provider instance backed by a local mock binary that records every prompt.
    let db = h.registry.open(ws).unwrap();
    let profile_id = db.profile_id().unwrap().unwrap();
    let claude_pi = "pi-mock-claude".to_owned();
    h.host_db
        .with_tx(|tx| {
            tx.execute(
                "INSERT INTO provider_instances (
                     provider_instance_id, profile_id, provider, display_name,
                     default_model, default_effort, config_json, created_at_ms, updated_at_ms
                 ) VALUES (?1, ?2, 'claude', 'Mock Claude', 'claude-sonnet', 'medium', '{}', 1, 1)",
                rusqlite::params![claude_pi, profile_id],
            )?;
            Ok(())
        })
        .unwrap();

    let prompt_log = h.data_root.join("claude-prompts.log");
    let mock_claude = h.data_root.join("mock-claude");
    fs::write(
        &mock_claude,
        format!(
            r#"#!/usr/bin/env python3
import json, sys
def send(**kw): print(json.dumps(kw), flush=True)
def read(): return json.loads(input())
assert read()['request']['hooks']['PreToolUse']
send(type='control_response', response=dict(subtype='success', request_id='init', response={{}}))
x = read()
with open({log:?}, 'a') as f:
    f.write(json.dumps(x['message']['content']) + '\n')
send(type='system', subtype='init', session_id='claude-sess-1')
send(type='user', isReplay=True, uuid=x['uuid'])
send(type='result', subtype='success', result='ack-from-claude')
sys.stdin.read()
"#,
            log = prompt_log.to_string_lossy()
        ),
    )
    .unwrap();
    fs::set_permissions(&mock_claude, fs::Permissions::from_mode(0o755)).unwrap();
    h.orchestrator
        .set_test_hooks(Some(Arc::new(OrchestratorTestHooks {
            claude_binary: Some(mock_claude),
            ..Default::default()
        })));

    // 1. Fresh /compact without a resumable Claude native session must fail cleanly
    // and must NOT advance native_sessions.coverage_item_seq.
    let compact = h
        .orchestrator
        .enqueue_work(EnqueueWorkRequest {
            command_id: "fresh-claude-compact".into(),
            workspace_id: ws.clone(),
            conversation_id: conv_id.clone(),
            provider_instance_id: claude_pi.clone(),
            model: "claude-sonnet".into(),
            prompt: "/compact".into(),
            options_json: "{}".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let compact_attempt = compact.attempt.unwrap().attempt_id;
    wait_for_attempt_status_in_harness(&h, ws, conv_id, &compact_attempt, &[AttemptStatus::Failed])
        .await;

    // 2. Next ordinary turn after resident shutdown/restart must still receive the
    // full historical handoff containing ALPHA_HANDOFF_42.
    let next = h
        .orchestrator
        .enqueue_work(EnqueueWorkRequest {
            command_id: "next-ordinary-claude".into(),
            workspace_id: ws.clone(),
            conversation_id: conv_id.clone(),
            provider_instance_id: claude_pi,
            model: "claude-sonnet".into(),
            prompt: "Continue after failed compact".into(),
            options_json: "{}".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let next_attempt = next.attempt.unwrap().attempt_id;
    wait_for_attempt_status_in_harness(&h, ws, conv_id, &next_attempt, &[AttemptStatus::Completed])
        .await;

    let logged = fs::read_to_string(&prompt_log).unwrap();
    assert!(
        logged.contains("ALPHA_HANDOFF_42"),
        "next ordinary turn after fresh compact lost historical handoff:\n{logged}"
    );
    assert!(logged.contains("Continue after failed compact"));
}

#[tokio::test]
async fn unsafe_acknowledgement_never_becomes_a_resume_token() {
    let h = HostHarness::new();
    let req = background_fixture(&h, json!({"task_id":"unused"}));
    let ws = &req.workspace_id;
    let conv = &req.conversation_id;
    let run = |cmd: &str, options: serde_json::Value| {
        h.orchestrator.enqueue_work(EnqueueWorkRequest {
            command_id: cmd.into(),
            options_json: options.to_string(),
            ..req.clone()
        })
    };
    let first = run("first", json!({"native_conversation_id":"safe"}))
        .await
        .unwrap()
        .attempt
        .unwrap();
    wait_for_attempt_status_in_harness(
        &h,
        ws,
        conv,
        &first.attempt_id,
        &[AttemptStatus::Completed],
    )
    .await;
    let mut events = h.events.subscribe_workspace(ws);
    let bad = "data:image/png;base64,iVBORw0KGgoAU0VOVElORUw=";
    let request = run(
        "unsafe",
        json!({"native_conversation_id":bad, "native_turn_id":bad}),
    )
    .await
    .unwrap()
    .work_request
    .unwrap();
    let snap = wait_for_request_status_in_harness(
        &h,
        ws,
        conv,
        &request.request_id,
        &[WorkRequestStatus::Completed],
    )
    .await;
    let ack = snap
        .attempts
        .iter()
        .find(|a| a.request_id == request.request_id)
        .unwrap();
    assert!(ack.native_conversation_id.is_empty());
    let turn = format!("opaque-{}", sha256_hex(bad.as_bytes()));
    assert_eq!(ack.native_turn_id, turn);
    let mut seen = false;
    while let Ok(evt) = events.try_recv() {
        if evt.kind == "attempt_acknowledged" {
            let payload: serde_json::Value = serde_json::from_str(&evt.payload_json).unwrap();
            assert_eq!(payload["native_conversation_id"], "");
            assert_eq!(payload["native_turn_id"], turn);
            seen = true;
        }
    }
    assert!(seen);
    h.registry
        .open(ws)
        .unwrap()
        .with_conn(|conn| {
            let ids: (String, String) = conn.query_row(
                "SELECT native_conversation_id, native_turn_id FROM attempts WHERE attempt_id=?1",
                [&ack.attempt_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            assert_eq!(ids, (String::new(), turn));
            assert!(
                !conn
                    .prepare("SELECT 1 FROM native_sessions WHERE conversation_id=?1")?
                    .exists([conv])?
            );
            Ok(())
        })
        .unwrap();
}

#[tokio::test]
async fn approval_ids_are_opaque_in_storage_and_snapshots_but_answers_use_the_provider_id() {
    let h = HostHarness::new();
    let mut req = background_fixture(&h, json!({"task_id": "unused"}));
    let ws = req.workspace_id.clone();
    let conv = req.conversation_id.clone();
    let id = r"request-data:image\/png;base64,SECRET";
    let collision = format!("opaque-{}", sha256_hex(id.as_bytes()));
    req.options_json = json!({"requests": [
        {"native_request_id": id, "title": "Allow?", "duplicate_once": true},
        {"native_request_id": collision, "title":"Again?", "duplicate_once":true}
    ]})
    .to_string();
    let attempt = h
        .orchestrator
        .enqueue_work(req)
        .await
        .unwrap()
        .attempt
        .unwrap();
    for expected in [
        collision.clone(),
        format!("opaque-{}", sha256_hex(collision.as_bytes())),
    ] {
        let snap = wait_for_attempt_status_in_harness(
            &h,
            &ws,
            &conv,
            &attempt.attempt_id,
            &[AttemptStatus::WaitingForInput],
        )
        .await;
        assert_eq!(snap.pending_requests.len(), 1);
        let pending = &snap.pending_requests[0];
        let stored: String = h
            .registry
            .open(&ws)
            .unwrap()
            .with_conn(|conn| {
                Ok(conn.query_row(
                    "SELECT native_request_id FROM runtime_requests WHERE runtime_request_id=?1",
                    [&pending.runtime_request_id],
                    |row| row.get(0),
                )?)
            })
            .unwrap();
        assert!(!stored.contains("SECRET"));
        assert_eq!(stored, expected);
        assert_eq!(pending.native_request_id, stored);
        let answered = h
            .orchestrator
            .answer_request(AnswerRequestRequest {
                workspace_id: ws.clone(),
                runtime_request_id: pending.runtime_request_id.clone(),
                decision: "approve".into(),
                answer_json: "{}".into(),
                ..Default::default()
            })
            .await
            .unwrap()
            .request
            .unwrap();
        assert_eq!(answered.native_request_id, stored);
    }
    // The scripted provider waits for an answer keyed by the exact original ID.
    let snap = wait_for_attempt_status_in_harness(
        &h,
        &ws,
        &conv,
        &attempt.attempt_id,
        &[AttemptStatus::Completed],
    )
    .await;
    assert!(
        snap.items
            .iter()
            .all(|item| !item.content.contains("SECRET"))
    );
}

#[tokio::test]
async fn large_nested_data_uris_are_redacted_across_completed_failed_cancelled_thoughts_and_resident_turns()
 {
    use devcroft_protocol::v1::EventEnvelope;
    use serde_json::Value;

    let h = HostHarness::new();
    let req = background_fixture(&h, json!({"task_id": "unused"}));
    let ws = &req.workspace_id;
    let conv_id = &req.conversation_id;

    let diagnostics = |sentinel: &str| {
        let image = json!({"type":"image","data":format!("{sentinel}=")});
        let twice = json!({"diagnostic": json!({"diagnostic":image.to_string()}).to_string()});
        let thrice = json!({"diagnostic":twice.to_string()});
        format!(
            r#"{twice}
{thrice}
iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=
data:image/png;base64, iVBORw0KGgoA\u0020{sentinel}=
{{"diagnostic":"{{\"url\":\"data:image\\\/png;base64,iVBORw0KGgoA{sentinel}=\"}}"}}
{{"diagnostic":"{{\"url\":\"data:image/png;base64,iVBORw0KGgoA\\\/{sentinel}=\"}}"}}
{{"url":"data:image\/png;base64,iVBORw0KGgoA\n{sentinel}="}}
{{"diagnostic":"{{\"type\":\"image\",\"data\":\n \"{sentinel}=\"}}"}}"#
        )
    };
    let make_nested_chunks = |sentinel: &str| -> Vec<Value> {
        // Force both JSON escapes to straddle provider deltas.
        let mut chunks: Vec<_> = diagnostics(sentinel)
            .as_bytes()
            .chunks(7)
            .map(|chunk| json!({"text": std::str::from_utf8(chunk).unwrap()}))
            .collect();
        chunks.push(json!({"text": format!(r#"{{"data":"QUJD\n{sentinel}=",{}"type":"image"}}"#, " ".repeat(9000))}));
        for slash in ["/", r"\/", r"\u002f"] {
            chunks.push(json!({"text": format!(r#"Before {{"nested":{{"url":"data:image{}"#, &slash[..slash.len()-1])}));
            chunks.push(json!({"text": format!("{}png;base64,iVBORw0KGgo{}\\", &slash[slash.len()-1..], "A".repeat(16_384))}));
            chunks.push(
                json!({"text": format!(r#"u002F{sentinel}{}"}}}} after"#, "B".repeat(16_384))}),
            );
        }
        chunks
    };

    let assert_clean = |h: &HostHarness,
                        live_rx: &mut tokio::sync::broadcast::Receiver<EventEnvelope>,
                        sentinels: &[&str],
                        label: &str| {
        let leaked = |s: &str| {
            sentinels.iter().any(|marker| s.contains(marker))
                || s.contains("A8AAQUBAScY42Y")
                || s.contains("AAAAAAAAAAAAAAAA")
                || s.contains("BBBBBBBBBBBBBBBB")
        };
        let mut text = String::new();
        let mut thought = String::new();
        while let Ok(evt) = live_rx.try_recv() {
            if matches!(evt.kind.as_str(), "text_delta" | "thought_delta") {
                let payload: Value = serde_json::from_str(&evt.payload_json).unwrap();
                let stream = if evt.kind == "text_delta" {
                    &mut text
                } else {
                    &mut thought
                };
                stream.push_str(payload["text"].as_str().unwrap());
                assert!(!leaked(&evt.payload_json), "{label}: leaked {}", evt.kind);
            }
        }
        assert!(
            text.contains("[image omitted]") && !leaked(&text),
            "{label}: live text"
        );
        assert!(
            thought.contains("[image omitted]") && !leaked(&thought),
            "{label}: live thought"
        );
        let db = h.registry.open(ws).unwrap();
        db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT content, metadata_json FROM timeline_items WHERE conversation_id = ?1",
            )?;
            let rows: Vec<(String, String)> = stmt
                .query_map([conv_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?;
            for (content, meta) in rows {
                assert!(
                    !leaked(&content),
                    "{label}: timeline content leaked sentinel"
                );
                assert!(
                    !leaked(&meta),
                    "{label}: timeline metadata_json leaked sentinel"
                );
            }
            let mut att_stmt = conn.prepare(
                "SELECT summary, error_message FROM attempts a
                 JOIN work_requests wr ON wr.request_id = a.request_id
                 WHERE wr.conversation_id = ?1",
            )?;
            let att_rows: Vec<(String, String)> = att_stmt
                .query_map([conv_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?;
            for (summary, err) in att_rows {
                assert!(
                    !leaked(&summary),
                    "{label}: attempt summary leaked sentinel"
                );
                assert!(!leaked(&err), "{label}: attempt error leaked sentinel");
            }
            Ok(())
        })
        .unwrap();

        let mut snap = h
            .threads
            .get_conversation(&GetConversationRequest {
                workspace_id: ws.clone(),
                conversation_id: conv_id.clone(),
                limit: 100,
                ..Default::default()
            })
            .unwrap();
        // The scripted provider receives its test inputs via options_json.
        for request in &mut snap.work_requests {
            if request.command_id.starts_with("nested-") {
                request.options_json.clear();
            }
        }
        let rendered = format!("{snap:?}");
        assert!(
            !leaked(&rendered),
            "{label}: reloaded snapshot leaked sentinel"
        );
    };

    // 1. Completed one-shot turn with large nested data URI in both thoughts and text.
    let s_completed_text = "U0VOVElORUxfQ09NUExFVEVEX1RFWFQ";
    let s_completed_thought = "U0VOVElORUxfQ09NUExFVEVEX1RIT1VHSFQ";
    let mut live_rx = h.events.subscribe_workspace(ws);
    let completed = h
        .orchestrator
        .enqueue_work(EnqueueWorkRequest {
            command_id: "nested-completed".into(),
            options_json: json!({
                "thought_chunks": make_nested_chunks(s_completed_thought),
                "chunks": make_nested_chunks(s_completed_text),
            })
            .to_string(),
            ..req.clone()
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &h,
        ws,
        conv_id,
        &completed.attempt.unwrap().attempt_id,
        &[AttemptStatus::Completed],
    )
    .await;
    assert_clean(
        &h,
        &mut live_rx,
        &[s_completed_text, s_completed_thought],
        "completed",
    );

    // 2. Failed one-shot turn streaming a large nested data URI before failing.
    let s_failed = "U0VOVElORUxfRkFJTEVEX1BBUlRJQUw";
    let mut live_rx = h.events.subscribe_workspace(ws);
    let failed = h
        .orchestrator
        .enqueue_work(EnqueueWorkRequest {
            command_id: "nested-failed".into(),
            options_json: json!({
                "thought_chunks": make_nested_chunks(s_failed),
                "chunks": make_nested_chunks(s_failed),
                "fail_message": format!("fail {}", diagnostics(s_failed))
            })
            .to_string(),
            ..req.clone()
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &h,
        ws,
        conv_id,
        &failed.attempt.unwrap().attempt_id,
        &[AttemptStatus::Failed],
    )
    .await;
    assert_clean(&h, &mut live_rx, &[s_failed], "failed");

    // 3. Cancelled one-shot turn streaming a large nested data URI before cancellation.
    let s_cancelled = "U0VOVElORUxfQ0FOQ0VMTEVEX1BBUlRJQUw";
    let mut live_rx = h.events.subscribe_workspace(ws);
    let cancelled = h
        .orchestrator
        .enqueue_work(EnqueueWorkRequest {
            command_id: "nested-cancelled".into(),
            options_json: json!({
                "thought_chunks": make_nested_chunks(s_cancelled),
                "chunks": make_nested_chunks(s_cancelled),
                "requests": [{"native_request_id": "hold-cancel", "title": "Hold"}]
            })
            .to_string(),
            ..req.clone()
        })
        .await
        .unwrap();
    let cancel_att = cancelled.attempt.unwrap().attempt_id;
    wait_for_attempt_status_in_harness(
        &h,
        ws,
        conv_id,
        &cancel_att,
        &[AttemptStatus::WaitingForInput],
    )
    .await;
    h.orchestrator
        .cancel_attempt(CancelAttemptRequest {
            workspace_id: ws.clone(),
            attempt_id: cancel_att.clone(),
            ..Default::default()
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(&h, ws, conv_id, &cancel_att, &[AttemptStatus::Cancelled])
        .await;
    assert_clean(&h, &mut live_rx, &[s_cancelled], "cancelled");

    // 4. Resident TurnCompleted (via background_tasks) with large nested data URI in text & thought.
    let s_resident_text = "U0VOVElORUxfUkVTSURFTlRfVEVYVA";
    let s_resident_thought = "U0VOVElORUxfUkVTSURFTlRfVEhPVUdIVA";
    let mut live_rx = h.events.subscribe_workspace(ws);
    let resident = h
        .orchestrator
        .enqueue_work(EnqueueWorkRequest {
            command_id: "nested-resident".into(),
            options_json: json!({
                "thought_chunks": make_nested_chunks(s_resident_thought),
                "chunks": make_nested_chunks(s_resident_text),
                "background_tasks": [{
                    "task_id": "bg-clean",
                    "delay_ms": 15,
                    "proactive_text": format!(r#"{} {{"url":"data:image\u002fpng;base64,iVBORw0KGgo{}\/{s_resident_text}"}}"#, diagnostics(s_resident_text), "C".repeat(16_384))
                }]
            })
            .to_string(),
            ..req.clone()
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(
        &h,
        ws,
        conv_id,
        &resident.attempt.unwrap().attempt_id,
        &[AttemptStatus::Completed],
    )
    .await;
    assert_clean(
        &h,
        &mut live_rx,
        &[s_resident_text, s_resident_thought],
        "resident",
    );
}

#[tokio::test]
async fn work_request_provenance_exposes_authoritative_queued_cancel_and_retry_eligibility() {
    use devcroft_protocol::v1::CancelQueuedWorkRequest;

    let h = HostHarness::new();
    let req = background_fixture(&h, json!({"task_id": "unused"}));
    let ws = &req.workspace_id;
    let conv_id = &req.conversation_id;

    // 1. Failed admitted work request -> retryable = true, cancelled_while_queued = false.
    let first = h
        .orchestrator
        .enqueue_work(EnqueueWorkRequest {
            command_id: "prov-initial".into(),
            prompt: "Retry provenance test".into(),
            options_json: json!({"fail_message": "boom"}).to_string(),
            ..req.clone()
        })
        .await
        .unwrap();
    let req_id = first.work_request.unwrap().request_id;
    let att_id = first.attempt.unwrap().attempt_id;
    wait_for_attempt_status_in_harness(&h, ws, conv_id, &att_id, &[AttemptStatus::Failed]).await;

    // 2. Block conversation, retry, then cancel while queued.
    let blocker = h
        .orchestrator
        .enqueue_work(EnqueueWorkRequest {
            command_id: "prov-blocker".into(),
            prompt: "Hold".into(),
            options_json: json!({"requests": [{"native_request_id": "h1", "title": "Hold"}]})
                .to_string(),
            ..req.clone()
        })
        .await
        .unwrap();
    // Settlement can admit this request before enqueue's own admission pass.
    let blocker_req = blocker.work_request.unwrap().request_id;
    let running = wait_for_request_status_in_harness(
        &h,
        ws,
        conv_id,
        &blocker_req,
        &[WorkRequestStatus::Running],
    )
    .await;
    let blocker_att = running
        .attempts
        .into_iter()
        .find(|a| a.request_id == blocker_req)
        .unwrap()
        .attempt_id;
    wait_for_attempt_status_in_harness(
        &h,
        ws,
        conv_id,
        &blocker_att,
        &[AttemptStatus::WaitingForInput],
    )
    .await;

    h.orchestrator
        .retry_attempt(RetryAttemptRequest {
            workspace_id: ws.clone(),
            request_id: req_id.clone(),
            ..Default::default()
        })
        .await
        .unwrap();

    let cancelled = h
        .orchestrator
        .cancel_queued_work(CancelQueuedWorkRequest {
            workspace_id: ws.clone(),
            request_id: req_id.clone(),
            ..Default::default()
        })
        .await
        .unwrap()
        .work_request
        .unwrap();
    assert!(cancelled.cancelled_while_queued);
    assert!(cancelled.retryable);

    // 3. Cancel the running blocker attempt -> cancelled_while_queued must be FALSE.
    h.orchestrator
        .cancel_attempt(CancelAttemptRequest {
            workspace_id: ws.clone(),
            attempt_id: blocker_att.clone(),
            ..Default::default()
        })
        .await
        .unwrap();
    wait_for_attempt_status_in_harness(&h, ws, conv_id, &blocker_att, &[AttemptStatus::Cancelled])
        .await;

    let snap = h
        .threads
        .get_conversation(&GetConversationRequest {
            workspace_id: ws.clone(),
            conversation_id: conv_id.clone(),
            limit: 50,
            ..Default::default()
        })
        .unwrap();
    let wr_retry = snap
        .work_requests
        .iter()
        .find(|r| r.request_id == req_id)
        .unwrap();
    assert!(wr_retry.cancelled_while_queued);
    assert!(wr_retry.retryable);
    let wr_blocker = snap
        .work_requests
        .iter()
        .find(|r| r.request_id == blocker_req)
        .unwrap();
    assert!(!wr_blocker.cancelled_while_queued);
    assert!(wr_blocker.retryable);

    // 4. Simulate a legacy database where the admitted user timeline item was deleted:
    // host snapshot must report retryable = false, matching RetryAttempt rejection.
    let db = h.registry.open(ws).unwrap();
    db.with_tx(|tx| {
        tx.execute(
            "DELETE FROM main.timeline_items
             WHERE conversation_id = ?1
               AND role = 'user'
               AND json_extract(metadata_json, '$.request_id') = ?2",
            rusqlite::params![conv_id, req_id],
        )?;
        Ok(())
    })
    .unwrap();
    let snap_legacy = h
        .threads
        .get_conversation(&GetConversationRequest {
            workspace_id: ws.clone(),
            conversation_id: conv_id.clone(),
            limit: 50,
            ..Default::default()
        })
        .unwrap();
    let wr_legacy = snap_legacy
        .work_requests
        .iter()
        .find(|r| r.request_id == req_id)
        .unwrap();
    assert!(
        !wr_legacy.retryable,
        "legacy cancelled user work missing its user timeline item must not be advertised as retryable"
    );
    assert!(
        h.orchestrator
            .retry_attempt(RetryAttemptRequest {
                workspace_id: ws.clone(),
                request_id: req_id,
                ..Default::default()
            })
            .await
            .is_err()
    );
}

#[test]
fn cancelled_request_history_preserves_retry_provenance_on_one_item_pages() {
    let h = HostHarness::new();
    let req = background_fixture(&h, json!({"task_id": "unused"}));
    let db = h.registry.open(&req.workspace_id).unwrap();
    db.with_tx(|tx| {
        tx.execute(
            "WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<2000)
             INSERT INTO main.work_requests(request_id, command_id, conversation_id, provider_instance_id,
                 model, prompt, status, created_at_ms, updated_at_ms, cancelled_while_queued)
             SELECT 'history-'||i, 'cmd-'||i, ?1, ?2, 'scripted', 'test', 'cancelled', i, i, i%4=0 FROM ids",
            rusqlite::params![req.conversation_id, req.provider_instance_id],
        )?;
        tx.execute(
            "INSERT INTO main.attempts(attempt_id, request_id, attempt_no, status, cwd, created_at_ms)
             SELECT 'att-'||request_id, request_id, 1, 'cancelled', '', created_at_ms
             FROM work_requests WHERE conversation_id=?1 AND created_at_ms%4<>1",
            [&req.conversation_id],
        )?;
        tx.execute(
            "INSERT INTO main.timeline_items(item_id, conversation_id, item_seq, role, kind, content, metadata_json, created_at_ms)
             SELECT 'item-'||request_id, conversation_id, created_at_ms+100,
                CASE WHEN created_at_ms%4=2 THEN 'assistant' ELSE 'user' END,
                'message', 'test', json_object('request_id',request_id), created_at_ms
             FROM work_requests WHERE conversation_id=?1",
            [&req.conversation_id],
        )?;
        Ok(())
    }).unwrap();
    let start = std::time::Instant::now();
    let snapshot = h
        .threads
        .get_conversation(&GetConversationRequest {
            workspace_id: req.workspace_id,
            conversation_id: req.conversation_id,
            limit: 1,
            ..Default::default()
        })
        .unwrap();
    eprintln!("2,000 cancelled requests, limit=1: {:?}", start.elapsed());
    assert_eq!(snapshot.items.len(), 1);
    assert_eq!(snapshot.work_requests.len(), 2000);
    for request in snapshot.work_requests {
        // Queued retry, never admitted, missing user item, admitted cancellation.
        let case = request.created_at_ms % 4;
        assert_eq!(request.cancelled_while_queued, matches!(case, 0 | 1));
        assert_eq!(request.retryable, matches!(case, 0 | 3));
    }
}
