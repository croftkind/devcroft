use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use devcroft_next_client::{HostClient, Paths, stop_async};
use devcroft_next_protocol::{
    CHANNEL, PROTOCOL_MAJOR, ProtocolVersion,
    v1::{
        AddWorkspaceRepoRequest, CleanupTaskRequest, ConversationKind, CreateConversationRequest,
        CreateTaskRequest, CreateWorkspaceRequest, DeleteProfileRequest, DeleteWorkspaceRequest,
        GetConversationRequest, GetDataDirectoryRequest, GetProfileRequest, GetTaskRequest,
        GetUsageSummaryRequest, GetWorkspaceRequest, HealthRequest, ListConversationsRequest,
        ListInboxRequest, ListProfilesRequest, ListTerminalsRequest, ListWorkspacesRequest,
        MarkInboxReadRequest, OpenTerminalRequest, ProviderInstanceInput, ProviderKind,
        RefreshRepoIndexRequest, RemoveWorkspaceRepoRequest, RepoBasePin, SetDataDirectoryRequest,
        SubscribeEventsRequest, SubscribeInboxRequest, TerminalAttachInit, TerminalInput,
        TerminalScope, UpdateTaskStateRequest, UpsertProfileRequest,
        terminal_input::Payload as InputPayload, terminal_output::Payload as OutputPayload,
    },
};
use tokio_stream::StreamExt;
use uuid::Uuid;

const HOST: &str = env!("CARGO_BIN_EXE_devcroft-next-host");

struct GrpcFixture {
    _temp: tempfile::TempDir,
    home: PathBuf,
    root: PathBuf,
    stable: PathBuf,
    config_dir: PathBuf,
    ring_size: Option<usize>,
}

impl GrpcFixture {
    fn new(ring_size: Option<usize>) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join("preview-next");
        let stable = temp.path().join("stable-devcroft");
        let config_dir = temp.path().join("next-config");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&stable).unwrap();
        Self {
            _temp: temp,
            home,
            root,
            stable,
            config_dir,
            ring_size,
        }
    }

    fn paths(&self) -> Paths {
        Paths::resolve(&self.root, &self.stable, None).unwrap()
    }

    fn spawn_host(&self) -> Child {
        let mut cmd = Command::new(HOST);
        cmd.arg("serve")
            .env("HOME", &self.home)
            .env("DEVCROFT_NEXT_DATA_DIR", &self.root)
            .env("DEVCROFT_NEXT_CONFIG_DIR", &self.config_dir)
            .env("DEVCROFT_DATA_DIR", &self.stable)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(ring_size) = self.ring_size {
            cmd.env("DEVCROFT_NEXT_EVENT_RING_SIZE", ring_size.to_string());
        }
        cmd.spawn().unwrap()
    }

    async fn start_and_connect(&self) -> (Child, HostClient) {
        let child = self.spawn_host();
        let paths = self.paths();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(Some(client)) = HostClient::connect_existing(&paths).await {
                if client.hello().await.is_ok() {
                    return (child, client);
                }
            }
            assert!(Instant::now() < deadline, "host did not become ready");
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    fn seed_git_repos(&self, names: &[&str]) -> (Vec<String>, Vec<String>) {
        let mut source_paths = Vec::new();
        let mut bases = Vec::new();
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
                        "Seed repository",
                    ],
                );
            }
            bases.push(git(&repo, &["rev-parse", "HEAD"]));
            source_paths.push(repo.to_string_lossy().into_owned());
        }
        (source_paths, bases)
    }
}

struct ChildGuard(Option<Child>);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn git(repository: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(repository)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

async fn create_default_profile(client: &HostClient, name: &str) -> String {
    let profile = client
        .profile_service()
        .upsert_profile(UpsertProfileRequest {
            command_id: format!("cmd-prof-{}", Uuid::new_v4()),
            profile_id: String::new(),
            name: name.to_owned(),
            gh_config_dir: "/tmp/devcroft-gh-test".to_owned(),
            git_author_name: "Dev Test".to_owned(),
            git_author_email: "dev@example.com".to_owned(),
            ssh_command: String::new(),
            instructions_md: "Be concise.".to_owned(),
            skills_dir: "/tmp/devcroft-skills".to_owned(),
            provider_instances: vec![ProviderInstanceInput {
                provider_instance_id: String::new(),
                provider: ProviderKind::Codex as i32,
                display_name: "Codex Work".to_owned(),
                home_dir: "/tmp/codex-work".to_owned(),
                app_data_dir: String::new(),
                shared_default_account: false,
                default_model: "gpt-5.4".to_owned(),
                default_effort: "high".to_owned(),
                config_json: "{\"sandbox\":\"workspaceWrite\"}".to_owned(),
            }],
        })
        .await
        .unwrap()
        .into_inner();
    profile.profile_id
}

#[tokio::test]
async fn host_service_health_and_custom_data_directory_settings() {
    let fixture = GrpcFixture::new(None);
    let (child, client) = fixture.start_and_connect().await;
    let _guard = ChildGuard(Some(child));

    let info = client.hello().await.unwrap();
    assert_eq!(
        info.version.as_ref().unwrap().protocol_major,
        PROTOCOL_MAJOR
    );
    assert_eq!(info.version.as_ref().unwrap().channel, CHANNEL);
    assert!(info.data_dir_overridden_by_env);
    assert_eq!(
        PathBuf::from(&info.data_dir),
        fixture.root.canonicalize().unwrap()
    );

    let health = client
        .host_service()
        .health(HealthRequest {})
        .await
        .unwrap()
        .into_inner();
    assert!(health.ok);
    assert_eq!(health.host_id, info.host_id);

    // Reject incompatible protocol version.
    let err = client
        .host_service()
        .hello(ProtocolVersion {
            protocol_major: PROTOCOL_MAJOR + 1,
            channel: CHANNEL.to_owned(),
        })
        .await
        .unwrap_err();
    assert_eq!(err.code(), tonic::Code::FailedPrecondition);

    // Query initial data-directory config.
    let dir_info = client
        .host_service()
        .get_data_directory(GetDataDirectoryRequest {})
        .await
        .unwrap()
        .into_inner();
    assert!(dir_info.overridden_by_env);
    assert!(dir_info.saved_dir.is_empty());

    // Reject stable-overlapping path without creating settings file.
    let overlap_err = client
        .host_service()
        .set_data_directory(SetDataDirectoryRequest {
            data_dir: fixture
                .stable
                .join("inside-stable")
                .to_string_lossy()
                .into_owned(),
        })
        .await
        .unwrap_err();
    assert_eq!(overlap_err.code(), tonic::Code::InvalidArgument);
    assert!(!fixture.config_dir.join("settings.json").exists());

    // Persist valid custom data directory outside the active data dir.
    let custom = fixture._temp.path().join("custom-devcroft-store");
    let updated = client
        .host_service()
        .set_data_directory(SetDataDirectoryRequest {
            data_dir: custom.to_string_lossy().into_owned(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(
        PathBuf::from(&updated.saved_dir).file_name(),
        custom.file_name()
    );
    assert!(fixture.config_dir.join("settings.json").is_file());

    // Resetting saved selection clears saved_dir cleanly.
    let cleared = client
        .host_service()
        .set_data_directory(SetDataDirectoryRequest {
            data_dir: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    assert!(cleared.saved_dir.is_empty());

    stop_async(&fixture.paths()).await.unwrap();
}

#[tokio::test]
async fn profile_crud_and_cross_workspace_delete_guard() {
    let fixture = GrpcFixture::new(None);
    let (source_paths, _) = fixture.seed_git_repos(&["api", "client", "shared"]);
    let (child, client) = fixture.start_and_connect().await;
    let _guard = ChildGuard(Some(child));

    let mut profiles = client.profile_service();

    // Reject absolute Antigravity app_data_dir per Milestone 1 findings.
    let bad_agy = profiles
        .upsert_profile(UpsertProfileRequest {
            command_id: "cmd-bad-agy".to_owned(),
            profile_id: String::new(),
            name: "Bad Agy".to_owned(),
            gh_config_dir: String::new(),
            git_author_name: String::new(),
            git_author_email: String::new(),
            ssh_command: String::new(),
            instructions_md: String::new(),
            skills_dir: String::new(),
            provider_instances: vec![ProviderInstanceInput {
                provider_instance_id: String::new(),
                provider: ProviderKind::Antigravity as i32,
                display_name: "Agy".to_owned(),
                home_dir: "/tmp/home".to_owned(),
                app_data_dir: "/absolute/not/allowed".to_owned(),
                shared_default_account: false,
                default_model: String::new(),
                default_effort: String::new(),
                config_json: String::new(),
            }],
        })
        .await
        .unwrap_err();
    assert_eq!(bad_agy.code(), tonic::Code::InvalidArgument);

    // Create Work profile with idempotent command_id.
    let create_req = UpsertProfileRequest {
        command_id: "cmd-create-work".to_owned(),
        profile_id: String::new(),
        name: "Work".to_owned(),
        gh_config_dir: "/tmp/gh-work".to_owned(),
        git_author_name: "Alice Work".to_owned(),
        git_author_email: "alice@work.example".to_owned(),
        ssh_command: "ssh -i ~/.ssh/work".to_owned(),
        instructions_md: "Follow company standards.".to_owned(),
        skills_dir: "/tmp/work-skills".to_owned(),
        provider_instances: vec![
            ProviderInstanceInput {
                provider_instance_id: String::new(),
                provider: ProviderKind::Codex as i32,
                display_name: "Codex Enterprise".to_owned(),
                home_dir: "/tmp/codex-ent".to_owned(),
                app_data_dir: String::new(),
                shared_default_account: false,
                default_model: "gpt-5.4".to_owned(),
                default_effort: "high".to_owned(),
                config_json: "{}".to_owned(),
            },
            ProviderInstanceInput {
                provider_instance_id: String::new(),
                provider: ProviderKind::Antigravity as i32,
                display_name: "Agy Work".to_owned(),
                home_dir: "/tmp/agy-home".to_owned(),
                app_data_dir: "work-profile".to_owned(),
                shared_default_account: true,
                default_model: String::new(),
                default_effort: String::new(),
                config_json: "{}".to_owned(),
            },
        ],
    };
    let created = profiles
        .upsert_profile(create_req.clone())
        .await
        .unwrap()
        .into_inner();
    assert_eq!(created.name, "Work");
    assert_eq!(created.gh_config_dir, "/tmp/gh-work");
    assert_eq!(created.provider_instances.len(), 2);

    // Replay same command_id returns same profile_id.
    let replayed = profiles
        .upsert_profile(create_req.clone())
        .await
        .unwrap()
        .into_inner();
    assert_eq!(replayed.profile_id, created.profile_id);

    // Reusing command_id with a different payload fails.
    let mut conflicting = create_req;
    conflicting.name = "Different".to_owned();
    assert_eq!(
        profiles
            .upsert_profile(conflicting)
            .await
            .unwrap_err()
            .code(),
        tonic::Code::InvalidArgument
    );

    // Update profile & verify ListProfiles / GetProfile / GetUsageSummary.
    let updated = profiles
        .upsert_profile(UpsertProfileRequest {
            command_id: "cmd-update-work".to_owned(),
            profile_id: created.profile_id.clone(),
            name: "Work Primary".to_owned(),
            gh_config_dir: "/tmp/gh-work-v2".to_owned(),
            git_author_name: "Alice Work".to_owned(),
            git_author_email: "alice@work.example".to_owned(),
            ssh_command: String::new(),
            instructions_md: "Updated rules.".to_owned(),
            skills_dir: String::new(),
            provider_instances: vec![ProviderInstanceInput {
                provider_instance_id: created.provider_instances[0].provider_instance_id.clone(),
                provider: ProviderKind::Codex as i32,
                display_name: "Codex Enterprise v2".to_owned(),
                home_dir: "/tmp/codex-ent".to_owned(),
                app_data_dir: String::new(),
                shared_default_account: false,
                default_model: "gpt-5.4".to_owned(),
                default_effort: "medium".to_owned(),
                config_json: "{}".to_owned(),
            }],
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(updated.name, "Work Primary");
    assert_eq!(updated.gh_config_dir, "/tmp/gh-work-v2");
    assert_eq!(updated.provider_instances.len(), 1);

    let fetched = profiles
        .get_profile(GetProfileRequest {
            profile_id: created.profile_id.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(fetched.name, "Work Primary");
    assert_eq!(
        profiles
            .list_profiles(ListProfilesRequest {})
            .await
            .unwrap()
            .into_inner()
            .profiles
            .len(),
        1
    );
    let usage = profiles
        .get_usage_summary(GetUsageSummaryRequest {
            profile_id: created.profile_id.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(usage.profile_id, created.profile_id);

    // Cross-workspace DeleteProfile guard: workspace referencing profile blocks deletion.
    let ws = client
        .workspace_service()
        .create_workspace(CreateWorkspaceRequest {
            command_id: "cmd-ws-guard".to_owned(),
            profile_id: created.profile_id.clone(),
            name: "Core Platform".to_owned(),
            clone_urls: source_paths,
            routing_rules_json: "{\"default_provider\":\"codex\"}".to_owned(),
        })
        .await
        .unwrap()
        .into_inner();
    let ws_id = ws.summary.unwrap().workspace_id;

    let blocked_by_ws = profiles
        .delete_profile(DeleteProfileRequest {
            command_id: "cmd-del-blocked-ws".to_owned(),
            profile_id: created.profile_id.clone(),
        })
        .await
        .unwrap_err();
    assert_eq!(blocked_by_ws.code(), tonic::Code::FailedPrecondition);

    // Delete workspace, then create a general conversation referencing the profile -> still blocked!
    client
        .workspace_service()
        .delete_workspace(DeleteWorkspaceRequest {
            command_id: "cmd-del-ws-guard".to_owned(),
            workspace_id: ws_id,
        })
        .await
        .unwrap();

    client
        .thread_service()
        .create_conversation(CreateConversationRequest {
            command_id: "cmd-gen-guard".to_owned(),
            workspace_id: String::new(),
            profile_id: created.profile_id.clone(),
            task_id: String::new(),
            parent_conversation_id: String::new(),
            pull_request_id: String::new(),
            kind: ConversationKind::General as i32,
            title: "Quick question".to_owned(),
            provider_instance_id: String::new(),
        })
        .await
        .unwrap();

    let blocked_by_general = profiles
        .delete_profile(DeleteProfileRequest {
            command_id: "cmd-del-blocked-gen".to_owned(),
            profile_id: created.profile_id.clone(),
        })
        .await
        .unwrap_err();
    assert_eq!(blocked_by_general.code(), tonic::Code::FailedPrecondition);

    // An unreferenced profile deletes cleanly.
    let personal_id = create_default_profile(&client, "Personal").await;
    let deleted = profiles
        .delete_profile(DeleteProfileRequest {
            command_id: "cmd-del-personal".to_owned(),
            profile_id: personal_id.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    assert!(deleted.deleted);
    assert_eq!(
        profiles
            .get_profile(GetProfileRequest {
                profile_id: personal_id,
            })
            .await
            .unwrap_err()
            .code(),
        tonic::Code::NotFound
    );

    stop_async(&fixture.paths()).await.unwrap();
}

#[tokio::test]
async fn workspace_lifecycle_repo_add_remove_task_checkouts_and_resumable_delete() {
    let fixture = GrpcFixture::new(None);
    let (source_paths, bases) = fixture.seed_git_repos(&["api", "client", "shared", "docs"]);
    let (child, client) = fixture.start_and_connect().await;
    let _guard = ChildGuard(Some(child));

    // Verify fresh host.db exists and legacy state.db is absent.
    assert!(fixture.root.join("host.db").is_file());
    assert!(!fixture.root.join("state.db").exists());

    let profile_id = create_default_profile(&client, "Work").await;
    let mut service = client.workspace_service();

    // Missing profile_id is rejected.
    let missing_prof = service
        .create_workspace(CreateWorkspaceRequest {
            command_id: "cmd-missing-prof".to_owned(),
            profile_id: "prof-does-not-exist".to_owned(),
            name: "Bad".to_owned(),
            clone_urls: source_paths[..3].to_vec(),
            routing_rules_json: String::new(),
        })
        .await
        .unwrap_err();
    assert_eq!(missing_prof.code(), tonic::Code::NotFound);

    // Failed clone leaves zero directories behind.
    let mut bad_urls = source_paths[..3].to_vec();
    bad_urls[2] = fixture
        ._temp
        .path()
        .join("missing-repo")
        .to_string_lossy()
        .into_owned();
    assert!(
        service
            .create_workspace(CreateWorkspaceRequest {
                command_id: "cmd-bad-clone".to_owned(),
                profile_id: profile_id.clone(),
                name: "Product".to_owned(),
                clone_urls: bad_urls,
                routing_rules_json: String::new(),
            })
            .await
            .is_err()
    );
    assert!(
        service
            .list_workspaces(ListWorkspacesRequest {
                profile_id: String::new(),
            })
            .await
            .unwrap()
            .into_inner()
            .workspaces
            .is_empty()
    );

    // Create workspace with 3 repos and routing rules; verify idempotency.
    let create_req = CreateWorkspaceRequest {
        command_id: "cmd-create-product".to_owned(),
        profile_id: profile_id.clone(),
        name: "Product".to_owned(),
        clone_urls: source_paths[..3].to_vec(),
        routing_rules_json: "{\"frontend\":\"claude\"}".to_owned(),
    };
    let workspace = service
        .create_workspace(create_req.clone())
        .await
        .unwrap()
        .into_inner();
    let workspace_id = workspace.summary.as_ref().unwrap().workspace_id.clone();
    assert_eq!(workspace.repos.len(), 3);
    assert_eq!(workspace.routing_rules_json, "{\"frontend\":\"claude\"}");

    let duplicate = service
        .create_workspace(create_req)
        .await
        .unwrap()
        .into_inner();
    assert_eq!(duplicate.summary.unwrap().workspace_id, workspace_id);

    let ws_dir = fixture.root.join("workspaces").join(&workspace_id);
    assert!(ws_dir.join("workspace.db").is_file());
    assert!(ws_dir.join("artifacts").is_dir());
    assert!(ws_dir.join("skills").is_dir());

    // Add 4th repository (`docs`) via AddWorkspaceRepo.
    let with_docs = service
        .add_workspace_repo(AddWorkspaceRepoRequest {
            command_id: "cmd-add-docs".to_owned(),
            workspace_id: workspace_id.clone(),
            clone_url: source_paths[3].clone(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(with_docs.repos.len(), 4);
    let docs_repo_id = with_docs
        .repos
        .iter()
        .find(|r| r.repo_name == "docs")
        .unwrap()
        .workspace_repo_id
        .clone();
    assert!(ws_dir.join("repos/docs").is_dir());

    // Open a workspace-root terminal targeting `docs` -> RemoveWorkspaceRepo must be rejected!
    let term = client
        .terminal_service()
        .open_terminal(OpenTerminalRequest {
            scope: TerminalScope::WorkspaceRoot as i32,
            workspace_id: workspace_id.clone(),
            task_id: String::new(),
            repo_name: "docs".to_owned(),
            cwd: String::new(),
            cols: 80,
            rows: 24,
            command: vec!["/bin/sh".to_owned(), "-c".to_owned(), "sleep 30".to_owned()],
            label: "docs-shell".to_owned(),
        })
        .await
        .unwrap()
        .into_inner();
    let blocked_remove = service
        .remove_workspace_repo(RemoveWorkspaceRepoRequest {
            command_id: "cmd-rm-docs-blocked".to_owned(),
            workspace_id: workspace_id.clone(),
            workspace_repo_id: docs_repo_id.clone(),
        })
        .await
        .unwrap_err();
    assert_eq!(blocked_remove.code(), tonic::Code::FailedPrecondition);

    // Close terminal -> RemoveWorkspaceRepo soft-removes `docs` and deletes `<ws>/repos/docs`.
    client
        .terminal_service()
        .close_terminal(devcroft_next_protocol::v1::CloseTerminalRequest {
            terminal_id: term.terminal_id,
        })
        .await
        .unwrap();
    let after_remove = service
        .remove_workspace_repo(RemoveWorkspaceRepoRequest {
            command_id: "cmd-rm-docs".to_owned(),
            workspace_id: workspace_id.clone(),
            workspace_repo_id: docs_repo_id.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(after_remove.repos.len(), 3);
    assert!(!ws_dir.join("repos/docs").exists());

    // Verify soft-removal preserved the row with removed_at_ms IS NOT NULL.
    let ws_conn = rusqlite::Connection::open(ws_dir.join("workspace.db")).unwrap();
    let removed_at: Option<i64> = ws_conn
        .query_row(
            "SELECT removed_at_ms FROM workspace_repos WHERE workspace_repo_id = ?1",
            rusqlite::params![docs_repo_id],
            |row| row.get(0),
        )
        .unwrap();
    assert!(removed_at.is_some());
    drop(ws_conn);

    // Create a task while temporarily hiding `client` to verify partial checkout failure + RetryTaskCheckouts.
    let discovery_root = ws_dir.join("repos");
    let original_client = discovery_root.join("client");
    let moved_client = discovery_root.join("client-unavailable");
    fs::rename(&original_client, &moved_client).unwrap();

    let task = service
        .create_task(CreateTaskRequest {
            command_id: "cmd-create-task".to_owned(),
            workspace_id: workspace_id.clone(),
            title: "Ship v2 auth".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            initial_prompt: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let task_summary = task.summary.as_ref().unwrap();
    let task_id = task_summary.task_id.clone();
    assert!(!task.main_conversation_id.is_empty());
    assert_eq!(task_summary.checkout_total_count, 3);
    assert_eq!(task_summary.checkout_ready_count, 2);
    assert_eq!(task_summary.checkout_failed_count, 1);

    let api_repo = task.repos.iter().find(|r| r.repo_name == "api").unwrap();
    assert_eq!(api_repo.checkout_phase, "ready");
    assert_eq!(api_repo.base_oid, bases[0]);
    assert_eq!(
        api_repo.canonical_rel_path,
        format!("tasks/{task_id}/repos/api")
    );
    fs::write(
        ws_dir
            .join("tasks")
            .join(&task_id)
            .join("repos/api/local.txt"),
        "keep",
    )
    .unwrap();

    // UpdateTaskState transitions cleanly.
    let in_progress = service
        .update_task_state(UpdateTaskStateRequest {
            command_id: "cmd-state-ip".to_owned(),
            workspace_id: workspace_id.clone(),
            task_id: task_id.clone(),
            user_state: "in_progress".to_owned(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(in_progress.summary.unwrap().user_state, "in_progress");

    // Restore `client`, stop host, plant interrupted creation + interrupted deletion + unmanaged dirs, and restart.
    fs::rename(&moved_client, &original_client).unwrap();
    stop_async(&fixture.paths()).await.unwrap();

    let interrupted_create = fixture.root.join("workspaces/ws-interrupted-create");
    fs::create_dir_all(interrupted_create.join("repos/api")).unwrap();
    fs::write(
        interrupted_create.join(".devcroft-workspace-creation"),
        "{\"workspace_id\":\"ws-interrupted-create\",\"command_id\":\"cmd-never-committed\"}",
    )
    .unwrap();

    let interrupted_delete = fixture.root.join("workspaces/ws-interrupted-delete");
    fs::create_dir_all(interrupted_delete.join("repos/api")).unwrap();
    {
        let host_conn = rusqlite::Connection::open(fixture.root.join("host.db")).unwrap();
        let payload_hash = devcroft_next_host::error::hash_payload(
            &serde_json::json!({ "workspace_id": "ws-interrupted-delete" }),
        );
        host_conn
            .execute(
                "INSERT INTO workspace_deletions (workspace_id, command_id, payload_hash, created_at_ms)
                 VALUES ('ws-interrupted-delete', 'cmd-delete-interrupted', ?1, 1)",
                rusqlite::params![payload_hash],
            )
            .unwrap();
    }

    // Stale creation marker on a published workspace (whose receipt IS in host.db) must NOT delete it.
    fs::write(
        ws_dir.join(".devcroft-workspace-creation"),
        serde_json::json!({
            "workspace_id": workspace_id,
            "command_id": "cmd-create-product",
        })
        .to_string(),
    )
    .unwrap();

    let unmanaged = fixture.root.join("workspaces/ws-unmanaged");
    fs::create_dir_all(&unmanaged).unwrap();

    let (child, client) = fixture.start_and_connect().await;
    let _restarted = ChildGuard(Some(child));

    assert!(!interrupted_create.exists());
    assert!(!interrupted_delete.exists());
    assert!(unmanaged.is_dir());
    assert!(ws_dir.is_dir());
    assert!(!ws_dir.join(".devcroft-workspace-creation").exists());

    // Retrying the recovered deletion command_id returns deleted=true rather than NotFound.
    let retry_deleted = client
        .workspace_service()
        .delete_workspace(DeleteWorkspaceRequest {
            command_id: "cmd-delete-interrupted".to_owned(),
            workspace_id: "ws-interrupted-delete".to_owned(),
        })
        .await
        .unwrap()
        .into_inner();
    assert!(retry_deleted.deleted);

    // RetryTaskCheckouts recovers `client` while preserving `api`'s local work.
    let mut service = client.workspace_service();
    let ready = service
        .retry_task_checkouts(GetTaskRequest {
            workspace_id: workspace_id.clone(),
            task_id: task_id.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(ready.summary.as_ref().unwrap().checkout_ready_count, 3);
    assert_eq!(ready.summary.as_ref().unwrap().checkout_failed_count, 0);
    assert_eq!(
        fs::read_to_string(
            ws_dir
                .join("tasks")
                .join(&task_id)
                .join("repos/api/local.txt")
        )
        .unwrap(),
        "keep"
    );

    // DeleteWorkspace removes directory and disappears from directory-scan ListWorkspaces.
    let del = service
        .delete_workspace(DeleteWorkspaceRequest {
            command_id: "cmd-delete-product".to_owned(),
            workspace_id: workspace_id.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    assert!(del.deleted);
    assert!(!ws_dir.exists());
    assert!(
        service
            .list_workspaces(ListWorkspacesRequest {
                profile_id: String::new(),
            })
            .await
            .unwrap()
            .into_inner()
            .workspaces
            .is_empty()
    );
    assert_eq!(
        service
            .get_workspace(GetWorkspaceRequest { workspace_id })
            .await
            .unwrap_err()
            .code(),
        tonic::Code::NotFound
    );

    stop_async(&fixture.paths()).await.unwrap();
}

#[tokio::test]
async fn startup_inbox_reconciliation_and_subscriptions() {
    let fixture = GrpcFixture::new(None);
    let (source_paths, _) = fixture.seed_git_repos(&["api", "client", "shared"]);
    let (child, client) = fixture.start_and_connect().await;
    let _guard = ChildGuard(Some(child));

    let profile_id = create_default_profile(&client, "Work").await;
    let ws = client
        .workspace_service()
        .create_workspace(CreateWorkspaceRequest {
            command_id: "cmd-ws-inbox".to_owned(),
            profile_id,
            name: "Inbox WS".to_owned(),
            clone_urls: source_paths,
            routing_rules_json: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = client
        .workspace_service()
        .create_task(CreateTaskRequest {
            command_id: "cmd-task-inbox".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Investigate crash".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            initial_prompt: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let task_id = task.summary.unwrap().task_id;
    let main_conv_id = task.main_conversation_id;

    // Create a child conversation too.
    let child_conv = client
        .thread_service()
        .create_conversation(CreateConversationRequest {
            command_id: "cmd-child-conv".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            task_id: task_id.clone(),
            parent_conversation_id: main_conv_id.clone(),
            pull_request_id: String::new(),
            kind: ConversationKind::TaskChild as i32,
            title: "Child api".to_owned(),
            provider_instance_id: "pi-codex".to_owned(),
        })
        .await
        .unwrap()
        .into_inner();
    let child_conv_id = child_conv.summary.unwrap().conversation_id;

    stop_async(&fixture.paths()).await.unwrap();

    // Seed pending runtime_request, blocked delegation, and uncertain attempt directly into workspace.db
    // (simulating a crash after workspace.db committed but before host.db.inbox_items was updated).
    let ws_db_path = fixture
        .root
        .join("workspaces")
        .join(&ws_id)
        .join("workspace.db");
    let conn = rusqlite::Connection::open(&ws_db_path).unwrap();
    conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
    conn.execute(
        "INSERT INTO work_requests (
             request_id, command_id, conversation_id, source_kind, provider_instance_id,
             model, prompt, status, created_at_ms, updated_at_ms
         ) VALUES ('req-uncertain', 'cmd-req-u', ?1, 'user', 'pi-codex', 'gpt-5.4', 'run', 'uncertain', 100, 100)",
        rusqlite::params![main_conv_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO attempts (
             attempt_id, request_id, attempt_no, status, cwd, locked_repos_json,
             error_message, created_at_ms
         ) VALUES ('att-uncertain', 'req-uncertain', 1, 'uncertain', '/tmp', '[\"api\"]', 'process could not be verified dead', 100)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO runtime_requests (
             runtime_request_id, attempt_id, conversation_id, native_request_id,
             kind, status, title, detail, created_at_ms
         ) VALUES ('rr-pending-1', 'att-uncertain', ?1, 'nat-1', 'permission', 'pending', 'Allow git commit?', 'Run git commit in api', 101)",
        rusqlite::params![main_conv_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO work_requests (
             request_id, command_id, conversation_id, source_kind, provider_instance_id,
             model, prompt, status, created_at_ms, updated_at_ms
         ) VALUES ('req-child-blocked', 'cmd-req-cb', ?1, 'parent_delegation', 'pi-codex', 'gpt-5.4', 'work', 'completed', 102, 102)",
        rusqlite::params![child_conv_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO delegations (
             delegation_id, command_id, task_id, parent_conversation_id,
             child_conversation_id, child_request_id, batch_id, wake_parent,
             status, result_summary, created_at_ms
         ) VALUES ('del-blocked-1', 'cmd-del-b1', ?1, ?2, ?3, 'req-child-blocked', 'batch-1', 1, 'blocked', 'Missing API schema decision', 103)",
        rusqlite::params![task_id, main_conv_id, child_conv_id],
    )
    .unwrap();
    drop(conn);

    // Restart host -> startup reconciliation must populate all 3 items in host.db.inbox_items.
    let (child, client) = fixture.start_and_connect().await;
    let _restarted1 = ChildGuard(Some(child));

    let mut inbox = client.inbox_service();
    let listed = inbox
        .list_inbox(ListInboxRequest {
            unread_only: false,
            include_resolved: false,
            workspace_id: String::new(),
            limit: 50,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(listed.items.len(), 3);

    let rr_item = listed
        .items
        .iter()
        .find(|i| i.source_kind == "runtime_request" && i.source_id == "rr-pending-1")
        .expect("pending runtime_request reconciled");
    assert_eq!(rr_item.workspace_id, ws_id);
    assert_eq!(rr_item.task_id, task_id);
    assert_eq!(rr_item.severity, "attention");
    assert_eq!(rr_item.title, "Allow git commit?");

    let blocker_item = listed
        .items
        .iter()
        .find(|i| i.source_kind == "delegation_blocker" && i.source_id == "del-blocked-1")
        .expect("blocked delegation reconciled");
    assert_eq!(blocker_item.body, "Missing API schema decision");

    let uncertain_item = listed
        .items
        .iter()
        .find(|i| i.source_kind == "uncertain_attempt" && i.source_id == "att-uncertain")
        .expect("uncertain attempt reconciled");
    assert_eq!(uncertain_item.severity, "error");

    // Subscribe to inbox events and mark an item read.
    let mut stream = inbox
        .subscribe_inbox(SubscribeInboxRequest {
            after_seq: listed.high_water_seq,
        })
        .await
        .unwrap()
        .into_inner();
    let marked = inbox
        .mark_inbox_read(MarkInboxReadRequest {
            command_id: "cmd-mark-read-1".to_owned(),
            inbox_item_id: blocker_item.inbox_item_id.clone(),
            read: true,
        })
        .await
        .unwrap()
        .into_inner();
    assert!(marked.read_at_ms > 0);
    let evt = tokio::time::timeout(Duration::from_secs(2), stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(evt.kind, "inbox_item_updated");

    // DeleteWorkspace must be blocked while uncertain attempt exists.
    let blocked_ws_del = client
        .workspace_service()
        .delete_workspace(DeleteWorkspaceRequest {
            command_id: "cmd-del-ws-uncertain".to_owned(),
            workspace_id: ws_id.clone(),
        })
        .await
        .unwrap_err();
    assert_eq!(blocked_ws_del.code(), tonic::Code::FailedPrecondition);

    // Restart again: verify idempotency (no duplicates, read_at_ms preserved) and stale resolution.
    stop_async(&fixture.paths()).await.unwrap();
    let conn = rusqlite::Connection::open(&ws_db_path).unwrap();
    conn.execute(
        "UPDATE runtime_requests SET status = 'answered', resolved_at_ms = 200 WHERE runtime_request_id = 'rr-pending-1'",
        [],
    )
    .unwrap();
    drop(conn);

    let (child, client) = fixture.start_and_connect().await;
    let _restarted2 = ChildGuard(Some(child));

    let open_after = client
        .inbox_service()
        .list_inbox(ListInboxRequest {
            unread_only: false,
            include_resolved: false,
            workspace_id: ws_id.clone(),
            limit: 50,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(open_after.items.len(), 2);
    let blocker_reloaded = open_after
        .items
        .iter()
        .find(|i| i.source_id == "del-blocked-1")
        .unwrap();
    assert_eq!(blocker_reloaded.inbox_item_id, blocker_item.inbox_item_id);
    assert_eq!(blocker_reloaded.read_at_ms, marked.read_at_ms);

    let all_after = client
        .inbox_service()
        .list_inbox(ListInboxRequest {
            unread_only: false,
            include_resolved: true,
            workspace_id: ws_id,
            limit: 50,
        })
        .await
        .unwrap()
        .into_inner();
    let resolved_rr = all_after
        .items
        .iter()
        .find(|i| i.source_id == "rr-pending-1")
        .unwrap();
    assert!(resolved_rr.resolved_at_ms > 0);

    stop_async(&fixture.paths()).await.unwrap();
}

#[tokio::test]
async fn conversations_workspace_and_general_and_terminal_scopes() {
    let fixture = GrpcFixture::new(Some(3));
    let (source_paths, _) = fixture.seed_git_repos(&["api", "client", "shared"]);
    let (child, client) = fixture.start_and_connect().await;
    let _guard = ChildGuard(Some(child));

    let profile_id = create_default_profile(&client, "Personal").await;
    let ws = client
        .workspace_service()
        .create_workspace(CreateWorkspaceRequest {
            command_id: "cmd-ws-conv".to_owned(),
            profile_id: profile_id.clone(),
            name: "Personal WS".to_owned(),
            clone_urls: source_paths,
            routing_rules_json: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let ws_id = ws.summary.unwrap().workspace_id;

    let mut threads = client.thread_service();
    let chat = threads
        .create_conversation(CreateConversationRequest {
            command_id: "cmd-ws-chat-1".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            task_id: String::new(),
            parent_conversation_id: String::new(),
            pull_request_id: String::new(),
            kind: ConversationKind::WorkspaceChat as i32,
            title: "Explore architecture".to_owned(),
            provider_instance_id: "pi-1".to_owned(),
        })
        .await
        .unwrap()
        .into_inner();
    let chat_id = chat.summary.as_ref().unwrap().conversation_id.clone();
    assert_eq!(
        chat.summary.as_ref().unwrap().kind,
        ConversationKind::WorkspaceChat as i32
    );

    // Create additional chats to overflow ring_size=3 and test resnapshot_required on pruned cursor.
    for idx in 2..=6 {
        threads
            .create_conversation(CreateConversationRequest {
                command_id: format!("cmd-ws-chat-{idx}"),
                workspace_id: ws_id.clone(),
                profile_id: String::new(),
                task_id: String::new(),
                parent_conversation_id: String::new(),
                pull_request_id: String::new(),
                kind: ConversationKind::WorkspaceChat as i32,
                title: format!("Explore {idx}"),
                provider_instance_id: String::new(),
            })
            .await
            .unwrap();
    }

    let mut resnap_stream = threads
        .subscribe_events(SubscribeEventsRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            scope: "*".to_owned(),
            after_seq: 1,
        })
        .await
        .unwrap()
        .into_inner();
    let first = resnap_stream.next().await.unwrap().unwrap();
    assert!(first.resnapshot_required);

    let ws_convs = threads
        .list_conversations(ListConversationsRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            task_id: String::new(),
            kind: ConversationKind::WorkspaceChat as i32,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(ws_convs.conversations.len(), 6);

    let reopened = threads
        .get_conversation(GetConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: chat_id,
            limit: 50,
            before_item_seq: 0,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(reopened.summary.unwrap().title, "Explore architecture");

    // General conversation stored in host.db.
    let general = threads
        .create_conversation(CreateConversationRequest {
            command_id: "cmd-gen-1".to_owned(),
            workspace_id: String::new(),
            profile_id: profile_id.clone(),
            task_id: String::new(),
            parent_conversation_id: String::new(),
            pull_request_id: String::new(),
            kind: ConversationKind::General as i32,
            title: "Standalone brainstorm".to_owned(),
            provider_instance_id: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let gen_id = general.summary.as_ref().unwrap().conversation_id.clone();
    assert_eq!(
        threads
            .list_conversations(ListConversationsRequest {
                workspace_id: String::new(),
                profile_id: profile_id.clone(),
                task_id: String::new(),
                kind: ConversationKind::General as i32,
            })
            .await
            .unwrap()
            .into_inner()
            .conversations
            .len(),
        1
    );
    let gen_reopened = threads
        .get_conversation(GetConversationRequest {
            workspace_id: String::new(),
            profile_id,
            conversation_id: gen_id,
            limit: 50,
            before_item_seq: 0,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(gen_reopened.summary.unwrap().title, "Standalone brainstorm");

    // TerminalService: workspace_root scope + AttachTerminal roundtrip.
    let mut terms = client.terminal_service();
    let info = terms
        .open_terminal(OpenTerminalRequest {
            scope: TerminalScope::WorkspaceRoot as i32,
            workspace_id: ws_id.clone(),
            task_id: String::new(),
            repo_name: "api".to_owned(),
            cwd: String::new(),
            cols: 80,
            rows: 24,
            command: vec![
                "/bin/sh".to_owned(),
                "-c".to_owned(),
                "echo DEVCROFT_V2_OK; exit 0".to_owned(),
            ],
            label: "api-ws-term".to_owned(),
        })
        .await
        .unwrap()
        .into_inner();
    assert!(info.cwd.ends_with("/repos/api"));
    assert_eq!(
        terms
            .list_terminals(ListTerminalsRequest {
                workspace_id: ws_id,
                task_id: String::new(),
            })
            .await
            .unwrap()
            .into_inner()
            .terminals
            .len(),
        1
    );

    let attach_req = tokio_stream::once(TerminalInput {
        payload: Some(InputPayload::Attach(TerminalAttachInit {
            terminal_id: info.terminal_id.clone(),
            cols: 80,
            rows: 24,
        })),
    });
    let mut out_stream = terms
        .attach_terminal(attach_req)
        .await
        .unwrap()
        .into_inner();
    let mut collected = Vec::new();
    let mut saw_snapshot = false;
    let mut saw_exit = false;
    while let Ok(Some(Ok(frame))) =
        tokio::time::timeout(Duration::from_secs(3), out_stream.next()).await
    {
        match frame.payload {
            Some(OutputPayload::Snapshot(snap)) => {
                saw_snapshot = true;
                collected.extend_from_slice(&snap.vt_bytes);
            }
            Some(OutputPayload::Data(bytes)) => collected.extend_from_slice(&bytes),
            Some(OutputPayload::Exit(exit)) => {
                assert!(exit.has_exit_code);
                assert_eq!(exit.exit_code, 0);
                saw_exit = true;
                break;
            }
            None => {}
        }
    }
    assert!(saw_snapshot);
    assert!(saw_exit);
    assert!(String::from_utf8_lossy(&collected).contains("DEVCROFT_V2_OK"));

    stop_async(&fixture.paths()).await.unwrap();
}

#[tokio::test]
async fn grpc_repo_index_strict_base_ref_and_task_archive_delete_flow() {
    let fixture = GrpcFixture::new(None);
    let (source_paths, bases) = fixture.seed_git_repos(&["api", "client", "shared"]);
    let (child, client) = fixture.start_and_connect().await;
    let _guard = ChildGuard(Some(child));

    let profile_id = create_default_profile(&client, "Work").await;
    let mut service = client.workspace_service();

    let ws = service
        .create_workspace(CreateWorkspaceRequest {
            command_id: "cmd-ws-22".to_owned(),
            profile_id,
            name: "M2.2 WS".to_owned(),
            clone_urls: source_paths,
            routing_rules_json: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let ws_id = ws.summary.unwrap().workspace_id;
    let api_id = ws
        .repos
        .iter()
        .find(|r| r.repo_name == "api")
        .unwrap()
        .workspace_repo_id
        .clone();

    // RefreshRepoIndex over gRPC populates repo_index_md and indexed_commit_sha.
    let indexed = service
        .refresh_repo_index(RefreshRepoIndexRequest {
            command_id: "cmd-refresh-22".to_owned(),
            workspace_id: ws_id.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    assert!(indexed.repo_index_updated_at_ms > 0);
    assert!(indexed.repo_index_md.contains("## api"));
    assert_eq!(
        indexed
            .repos
            .iter()
            .find(|r| r.repo_name == "api")
            .unwrap()
            .indexed_commit_sha,
        bases[0]
    );

    // Unresolvable explicit base_ref fails with gRPC InvalidArgument.
    let bad_pin = service
        .create_task(CreateTaskRequest {
            command_id: "cmd-bad-pin-grpc".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Invalid ref task".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: vec![RepoBasePin {
                workspace_repo_id: api_id.clone(),
                base_ref: "no-such-branch".to_owned(),
            }],
            artifact_ids: Vec::new(),
            initial_prompt: String::new(),
        })
        .await
        .unwrap_err();
    assert_eq!(bad_pin.code(), tonic::Code::InvalidArgument);

    // Valid explicit OID pin succeeds.
    let task = service
        .create_task(CreateTaskRequest {
            command_id: "cmd-good-pin-grpc".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Pinned task".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: vec![RepoBasePin {
                workspace_repo_id: api_id,
                base_ref: bases[0].clone(),
            }],
            artifact_ids: Vec::new(),
            initial_prompt: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let task_id = task.summary.unwrap().task_id;
    assert_eq!(
        task.repos
            .iter()
            .find(|r| r.repo_name == "api")
            .unwrap()
            .base_oid,
        bases[0]
    );

    // ArchiveTask two-phase flow over gRPC.
    let task_dir = fixture
        .root
        .join("workspaces")
        .join(&ws_id)
        .join("tasks")
        .join(&task_id);
    fs::write(task_dir.join("repos/api/dirty.txt"), "uncommitted").unwrap();

    let confirm_arch = service
        .archive_task(CleanupTaskRequest {
            command_id: "cmd-grpc-arch-1".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            confirm: false,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(confirm_arch.cleanup_phase, "confirming");
    assert_eq!(confirm_arch.warnings.len(), 1);
    assert!(confirm_arch.warnings[0].has_uncommitted_changes);

    // Opening a task-scoped terminal over gRPC while confirming MUST be rejected with FailedPrecondition
    // (both with TaskScoped metadata and with explicit task cwd + default Unspecified scope).
    let mut term_svc = client.terminal_service();
    let blocked_term = term_svc
        .open_terminal(OpenTerminalRequest {
            scope: TerminalScope::TaskScoped as i32,
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            repo_name: "api".to_owned(),
            cwd: String::new(),
            cols: 80,
            rows: 24,
            command: vec!["/bin/sh".to_owned(), "-c".to_owned(), "sleep 30".to_owned()],
            label: "blocked-grpc".to_owned(),
        })
        .await
        .unwrap_err();
    assert_eq!(blocked_term.code(), tonic::Code::FailedPrecondition);

    let blocked_explicit_cwd = term_svc
        .open_terminal(OpenTerminalRequest {
            scope: TerminalScope::Unspecified as i32,
            workspace_id: String::new(),
            task_id: String::new(),
            repo_name: String::new(),
            cwd: task_dir.join("repos/api").to_string_lossy().into_owned(),
            cols: 80,
            rows: 24,
            command: vec!["/bin/sh".to_owned(), "-c".to_owned(), "sleep 30".to_owned()],
            label: "blocked-explicit-cwd-grpc".to_owned(),
        })
        .await
        .unwrap_err();
    assert_eq!(blocked_explicit_cwd.code(), tonic::Code::FailedPrecondition);

    let archived = service
        .archive_task(CleanupTaskRequest {
            command_id: "cmd-grpc-arch-2".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            confirm: true,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(archived.cleanup_phase, "archived");
    assert!(!archived.deleted);
    assert!(!task_dir.exists());

    // DeleteTask on the already-archived task removes the task record cleanly.
    let deleted = service
        .delete_task(CleanupTaskRequest {
            command_id: "cmd-grpc-del-archived".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            confirm: true,
        })
        .await
        .unwrap()
        .into_inner();
    assert!(deleted.deleted);
    assert_eq!(
        service
            .get_task(GetTaskRequest {
                workspace_id: ws_id,
                task_id,
            })
            .await
            .unwrap_err()
            .code(),
        tonic::Code::NotFound
    );

    stop_async(&fixture.paths()).await.unwrap();
}
