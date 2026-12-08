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
        AddWorkspaceRepoRequest, AnswerRequestRequest, ArchiveArtifactRequest, ArtifactAsset,
        ArtifactRevisionAuthor, ArtifactRevisionSummary, ArtifactUploadHeader, ArtifactUploadPart,
        AttemptStatus, CleanupTaskRequest, CloseTerminalRequest, ConversationKind,
        CreateConversationRequest, CreateTaskRequest, CreateWorkspaceRequest, DeleteProfileRequest,
        DeleteWorkspaceRequest, EnqueueWorkRequest, FileScope, GetArtifactAssetRequest,
        GetArtifactRequest, GetConversationRequest, GetDataDirectoryRequest, GetProfileRequest,
        GetTaskDiffRequest, GetTaskRequest, GetUsageSummaryRequest, GetWorkspaceChatDriftRequest,
        GetWorkspaceRequest, HealthRequest, LinkTaskArtifactRequest, ListArtifactRevisionsRequest,
        ListArtifactsRequest, ListConversationsRequest, ListFilesRequest, ListInboxRequest,
        ListProfilesRequest, ListProviderModelsRequest, ListTerminalsRequest,
        ListWorkspacesRequest, MarkInboxReadRequest, OpenTerminalRequest, ProviderInstanceInput,
        ProviderKind, ReadFileRequest, RefreshRepoIndexRequest, RemoveWorkspaceRepoRequest,
        RepoBasePin, ResolveUncertainAttemptRequest, RetryAttemptRequest, SaveFileRequest,
        SetDataDirectoryRequest, StartTaskRequest, SubscribeEventsRequest, SubscribeInboxRequest,
        TaskDiffMode, TerminalAttachInit, TerminalInput, TerminalResize, TerminalScope,
        UpdateTaskDescriptionRequest, UpdateTaskStateRequest, UpsertArtifactRequest,
        UpsertProfileRequest, WorkRequestStatus, WorkspaceFileRef,
        artifact_upload_part::Part as UploadPart, terminal_input::Payload as InputPayload,
        terminal_output::Payload as OutputPayload,
    },
};
use tokio_stream::StreamExt;
use uuid::Uuid;

const HOST: &str = env!("CARGO_BIN_EXE_devcroft-next-host");

#[tokio::test]
async fn provider_sign_in_and_model_discovery_use_the_same_managed_home() {
    use devcroft_next_protocol::v1::OpenProviderLoginRequest;
    use std::os::unix::fs::PermissionsExt;

    let fixture = GrpcFixture::new(None);
    let global_dir = fixture.home.join(".codex");
    fs::create_dir_all(&global_dir).unwrap();
    fs::write(global_dir.join("fixture-login"), b"global").unwrap();
    let codex = fixture._temp.path().join("codex");
    fs::write(
        &codex,
        r#"#!/bin/sh
case " $* " in
    *' -c cli_auth_credentials_store="file" '*) ;;
    *) exit 6 ;;
esac
if [ "$3" = login ]; then
    [ "$HOME/.codex" = "$CODEX_HOME" ] || exit 1
    [ "$PWD" = "$HOME" ] || exit 2
    [ -z "$OPENAI_API_KEY" ] || exit 3
    read -r confirmation
    [ "$confirmation" = "confirm" ] || exit 5
    printf signed-in > "$CODEX_HOME/fixture-login"
    exit
fi
[ "$(cat "$CODEX_HOME/fixture-login" 2>/dev/null)" = signed-in ] || exit 4
printf model-discovery > "$CODEX_HOME/fixture-model"
exit 0
"#,
    )
    .unwrap();
    fs::set_permissions(&codex, fs::Permissions::from_mode(0o700)).unwrap();
    let (child, client) = fixture
        .start_and_connect_with_env(&[
            ("DEVCROFT_NEXT_CODEX_BIN", codex.to_str().unwrap()),
            ("CODEX_HOME", global_dir.to_str().unwrap()),
            ("OPENAI_API_KEY", "placeholder"),
        ])
        .await;
    let _child = ChildGuard(Some(child));

    let profile = client
        .profile_service()
        .upsert_profile(UpsertProfileRequest {
            command_id: "managed-login".into(),
            name: "Personal".into(),
            provider_instances: vec![ProviderInstanceInput {
                provider: ProviderKind::Codex as i32,
                display_name: "Codex".into(),
                ..Default::default()
            }],
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let instance_id = profile.provider_instances[0].provider_instance_id.clone();
    assert_eq!(profile.directory_name, "personal");
    let managed = fixture
        .root
        .join("profiles")
        .join(&profile.directory_name)
        .join(&instance_id)
        .join("codex/.codex");
    assert!(managed.is_dir());
    let mut terminals = client.terminal_service();
    let request = OpenProviderLoginRequest {
        profile_id: profile.profile_id.clone(),
        provider_instance_id: instance_id.clone(),
    };
    let mut incorrect = request.clone();
    incorrect.profile_id = "another-profile".into();
    assert_eq!(
        terminals
            .open_provider_login(incorrect)
            .await
            .unwrap_err()
            .code(),
        tonic::Code::NotFound
    );
    let terminal = terminals
        .open_provider_login(request)
        .await
        .unwrap()
        .into_inner();
    assert_eq!(
        PathBuf::from(terminal.cwd).canonicalize().unwrap(),
        managed.parent().unwrap().canonicalize().unwrap()
    );
    let (input, receiver) = tokio::sync::mpsc::channel(2);
    input
        .send(TerminalInput {
            payload: Some(InputPayload::Attach(TerminalAttachInit {
                terminal_id: terminal.terminal_id,
                cols: 80,
                rows: 24,
            })),
        })
        .await
        .unwrap();
    let mut output = terminals
        .attach_terminal(tokio_stream::wrappers::ReceiverStream::new(receiver))
        .await
        .unwrap()
        .into_inner();
    input
        .send(TerminalInput {
            payload: Some(InputPayload::Data(b"confirm\r".to_vec())),
        })
        .await
        .unwrap();
    let exit = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(message) = output.message().await.unwrap() {
            if let Some(OutputPayload::Exit(exit)) = message.payload {
                return exit;
            }
        }
        panic!("login terminal closed without an exit event");
    })
    .await
    .expect("login process did not finish after receiving confirmation");
    assert!(exit.has_exit_code);
    assert_eq!(exit.exit_code, 0);
    let renamed = client
        .profile_service()
        .upsert_profile(UpsertProfileRequest {
            command_id: "rename-managed-login".into(),
            profile_id: profile.profile_id,
            name: "Renamed Personal".into(),
            provider_instances: vec![ProviderInstanceInput {
                provider_instance_id: instance_id.clone(),
                provider: ProviderKind::Codex as i32,
                display_name: "Codex".into(),
                ..Default::default()
            }],
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(renamed.directory_name, "personal");
    client
        .profile_service()
        .list_provider_models(ListProviderModelsRequest {
            provider_instance_id: instance_id,
            force_refresh: true,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(
        fs::read(managed.join("fixture-model")).unwrap(),
        b"model-discovery"
    );
    assert_eq!(
        fs::read(global_dir.join("fixture-login")).unwrap(),
        b"global"
    );
    assert!(!global_dir.join("fixture-model").exists());
}

#[tokio::test]
async fn profile_names_must_be_unique_after_normalization() {
    let fixture = GrpcFixture::new(None);
    let (child, client) = fixture.start_and_connect().await;
    let _child = ChildGuard(Some(child));
    let mut profiles = client.profile_service();
    let profile = profiles
        .upsert_profile(UpsertProfileRequest {
            command_id: "readable-profile".into(),
            name: "Foo Bar".into(),
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(profile.directory_name, "foo-bar");
    for (index, name) in ["FOO BAR", "foo-bar"].into_iter().enumerate() {
        let err = profiles
            .upsert_profile(UpsertProfileRequest {
                command_id: format!("duplicate-profile-{index}"),
                name: name.into(),
                ..Default::default()
            })
            .await
            .unwrap_err();
        assert_eq!(err.code(), tonic::Code::InvalidArgument);
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
#[ignore = "requires DEVCROFT_TEST_AGY_HOME signed in to Antigravity"]
async fn antigravity_live_subset_turn() {
    use devcroft_next_protocol::v1::ConversationSnapshot;

    let account = std::env::var("DEVCROFT_TEST_AGY_HOME").expect("signed-in Antigravity HOME");
    let fixture = GrpcFixture::new(None);
    let (source_paths, _) = fixture.seed_git_repos(&["api", "web", "shared"]);
    let (child, client) = fixture.start_and_connect().await;
    let _child = ChildGuard(Some(child));
    let profile = client
        .profile_service()
        .upsert_profile(UpsertProfileRequest {
            command_id: "agy-profile".into(),
            name: "Antigravity fixture".into(),
            git_author_name: "Fixture".into(),
            git_author_email: "fixture@example.com".into(),
            provider_instances: vec![ProviderInstanceInput {
                provider: ProviderKind::Antigravity as i32,
                display_name: "Antigravity Personal".into(),
                ..Default::default()
            }],
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let provider = profile.provider_instances[0].provider_instance_id.clone();
    // Seed the disposable managed home with this test account's local state.
    let managed = fixture
        .root
        .join("profiles")
        .join(&profile.directory_name)
        .join(&provider)
        .join("antigravity");
    let source = PathBuf::from(account).join(".gemini/antigravity-cli");
    let dest = managed.join(".gemini/antigravity-cli");
    for filename in [
        "installation_id",
        "jetski_state.pbtxt",
        "antigravity-oauth-token",
    ] {
        fs::copy(source.join(filename), dest.join(filename)).unwrap();
    }
    let catalog = client
        .profile_service()
        .list_provider_models(ListProviderModelsRequest {
            provider_instance_id: provider.clone(),
            force_refresh: true,
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    assert!(catalog.live, "model discovery: {}", catalog.note);
    assert_eq!(
        catalog
            .models
            .iter()
            .filter(|model| model.is_default)
            .count(),
        1
    );
    let alternate = catalog
        .models
        .iter()
        .find(|model| !model.is_default && model.slug == "gemini-4-carbon")
        .or_else(|| catalog.models.iter().find(|model| !model.is_default))
        .expect("Antigravity should report an alternative to the default model");
    if let Some(orchestrator) = catalog
        .models
        .iter()
        .find(|model| model.slug == "gemini-pro-orchestrator-neon")
    {
        assert!(orchestrator.supported_efforts.is_empty());
        assert!(orchestrator.default_effort.is_empty());
    }
    let workspace = client
        .workspace_service()
        .create_workspace(CreateWorkspaceRequest {
            command_id: "agy-workspace".into(),
            profile_id: profile.profile_id,
            name: "Antigravity integration".into(),
            clone_urls: source_paths,
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner()
        .summary
        .unwrap()
        .workspace_id;
    let task = client
        .workspace_service()
        .create_task(CreateTaskRequest {
            command_id: "agy-task".into(),
            workspace_id: workspace.clone(),
            title: "Antigravity subset integration".into(),
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let task_id = task.summary.unwrap().task_id;
    let conversation = client
        .thread_service()
        .create_conversation(CreateConversationRequest {
            command_id: "agy-conversation".into(),
            workspace_id: workspace.clone(),
            task_id: task_id.clone(),
            parent_conversation_id: task.main_conversation_id,
            kind: ConversationKind::TaskChild as i32,
            provider_instance_id: provider.clone(),
            title: "Antigravity api child".into(),
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner()
        .summary
        .unwrap()
        .conversation_id;
    let mut threads = client.thread_service();
    let root = fixture
        .root
        .join("workspaces")
        .join(&workspace)
        .join("tasks")
        .join(task_id)
        .join("repos")
        .canonicalize()
        .unwrap();
    let shared_readme = root.join("shared/README.md");
    let mut saw_shell_approval = false;
    let mut snapshots = Vec::<ConversationSnapshot>::new();
    for (index, prompt) in [
        "This is a disposable Devcroft integration test using seeded repos only. Call the Devcroft query_repo_index tool. Then use one shell tool call with exactly this command: printf '%s\\n' devcroft-agy-fixture > AGY_INTEGRATION.txt. Read ../shared/README.md and report its contents, the repos returned by the Devcroft tool, and the memory token apricot-275. Finish without any other writes.",
        "Report the memory token from the preceding turn and the relative path of the file you wrote. Do not call any tools or write anything.",
    ].into_iter().enumerate() {
        let attempt = threads
            .enqueue_work(EnqueueWorkRequest {
                command_id: format!("agy-turn-{index}"),
                workspace_id: workspace.clone(),
                conversation_id: conversation.clone(),
                provider_instance_id: provider.clone(),
                model: if index == 1 { alternate.slug.clone() } else { String::new() },
                effort: if index == 1 { alternate.default_effort.clone() } else { "low".into() },
                prompt: prompt.into(),
                target_repos: vec!["api".into()],
                anchors_json: "[]".into(),
                options_json: "{}".into(),
                ..Default::default()
            })
            .await
            .unwrap()
            .into_inner()
            .attempt
            .expect("api attempt admitted");
        let deadline = Instant::now() + Duration::from_secs(160);
        loop {
            let snapshot = threads
                .get_conversation(GetConversationRequest {
                    workspace_id: workspace.clone(),
                    conversation_id: conversation.clone(),
                    limit: 80,
                    ..Default::default()
                })
                .await
                .unwrap()
                .into_inner();
            for request in &snapshot.pending_requests {
                let command = request.detail.trim();
                let fixture_write = command == "printf '%s\\n' devcroft-agy-fixture > AGY_INTEGRATION.txt";
                saw_shell_approval |= fixture_write;
                let permitted = fixture_write
                    || command == "cat ../shared/README.md"
                    || (request.title == "File ../shared/README.md" && Path::new(command) == shared_readme);
                assert!(permitted, "unexpected ACP request: {} ({command})", request.title);
                threads
                    .answer_request(AnswerRequestRequest {
                        command_id: format!("agy-answer-{}", request.runtime_request_id),
                        workspace_id: workspace.clone(),
                        runtime_request_id: request.runtime_request_id.clone(),
                        decision: "allow".into(),
                        answer_json: "{}".into(),
                        ..Default::default()
                    })
                    .await
                    .unwrap();
            }
            let status = snapshot.attempts.iter().find(|a| a.attempt_id == attempt.attempt_id)
                .map(|a| AttemptStatus::try_from(a.status).unwrap()).unwrap();
            match status {
                AttemptStatus::Completed => {
                    snapshots.push(snapshot);
                    break;
                }
                AttemptStatus::Failed | AttemptStatus::Cancelled | AttemptStatus::Interrupted | AttemptStatus::Uncertain =>
                    panic!("Antigravity turn {index} ended {status:?}: {:?}", snapshot.items.iter().rev().take(6).collect::<Vec<_>>()),
                _ => {}
            }
            assert!(Instant::now() < deadline, "Antigravity turn {index} timed out");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    let file = fs::read_to_string(root.join("api/AGY_INTEGRATION.txt")).unwrap_or_else(|err| {
        panic!(
            "expected api write: {err}; events: {:?}",
            snapshots[0].items
        )
    });
    assert_eq!(file, "devcroft-agy-fixture\n");
    assert!(
        saw_shell_approval,
        "Antigravity never requested approval for the shell write"
    );
    assert!(!root.join("web/AGY_INTEGRATION.txt").exists());
    let first_turn = format!("{:?}", snapshots[0].items);
    assert!(first_turn.contains("query_repo_index") && first_turn.contains("# shared"));
    let last_item = format!("{:?}", snapshots[1].items.last().unwrap());
    assert!(last_item.contains("apricot-275"), "{last_item}");
    let sessions: Vec<_> = snapshots[1]
        .attempts
        .iter()
        .map(|attempt| &attempt.native_conversation_id)
        .collect();
    assert_eq!(sessions.len(), 2);
    assert!(!sessions[0].is_empty());
    assert_eq!(
        sessions[0], sessions[1],
        "expected native ACP session reuse"
    );
}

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

    fn spawn_host_with_env(&self, extra_env: &[(&str, &str)]) -> Child {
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
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
        cmd.spawn().unwrap()
    }

    async fn start_and_connect(&self) -> (Child, HostClient) {
        self.start_and_connect_with_env(&[]).await
    }

    async fn start_and_connect_with_env(&self, extra_env: &[(&str, &str)]) -> (Child, HostClient) {
        let child = self.spawn_host_with_env(extra_env);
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
            use_managed_github_config: false,
            git_author_name: "Dev Test".to_owned(),
            git_author_email: "dev@example.com".to_owned(),
            ssh_command: String::new(),
            instructions_md: "Be concise.".to_owned(),
            skills_dir: "/tmp/devcroft-skills".to_owned(),
            provider_instances: vec![ProviderInstanceInput {
                provider_instance_id: String::new(),
                provider: ProviderKind::Codex as i32,
                display_name: "Codex Work".to_owned(),
                default_model: "gpt-5.4".to_owned(),
                default_effort: "high".to_owned(),
                config_json: "{\"sandbox\":\"workspaceWrite\"}".to_owned(),
                ..Default::default()
            }],
            ..Default::default()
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

    // Create Work profile with idempotent command_id.
    let create_req = UpsertProfileRequest {
        command_id: "cmd-create-work".to_owned(),
        profile_id: String::new(),
        name: "Work".to_owned(),
        gh_config_dir: "/tmp/gh-work".to_owned(),
        use_managed_github_config: false,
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
                default_model: "gpt-5.4".to_owned(),
                default_effort: "high".to_owned(),
                config_json: "{}".to_owned(),
                ..Default::default()
            },
            ProviderInstanceInput {
                provider_instance_id: String::new(),
                provider: ProviderKind::Antigravity as i32,
                display_name: "Agy Work".to_owned(),
                default_model: String::new(),
                default_effort: String::new(),
                config_json: "{}".to_owned(),
                ..Default::default()
            },
        ],
        ..Default::default()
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
            use_managed_github_config: false,
            git_author_name: "Alice Work".to_owned(),
            git_author_email: "alice@work.example".to_owned(),
            ssh_command: String::new(),
            instructions_md: "Updated rules.".to_owned(),
            skills_dir: String::new(),
            provider_instances: vec![ProviderInstanceInput {
                provider_instance_id: created.provider_instances[0].provider_instance_id.clone(),
                provider: ProviderKind::Codex as i32,
                display_name: "Codex Enterprise v2".to_owned(),
                default_model: "gpt-5.4".to_owned(),
                default_effort: "medium".to_owned(),
                config_json: "{}".to_owned(),
                ..Default::default()
            }],
            ..Default::default()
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
            description: String::new(),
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
            description: String::new(),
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

    // Seed runtime requests, a blocked delegation, and settled/uncertain attempts in workspace.db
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
    conn.execute(
        "INSERT INTO attempts (
             attempt_id, request_id, attempt_no, status, cwd, summary, created_at_ms, completed_at_ms
         ) VALUES ('att-completed', 'req-child-blocked', 1, 'completed', '/tmp', 'Finished review', 102, 104)",
        [],
    )
    .unwrap();
    drop(conn);

    // Startup reconciliation must fill the Inbox from each durable source.
    let (child, client) = fixture.start_and_connect().await;
    let _restarted1 = ChildGuard(Some(child));

    let mut inbox = client.inbox_service();
    let listed = inbox
        .list_inbox_feed(ListInboxRequest {
            unread_only: false,
            include_resolved: false,
            workspace_id: String::new(),
            limit: 50,
            before: None,
            global_notifications: false,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(listed.items.len(), 4);
    assert_eq!(listed.unread_count, 4);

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

    let completion = listed
        .items
        .iter()
        .find(|item| item.source_kind == "attempt_completion")
        .expect("missing crashed completion write must be reconciled");
    assert_eq!(completion.source_id, "att-completed");
    assert_eq!(completion.conversation_id, child_conv_id);
    assert_eq!(completion.created_at_ms, 104);
    let newest = inbox
        .list_inbox_feed(ListInboxRequest {
            include_resolved: true,
            limit: 2,
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(newest.unread_count, 4);
    assert_eq!(newest.high_water_seq, listed.high_water_seq);

    let completion_read = inbox
        .mark_inbox_read(MarkInboxReadRequest {
            command_id: "cmd-mark-completion-read".to_owned(),
            inbox_item_id: completion.inbox_item_id.clone(),
            read: true,
        })
        .await
        .unwrap()
        .into_inner();
    let older = inbox
        .list_inbox_feed(ListInboxRequest {
            include_resolved: true,
            limit: 2,
            before: newest.next_page,
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(older.unread_count, 3);
    assert!(older.next_page.is_none());
    assert_eq!(
        [newest.items, older.items]
            .concat()
            .iter()
            .map(|i| &i.inbox_item_id)
            .collect::<Vec<_>>(),
        listed
            .items
            .iter()
            .map(|i| &i.inbox_item_id)
            .collect::<Vec<_>>()
    );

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
    // The changes between snapshot and subscribe must replay in commit order as full rows.
    let mut stream = inbox
        .subscribe_inbox_feed(SubscribeInboxRequest {
            after_seq: listed.high_water_seq,
            global_notifications: false,
        })
        .await
        .unwrap()
        .into_inner();
    for (item, unread) in [(&completion_read, 3), (&marked, 2)] {
        let evt = tokio::time::timeout(Duration::from_secs(2), stream.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(evt.kind, "inbox_item_updated");
        let payload: serde_json::Value = serde_json::from_str(&evt.payload_json).unwrap();
        assert_eq!(payload["item"]["inboxItemId"], item.inbox_item_id);
        assert_eq!(payload["item"]["readAtMs"], item.read_at_ms);
        assert_eq!(payload["unreadCount"], unread);
    }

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
        .list_inbox_feed(ListInboxRequest {
            unread_only: false,
            include_resolved: false,
            workspace_id: ws_id.clone(),
            limit: 50,
            before: None,
            global_notifications: false,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(open_after.items.len(), 3);
    assert_eq!(open_after.unread_count, 1);
    let blocker_reloaded = open_after
        .items
        .iter()
        .find(|i| i.source_id == "del-blocked-1")
        .unwrap();
    assert_eq!(blocker_reloaded.inbox_item_id, blocker_item.inbox_item_id);
    assert_eq!(blocker_reloaded.read_at_ms, marked.read_at_ms);
    assert_eq!(
        open_after
            .items
            .iter()
            .filter(|item| item.source_kind == "attempt_completion")
            .collect::<Vec<_>>(),
        vec![&completion_read]
    );

    let all_after = client
        .inbox_service()
        .list_inbox_feed(ListInboxRequest {
            unread_only: false,
            include_resolved: true,
            workspace_id: ws_id,
            limit: 50,
            before: None,
            global_notifications: false,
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
            description: String::new(),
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
            description: String::new(),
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
            delete_artifacts: false,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(confirm_arch.cleanup_phase, "confirming");
    assert_eq!(confirm_arch.warnings.len(), 1);
    assert_eq!(confirm_arch.warnings[0].uncommitted_file_count, 1);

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
            delete_artifacts: false,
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
            delete_artifacts: false,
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

async fn create_scripted_and_codex_profile(
    client: &HostClient,
    fixture: &GrpcFixture,
    codex_home: &Path,
) -> (String, String, String) {
    let profile = client
        .profile_service()
        .upsert_profile(UpsertProfileRequest {
            command_id: format!("cmd-prof-m24-{}", Uuid::new_v4()),
            profile_id: String::new(),
            name: format!("Orchestrator {}", Uuid::new_v4()),
            gh_config_dir: "/tmp/devcroft-gh-m24".to_owned(),
            use_managed_github_config: false,
            git_author_name: "Dev Orchestrator".to_owned(),
            git_author_email: "orch@example.com".to_owned(),
            ssh_command: String::new(),
            instructions_md: "Be precise.".to_owned(),
            skills_dir: String::new(),
            provider_instances: vec![
                ProviderInstanceInput {
                    provider_instance_id: String::new(),
                    provider: ProviderKind::Scripted as i32,
                    display_name: "Scripted Test".to_owned(),
                    default_model: "scripted-v1".to_owned(),
                    default_effort: "medium".to_owned(),
                    config_json: "{}".to_owned(),
                    ..Default::default()
                },
                ProviderInstanceInput {
                    provider_instance_id: String::new(),
                    provider: ProviderKind::Codex as i32,
                    display_name: "Codex Test".to_owned(),
                    default_model: String::new(),
                    default_effort: "low".to_owned(),
                    config_json: "{}".to_owned(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let scripted_pi = profile
        .provider_instances
        .iter()
        .find(|p| p.provider == ProviderKind::Scripted as i32)
        .unwrap()
        .provider_instance_id
        .clone();
    let codex_pi = profile
        .provider_instances
        .iter()
        .find(|p| p.provider == ProviderKind::Codex as i32)
        .unwrap()
        .provider_instance_id
        .clone();
    seed_codex_test_auth(fixture, &profile.directory_name, &codex_pi, codex_home);
    (profile.profile_id, scripted_pi, codex_pi)
}

fn seed_codex_test_auth(
    fixture: &GrpcFixture,
    profile_directory: &str,
    instance_id: &str,
    from: &Path,
) {
    let auth = from.join("auth.json");
    if auth.is_file() {
        let destination = fixture
            .root
            .join("profiles")
            .join(profile_directory)
            .join(instance_id)
            .join("codex/.codex");
        fs::copy(auth, destination.join("auth.json")).unwrap();
    }
}

async fn wait_grpc_attempt_status(
    client: &HostClient,
    ws_id: &str,
    conv_id: &str,
    attempt_id: &str,
    expected: AttemptStatus,
) -> devcroft_next_protocol::v1::ConversationSnapshot {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let snap = client
            .thread_service()
            .get_conversation(GetConversationRequest {
                workspace_id: ws_id.to_owned(),
                profile_id: String::new(),
                conversation_id: conv_id.to_owned(),
                limit: 100,
                before_item_seq: 0,
            })
            .await
            .unwrap()
            .into_inner();
        if let Some(att) = snap.attempts.iter().find(|a| a.attempt_id == attempt_id)
            && att.status == expected as i32
        {
            return snap;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for attempt {attempt_id} to reach {expected:?}: {:?}",
            snap.attempts
                .iter()
                .find(|attempt| attempt.attempt_id == attempt_id)
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

async fn wait_grpc_request_status(
    client: &HostClient,
    ws_id: &str,
    conv_id: &str,
    request_id: &str,
    expected_status: WorkRequestStatus,
) -> devcroft_next_protocol::v1::ConversationSnapshot {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let snap = client
            .thread_service()
            .get_conversation(GetConversationRequest {
                workspace_id: ws_id.to_owned(),
                profile_id: String::new(),
                conversation_id: conv_id.to_owned(),
                limit: 100,
                before_item_seq: 0,
            })
            .await
            .unwrap()
            .into_inner();
        if let Some(wr) = snap
            .work_requests
            .iter()
            .find(|r| r.request_id == request_id)
            && wr.status == expected_status as i32
        {
            return snap;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for work_request {request_id} to reach {expected_status:?}; work_requests={:?}; attempts={:?}",
            snap.work_requests,
            snap.attempts
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

fn git_ref_exists(repo: &Path, ref_name: &str) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["show-ref", "--verify", "--quiet", ref_name])
        .status()
        .is_ok_and(|s| s.success())
}

#[tokio::test]
async fn grpc_orchestrator_uncertain_crash_retains_locks_dirty_checkpoints_and_retry() {
    let fixture = GrpcFixture::new(None);
    let (source_paths, _) = fixture.seed_git_repos(&["api", "client", "shared"]);
    let (mut child, client) = fixture.start_and_connect().await;

    let codex_home = fixture._temp.path().join("codex-home-crash");
    fs::create_dir_all(&codex_home).unwrap();
    let (profile_id, scripted_pi, _) =
        create_scripted_and_codex_profile(&client, &fixture, &codex_home).await;

    let ws = client
        .workspace_service()
        .create_workspace(CreateWorkspaceRequest {
            command_id: "cmd-m24-crash-ws".to_owned(),
            profile_id,
            name: "Crash Recovery WS".to_owned(),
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
            command_id: "cmd-m24-crash-task".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Dirty crash lock retention".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let task_id = task.summary.unwrap().task_id;
    let main_conv_id = task.main_conversation_id;
    let task_repos_dir = fixture
        .root
        .join("workspaces")
        .join(&ws_id)
        .join("tasks")
        .join(&task_id)
        .join("repos");
    let api_dir = task_repos_dir.join("api");
    let client_dir = task_repos_dir.join("client");
    let shared_dir = task_repos_dir.join("shared");

    // Pre-existing uncommitted edit in `api` BEFORE dispatch (dirty-start checkpoint baseline).
    fs::write(api_dir.join("pre_existing.txt"), "dirty-before-dispatch\n").unwrap();

    // Enqueue Turn 1: writes to `api` before pausing on a permission request, leaving `client` and `shared` untouched.
    let turn1_spec = serde_json::json!({
        "ack_delay_ms": 5,
        "chunks": [{"text": "Applying api edits before approval...", "delay_ms": 5}],
        "write_files_before_requests": [
            {"rel_path": "api/pre_existing.txt", "content": "dirty-before-dispatch\nagent-edit-1\n"},
            {"rel_path": "api/from_agent.txt", "content": "crash-edit\n"}
        ],
        "requests": [{
            "native_request_id": "req-crash-pause",
            "kind": "permission",
            "title": "Allow finalizing api?",
            "detail": "Waiting before host crash",
            "options": ["approve", "deny"]
        }],
        "post_request_chunks": [{"text": "Finalized cleanly.", "delay_ms": 5}]
    });
    let mut threads = client.thread_service();
    let enq1 = threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m24-enq1".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv_id.clone(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted-v1".to_owned(),
            effort: "medium".to_owned(),
            options_json: turn1_spec.to_string(),
            prompt: "Edit api cleanly".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap()
        .into_inner();
    let req1_id = enq1.work_request.unwrap().request_id;
    let att1 = enq1.attempt.expect("turn 1 admitted immediately");
    assert_eq!(att1.attempt_no, 1);
    let started_task = client
        .workspace_service()
        .get_task(GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(started_task.summary.unwrap().user_state, "in_progress");

    // Wait until Turn 1 pauses in WaitingForInput (meaning `api` edits are written and locks are held).
    let paused = wait_grpc_attempt_status(
        &client,
        &ws_id,
        &main_conv_id,
        &att1.attempt_id,
        AttemptStatus::WaitingForInput,
    )
    .await;
    assert_eq!(paused.pending_requests.len(), 1);
    let stale_request_id = paused.pending_requests[0].runtime_request_id.clone();
    assert_eq!(
        fs::read_to_string(api_dir.join("from_agent.txt")).unwrap(),
        "crash-edit\n"
    );

    // Enqueue a follow-up while Turn 1 is live -> must remain `queued` (per-conversation serialization).
    let followup_spec = serde_json::json!({
        "ack_delay_ms": 5,
        "chunks": [{"text": "Follow-up ran after resolve.", "delay_ms": 5}],
        "write_files": [{"rel_path": "client/FOLLOWUP.txt", "content": "after-resolve\n"}]
    });
    let enq2 = threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m24-enq2".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv_id.clone(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted-v1".to_owned(),
            effort: "medium".to_owned(),
            options_json: followup_spec.to_string(),
            prompt: "Follow-up client change".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap()
        .into_inner();
    let req2_id = enq2.work_request.unwrap().request_id;
    assert!(
        enq2.attempt.is_none(),
        "follow-up must stay queued while turn 1 is active"
    );

    // Verify all 3 repos are locked by att1 and pre-dispatch `before` checkpoint refs exist.
    let task_before_crash = client
        .workspace_service()
        .get_task(GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    for repo in &task_before_crash.repos {
        assert_eq!(repo.write_lock_attempt_id, att1.attempt_id);
    }
    let before_ref = format!("refs/devcroft/checkpoints/{}/before", att1.attempt_id);
    assert!(git_ref_exists(&api_dir, &before_ref));
    assert!(git_ref_exists(&client_dir, &before_ref));
    assert!(git_ref_exists(&shared_dir, &before_ref));

    // Hard crash (SIGKILL) the host daemon!
    child.kill().unwrap();
    let _ = child.wait();
    drop(client);

    // Restart the host -> startup recovery must mark att1 `uncertain` and retain all 3 locks!
    let (restarted_child, client) = fixture.start_and_connect().await;
    let _guard = ChildGuard(Some(restarted_child));

    let after_crash_conv = client
        .thread_service()
        .get_conversation(GetConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv_id.clone(),
            limit: 100,
            before_item_seq: 0,
        })
        .await
        .unwrap()
        .into_inner();
    let att1_after_crash = after_crash_conv
        .attempts
        .iter()
        .find(|a| a.attempt_id == att1.attempt_id)
        .unwrap();
    assert_eq!(att1_after_crash.status, AttemptStatus::Uncertain as i32);
    let req2_after_crash = after_crash_conv
        .work_requests
        .iter()
        .find(|r| r.request_id == req2_id)
        .unwrap();
    assert_eq!(
        req2_after_crash.status,
        WorkRequestStatus::Queued as i32,
        "queued follow-up must NOT run while uncertain writer holds locks"
    );

    let task_after_crash = client
        .workspace_service()
        .get_task(GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    for repo in &task_after_crash.repos {
        assert_eq!(
            repo.write_lock_attempt_id, att1.attempt_id,
            "uncertain writer must retain write lock across host restart"
        );
    }

    // Inbox must contain an open `uncertain_attempt` item for att1.
    let inbox_open = client
        .inbox_service()
        .list_inbox_feed(ListInboxRequest {
            unread_only: false,
            include_resolved: false,
            workspace_id: ws_id.clone(),
            limit: 50,
            before: None,
            global_notifications: false,
        })
        .await
        .unwrap()
        .into_inner();
    assert!(
        inbox_open
            .items
            .iter()
            .any(|i| i.source_kind == "uncertain_attempt" && i.source_id == att1.attempt_id)
    );

    // RetryAttempt and ArchiveTask MUST be rejected while att1 is uncertain.
    let retry_blocked = client
        .thread_service()
        .retry_attempt(RetryAttemptRequest {
            command_id: "cmd-m24-retry-blocked".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            request_id: req1_id.clone(),
        })
        .await
        .unwrap_err();
    assert_eq!(retry_blocked.code(), tonic::Code::FailedPrecondition);

    let archive_blocked = client
        .workspace_service()
        .archive_task(CleanupTaskRequest {
            command_id: "cmd-m24-archive-blocked".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            confirm: false,
            delete_artifacts: false,
        })
        .await
        .unwrap_err();
    assert_eq!(archive_blocked.code(), tonic::Code::FailedPrecondition);

    // ResolveUncertainAttempt reconciles dirty-start checkpoints, prunes no-op repos, releases locks,
    // resolves Inbox, and auto-admits the queued follow-up!
    let resolve_req = ResolveUncertainAttemptRequest {
        command_id: "cmd-m24-resolve-1".to_owned(),
        workspace_id: ws_id.clone(),
        profile_id: String::new(),
        attempt_id: att1.attempt_id.clone(),
        resolution: "interrupted".to_owned(),
        note: "Verified process stopped after SIGKILL".to_owned(),
    };
    let resolved = client
        .thread_service()
        .resolve_uncertain_attempt(resolve_req.clone())
        .await
        .unwrap()
        .into_inner();
    assert!(!resolved.deduplicated);
    assert_eq!(
        resolved.attempt.as_ref().unwrap().status,
        AttemptStatus::Interrupted as i32
    );
    assert_eq!(
        resolved.released_repos,
        vec!["api".to_owned(), "client".to_owned(), "shared".to_owned()]
    );

    // Replay of same command_id is idempotent.
    let replayed = client
        .thread_service()
        .resolve_uncertain_attempt(resolve_req)
        .await
        .unwrap()
        .into_inner();
    assert!(replayed.deduplicated);

    // Verify dirty-start checkpoint on `api` (before != before_head, after finalized) and pruning on `client`/`shared`.
    let after_ref = format!("refs/devcroft/checkpoints/{}/after", att1.attempt_id);
    assert!(git_ref_exists(&api_dir, &before_ref));
    assert!(git_ref_exists(&api_dir, &after_ref));
    assert!(!git_ref_exists(&client_dir, &before_ref));
    assert!(!git_ref_exists(&shared_dir, &before_ref));
    let before_pre_content = git(
        &api_dir,
        &["show", &format!("{before_ref}:pre_existing.txt")],
    );
    assert_eq!(before_pre_content, "dirty-before-dispatch");
    let after_agent_content = git(&api_dir, &["show", &format!("{after_ref}:from_agent.txt")]);
    assert_eq!(after_agent_content, "crash-edit");

    let ws_db_path = fixture
        .root
        .join("workspaces")
        .join(&ws_id)
        .join("workspace.db");
    let conn = rusqlite::Connection::open(&ws_db_path).unwrap();
    let cp_rows: Vec<(String, String, String, Option<String>)> = {
        let mut stmt = conn
            .prepare(
                "SELECT canonical_rel_path, before_oid, before_head_oid, after_oid
                 FROM attempt_checkpoints
                 WHERE attempt_id = ?1",
            )
            .unwrap();
        stmt.query_map(rusqlite::params![att1.attempt_id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
    };
    drop(conn);
    assert_eq!(cp_rows.len(), 1);
    assert!(cp_rows[0].0.ends_with("/api"));
    assert_ne!(
        cp_rows[0].1, cp_rows[0].2,
        "dirty pre-dispatch baseline must create synthetic commit distinct from HEAD"
    );
    assert!(cp_rows[0].3.is_some());

    // Wait for queued follow-up (`req2_id`) to complete automatically.
    wait_grpc_request_status(
        &client,
        &ws_id,
        &main_conv_id,
        &req2_id,
        WorkRequestStatus::Completed,
    )
    .await;
    assert_eq!(
        fs::read_to_string(client_dir.join("FOLLOWUP.txt")).unwrap(),
        "after-resolve\n"
    );

    // Inbox uncertain_attempt item must now be resolved.
    let inbox_after = client
        .inbox_service()
        .list_inbox_feed(ListInboxRequest {
            unread_only: false,
            include_resolved: false,
            workspace_id: ws_id.clone(),
            limit: 50,
            before: None,
            global_notifications: false,
        })
        .await
        .unwrap()
        .into_inner();
    assert!(
        inbox_after
            .items
            .iter()
            .all(|item| item.source_kind != "uncertain_attempt")
    );

    // RetryAttempt on the interrupted attempt allocates attempt_no = 2 with a fresh attempt_id.
    let retried = client
        .thread_service()
        .retry_attempt(RetryAttemptRequest {
            command_id: "cmd-m24-retry-ok".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            request_id: req1_id.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(retried.work_request.unwrap().request_id, req1_id);
    let att2 = retried.attempt.expect("retry attempt admitted immediately");
    assert_eq!(att2.attempt_no, 2);
    assert_ne!(att2.attempt_id, att1.attempt_id);

    // Approve attempt 2's permission request via AnswerRequest (and verify idempotency).
    let paused2 = wait_grpc_attempt_status(
        &client,
        &ws_id,
        &main_conv_id,
        &att2.attempt_id,
        AttemptStatus::WaitingForInput,
    )
    .await;
    let rr2_id = paused2.pending_requests[0].runtime_request_id.clone();
    assert_ne!(stale_request_id, rr2_id);
    let late_answer = client
        .thread_service()
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-m24-late-answer".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: stale_request_id,
            decision: "deny".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap_err();
    assert_eq!(late_answer.code(), tonic::Code::FailedPrecondition);
    let ans_req = AnswerRequestRequest {
        command_id: "cmd-m24-ans-2".to_owned(),
        workspace_id: ws_id.clone(),
        profile_id: String::new(),
        runtime_request_id: rr2_id,
        decision: "approve".to_owned(),
        answer_json: "{}".to_owned(),
    };
    let ans1 = client
        .thread_service()
        .answer_request(ans_req.clone())
        .await
        .unwrap()
        .into_inner();
    assert!(!ans1.deduplicated);
    let ans_dup = client
        .thread_service()
        .answer_request(ans_req)
        .await
        .unwrap()
        .into_inner();
    assert!(ans_dup.deduplicated);

    wait_grpc_attempt_status(
        &client,
        &ws_id,
        &main_conv_id,
        &att2.attempt_id,
        AttemptStatus::Completed,
    )
    .await;

    // All repo write locks must be released once settled.
    let final_task = client
        .workspace_service()
        .get_task(GetTaskRequest {
            workspace_id: ws_id,
            task_id,
        })
        .await
        .unwrap()
        .into_inner();
    assert!(
        final_task
            .repos
            .iter()
            .all(|r| r.write_lock_attempt_id.is_empty())
    );

    stop_async(&fixture.paths()).await.unwrap();
}

#[tokio::test]
async fn grpc_orchestrator_add_workspace_repo_deferred_during_live_root_writable_turn() {
    let fixture = GrpcFixture::new(None);
    let (source_paths, _) = fixture.seed_git_repos(&["api", "client", "shared", "docs"]);
    let (child, client) = fixture.start_and_connect().await;
    let _guard = ChildGuard(Some(child));

    let codex_home = fixture._temp.path().join("codex-home-defer");
    fs::create_dir_all(&codex_home).unwrap();
    let (profile_id, scripted_pi, _) =
        create_scripted_and_codex_profile(&client, &fixture, &codex_home).await;

    let ws = client
        .workspace_service()
        .create_workspace(CreateWorkspaceRequest {
            command_id: "cmd-m24-defer-ws".to_owned(),
            profile_id,
            name: "Defer WS".to_owned(),
            clone_urls: source_paths[..3].to_vec(),
            routing_rules_json: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let ws_id = ws.summary.unwrap().workspace_id;

    let task = client
        .workspace_service()
        .create_task(CreateTaskRequest {
            command_id: "cmd-m24-defer-task".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Root-writable deferral".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let task_id = task.summary.unwrap().task_id;
    let main_conv_id = task.main_conversation_id;
    let task_repos_dir = fixture
        .root
        .join("workspaces")
        .join(&ws_id)
        .join("tasks")
        .join(&task_id)
        .join("repos");

    // Start a live root-writable task_main turn paused on approval.
    let turn1_spec = serde_json::json!({
        "ack_delay_ms": 5,
        "chunks": [{"text": "Root writable turn active", "delay_ms": 5}],
        "requests": [{
            "native_request_id": "req-defer-pause",
            "kind": "permission",
            "title": "Hold root lease",
            "detail": "Waiting while AddWorkspaceRepo runs",
            "options": ["approve"]
        }],
        "post_request_chunks": [{"text": "Done", "delay_ms": 5}]
    });
    let enq1 = client
        .thread_service()
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m24-defer-enq1".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv_id.clone(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted-v1".to_owned(),
            effort: "medium".to_owned(),
            options_json: turn1_spec.to_string(),
            prompt: "Hold root lease".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap()
        .into_inner();
    let att1 = enq1.attempt.expect("turn 1 admitted");
    let paused = wait_grpc_attempt_status(
        &client,
        &ws_id,
        &main_conv_id,
        &att1.attempt_id,
        AttemptStatus::WaitingForInput,
    )
    .await;
    let rr1_id = paused.pending_requests[0].runtime_request_id.clone();

    // AddWorkspaceRepo(`docs`) while root-writable turn is live -> must defer materialization!
    let ws_after_add = client
        .workspace_service()
        .add_workspace_repo(AddWorkspaceRepoRequest {
            command_id: "cmd-m24-defer-add-docs".to_owned(),
            workspace_id: ws_id.clone(),
            clone_url: source_paths[3].clone(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(ws_after_add.repos.len(), 4);

    let task_during_turn = client
        .workspace_service()
        .get_task(GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    let docs_during = task_during_turn
        .repos
        .iter()
        .find(|r| r.repo_name == "docs")
        .expect("docs task_repo row inserted");
    assert_eq!(docs_during.checkout_phase, "pending");
    assert!(!task_repos_dir.join("docs").exists());

    // RetryTaskCheckouts must reject while root-writable turn is active.
    let retry_err = client
        .workspace_service()
        .retry_task_checkouts(GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
        })
        .await
        .unwrap_err();
    assert_eq!(retry_err.code(), tonic::Code::FailedPrecondition);

    // Approve Turn 1 -> orchestrator settles Turn 1 and automatically materializes `docs` to `ready`!
    client
        .thread_service()
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-m24-defer-ans1".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: rr1_id,
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_grpc_attempt_status(
        &client,
        &ws_id,
        &main_conv_id,
        &att1.attempt_id,
        AttemptStatus::Completed,
    )
    .await;

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let t = client
            .workspace_service()
            .get_task(GetTaskRequest {
                workspace_id: ws_id.clone(),
                task_id: task_id.clone(),
            })
            .await
            .unwrap()
            .into_inner();
        if t.repos
            .iter()
            .find(|r| r.repo_name == "docs")
            .is_some_and(|r| r.checkout_phase == "ready")
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "docs was not auto-materialized after turn 1"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(task_repos_dir.join("docs/README.md").is_file());

    // Turn 2 now automatically leases all 4 repos including `docs` and edits `docs/ADDED.txt`.
    let turn2_spec = serde_json::json!({
        "ack_delay_ms": 5,
        "chunks": [{"text": "Updated docs", "delay_ms": 5}],
        "write_files": [{"rel_path": "docs/ADDED.txt", "content": "deferred-docs-ready\n"}]
    });
    let enq2 = client
        .thread_service()
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m24-defer-enq2".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv_id.clone(),
            provider_instance_id: scripted_pi,
            model: "scripted-v1".to_owned(),
            effort: "medium".to_owned(),
            options_json: turn2_spec.to_string(),
            prompt: "Update docs".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap()
        .into_inner();
    let att2 = enq2.attempt.expect("turn 2 admitted");
    assert_eq!(att2.locked_repos.len(), 4);
    assert!(att2.locked_repos.contains(&"docs".to_owned()));
    wait_grpc_attempt_status(
        &client,
        &ws_id,
        &main_conv_id,
        &att2.attempt_id,
        AttemptStatus::Completed,
    )
    .await;
    assert_eq!(
        fs::read_to_string(task_repos_dir.join("docs/ADDED.txt")).unwrap(),
        "deferred-docs-ready\n"
    );

    stop_async(&fixture.paths()).await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn grpc_orchestrator_codex_adapter_subset_cwd_and_surviving_process_recovery() {
    use devcroft_next_protocol::v1::OpenProviderLoginRequest;
    use std::os::unix::fs::PermissionsExt;

    let fixture = GrpcFixture::new(None);
    let (source_paths, _) = fixture.seed_git_repos(&["api", "client", "shared"]);
    let codex_home = fixture._temp.path().join("codex-home-fake");
    fs::create_dir_all(&codex_home).unwrap();
    let record_file = fixture._temp.path().join("fake-codex-record.json");
    let fake_codex = fixture._temp.path().join("fake-codex.py");

    let script = format!(
        r#"#!/usr/bin/env python3
import json, os, sys, time

record_path = {record_path:?}

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

thread_id = "thr-fake-codex-1"
turn_counter = 0

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    mid = msg.get("id")
    method = msg.get("method")
    params = msg.get("params") or {{}}
    if method == "initialize":
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"serverInfo": {{"name": "fake-codex"}}}}}})
    elif method == "skills/extraRoots/set":
        send({{"jsonrpc": "2.0", "id": mid, "result": {{}}}})
    elif method == "thread/start":
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"thread": {{"id": thread_id}}}}}})
    elif method == "thread/resume":
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"thread": {{"id": params.get("threadId", thread_id)}}}}}})
    elif method == "turn/start":
        turn_counter += 1
        turn_id = f"turn-{{turn_counter}}"
        prompt_text = ""
        for item in params.get("input", []):
            if isinstance(item, dict) and item.get("type") == "text":
                prompt_text += item.get("text", "")
        sandbox_policy = params.get("sandboxPolicy") or {{}}
        info = {{
            "pid": os.getpid(),
            "cwd": os.getcwd(),
            "task_root": os.environ.get("DEVCROFT_TASK_ROOT", ""),
            "tmpdir": os.environ.get("TMPDIR", ""),
            "sandbox_policy": sandbox_policy,
            "prompt": prompt_text,
        }}
        with open(record_path, "w") as f:
            json.dump(info, f)
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"turn": {{"id": turn_id}}}}}})
        if "SURVIVE_HOST_CRASH" in prompt_text:
            with open(os.path.join(os.getcwd(), "SURVIVING.txt"), "w") as f:
                f.write("surviving-codex-edit\n")
            send({{
                "jsonrpc": "2.0",
                "id": "srv-req-survive",
                "method": "item/commandExecution/requestApproval",
                "params": {{"command": "echo hold", "reason": "Stay alive across host SIGKILL"}}
            }})
            # Keep running even if stdin hits EOF after host SIGKILL until explicitly killed!
            while True:
                time.sleep(0.25)
        else:
            with open(os.path.join(os.getcwd(), "CODEX_SUBSET.txt"), "w") as f:
                f.write("codex-subset-ok\n")
            send({{"jsonrpc": "2.0", "method": "item/agentMessage/delta", "params": {{"delta": "Edited api subset."}}}})
            send({{"jsonrpc": "2.0", "method": "turn/completed", "params": {{"turn": {{"id": turn_id, "status": "completed"}}}}}})
            break
"#,
        record_path = record_file.to_string_lossy().as_ref()
    );
    fs::write(&fake_codex, script).unwrap();
    let mut perms = fs::metadata(&fake_codex).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_codex, perms).unwrap();

    let fake_bin_str = fake_codex.to_string_lossy().into_owned();
    let env_vars = [("DEVCROFT_NEXT_CODEX_BIN", fake_bin_str.as_str())];
    let (mut child, client) = fixture.start_and_connect_with_env(&env_vars).await;

    let (profile_id, _, codex_pi) =
        create_scripted_and_codex_profile(&client, &fixture, &codex_home).await;
    let sign_in = OpenProviderLoginRequest {
        profile_id: profile_id.clone(),
        provider_instance_id: codex_pi.clone(),
    };
    let ws = client
        .workspace_service()
        .create_workspace(CreateWorkspaceRequest {
            command_id: "cmd-m24-codex-ws".to_owned(),
            profile_id,
            name: "Codex Adapter WS".to_owned(),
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
            command_id: "cmd-m24-codex-task".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Codex subset & surviving PID".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let task_id = task.summary.unwrap().task_id;
    let main_conv_id = task.main_conversation_id;

    // Create a `task_child` conversation to test subset-repo lock (`api` only).
    let child_conv = client
        .thread_service()
        .create_conversation(CreateConversationRequest {
            command_id: "cmd-m24-codex-child".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            task_id: task_id.clone(),
            parent_conversation_id: main_conv_id,
            pull_request_id: String::new(),
            kind: ConversationKind::TaskChild as i32,
            title: "Codex api child".to_owned(),
            provider_instance_id: codex_pi.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    let child_conv_id = child_conv.summary.unwrap().conversation_id;
    let task_repos_dir = fixture
        .root
        .join("workspaces")
        .join(&ws_id)
        .join("tasks")
        .join(&task_id)
        .join("repos");

    // Phase A: Subset-repo Codex turn targeting `api`.
    let enq_a = client
        .thread_service()
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m24-codex-enq-a".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: child_conv_id.clone(),
            provider_instance_id: codex_pi.clone(),
            model: String::new(),
            effort: "low".to_owned(),
            options_json: "{}".to_owned(),
            prompt: "Edit api subset".to_owned(),
            target_repos: vec!["api".to_owned()],
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap()
        .into_inner();
    let att_a = enq_a.attempt.expect("phase A admitted");
    wait_grpc_attempt_status(
        &client,
        &ws_id,
        &child_conv_id,
        &att_a.attempt_id,
        AttemptStatus::Completed,
    )
    .await;

    let recorded: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&record_file).unwrap()).unwrap();
    assert_eq!(
        PathBuf::from(recorded["cwd"].as_str().unwrap())
            .canonicalize()
            .unwrap(),
        task_repos_dir.join("api").canonicalize().unwrap()
    );
    assert_eq!(
        PathBuf::from(recorded["task_root"].as_str().unwrap())
            .canonicalize()
            .unwrap(),
        task_repos_dir.canonicalize().unwrap()
    );
    assert_eq!(recorded["sandbox_policy"]["excludeTmpdirEnvVar"], true);
    assert_eq!(recorded["sandbox_policy"]["excludeSlashTmp"], true);
    let writable_roots: Vec<String> = recorded["sandbox_policy"]["writableRoots"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();
    assert!(writable_roots.iter().any(|r| r.ends_with("/repos/api")));
    assert!(!writable_roots.iter().any(|r| r.ends_with("/repos/client")));
    assert!(!writable_roots.iter().any(|r| r.ends_with("/repos/shared")));
    assert_eq!(
        fs::read_to_string(task_repos_dir.join("api/CODEX_SUBSET.txt")).unwrap(),
        "codex-subset-ok\n"
    );

    // Phase B: Surviving detached subprocess across host SIGKILL -> uncertain -> ResolveUncertainAttempt kills it!
    let enq_b = client
        .thread_service()
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m24-codex-enq-b".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: child_conv_id.clone(),
            provider_instance_id: codex_pi,
            model: String::new(),
            effort: "low".to_owned(),
            options_json: "{}".to_owned(),
            prompt: "SURVIVE_HOST_CRASH".to_owned(),
            target_repos: vec!["api".to_owned()],
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap()
        .into_inner();
    let att_b = enq_b.attempt.expect("phase B admitted");
    let snap_b = wait_grpc_attempt_status(
        &client,
        &ws_id,
        &child_conv_id,
        &att_b.attempt_id,
        AttemptStatus::WaitingForInput,
    )
    .await;
    let live_b = snap_b
        .attempts
        .iter()
        .find(|a| a.attempt_id == att_b.attempt_id)
        .unwrap();
    assert!(live_b.process_pid > 0);
    assert!(live_b.process_start_ms > 0);
    let surviving_pid = live_b.process_pid as i32;
    let scratch_dir = PathBuf::from(&live_b.temp_dir);
    assert!(scratch_dir.is_dir());

    // SIGKILL the host daemon while the detached fake codex process stays alive.
    child.kill().unwrap();
    let _ = child.wait();
    drop(client);

    // Confirm fake codex process survived the host crash!
    assert_eq!(
        unsafe { libc::kill(surviving_pid, 0) },
        0,
        "detached fake codex subprocess must survive host SIGKILL"
    );

    // Restart host -> startup recovery detects alive OS process -> marks `uncertain` & retains lock + scratch dir!
    let (restarted_child, client) = fixture.start_and_connect_with_env(&env_vars).await;
    let _guard = ChildGuard(Some(restarted_child));

    let after_restart = client
        .thread_service()
        .get_conversation(GetConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: child_conv_id,
            limit: 100,
            before_item_seq: 0,
        })
        .await
        .unwrap()
        .into_inner();
    let att_b_uncertain = after_restart
        .attempts
        .iter()
        .find(|a| a.attempt_id == att_b.attempt_id)
        .unwrap();
    assert_eq!(att_b_uncertain.status, AttemptStatus::Uncertain as i32);
    assert!(
        scratch_dir.is_dir(),
        "scratch dir of uncertain surviving process must be retained until resolved"
    );

    let task_uncertain = client
        .workspace_service()
        .get_task(GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(
        task_uncertain
            .repos
            .iter()
            .find(|r| r.repo_name == "api")
            .unwrap()
            .write_lock_attempt_id,
        att_b.attempt_id
    );

    let sign_in_error = client
        .terminal_service()
        .open_provider_login(sign_in.clone())
        .await
        .unwrap_err();
    assert_eq!(sign_in_error.code(), tonic::Code::FailedPrecondition);
    assert!(sign_in_error.message().contains(&att_b.attempt_id));

    // ResolveUncertainAttempt must terminate the surviving process group, reconcile checkpoint,
    // release the `api` write lock, clean scratch_dir, and resolve the Inbox item.
    let resolved = client
        .thread_service()
        .resolve_uncertain_attempt(ResolveUncertainAttemptRequest {
            command_id: "cmd-m24-codex-resolve".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            attempt_id: att_b.attempt_id.clone(),
            resolution: "cancelled".to_owned(),
            note: "Terminated surviving codex subprocess".to_owned(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(
        resolved.attempt.as_ref().unwrap().status,
        AttemptStatus::Cancelled as i32
    );
    assert_eq!(resolved.released_repos, vec!["api".to_owned()]);
    let login_terminal = client
        .terminal_service()
        .open_provider_login(sign_in)
        .await
        .unwrap()
        .into_inner();
    client
        .terminal_service()
        .close_terminal(CloseTerminalRequest {
            terminal_id: login_terminal.terminal_id,
        })
        .await
        .unwrap();
    assert_ne!(
        unsafe { libc::kill(surviving_pid, 0) },
        0,
        "surviving fake codex subprocess must be dead after ResolveUncertainAttempt"
    );
    assert!(
        !scratch_dir.exists(),
        "scratch dir must be deleted after resolve"
    );

    let after_ref_b = format!("refs/devcroft/checkpoints/{}/after", att_b.attempt_id);
    assert!(git_ref_exists(&task_repos_dir.join("api"), &after_ref_b));
    assert_eq!(
        git(
            &task_repos_dir.join("api"),
            &["show", &format!("{after_ref_b}:SURVIVING.txt")]
        ),
        "surviving-codex-edit"
    );

    let task_after_resolve = client
        .workspace_service()
        .get_task(GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id,
        })
        .await
        .unwrap()
        .into_inner();
    assert!(
        task_after_resolve
            .repos
            .iter()
            .all(|r| r.write_lock_attempt_id.is_empty())
    );
    assert!(
        client
            .inbox_service()
            .list_inbox_feed(ListInboxRequest {
                unread_only: false,
                include_resolved: false,
                workspace_id: ws_id,
                limit: 50,
                before: None,
                global_notifications: false,
            })
            .await
            .unwrap()
            .into_inner()
            .items
            .iter()
            .all(|item| item.source_kind != "uncertain_attempt")
    );

    stop_async(&fixture.paths()).await.unwrap();
}

#[tokio::test]
async fn grpc_orchestrator_startup_resumes_queued_work_after_dead_attempt_and_blocks_behind_uncertain()
 {
    let fixture = GrpcFixture::new(None);
    let (source_paths, _) = fixture.seed_git_repos(&["api", "client", "shared"]);
    let (mut child, client) = fixture.start_and_connect().await;

    let codex_home = fixture._temp.path().join("codex-home-startup-queue");
    fs::create_dir_all(&codex_home).unwrap();
    let (profile_id, scripted_pi, _) =
        create_scripted_and_codex_profile(&client, &fixture, &codex_home).await;

    let ws = client
        .workspace_service()
        .create_workspace(CreateWorkspaceRequest {
            command_id: "cmd-rev-sq-ws".to_owned(),
            profile_id,
            name: "Startup Queue WS".to_owned(),
            clone_urls: source_paths,
            routing_rules_json: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let ws_id = ws.summary.unwrap().workspace_id;

    // Task 1: Attempt A (will have confirmed-dead PID on restart -> interrupted) + queued B (MUST auto-run!).
    let task1 = client
        .workspace_service()
        .create_task(CreateTaskRequest {
            command_id: "cmd-rev-sq-t1".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Task 1 dead PID queue resume".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let t1_id = task1.summary.unwrap().task_id;
    let t1_conv = task1.main_conversation_id;

    // Task 2: Attempt C (unknown PID -> uncertain) + queued D (MUST remain queued behind uncertain C!).
    let task2 = client
        .workspace_service()
        .create_task(CreateTaskRequest {
            command_id: "cmd-rev-sq-t2".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Task 2 uncertain barrier".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let t2_id = task2.summary.unwrap().task_id;
    let t2_conv = task2.main_conversation_id;

    let pause_spec = serde_json::json!({
        "ack_delay_ms": 5,
        "chunks": [{"text": "Pausing on approval", "delay_ms": 5}],
        "requests": [{
            "native_request_id": "req-sq-pause",
            "kind": "permission",
            "title": "Hold lock until crash",
            "detail": "wait",
            "options": ["approve"]
        }]
    });
    let queued_b_spec = serde_json::json!({
        "ack_delay_ms": 5,
        "chunks": [{"text": "Queued B ran after restart", "delay_ms": 5}],
        "write_files": [{"rel_path": "api/QUEUED_B_RAN.txt", "content": "resumed-on-startup\n"}]
    });
    let queued_d_spec = serde_json::json!({
        "ack_delay_ms": 5,
        "chunks": [{"text": "Queued D ran after resolve", "delay_ms": 5}],
        "write_files": [{"rel_path": "api/QUEUED_D_RAN.txt", "content": "after-uncertain-resolve\n"}]
    });

    let mut threads = client.thread_service();
    let enq_a = threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-rev-sq-a".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: t1_conv.clone(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted-v1".to_owned(),
            effort: String::new(),
            options_json: pause_spec.to_string(),
            prompt: "Run A".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap()
        .into_inner();
    let att_a_id = enq_a.attempt.unwrap().attempt_id;
    wait_grpc_attempt_status(
        &client,
        &ws_id,
        &t1_conv,
        &att_a_id,
        AttemptStatus::WaitingForInput,
    )
    .await;

    let enq_b = threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-rev-sq-b".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: t1_conv.clone(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted-v1".to_owned(),
            effort: String::new(),
            options_json: queued_b_spec.to_string(),
            prompt: "Run B after restart".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap()
        .into_inner();
    let req_b_id = enq_b.work_request.unwrap().request_id;
    assert!(enq_b.attempt.is_none());

    let enq_c = threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-rev-sq-c".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: t2_conv.clone(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted-v1".to_owned(),
            effort: String::new(),
            options_json: pause_spec.to_string(),
            prompt: "Run C".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap()
        .into_inner();
    let att_c_id = enq_c.attempt.unwrap().attempt_id;
    wait_grpc_attempt_status(
        &client,
        &ws_id,
        &t2_conv,
        &att_c_id,
        AttemptStatus::WaitingForInput,
    )
    .await;

    let enq_d = threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-rev-sq-d".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: t2_conv.clone(),
            provider_instance_id: scripted_pi,
            model: "scripted-v1".to_owned(),
            effort: String::new(),
            options_json: queued_d_spec.to_string(),
            prompt: "Run D after resolve".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap()
        .into_inner();
    let req_d_id = enq_d.work_request.unwrap().request_id;
    assert!(enq_d.attempt.is_none());

    // SIGKILL the host daemon!
    child.kill().unwrap();
    let _ = child.wait();
    drop(client);

    // Spawn and immediately reap a short-lived process to get a guaranteed-dead PID for Attempt A.
    let mut dead_proc = Command::new("/bin/sh")
        .args(["-c", "exit 0"])
        .spawn()
        .unwrap();
    let dead_pid = dead_proc.id() as i64;
    let _ = dead_proc.wait();

    // Stamp Attempt A with confirmed-dead PID while leaving Attempt C with unknown PID (`NULL`).
    let ws_db_path = fixture
        .root
        .join("workspaces")
        .join(&ws_id)
        .join("workspace.db");
    {
        let conn = rusqlite::Connection::open(&ws_db_path).unwrap();
        conn.execute(
            "UPDATE attempts SET process_pid = ?1, process_start_ms = 1 WHERE attempt_id = ?2",
            rusqlite::params![dead_pid, att_a_id],
        )
        .unwrap();
    }

    // Restart host -> Attempt A recovers as Interrupted and queued Request B MUST auto-run!
    // Meanwhile Attempt C recovers as Uncertain and Request D MUST remain queued!
    let (restarted_child, client) = fixture.start_and_connect().await;
    let _guard = ChildGuard(Some(restarted_child));

    let t1_after = wait_grpc_request_status(
        &client,
        &ws_id,
        &t1_conv,
        &req_b_id,
        WorkRequestStatus::Completed,
    )
    .await;
    assert_eq!(
        t1_after
            .attempts
            .iter()
            .find(|a| a.attempt_id == att_a_id)
            .unwrap()
            .status,
        AttemptStatus::Interrupted as i32
    );
    let t1_api_file = fixture
        .root
        .join("workspaces")
        .join(&ws_id)
        .join("tasks")
        .join(&t1_id)
        .join("repos/api/QUEUED_B_RAN.txt");
    assert_eq!(
        fs::read_to_string(&t1_api_file).unwrap(),
        "resumed-on-startup\n"
    );

    // Confirm Task 2's Attempt C is Uncertain and Request D is STILL Queued.
    let t2_after = client
        .thread_service()
        .get_conversation(GetConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: t2_conv.clone(),
            limit: 50,
            before_item_seq: 0,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(
        t2_after
            .attempts
            .iter()
            .find(|a| a.attempt_id == att_c_id)
            .unwrap()
            .status,
        AttemptStatus::Uncertain as i32
    );
    assert_eq!(
        t2_after
            .work_requests
            .iter()
            .find(|r| r.request_id == req_d_id)
            .unwrap()
            .status,
        WorkRequestStatus::Queued as i32
    );

    // Resolving Attempt C unblocks and completes Request D.
    client
        .thread_service()
        .resolve_uncertain_attempt(ResolveUncertainAttemptRequest {
            command_id: "cmd-rev-sq-res-c".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            attempt_id: att_c_id,
            resolution: "interrupted".to_owned(),
            note: "confirmed dead".to_owned(),
        })
        .await
        .unwrap();
    wait_grpc_request_status(
        &client,
        &ws_id,
        &t2_conv,
        &req_d_id,
        WorkRequestStatus::Completed,
    )
    .await;
    let t2_api_file = fixture
        .root
        .join("workspaces")
        .join(&ws_id)
        .join("tasks")
        .join(&t2_id)
        .join("repos/api/QUEUED_D_RAN.txt");
    assert_eq!(
        fs::read_to_string(&t2_api_file).unwrap(),
        "after-uncertain-resolve\n"
    );

    stop_async(&fixture.paths()).await.unwrap();
}

#[tokio::test]
async fn grpc_usage_summary_persists_only_for_the_reporting_instance() {
    use devcroft_next_protocol::v1::GetUsageSummaryRequest;
    use std::os::unix::fs::PermissionsExt;

    let fixture = GrpcFixture::new(None);
    let (repos, _) = fixture.seed_git_repos(&["api"]);
    let fake_codex = fixture._temp.path().join("usage-codex");
    fs::write(
        &fake_codex,
        r#"#!/usr/bin/env python3
import json, sys

def send(**message):
    print(json.dumps(message), flush=True)

for line in sys.stdin:
    request = json.loads(line)
    method = request["method"]
    if method in ("initialize", "skills/extraRoots/set"):
        send(id=request["id"], result={})
    elif method == "account/rateLimits/read":
        send(id=request["id"], result={"rateLimits": {
            "limitId": "codex", "planType": "plus", "primary": {
                "usedPercent": 42, "resetsAt": 1795275000, "windowDurationMins": 300
            }
        }})
    elif method == "thread/start":
        send(id=request["id"], result={"thread": {"id": "thread-1"}})
    elif method == "turn/start":
        send(id=request["id"], result={"turn": {"id": "turn-1"}})
        tokens = {"inputTokens": 10, "outputTokens": 5, "totalTokens": 15,
                  "cachedInputTokens": 6, "cacheWriteInputTokens": 0, "reasoningOutputTokens": 2}
        send(method="thread/tokenUsage/updated", params={
            "threadId": "thread-1", "turnId": "turn-1",
            "tokenUsage": {"last": tokens, "total": tokens, "modelContextWindow": 100},
        })
        send(method="turn/completed", params={"turn": {"id": "turn-1", "status": "completed"}})
        break
"#,
    )
    .unwrap();
    fs::set_permissions(&fake_codex, fs::Permissions::from_mode(0o700)).unwrap();
    let env = [("DEVCROFT_NEXT_CODEX_BIN", fake_codex.to_str().unwrap())];
    let (child, client) = fixture.start_and_connect_with_env(&env).await;
    let _child = ChildGuard(Some(child));
    let mut profiles = client.profile_service();
    let profile = profiles
        .upsert_profile(UpsertProfileRequest {
            command_id: "usage-profile".into(),
            name: "Usage accounts".into(),
            provider_instances: ["Codex Used", "Codex Idle"]
                .into_iter()
                .map(|name| ProviderInstanceInput {
                    provider: ProviderKind::Codex as i32,
                    display_name: name.into(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let used_id = profile
        .provider_instances
        .iter()
        .find(|item| item.display_name == "Codex Used")
        .unwrap()
        .provider_instance_id
        .clone();
    let request = GetUsageSummaryRequest {
        profile_id: profile.profile_id.clone(),
    };
    let before = profiles
        .get_usage_summary(request.clone())
        .await
        .unwrap()
        .into_inner();
    assert_eq!(before.entries.len(), 2);
    assert!(before.entries.iter().all(|entry| entry.status == "pending"));

    let workspace = client
        .workspace_service()
        .create_workspace(CreateWorkspaceRequest {
            command_id: "usage-workspace".into(),
            profile_id: profile.profile_id,
            name: "Usage test".into(),
            clone_urls: repos,
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner()
        .summary
        .unwrap()
        .workspace_id;
    let mut threads = client.thread_service();
    let chat = threads
        .create_conversation(CreateConversationRequest {
            command_id: "usage-chat".into(),
            workspace_id: workspace.clone(),
            kind: ConversationKind::WorkspaceChat as i32,
            provider_instance_id: used_id.clone(),
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner()
        .summary
        .unwrap()
        .conversation_id;
    let attempt = threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "usage-turn".into(),
            workspace_id: workspace.clone(),
            conversation_id: chat.clone(),
            provider_instance_id: used_id.clone(),
            prompt: "Record the test turn".into(),
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner()
        .attempt
        .unwrap();
    wait_grpc_attempt_status(
        &client,
        &workspace,
        &chat,
        &attempt.attempt_id,
        AttemptStatus::Completed,
    )
    .await;

    stop_async(&fixture.paths()).await.unwrap();
    let (child, client) = fixture.start_and_connect().await;
    let _child = ChildGuard(Some(child));
    let after = client
        .profile_service()
        .get_usage_summary(request.clone())
        .await
        .unwrap()
        .into_inner();
    assert_eq!(after.profile_id, request.profile_id);
    let used = after
        .entries
        .iter()
        .find(|entry| entry.provider_instance_id == used_id)
        .unwrap();
    assert_eq!(used.status, "observed");
    assert!(used.updated_at_ms > 0);
    let snapshot: serde_json::Value = serde_json::from_str(&used.summary_json).unwrap();
    assert_eq!(snapshot["plan"], "plus");
    assert_eq!(snapshot["windows"][0]["usedPercent"], 42.0);
    assert_eq!(snapshot["turn"]["totalTokens"], 15);
    let conversation = client
        .thread_service()
        .get_conversation(GetConversationRequest {
            workspace_id: workspace,
            conversation_id: chat,
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let stored = conversation
        .attempts
        .iter()
        .find(|row| row.attempt_id == attempt.attempt_id)
        .unwrap();
    let details: serde_json::Value =
        serde_json::from_str(stored.usage_json.as_deref().unwrap()).unwrap();
    assert_eq!(details["turn"]["cachedReadTokens"], 6);
    assert_eq!(details["turn"]["cachedWriteTokens"], 0);
    assert_eq!(details["turn"]["thinkingTokens"], 2);
    assert_eq!(details["context"]["usedTokens"], 15);
    assert_eq!(details["context"]["capacityTokens"], 100);
    assert!(details.get("windows").is_none());
    let idle = after
        .entries
        .iter()
        .find(|entry| entry.provider_instance_id != used_id)
        .unwrap();
    assert_eq!(idle.status, "pending");
    assert!(idle.summary_json.is_empty());
    stop_async(&fixture.paths()).await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn grpc_orchestrator_handoff_and_session_coverage_exclude_later_queued_prompts() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = GrpcFixture::new(None);
    let (source_paths, _) = fixture.seed_git_repos(&["api", "client", "shared"]);
    let codex_home = fixture._temp.path().join("codex-home-handoff");
    fs::create_dir_all(&codex_home).unwrap();
    let log_file = fixture._temp.path().join("fake-codex-handoff.jsonl");
    let fake_codex = fixture._temp.path().join("fake-codex-handoff.py");

    let script = format!(
        r#"#!/usr/bin/env python3
import json, os, sys

log_path = {log_path:?}

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def append_log(entry):
    with open(log_path, "a") as f:
        f.write(json.dumps(entry) + "\n")

thread_method = None
dev_instructions = None
resumed_from = None
thread_id = f"thr-{{os.getpid()}}"

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    mid = msg.get("id")
    method = msg.get("method")
    params = msg.get("params") or {{}}
    if method == "initialize":
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"serverInfo": {{"name": "fake-codex-handoff"}}}}}})
    elif method == "skills/extraRoots/set":
        send({{"jsonrpc": "2.0", "id": mid, "result": {{}}}})
    elif method == "thread/start":
        thread_method = "thread/start"
        dev_instructions = params.get("developerInstructions") or ""
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"thread": {{"id": thread_id}}}}}})
    elif method == "thread/resume":
        thread_method = "thread/resume"
        dev_instructions = params.get("developerInstructions") or ""
        resumed_from = params.get("threadId")
        if os.path.basename(os.getcwd()) == "client":
            send({{"jsonrpc": "2.0", "id": mid, "error": {{"code": -32602, "message": "missing rollout"}}}})
            continue
        thread_id = resumed_from or thread_id
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"thread": {{"id": thread_id}}}}}})
    elif method == "turn/start":
        prompt_text = ""
        for item in params.get("input", []):
            if isinstance(item, dict) and item.get("type") == "text":
                prompt_text += item.get("text", "")
        append_log({{
            "thread_method": thread_method,
            "resumed_from": resumed_from,
            "cwd": os.getcwd(),
            "developer_instructions": dev_instructions,
            "prompt": prompt_text,
        }})
        turn_id = f"turn-{{os.getpid()}}"
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"turn": {{"id": turn_id}}}}}})
        send({{"jsonrpc": "2.0", "method": "item/agentMessage/delta", "params": {{"delta": f"REPLY_FOR:{{prompt_text}}"}}}})
        send({{"jsonrpc": "2.0", "method": "turn/completed", "params": {{"turn": {{"id": turn_id, "status": "completed"}}}}}})
        break
"#,
        log_path = log_file.to_string_lossy().as_ref()
    );
    fs::write(&fake_codex, script).unwrap();
    let mut perms = fs::metadata(&fake_codex).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_codex, perms).unwrap();

    let fake_bin_str = fake_codex.to_string_lossy().into_owned();
    let env_vars = [("DEVCROFT_NEXT_CODEX_BIN", fake_bin_str.as_str())];
    let (child, client) = fixture.start_and_connect_with_env(&env_vars).await;
    let _guard = ChildGuard(Some(child));

    let (profile_id, scripted_pi, codex_pi) =
        create_scripted_and_codex_profile(&client, &fixture, &codex_home).await;
    let ws = client
        .workspace_service()
        .create_workspace(CreateWorkspaceRequest {
            command_id: "cmd-rev-ho-ws".to_owned(),
            profile_id,
            name: "Handoff Queue WS".to_owned(),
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
            command_id: "cmd-rev-ho-task".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Queued handoff isolation".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let task_id = task.summary.unwrap().task_id;
    let main_conv = task.main_conversation_id;

    // Create a Scripted child thread that holds `api` write lock while we queue TWO Codex turns
    // (`Prompt A` and `Prompt B`) on `task_main` BEFORE any native session exists!
    let blocker_child = client
        .thread_service()
        .create_conversation(CreateConversationRequest {
            command_id: "cmd-rev-ho-blocker-conv".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            task_id: task_id.clone(),
            parent_conversation_id: main_conv.clone(),
            pull_request_id: String::new(),
            kind: ConversationKind::TaskChild as i32,
            title: "Api lock holder".to_owned(),
            provider_instance_id: scripted_pi.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    let blocker_conv_id = blocker_child.summary.unwrap().conversation_id;

    let hold_spec = serde_json::json!({
        "ack_delay_ms": 5,
        "requests": [{
            "native_request_id": "req-hold-api",
            "kind": "permission",
            "title": "Hold api lock",
            "detail": "hold",
            "options": ["approve"]
        }]
    });
    let mut threads = client.thread_service();
    let hold_enq = threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-rev-ho-hold".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: blocker_conv_id.clone(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted-v1".to_owned(),
            effort: String::new(),
            options_json: hold_spec.to_string(),
            prompt: "Hold api".to_owned(),
            target_repos: vec!["api".to_owned()],
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap()
        .into_inner();
    let hold_att_id = hold_enq.attempt.unwrap().attempt_id;
    let hold_snap = wait_grpc_attempt_status(
        &client,
        &ws_id,
        &blocker_conv_id,
        &hold_att_id,
        AttemptStatus::WaitingForInput,
    )
    .await;
    let hold_rr_id = hold_snap.pending_requests[0].runtime_request_id.clone();

    // Queue Prompt A (target: api) and Prompt B (target: api) on `task_main` while `api` is locked.
    let enq_a = threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-rev-ho-a".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv.clone(),
            provider_instance_id: codex_pi.clone(),
            model: String::new(),
            effort: "low".to_owned(),
            options_json: "{}".to_owned(),
            prompt: "FIRST_QUEUED_PROMPT_A".to_owned(),
            target_repos: vec!["api".to_owned()],
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap()
        .into_inner();
    assert!(enq_a.attempt.is_none());
    let req_a_id = enq_a.work_request.unwrap().request_id;

    let enq_b = threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-rev-ho-b".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv.clone(),
            provider_instance_id: codex_pi.clone(),
            model: String::new(),
            effort: "low".to_owned(),
            options_json: "{}".to_owned(),
            prompt: "SECOND_QUEUED_PROMPT_B".to_owned(),
            target_repos: vec!["api".to_owned()],
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap()
        .into_inner();
    assert!(enq_b.attempt.is_none());
    let req_b_id = enq_b.work_request.unwrap().request_id;

    // Also queue Prompt C (different cwd: `client`) AND Prompt D (`client`) right behind B so
    // when C runs on a fresh `client` native session with handoff, Prompt D is ALSO excluded!
    let enq_c = threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-rev-ho-c".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv.clone(),
            provider_instance_id: codex_pi.clone(),
            model: String::new(),
            effort: "low".to_owned(),
            options_json: "{}".to_owned(),
            prompt: "THIRD_QUEUED_PROMPT_C".to_owned(),
            target_repos: vec!["client".to_owned()],
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap()
        .into_inner();
    assert!(enq_c.attempt.is_none());

    let enq_d = threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-rev-ho-d".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv.clone(),
            provider_instance_id: codex_pi,
            model: String::new(),
            effort: "low".to_owned(),
            options_json: "{}".to_owned(),
            prompt: "FOURTH_QUEUED_PROMPT_D".to_owned(),
            target_repos: vec!["client".to_owned()],
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap()
        .into_inner();
    assert!(enq_d.attempt.is_none());
    let req_d_id = enq_d.work_request.unwrap().request_id;

    // Release the child's lock on `api` -> A, B, C, D execute strictly in order!
    threads
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-rev-ho-release".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: hold_rr_id,
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();

    wait_grpc_request_status(
        &client,
        &ws_id,
        &main_conv,
        &req_a_id,
        WorkRequestStatus::Completed,
    )
    .await;
    wait_grpc_request_status(
        &client,
        &ws_id,
        &main_conv,
        &req_b_id,
        WorkRequestStatus::Completed,
    )
    .await;
    wait_grpc_request_status(
        &client,
        &ws_id,
        &main_conv,
        &req_d_id,
        WorkRequestStatus::Completed,
    )
    .await;

    let entries: Vec<serde_json::Value> = fs::read_to_string(&log_file)
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(entries.len(), 4);

    // Turn 1 (Prompt A on `api`): fresh `thread/start`, MUST NOT leak B, C, or D in handoff!
    assert_eq!(entries[0]["thread_method"], "thread/start");
    assert_eq!(entries[0]["prompt"], "FIRST_QUEUED_PROMPT_A");
    let dev_a = entries[0]["developer_instructions"].as_str().unwrap();
    assert!(
        !dev_a.contains("SECOND_QUEUED_PROMPT_B"),
        "Prompt A handoff leaked later queued Prompt B: {dev_a}"
    );
    assert!(!dev_a.contains("THIRD_QUEUED_PROMPT_C"));
    assert!(!dev_a.contains("FOURTH_QUEUED_PROMPT_D"));

    // Turn 2 (Prompt B on same `api` cwd): MUST reuse A's native session via `thread/resume`
    // (proving queued C & D did NOT poison `latest_prior_seq` coverage check!).
    assert_eq!(entries[1]["thread_method"], "thread/resume");
    assert_eq!(entries[1]["prompt"], "SECOND_QUEUED_PROMPT_B");
    assert!(
        !entries[1]["developer_instructions"]
            .as_str()
            .unwrap()
            .contains("FIRST_QUEUED_PROMPT_A")
    );

    // Turn 3 (Prompt C on new `client` cwd): fresh `thread/start` with handoff of A & B,
    // MUST NOT leak still-queued Prompt D!
    assert_eq!(entries[2]["thread_method"], "thread/start");
    assert_eq!(entries[2]["prompt"], "THIRD_QUEUED_PROMPT_C");
    let dev_c = entries[2]["developer_instructions"].as_str().unwrap();
    assert!(dev_c.contains("FIRST_QUEUED_PROMPT_A"));
    assert!(dev_c.contains("REPLY_FOR:FIRST_QUEUED_PROMPT_A"));
    assert!(dev_c.contains("SECOND_QUEUED_PROMPT_B"));
    assert!(dev_c.contains("REPLY_FOR:SECOND_QUEUED_PROMPT_B"));
    assert!(
        !dev_c.contains("FOURTH_QUEUED_PROMPT_D"),
        "Prompt C handoff leaked later queued Prompt D: {dev_c}"
    );

    // Turn 4 (Prompt D on same `client` cwd): resume is rejected, so a fresh thread gets the handoff.
    assert!(entries[3]["resumed_from"].is_string());
    assert_eq!(entries[3]["thread_method"], "thread/start");
    assert_eq!(entries[3]["prompt"], "FOURTH_QUEUED_PROMPT_D");
    let dev_d = entries[3]["developer_instructions"].as_str().unwrap();
    assert!(dev_d.contains("THIRD_QUEUED_PROMPT_C"));
    assert!(dev_d.contains("REPLY_FOR:THIRD_QUEUED_PROMPT_C"));
    assert!(!dev_d.contains("FOURTH_QUEUED_PROMPT_D"));

    stop_async(&fixture.paths()).await.unwrap();
}

#[tokio::test]
async fn grpc_workspace_chat_codex_mcp_exploration_and_delayed_call_rejection() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = GrpcFixture::new(None);
    let (source_paths, _) = fixture.seed_git_repos(&["api", "web", "shared"]);
    let api_src = PathBuf::from(&source_paths[0]);

    // Add a feature branch in upstream `api` for Codex MCP `checkout_ref`.
    let run_git = |dir: &Path, args: &[&str]| -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .env("GIT_AUTHOR_NAME", "Test User")
            .env("GIT_AUTHOR_EMAIL", "test@devcroft.local")
            .env("GIT_COMMITTER_NAME", "Test User")
            .env("GIT_COMMITTER_EMAIL", "test@devcroft.local")
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    run_git(&api_src, &["checkout", "-b", "feature-mcp"]);
    fs::write(api_src.join("mcp.txt"), "from feature-mcp\n").unwrap();
    run_git(&api_src, &["add", "mcp.txt"]);
    run_git(&api_src, &["commit", "-m", "Add mcp feature"]);
    let feature_mcp_oid = run_git(&api_src, &["rev-parse", "HEAD"]);
    run_git(&api_src, &["checkout", "main"]);

    let codex_home = fixture.root.join("codex-home-mcp");
    fs::create_dir_all(&codex_home).unwrap();
    fs::write(codex_home.join("auth.json"), r#"{"token":"fake"}"#).unwrap();

    let state_file = fixture.root.join("fake-codex-mcp-state.json");
    let log_file = fixture.root.join("fake-codex-mcp-log.jsonl");
    let fake_codex = fixture.root.join("fake-codex-mcp");
    let script = format!(
        r#"#!/usr/bin/env python3
import json, os, sys, urllib.request, urllib.error

STATE_PATH = {state_path:?}
LOG_PATH = {log_path:?}

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def log_entry(entry):
    with open(LOG_PATH, "a") as f:
        f.write(json.dumps(entry) + "\n")

def mcp_call(url, auth_header, payload):
    data = json.dumps(payload).encode("utf-8")
    headers = {{"Content-Type": "application/json"}}
    if auth_header:
        headers["Authorization"] = auth_header
    req = urllib.request.Request(url, data=data, headers=headers, method="POST")
    try:
        with urllib.request.urlopen(req, timeout=5) as resp:
            raw = resp.read().decode("utf-8")
            return resp.status, (json.loads(raw) if raw else None)
    except urllib.error.HTTPError as e:
        raw = e.read().decode("utf-8")
        return e.code, (json.loads(raw) if raw else None)

def publish_artifact(url, auth_header, rpc_id, content, **revision):
    status, body = mcp_call(url, auth_header, {{
        "jsonrpc": "2.0", "id": rpc_id, "method": "tools/call",
        "params": {{"name": "publish_artifact", "arguments": {{
            "title": "Workspace exploration notes", "mime_type": "text/markdown",
            "content": content, **revision,
        }}}},
    }})
    assert status == 200 and not body["result"]["isError"], body
    return body["result"]["structuredContent"]["artifact"]["artifact_id"]

mcp_url = ""
mcp_auth = ""
sandbox = ""
cwd = ""
instructions = ""

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    mid = msg.get("id")
    params = msg.get("params") or {{}}
    if method == "initialize":
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"serverInfo": {{"name": "fake-codex"}}}}}})
    elif method == "skills/extraRoots/set":
        send({{"jsonrpc": "2.0", "id": mid, "result": {{}}}})
    elif method in ("thread/start", "thread/resume"):
        cwd = params.get("cwd", "")
        sandbox = params.get("sandbox", "")
        instructions = params.get("developerInstructions", "")
        cfg = params.get("config") or {{}}
        devcroft = (cfg.get("mcp_servers") or {{}}).get("devcroft") or {{}}
        mcp_url = devcroft.get("url", "")
        mcp_auth = (devcroft.get("http_headers") or {{}}).get("Authorization", "")
        tid = params.get("threadId") or f"thread-{{os.getpid()}}"
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"thread": {{"id": tid}}}}}})
    elif method == "turn/start":
        prompt_text = params["input"][0]["text"]
        turn_id = f"turn-{{os.getpid()}}"
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"turn": {{"id": turn_id}}}}}})

        if prompt_text == "TURN_1_EXPLORE":
            s_init, b_init = mcp_call(mcp_url, mcp_auth, {{"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {{"protocolVersion": "2025-03-26"}}}})
            s_notif, _ = mcp_call(mcp_url, mcp_auth, {{"jsonrpc": "2.0", "method": "notifications/initialized"}})
            s_list, b_list = mcp_call(mcp_url, mcp_auth, {{"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {{}}}})
            artifact_id = publish_artifact(mcp_url, mcp_auth, 7, '# Exploration notes\n')
            with open(STATE_PATH, "w") as f:
                json.dump({{"attempt1_url": mcp_url, "attempt1_auth": mcp_auth, "artifact_id": artifact_id}}, f)
            s_ref, b_ref = mcp_call(mcp_url, mcp_auth, {{"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {{"name": "refresh_repo_index", "arguments": {{"tool_call_id": "codex-idx-1"}}}}}})
            s_co, b_co = mcp_call(mcp_url, mcp_auth, {{"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {{"name": "checkout_ref", "arguments": {{"repo": "api", "ref": "feature-mcp", "tool_call_id": "codex-co-1"}}}}}})
            draft_call = {{"jsonrpc": "2.0", "id": 8, "method": "tools/call", "params": {{"name": "draft_task", "arguments": {{
                "title": "Suggested telemetry", "description": "Record issuance metrics.",
                "artifact_ids": [artifact_id], "tool_call_id": "codex-draft-1",
            }}}}}}
            _, draft = mcp_call(mcp_url, mcp_auth, draft_call)
            _, replay = mcp_call(mcp_url, mcp_auth, draft_call)
            s_ct1, b_ct1 = mcp_call(mcp_url, mcp_auth, {{"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {{"name": "create_task", "arguments": {{"title": "From Codex MCP", "description": "Implement MCP task", "tool_call_id": "codex-ct-1"}}}}}})
            s_ct1_dup, b_ct1_dup = mcp_call(mcp_url, mcp_auth, {{"jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": {{"name": "create_task", "arguments": {{"title": "From Codex MCP", "description": "Implement MCP task", "tool_call_id": "codex-ct-1"}}}}}})
            log_entry({{
                "turn": 1,
                "cwd": cwd,
                "sandbox": sandbox,
                "init_status": s_init,
                "notif_status": s_notif,
                "tool_count": len(b_list["result"]["tools"]),
                "artifact_guidance": "`publish_artifact`" in instructions,
                "draft_guidance": "`draft_task`" in instructions,
                "draft_id": draft["result"]["structuredContent"]["draft_id"],
                "draft_retry_id": replay["result"]["structuredContent"]["draft_id"],
                "artifact_id": artifact_id,
                "refresh_stale": b_ref["result"]["structuredContent"]["stale"],
                "checkout_oid": b_co["result"]["structuredContent"]["head_oid"],
                "task_id": b_ct1["result"]["structuredContent"]["task_id"],
                "task_dup_id": b_ct1_dup["result"]["structuredContent"]["task_id"],
                "task_dup_flag": b_ct1_dup["result"]["structuredContent"]["deduplicated"],
            }})
        elif prompt_text == "TURN_2_DELAYED_CHECK":
            with open(STATE_PATH) as f:
                saved = json.load(f)
            # Replay Attempt 1's old token during Attempt 2 -> MUST be rejected with HTTP 403!
            s_old_co, b_old_co = mcp_call(saved["attempt1_url"], saved["attempt1_auth"], {{"jsonrpc": "2.0", "id": 10, "method": "tools/call", "params": {{"name": "checkout_ref", "arguments": {{"repo": "api", "ref": "feature-mcp"}}}}}})
            s_old_ct, b_old_ct = mcp_call(saved["attempt1_url"], saved["attempt1_auth"], {{"jsonrpc": "2.0", "id": 11, "method": "tools/call", "params": {{"name": "create_task", "arguments": {{"title": "Stale attempt task"}}}}}})
            # Attempt 2's own fresh token MUST succeed!
            s_cur_q, b_cur_q = mcp_call(mcp_url, mcp_auth, {{"jsonrpc": "2.0", "id": 12, "method": "tools/call", "params": {{"name": "query_repo_index", "arguments": {{}}}}}})
            artifact_id = publish_artifact(mcp_url, mcp_auth, 13, '# Updated notes\n',
                                           artifact_id=saved["artifact_id"], expected_rev=1)
            log_entry({{
                "turn": 2,
                "artifact_guidance": "`publish_artifact`" in instructions,
                "artifact_id": artifact_id,
                "old_co_status": s_old_co,
                "old_co_code": b_old_co["error"]["code"],
                "old_ct_status": s_old_ct,
                "old_ct_code": b_old_ct["error"]["code"],
                "cur_q_status": s_cur_q,
                "cur_q_error": b_cur_q["result"]["isError"],
            }})

        send({{"jsonrpc": "2.0", "method": "item/agentMessage/delta", "params": {{"delta": f"DONE:{{prompt_text}}"}}}})
        send({{"jsonrpc": "2.0", "method": "turn/completed", "params": {{"turn": {{"id": turn_id, "status": "completed"}}}}}})
        break
"#,
        state_path = state_file.to_string_lossy().as_ref(),
        log_path = log_file.to_string_lossy().as_ref()
    );
    fs::write(&fake_codex, script).unwrap();
    let mut perms = fs::metadata(&fake_codex).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_codex, perms).unwrap();

    let fake_bin_str = fake_codex.to_string_lossy().into_owned();
    let env_vars = [("DEVCROFT_NEXT_CODEX_BIN", fake_bin_str.as_str())];
    let (child, client) = fixture.start_and_connect_with_env(&env_vars).await;
    let _guard = ChildGuard(Some(child));

    let (profile_id, scripted_pi, codex_pi) =
        create_scripted_and_codex_profile(&client, &fixture, &codex_home).await;
    let ws = client
        .workspace_service()
        .create_workspace(CreateWorkspaceRequest {
            command_id: "cmd-grpc-mcp-ws".to_owned(),
            profile_id,
            name: "gRPC MCP Exploration WS".to_owned(),
            clone_urls: source_paths,
            routing_rules_json: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let ws_id = ws.summary.unwrap().workspace_id;

    let chat = client
        .thread_service()
        .create_conversation(CreateConversationRequest {
            command_id: "cmd-grpc-mcp-chat".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            task_id: String::new(),
            parent_conversation_id: String::new(),
            pull_request_id: String::new(),
            kind: ConversationKind::WorkspaceChat as i32,
            title: "MCP Chat".to_owned(),
            provider_instance_id: codex_pi.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    let chat_id = chat.summary.unwrap().conversation_id;

    // Turn 1: Codex explores via embedded HTTP MCP, switches `api` to `feature-mcp`, and creates a task.
    let enq1 = client
        .thread_service()
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-grpc-mcp-t1".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: chat_id.clone(),
            provider_instance_id: codex_pi.clone(),
            model: String::new(),
            effort: "low".to_owned(),
            options_json: "{}".to_owned(),
            prompt: "TURN_1_EXPLORE".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap()
        .into_inner();
    let req1_id = enq1.work_request.unwrap().request_id;
    let att1_id = enq1.attempt.unwrap().attempt_id;
    wait_grpc_request_status(
        &client,
        &ws_id,
        &chat_id,
        &req1_id,
        WorkRequestStatus::Completed,
    )
    .await;

    // Externally move `<workspace>/repos/api` back to `main` and dirty a file before Turn 2!
    let discovery_api = fixture
        .root
        .join("workspaces")
        .join(&ws_id)
        .join("repos/api");
    run_git(&discovery_api, &["checkout", "main"]);
    let live_main_oid = run_git(&discovery_api, &["rev-parse", "HEAD"]);
    fs::write(discovery_api.join("dirty.txt"), "external dirty\n").unwrap();

    // Turn 2: Fake Codex attempts delayed MCP calls using Attempt 1's old token during Attempt 2.
    let enq2 = client
        .thread_service()
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-grpc-mcp-t2".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: chat_id.clone(),
            provider_instance_id: codex_pi,
            model: String::new(),
            effort: "low".to_owned(),
            options_json: "{}".to_owned(),
            prompt: "TURN_2_DELAYED_CHECK".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap()
        .into_inner();
    let req2_id = enq2.work_request.unwrap().request_id;
    wait_grpc_request_status(
        &client,
        &ws_id,
        &chat_id,
        &req2_id,
        WorkRequestStatus::Completed,
    )
    .await;

    let logs: Vec<serde_json::Value> = fs::read_to_string(&log_file)
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(logs.len(), 2);

    // Verify Turn 1 MCP actions & read-only `<workspace>/repos` cwd.
    let expected_repos_cwd =
        fs::canonicalize(fixture.root.join("workspaces").join(&ws_id).join("repos")).unwrap();
    assert_eq!(
        PathBuf::from(logs[0]["cwd"].as_str().unwrap()),
        expected_repos_cwd
    );
    assert_eq!(logs[0]["sandbox"], "read-only");
    assert_eq!(logs[0]["init_status"], 200);
    assert_eq!(logs[0]["notif_status"], 202);
    assert_eq!(logs[0]["tool_count"], 15);
    assert_eq!(logs[0]["draft_guidance"], true);
    assert_eq!(logs[0]["draft_id"], logs[0]["draft_retry_id"]);
    assert_eq!(logs[0]["refresh_stale"], false);
    assert_eq!(logs[0]["checkout_oid"], feature_mcp_oid);
    assert_eq!(logs[0]["task_id"], logs[0]["task_dup_id"]);
    assert_eq!(logs[0]["task_dup_flag"], true);

    // Verify Turn 2 rejected delayed calls from Attempt 1 with HTTP 403 / JSON-RPC -32001!
    assert_eq!(logs[1]["old_co_status"], 403);
    assert_eq!(logs[1]["old_co_code"], -32001);
    assert_eq!(logs[1]["old_ct_status"], 403);
    assert_eq!(logs[1]["old_ct_code"], -32001);
    assert_eq!(logs[1]["cur_q_status"], 200);
    assert_eq!(logs[1]["cur_q_error"], false);

    // The independently published artifact is visible in the workspace gallery after revision.
    assert_eq!(logs[0]["artifact_guidance"], true);
    assert_eq!(logs[1]["artifact_guidance"], true);
    let mut content = client.content_service();
    let artifacts = content
        .list_artifacts(ListArtifactsRequest {
            workspace_id: ws_id.clone(),
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner()
        .artifacts;
    assert_eq!(artifacts.len(), 1);
    let artifact = &artifacts[0];
    assert_eq!(logs[0]["artifact_id"], artifact.artifact_id);
    assert_eq!(logs[1]["artifact_id"], artifact.artifact_id);
    assert_eq!(artifact.title, "Workspace exploration notes");
    assert_eq!(artifact.created_by_conversation_id, chat_id);
    assert_eq!(artifact.latest_rev, 2);
    let latest = content
        .get_artifact(GetArtifactRequest {
            workspace_id: ws_id.clone(),
            artifact_id: artifact.artifact_id.clone(),
            rev: 2,
        })
        .await
        .unwrap()
        .into_inner()
        .revision
        .unwrap();
    assert_eq!(latest.content, b"# Updated notes\n");
    assert_eq!(latest.author.unwrap().conversation_id, chat_id);

    let snapshot = client
        .thread_service()
        .get_conversation(GetConversationRequest {
            workspace_id: ws_id.clone(),
            conversation_id: chat_id.clone(),
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let publication_history = snapshot.artifact_publications;
    assert_eq!(publication_history.len(), 2);
    for (publication, rev) in publication_history.iter().zip([1, 2]) {
        assert_eq!(publication.artifact_id, artifact.artifact_id);
        assert_eq!(publication.rev, rev);
        assert_eq!(publication.title, artifact.title);
        assert_eq!(publication.mime_type, artifact.mime_type);
    }
    let drafts: Vec<_> = snapshot
        .items
        .iter()
        .filter(|item| item.kind == "task_draft")
        .collect();
    assert_eq!(drafts.len(), 1);
    let draft = drafts[0];
    let draft_meta: serde_json::Value = serde_json::from_str(&draft.metadata_json).unwrap();
    assert_eq!(draft.content, "Suggested telemetry");
    assert!(draft_meta.get("task_id").is_none());
    assert_eq!(draft_meta["artifact_ids"][0], artifact.artifact_id);
    assert_eq!(draft_meta["draft_id"], logs[0]["draft_id"]);
    assert_eq!(draft_meta["description"], "Record issuance metrics.");

    let mut threads = client.thread_service();
    let page_request = GetConversationRequest {
        workspace_id: ws_id.clone(),
        conversation_id: chat_id.clone(),
        limit: 2,
        ..Default::default()
    };
    let recent = threads
        .get_conversation(page_request.clone())
        .await
        .unwrap()
        .into_inner();
    let earlier = threads
        .get_conversation(GetConversationRequest {
            before_item_seq: recent.items[0].item_seq,
            limit: 3,
            ..page_request
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(earlier.artifact_publications, publication_history[..1]);
    assert_eq!(recent.artifact_publications, publication_history[1..]);

    // Accept the draft using its original turn, even after another turn has completed.
    assert_eq!(draft.attempt_id, att1_id);
    let accept = CreateTaskRequest {
        command_id: format!(
            "accept-task-draft:{}",
            draft_meta["draft_id"].as_str().unwrap()
        ),
        workspace_id: ws_id.clone(),
        title: draft.content.clone(),
        source_chat_id: chat_id.clone(),
        source_attempt_id: draft.attempt_id.clone(),
        base_pins: Vec::new(),
        artifact_ids: vec![artifact.artifact_id.clone()],
        description: draft_meta["description"].as_str().unwrap().to_owned(),
    };
    let grpc_task = client
        .workspace_service()
        .create_task(accept.clone())
        .await
        .unwrap()
        .into_inner();
    let created_id = &grpc_task.summary.as_ref().unwrap().task_id;
    let replayed = client
        .workspace_service()
        .create_task(accept)
        .await
        .unwrap()
        .into_inner();
    assert_eq!(&replayed.summary.unwrap().task_id, created_id);
    let refreshed = threads
        .get_conversation(GetConversationRequest {
            workspace_id: ws_id.clone(),
            conversation_id: chat_id.clone(),
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let accepted = refreshed
        .items
        .iter()
        .find(|item| item.item_id == draft.item_id)
        .unwrap();
    let accepted_meta: serde_json::Value = serde_json::from_str(&accepted.metadata_json).unwrap();
    assert_eq!(accepted_meta["task_id"], *created_id);
    let api_repo = grpc_task
        .repos
        .iter()
        .find(|r| r.repo_name == "api")
        .unwrap();
    assert_eq!(api_repo.base_ref, "feature-mcp");
    assert_eq!(api_repo.base_oid, feature_mcp_oid);
    assert_eq!(grpc_task.drift_disclosures.len(), 1);
    let d = &grpc_task.drift_disclosures[0];
    assert_eq!(d.repo_name, "api");
    assert_eq!(d.discussed_oid, feature_mcp_oid);
    assert_eq!(d.live_oid, live_main_oid);
    assert!(d.head_moved);
    assert!(d.has_uncommitted_changes);

    assert_eq!(grpc_task.description, draft_meta["description"]);
    assert_eq!(grpc_task.summary.as_ref().unwrap().user_state, "todo");
    let get_main = GetConversationRequest {
        workspace_id: ws_id.clone(),
        conversation_id: grpc_task.main_conversation_id.clone(),
        ..Default::default()
    };
    let main = threads
        .get_conversation(get_main.clone())
        .await
        .unwrap()
        .into_inner();
    assert!(main.items.is_empty());
    assert!(main.work_requests.is_empty());

    let edited = client
        .workspace_service()
        .update_task_description(UpdateTaskDescriptionRequest {
            command_id: "edit-draft-description".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: created_id.clone(),
            description: "  Implement the revised API  ".to_owned(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(edited.description, "Implement the revised API");
    let start = StartTaskRequest {
        command_id: "start-drafted-task".to_owned(),
        workspace_id: ws_id.clone(),
        conversation_id: grpc_task.main_conversation_id.clone(),
        provider_instance_id: scripted_pi,
        ..Default::default()
    };
    let started = threads
        .start_task(start.clone())
        .await
        .unwrap()
        .into_inner();
    assert_eq!(started.work_request.unwrap().prompt, edited.description);
    assert_eq!(started.user_item.unwrap().content, edited.description);
    assert!(
        threads
            .start_task(start.clone())
            .await
            .unwrap()
            .into_inner()
            .deduplicated
    );
    assert_eq!(
        threads
            .start_task(StartTaskRequest {
                command_id: "start-drafted-task-again".to_owned(),
                ..start
            })
            .await
            .unwrap_err()
            .code(),
        tonic::Code::FailedPrecondition,
    );
    let main = threads
        .get_conversation(get_main)
        .await
        .unwrap()
        .into_inner();
    assert_eq!(main.work_requests.len(), 1);
    let task_after_start = client
        .workspace_service()
        .get_task(GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: created_id.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(task_after_start.summary.unwrap().user_state, "in_progress");
    assert_eq!(task_after_start.description, edited.description);

    // Confirm workspace now has exactly 2 tasks (neither delayed call nor idempotent replay
    // created an extra task) and workspace_chat remains open!
    let ws_after = client
        .workspace_service()
        .get_workspace(GetWorkspaceRequest {
            workspace_id: ws_id,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(ws_after.tasks.len(), 2);
    assert_eq!(ws_after.workspace_chats.len(), 1);

    stop_async(&fixture.paths()).await.unwrap();
}

#[tokio::test]
async fn grpc_artifact_revisions_survive_restart_and_failed_publication() {
    let fixture = GrpcFixture::new(None);
    let (child, client) = fixture.start_and_connect().await;
    let guard = ChildGuard(Some(child));
    let profile_id = create_default_profile(&client, "Artifact Profile").await;
    let (clone_urls, _) = fixture.seed_git_repos(&["api"]);
    let workspace_id = client
        .workspace_service()
        .create_workspace(CreateWorkspaceRequest {
            command_id: "create-artifact-workspace".to_owned(),
            profile_id,
            name: "Artifact Workspace".to_owned(),
            clone_urls,
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner()
        .summary
        .unwrap()
        .workspace_id;
    let mut content = client.content_service();
    let publish = UpsertArtifactRequest {
        command_id: "publish-r1".to_owned(),
        workspace_id: workspace_id.clone(),
        title: "Status".to_owned(),
        mime_type: "text/markdown".to_owned(),
        summary: "Initial".to_owned(),
        content: b"# Initial\n".to_vec(),
        ..Default::default()
    };
    let first = content
        .upsert_artifact(publish.clone())
        .await
        .unwrap()
        .into_inner()
        .revision
        .unwrap();
    assert_eq!(first.rev, 1);
    let change = UpsertArtifactRequest {
        command_id: "publish-r2".to_owned(),
        artifact_id: first.artifact_id.clone(),
        title: "Current status".to_owned(),
        summary: "Update".to_owned(),
        content: b"# Current\n".to_vec(),
        expected_rev: 1,
        ..publish.clone()
    };
    let second = content
        .upsert_artifact(change.clone())
        .await
        .unwrap()
        .into_inner()
        .revision
        .unwrap();
    assert_eq!(second.rev, 2);
    assert_ne!(first.storage_rel_path, second.storage_rel_path);
    let stale = content
        .upsert_artifact(UpsertArtifactRequest {
            command_id: "publish-stale".to_owned(),
            ..change.clone()
        })
        .await
        .unwrap_err();
    assert_eq!(stale.code(), tonic::Code::FailedPrecondition);

    let workspace_dir = fixture.root.join("workspaces").join(&workspace_id);
    let artifact_dir = workspace_dir.join("artifacts").join(&first.artifact_id);
    let db = rusqlite::Connection::open(workspace_dir.join("workspace.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER fail_artifact_revision BEFORE INSERT ON artifact_revisions
         BEGIN SELECT RAISE(ABORT, 'injected artifact commit failure'); END;",
    )
    .unwrap();
    let third = UpsertArtifactRequest {
        command_id: "publish-r3".to_owned(),
        expected_rev: 2,
        content: b"# Next\n".to_vec(),
        ..change
    };
    assert_eq!(
        content
            .upsert_artifact(third.clone())
            .await
            .unwrap_err()
            .code(),
        tonic::Code::Internal
    );
    db.execute_batch("DROP TRIGGER fail_artifact_revision;")
        .unwrap();
    drop(db);
    assert_eq!(fs::read_dir(&artifact_dir).unwrap().count(), 3);
    let staging = artifact_dir.join(".stage-interrupted");
    fs::create_dir(&staging).unwrap();
    fs::write(staging.join("body"), b"partial").unwrap();
    drop(guard);

    let (child, client) = fixture.start_and_connect().await;
    let _guard = ChildGuard(Some(child));
    let mut content = client.content_service();
    assert_eq!(fs::read_dir(&artifact_dir).unwrap().count(), 2);
    let request = GetArtifactRequest {
        workspace_id: workspace_id.clone(),
        artifact_id: first.artifact_id.clone(),
        rev: 1,
    };
    let reopened = content
        .get_artifact(request.clone())
        .await
        .unwrap()
        .into_inner();
    assert_eq!(reopened.revision.unwrap(), first);
    assert_eq!(reopened.artifact.unwrap().latest_rev, 2);
    let latest = content
        .get_artifact(GetArtifactRequest {
            rev: 0,
            ..request.clone()
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(latest.revision.unwrap(), second);
    let listed = content
        .list_artifacts(ListArtifactsRequest {
            workspace_id: workspace_id.clone(),
            task_id: String::new(),
            include_archived: false,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(listed.artifacts, vec![latest.artifact.unwrap()]);

    let replayed = content
        .upsert_artifact(publish.clone())
        .await
        .unwrap()
        .into_inner();
    assert_eq!(replayed.revision.unwrap(), first);
    let conflict = content
        .upsert_artifact(UpsertArtifactRequest {
            content: b"different content".to_vec(),
            ..publish
        })
        .await
        .unwrap_err();
    assert_eq!(conflict.code(), tonic::Code::InvalidArgument);
    let retried = content
        .upsert_artifact(third)
        .await
        .unwrap()
        .into_inner()
        .revision
        .unwrap();
    assert_eq!(retried.rev, 3);
    assert_eq!(retried.content, b"# Next\n");

    let body_path = workspace_dir.join(&first.storage_rel_path);
    let original = body_path.with_file_name("original-body");
    fs::rename(&body_path, &original).unwrap();
    let outside = fixture._temp.path().join("outside-artifact");
    fs::write(&outside, b"outside artifact storage").unwrap();
    std::os::unix::fs::symlink(&outside, &body_path).unwrap();
    let symlink = content.get_artifact(request).await.unwrap_err();
    assert_eq!(symlink.code(), tonic::Code::InvalidArgument);
    fs::remove_file(&body_path).unwrap();
    fs::rename(&original, &body_path).unwrap();
    assert_eq!(fs::read(&body_path).unwrap(), first.content);

    let invalid_body = content
        .upsert_artifact(UpsertArtifactRequest {
            command_id: "invalid-body".to_owned(),
            workspace_id,
            title: "Invalid body".to_owned(),
            mime_type: "text/markdown".to_owned(),
            content: vec![0xff],
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert_eq!(invalid_body.code(), tonic::Code::InvalidArgument);
}

#[tokio::test]
async fn grpc_artifact_history_and_archive_survive_restart() {
    let fixture = GrpcFixture::new(None);
    let (child, client) = fixture.start_and_connect().await;
    let guard = ChildGuard(Some(child));
    let profile_id = create_default_profile(&client, "Archive Profile").await;
    let (clone_urls, _) = fixture.seed_git_repos(&["api"]);
    let workspace_id = client
        .workspace_service()
        .create_workspace(CreateWorkspaceRequest {
            command_id: "create-archive-workspace".to_owned(),
            profile_id,
            name: "Archive Workspace".to_owned(),
            clone_urls,
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner()
        .summary
        .unwrap()
        .workspace_id;
    let mut content = client.content_service();
    let publish = UpsertArtifactRequest {
        command_id: "publish-original".to_owned(),
        workspace_id: workspace_id.clone(),
        title: "Status".to_owned(),
        mime_type: "text/markdown".to_owned(),
        summary: "Initial".to_owned(),
        content: b"# Initial\n".to_vec(),
        ..Default::default()
    };
    let first = content
        .upsert_artifact(publish.clone())
        .await
        .unwrap()
        .into_inner()
        .revision
        .unwrap();
    let second = content
        .upsert_artifact(UpsertArtifactRequest {
            command_id: "publish-update".to_owned(),
            artifact_id: first.artifact_id.clone(),
            summary: "Update".to_owned(),
            content: b"# Current\n".to_vec(),
            expected_rev: first.rev,
            ..publish.clone()
        })
        .await
        .unwrap()
        .into_inner()
        .revision
        .unwrap();
    drop(guard);

    let db_path = fixture
        .root
        .join("workspaces")
        .join(&workspace_id)
        .join("workspace.db");
    // Retain the published revisions while recreating the schema the previous host wrote.
    rusqlite::Connection::open(&db_path)
        .unwrap()
        .execute_batch(
            "BEGIN;
             DROP TABLE artifact_revision_assets;
             ALTER TABLE artifact_revisions DROP COLUMN author_kind;
             ALTER TABLE artifact_revisions DROP COLUMN author_conversation_id;
             ALTER TABLE artifact_revisions DROP COLUMN author_attempt_id;
             ALTER TABLE artifacts DROP COLUMN archived_at_ms;
             DELETE FROM schema_migrations WHERE version IN (2, 3);
             COMMIT;",
        )
        .unwrap();

    let (child, client) = fixture.start_and_connect().await;
    let guard = ChildGuard(Some(child));
    let mut content = client.content_service();
    let listing = ListArtifactsRequest {
        workspace_id: workspace_id.clone(),
        ..Default::default()
    };
    let visible = content
        .list_artifacts(listing.clone())
        .await
        .unwrap()
        .into_inner()
        .artifacts;
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].archived_at_ms, None);
    let history = ListArtifactRevisionsRequest {
        workspace_id: workspace_id.clone(),
        artifact_id: first.artifact_id.clone(),
    };
    let legacy_author = ArtifactRevisionAuthor {
        kind: "unknown".to_owned(),
        ..Default::default()
    };
    let expected_history: Vec<_> = [&second, &first]
        .into_iter()
        .map(|revision| ArtifactRevisionSummary {
            rev: revision.rev,
            summary: revision.summary.clone(),
            created_at_ms: revision.created_at_ms,
            author: Some(legacy_author.clone()),
        })
        .collect();
    assert_eq!(
        content
            .list_artifact_revisions(history.clone())
            .await
            .unwrap()
            .into_inner()
            .revisions,
        expected_history
    );
    let request = ArchiveArtifactRequest {
        command_id: "archive-status".to_owned(),
        workspace_id: workspace_id.clone(),
        artifact_id: first.artifact_id.clone(),
    };
    let archived = content
        .archive_artifact(request.clone())
        .await
        .unwrap()
        .into_inner();
    assert!(archived.archived_at_ms.is_some());
    assert_eq!(archived.latest_rev, second.rev);
    assert!(
        content
            .list_artifacts(listing.clone())
            .await
            .unwrap()
            .into_inner()
            .artifacts
            .is_empty()
    );
    let second_archive = ArchiveArtifactRequest {
        command_id: "archive-status-again".to_owned(),
        ..request.clone()
    };
    assert_eq!(
        content
            .archive_artifact(second_archive)
            .await
            .unwrap()
            .into_inner(),
        archived
    );
    let db = rusqlite::Connection::open(&db_path).unwrap();
    let event_count: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM stream_events WHERE kind = 'artifact_archived'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(event_count, 1);
    drop(db);
    drop(guard);

    let (child, client) = fixture.start_and_connect().await;
    let _guard = ChildGuard(Some(child));
    let mut content = client.content_service();
    assert_eq!(
        content
            .archive_artifact(request)
            .await
            .unwrap()
            .into_inner(),
        archived
    );
    assert!(
        content
            .list_artifacts(listing.clone())
            .await
            .unwrap()
            .into_inner()
            .artifacts
            .is_empty()
    );
    assert_eq!(
        content
            .list_artifacts(ListArtifactsRequest {
                include_archived: true,
                ..listing
            })
            .await
            .unwrap()
            .into_inner()
            .artifacts,
        vec![archived.clone()]
    );
    assert_eq!(
        content
            .list_artifact_revisions(history)
            .await
            .unwrap()
            .into_inner()
            .revisions,
        expected_history
    );
    for mut revision in [first, second] {
        revision.author = Some(legacy_author.clone());
        let reopened = content
            .get_artifact(GetArtifactRequest {
                workspace_id: workspace_id.clone(),
                artifact_id: revision.artifact_id.clone(),
                rev: revision.rev,
            })
            .await
            .unwrap()
            .into_inner();
        assert_eq!(reopened.artifact.unwrap(), archived);
        assert_eq!(reopened.revision.unwrap(), revision);
    }
}

#[tokio::test]
async fn grpc_artifact_anchors_are_validated_persisted_and_dispatched() {
    let fixture = GrpcFixture::new(None);
    let (child, client) = fixture.start_and_connect().await;
    let _guard = ChildGuard(Some(child));
    let profile = client
        .profile_service()
        .upsert_profile(UpsertProfileRequest {
            command_id: "anchor-profile".to_owned(),
            name: "Anchor fixture".to_owned(),
            provider_instances: vec![ProviderInstanceInput {
                provider: ProviderKind::Scripted as i32,
                display_name: "Scripted".to_owned(),
                ..Default::default()
            }],
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let provider_id = profile.provider_instances[0].provider_instance_id.clone();
    let (clone_urls, _) = fixture.seed_git_repos(&["api"]);
    let ws = client
        .workspace_service()
        .create_workspace(CreateWorkspaceRequest {
            command_id: "anchor-workspace".to_owned(),
            profile_id: profile.profile_id,
            name: "Anchor fixture".to_owned(),
            clone_urls,
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner()
        .summary
        .unwrap()
        .workspace_id;
    let mut content = client.content_service();
    let original = UpsertArtifactRequest {
        command_id: "anchor-artifact-1".to_owned(),
        workspace_id: ws.clone(),
        title: "Canary notes".to_owned(),
        mime_type: "text/markdown".to_owned(),
        content: "🧪 café original".as_bytes().to_vec(),
        ..Default::default()
    };
    let artifact_id = content
        .upsert_artifact(original.clone())
        .await
        .unwrap()
        .into_inner()
        .artifact
        .unwrap()
        .artifact_id;
    content
        .upsert_artifact(UpsertArtifactRequest {
            command_id: "anchor-artifact-2".to_owned(),
            artifact_id: artifact_id.clone(),
            expected_rev: 1,
            content: "Revised instructions".as_bytes().to_vec(),
            ..original
        })
        .await
        .unwrap();
    let mut threads = client.thread_service();
    let conversation_id = threads
        .create_conversation(CreateConversationRequest {
            command_id: "anchor-chat".to_owned(),
            workspace_id: ws.clone(),
            kind: ConversationKind::WorkspaceChat as i32,
            title: "Anchor test".to_owned(),
            provider_instance_id: provider_id,
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner()
        .summary
        .unwrap()
        .conversation_id;
    let quote = "café original";
    let start = "🧪 ".len();
    let anchors = serde_json::json!([{
        "kind": "artifact",
        "artifact_id": artifact_id,
        "rev": 1,
        "selection": {"kind": "markdown", "start": start, "end": start + quote.len(), "quote": quote},
    }]);
    let request = EnqueueWorkRequest {
        command_id: "anchor-enqueue".to_owned(),
        workspace_id: ws.clone(),
        conversation_id: conversation_id.clone(),
        prompt: "Explain this passage".to_owned(),
        anchors_json: anchors.to_string(),
        ..Default::default()
    };
    let mut invalid = anchors.clone();
    invalid[0]["rev"] = 2.into();
    assert_eq!(
        threads
            .enqueue_work(EnqueueWorkRequest {
                anchors_json: invalid.to_string(),
                ..request.clone()
            })
            .await
            .unwrap_err()
            .code(),
        tonic::Code::InvalidArgument,
    );
    invalid[0]["rev"] = 1.into();
    invalid[0]["selection"]["start"] = 1.into();
    invalid[0]["selection"]["end"] = (1 + quote.len()).into();
    assert_eq!(
        threads
            .enqueue_work(EnqueueWorkRequest {
                anchors_json: invalid.to_string(),
                ..request.clone()
            })
            .await
            .unwrap_err()
            .code(),
        tonic::Code::InvalidArgument,
    );

    let result = threads
        .enqueue_work(request.clone())
        .await
        .unwrap()
        .into_inner();
    let replay = threads.enqueue_work(request).await.unwrap().into_inner();
    assert_eq!(
        replay.work_request.as_ref().unwrap().request_id,
        result.work_request.as_ref().unwrap().request_id
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&result.work_request.unwrap().anchors_json)
            .unwrap(),
        anchors,
    );
    let user_item = result.user_item.unwrap();
    assert_eq!(user_item.content, "Explain this passage");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&user_item.anchors_json).unwrap(),
        anchors
    );

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let snapshot = threads
            .get_conversation(GetConversationRequest {
                workspace_id: ws.clone(),
                conversation_id: conversation_id.clone(),
                limit: 100,
                ..Default::default()
            })
            .await
            .unwrap()
            .into_inner();
        assert_eq!(snapshot.work_requests.len(), 1);
        if snapshot
            .items
            .iter()
            .any(|item| item.content.contains("Read-only analysis for:"))
        {
            assert!(
                snapshot
                    .items
                    .iter()
                    .any(|item| item.content.contains(quote)
                        && item.content.contains("exact revisions")
                        && item.content.contains(&artifact_id))
            );
            break;
        }
        assert!(
            Instant::now() < deadline,
            "provider did not receive the attached quote"
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}

#[tokio::test]
async fn grpc_artifact_asset_transfer_is_bounded_and_revision_scoped() {
    let fixture = GrpcFixture::new(None);
    let (child, client) = fixture.start_and_connect().await;
    let guard = ChildGuard(Some(child));
    let profile_id = create_default_profile(&client, "Asset Profile").await;
    let (clone_urls, _) = fixture.seed_git_repos(&["api"]);
    let workspace_id = client
        .workspace_service()
        .create_workspace(CreateWorkspaceRequest {
            command_id: "create-asset-workspace".to_owned(),
            profile_id,
            name: "Asset Workspace".to_owned(),
            clone_urls,
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner()
        .summary
        .unwrap()
        .workspace_id;
    let mut content = client.content_service();
    let publish = UpsertArtifactRequest {
        command_id: "publish-assets".to_owned(),
        workspace_id: workspace_id.clone(),
        title: "Status".to_owned(),
        mime_type: "text/html".to_owned(),
        content: b"<img src='images/status.png'>".to_vec(),
        ..Default::default()
    };
    let large = vec![b'x'; 2 * 1024 * 1024];
    let asset = ArtifactAsset {
        logical_path: "images/status.png".to_owned(),
        mime_type: "image/png".to_owned(),
        size_bytes: large.len() as u32,
    };
    let other = ArtifactAsset {
        logical_path: "images/detail.png".to_owned(),
        ..asset.clone()
    };
    let css = ArtifactAsset {
        logical_path: "main.css".to_owned(),
        mime_type: "text/css".to_owned(),
        size_bytes: 1,
    };
    let upload = |request, assets| ArtifactUploadPart {
        part: Some(UploadPart::Header(ArtifactUploadHeader {
            artifact: Some(request),
            assets,
        })),
    };
    let chunk = |bytes: &[u8]| ArtifactUploadPart {
        part: Some(UploadPart::Chunk(bytes.to_vec())),
    };
    let manifest = vec![asset.clone(), other.clone(), css.clone()];
    let mut parts = vec![upload(publish.clone(), manifest)];
    parts.extend(large.chunks(256 * 1024).map(chunk));
    parts.extend(large.chunks(256 * 1024).map(chunk));
    parts.push(chunk(b" "));
    let first = content
        .upsert_artifact_with_assets(tokio_stream::iter(parts.clone()))
        .await
        .unwrap()
        .into_inner()
        .revision
        .unwrap();
    assert_eq!(first.assets, vec![other, asset.clone(), css]);
    assert_eq!(first.author.as_ref().unwrap().kind, "user");
    assert_eq!(
        content
            .upsert_artifact_with_assets(tokio_stream::iter(parts))
            .await
            .unwrap()
            .into_inner()
            .revision
            .unwrap(),
        first
    );

    let update = UpsertArtifactRequest {
        command_id: "update-assets".to_owned(),
        artifact_id: first.artifact_id.clone(),
        expected_rev: first.rev,
        content: b"<p>Next revision</p>".to_vec(),
        ..publish
    };
    let latest = GetArtifactRequest {
        workspace_id: workspace_id.clone(),
        artifact_id: first.artifact_id.clone(),
        rev: 0,
    };
    for invalid_manifest in [
        vec![ArtifactAsset {
            logical_path: "images/../main.png".to_owned(),
            ..asset.clone()
        }],
        vec![ArtifactAsset {
            mime_type: "text/html".to_owned(),
            ..asset.clone()
        }],
        vec![ArtifactAsset {
            size_bytes: asset.size_bytes + 1,
            ..asset.clone()
        }],
        vec![
            asset.clone(),
            ArtifactAsset {
                logical_path: "IMAGES/STATUS.PNG".to_owned(),
                ..asset.clone()
            },
        ],
        vec![asset.clone()],
    ] {
        let partial = vec![
            upload(update.clone(), invalid_manifest),
            chunk(b"incomplete"),
        ];
        assert_eq!(
            content
                .upsert_artifact_with_assets(tokio_stream::iter(partial))
                .await
                .unwrap_err()
                .code(),
            tonic::Code::InvalidArgument
        );
    }
    assert_eq!(
        content
            .get_artifact(latest.clone())
            .await
            .unwrap()
            .into_inner()
            .revision
            .unwrap(),
        first
    );
    let read = GetArtifactAssetRequest {
        workspace_id,
        artifact_id: first.artifact_id.clone(),
        rev: first.rev,
        logical_path: asset.logical_path.clone(),
    };
    assert_eq!(
        content
            .get_artifact_asset(GetArtifactAssetRequest {
                rev: 0,
                ..read.clone()
            })
            .await
            .unwrap_err()
            .code(),
        tonic::Code::InvalidArgument
    );
    let second = content
        .upsert_artifact(update)
        .await
        .unwrap()
        .into_inner()
        .revision
        .unwrap();
    assert_eq!(second.rev, first.rev + 1);
    assert!(second.assets.is_empty());
    drop(guard);

    let (child, client) = fixture.start_and_connect().await;
    let _guard = ChildGuard(Some(child));
    let mut content = client.content_service();
    let stored = content
        .get_artifact_asset(read.clone())
        .await
        .unwrap()
        .into_inner();
    assert_eq!(stored.asset.unwrap(), asset);
    assert_eq!(stored.content, large);
    assert_eq!(
        content
            .get_artifact_asset(GetArtifactAssetRequest {
                rev: second.rev,
                ..read.clone()
            })
            .await
            .unwrap_err()
            .code(),
        tonic::Code::NotFound
    );
    let body = fixture
        .root
        .join("workspaces")
        .join(&read.workspace_id)
        .join(&first.storage_rel_path);
    fs::write(body.with_file_name("unlisted.css"), b"private").unwrap();
    assert_eq!(
        content
            .get_artifact_asset(GetArtifactAssetRequest {
                logical_path: "unlisted.css".to_owned(),
                ..read.clone()
            })
            .await
            .unwrap_err()
            .code(),
        tonic::Code::NotFound
    );
    let stored_asset = body.with_file_name("asset-1");
    fs::remove_file(&stored_asset).unwrap();
    std::os::unix::fs::symlink(body.with_file_name("unlisted.css"), &stored_asset).unwrap();
    assert_eq!(
        content.get_artifact_asset(read).await.unwrap_err().code(),
        tonic::Code::InvalidArgument
    );
}

#[tokio::test]
async fn grpc_artifact_task_links_use_the_same_rules_as_promotion() {
    let fixture = GrpcFixture::new(None);
    let (child, client) = fixture.start_and_connect().await;
    let _guard = ChildGuard(Some(child));
    let profile_id = create_default_profile(&client, "Link Profile").await;
    let (clone_urls, _) = fixture.seed_git_repos(&["api"]);
    let mut workspaces = client.workspace_service();
    let mut content = client.content_service();
    let workspace = |name: &str| CreateWorkspaceRequest {
        command_id: format!("create-{name}"),
        profile_id: profile_id.clone(),
        name: name.to_owned(),
        clone_urls: clone_urls.clone(),
        ..Default::default()
    };
    let workspace_id = workspaces
        .create_workspace(workspace("Artifact Link Workspace"))
        .await
        .unwrap()
        .into_inner()
        .summary
        .unwrap()
        .workspace_id;
    let other_workspace = workspaces
        .create_workspace(workspace("Foreign Artifact Workspace"))
        .await
        .unwrap()
        .into_inner()
        .summary
        .unwrap()
        .workspace_id;
    let publish = |workspace_id: &str| UpsertArtifactRequest {
        command_id: "publish".to_owned(),
        workspace_id: workspace_id.to_owned(),
        title: "Plan".to_owned(),
        mime_type: "text/markdown".to_owned(),
        content: b"# Plan".to_vec(),
        ..Default::default()
    };
    let artifact_id = content
        .upsert_artifact(publish(&workspace_id))
        .await
        .unwrap()
        .into_inner()
        .artifact
        .unwrap()
        .artifact_id;
    let foreign_id = content
        .upsert_artifact(publish(&other_workspace))
        .await
        .unwrap()
        .into_inner()
        .artifact
        .unwrap()
        .artifact_id;
    let promote = CreateTaskRequest {
        command_id: "promote-artifact".to_owned(),
        workspace_id: workspace_id.clone(),
        title: "Implement plan".to_owned(),
        artifact_ids: vec![artifact_id.clone(), artifact_id.clone()],
        ..Default::default()
    };
    let task = workspaces
        .create_task(promote.clone())
        .await
        .unwrap()
        .into_inner();
    assert_eq!(task.artifacts.len(), 1);
    assert_eq!(task.artifacts[0].relation, "consumed");
    let task_id = task.summary.unwrap().task_id;
    let link = LinkTaskArtifactRequest {
        command_id: "link-output".to_owned(),
        workspace_id: workspace_id.clone(),
        task_id: task_id.clone(),
        artifact_id: artifact_id.clone(),
        relation: "produced".to_owned(),
    };
    for command_id in ["link-output", "link-output", "link-output-again"] {
        assert!(
            content
                .link_task_artifact(LinkTaskArtifactRequest {
                    command_id: command_id.to_owned(),
                    ..link.clone()
                })
                .await
                .unwrap()
                .into_inner()
                .linked
        );
    }
    let task = workspaces
        .get_task(GetTaskRequest {
            workspace_id: workspace_id.clone(),
            task_id: task_id.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    let mut relations: Vec<_> = task
        .artifacts
        .iter()
        .map(|artifact| artifact.relation.as_str())
        .collect();
    relations.sort_unstable();
    assert_eq!(relations, ["consumed", "produced"]);
    let list = content
        .list_artifacts(ListArtifactsRequest {
            workspace_id: workspace_id.clone(),
            task_id,
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(list.artifacts.len(), 1);
    assert_eq!(list.artifacts[0].artifact_id, artifact_id);

    for foreign_link in [
        LinkTaskArtifactRequest {
            artifact_id: foreign_id.clone(),
            ..link.clone()
        },
        LinkTaskArtifactRequest {
            workspace_id: other_workspace,
            artifact_id: foreign_id.clone(),
            ..link.clone()
        },
    ] {
        assert_eq!(
            content
                .link_task_artifact(LinkTaskArtifactRequest {
                    command_id: "foreign-link".to_owned(),
                    ..foreign_link
                })
                .await
                .unwrap_err()
                .code(),
            tonic::Code::NotFound
        );
    }
    assert_eq!(
        content
            .link_task_artifact(LinkTaskArtifactRequest {
                relation: "mentioned".to_owned(),
                ..link
            })
            .await
            .unwrap_err()
            .code(),
        tonic::Code::InvalidArgument
    );
    assert_eq!(
        workspaces
            .create_task(CreateTaskRequest {
                command_id: "foreign-promotion".to_owned(),
                artifact_ids: vec![foreign_id],
                ..promote
            })
            .await
            .unwrap_err()
            .code(),
        tonic::Code::NotFound
    );
    assert_eq!(
        workspaces
            .get_workspace(GetWorkspaceRequest { workspace_id })
            .await
            .unwrap()
            .into_inner()
            .tasks
            .len(),
        1
    );
}

#[tokio::test]
async fn grpc_content_service_grouped_diffs_and_dual_scope_terminals() {
    let fixture = GrpcFixture::new(None);
    let (source_paths, _) = fixture.seed_git_repos(&["api", "client", "shared"]);
    let (child, client) = fixture.start_and_connect().await;
    let _guard = ChildGuard(Some(child));

    let profile = client
        .profile_service()
        .upsert_profile(UpsertProfileRequest {
            command_id: "cmd-grpc-26-prof".to_owned(),
            profile_id: String::new(),
            name: "M2.6 Profile".to_owned(),
            gh_config_dir: String::new(),
            use_managed_github_config: false,
            git_author_name: "Dev".to_owned(),
            git_author_email: "dev@example.com".to_owned(),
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
        .await
        .unwrap()
        .into_inner();
    let pi_id = profile.provider_instances[0].provider_instance_id.clone();

    let ws = client
        .workspace_service()
        .create_workspace(CreateWorkspaceRequest {
            command_id: "cmd-grpc-26-ws".to_owned(),
            profile_id: profile.profile_id,
            name: "M2.6 gRPC WS".to_owned(),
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
    let client_id = ws
        .repos
        .iter()
        .find(|r| r.repo_name == "client")
        .unwrap()
        .workspace_repo_id
        .clone();

    let task1 = client
        .workspace_service()
        .create_task(CreateTaskRequest {
            command_id: "cmd-grpc-26-t1".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Task One".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let task1_id = task1.summary.unwrap().task_id;
    let main_conv_id = task1.main_conversation_id;

    let task2 = client
        .workspace_service()
        .create_task(CreateTaskRequest {
            command_id: "cmd-grpc-26-t2".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Task Two".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let task2_id = task2.summary.unwrap().task_id;

    // 1. WorkspaceContentService: ReadFile / SaveFile + idempotency + workspace-root AGENTS.md.
    let mut content = client.content_service();
    let client_readme_ref = WorkspaceFileRef {
        workspace_id: ws_id.clone(),
        scope: FileScope::TaskRepo as i32,
        task_id: task1_id.clone(),
        workspace_repo_id: client_id.clone(),
        rel_path: "README.md".to_owned(),
    };
    let r1 = content
        .read_file(ReadFileRequest {
            file_ref: Some(client_readme_ref.clone()),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(r1.content, b"# client\n");
    assert!(!r1.read_only);

    let s1 = content
        .save_file(SaveFileRequest {
            command_id: "cmd-grpc-26-save-client".to_owned(),
            file_ref: Some(client_readme_ref.clone()),
            content: b"# client\nfrom-editor\n".to_vec(),
            expected_content_sha256: r1.content_sha256.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    assert!(!s1.deduplicated);

    let s1_dup = content
        .save_file(SaveFileRequest {
            command_id: "cmd-grpc-26-save-client".to_owned(),
            file_ref: Some(client_readme_ref),
            content: b"# client\nfrom-editor\n".to_vec(),
            expected_content_sha256: r1.content_sha256,
        })
        .await
        .unwrap()
        .into_inner();
    assert!(s1_dup.deduplicated);
    assert_eq!(s1_dup.content_sha256, s1.content_sha256);

    // 2. Start a scripted attempt locking `api` and pausing on a permission prompt:
    //    Verify `ReadFile` on `api` reports read_only + owner, `SaveFile` returns FailedPrecondition.
    let spec = serde_json::json!({
        "chunks": [{"text": "Editing api", "delay_ms": 5}],
        "requests": [{
            "native_request_id": "perm-grpc-26",
            "kind": "permission",
            "title": "Confirm edit",
            "detail": "Modify api/README.md",
            "options": ["allow"],
            "duplicate_once": false,
            "delay_ms": 5
        }],
        "write_files": [{
            "rel_path": "api/README.md",
            "content": "# api\nagent-edit\n"
        }],
        "post_request_chunks": [{"text": "Done editing api", "delay_ms": 5}]
    });
    let enq = client
        .thread_service()
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-grpc-26-enq".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv_id.clone(),
            provider_instance_id: pi_id,
            model: "scripted-1".to_owned(),
            effort: String::new(),
            options_json: spec.to_string(),
            prompt: "Update api README".to_owned(),
            target_repos: vec!["api".to_owned()],
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap()
        .into_inner();
    let att_id = enq.attempt.unwrap().attempt_id;
    let req_id = enq.work_request.unwrap().request_id;

    let deadline = Instant::now() + Duration::from_secs(5);
    let rr_id = loop {
        let snap = client
            .thread_service()
            .get_conversation(GetConversationRequest {
                workspace_id: ws_id.clone(),
                profile_id: String::new(),
                conversation_id: main_conv_id.clone(),
                before_item_seq: 0,
                limit: 50,
            })
            .await
            .unwrap()
            .into_inner();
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
        tokio::time::sleep(Duration::from_millis(25)).await;
    };

    let api_readme_ref = WorkspaceFileRef {
        workspace_id: ws_id.clone(),
        scope: FileScope::TaskRepo as i32,
        task_id: task1_id.clone(),
        workspace_repo_id: api_id.clone(),
        rel_path: "README.md".to_owned(),
    };
    let locked_read = content
        .read_file(ReadFileRequest {
            file_ref: Some(api_readme_ref.clone()),
        })
        .await
        .unwrap()
        .into_inner();
    assert!(locked_read.read_only);
    assert_eq!(locked_read.locked_by_attempt_id, att_id);
    assert_eq!(locked_read.locked_by_conversation_id, main_conv_id);

    let locked_err = content
        .save_file(SaveFileRequest {
            command_id: "cmd-grpc-26-locked-save".to_owned(),
            file_ref: Some(api_readme_ref.clone()),
            content: b"nope".to_vec(),
            expected_content_sha256: locked_read.content_sha256.clone(),
        })
        .await
        .unwrap_err();
    assert_eq!(locked_err.code(), tonic::Code::FailedPrecondition);
    assert!(locked_err.message().contains("repo_locked_by_agent"));

    // Approve and wait for completion.
    client
        .thread_service()
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-grpc-26-ans".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: rr_id,
            decision: "allow".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_grpc_request_status(
        &client,
        &ws_id,
        &main_conv_id,
        &req_id,
        WorkRequestStatus::Completed,
    )
    .await;

    let unlocked_read = content
        .read_file(ReadFileRequest {
            file_ref: Some(api_readme_ref),
        })
        .await
        .unwrap()
        .into_inner();
    assert!(!unlocked_read.read_only);
    assert_eq!(unlocked_read.content, b"# api\nagent-edit\n");

    // 3. WorkspaceService.GetTaskDiff across all 3 modes over gRPC.
    let mut ws_svc = client.workspace_service();
    let diff_base = ws_svc
        .get_task_diff(GetTaskDiffRequest {
            workspace_id: ws_id.clone(),
            task_id: task1_id.clone(),
            mode: TaskDiffMode::AgainstBase as i32,
            attempt_id: String::new(),
            workspace_repo_id: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let base_names: Vec<&str> = diff_base
        .repos
        .iter()
        .map(|r| r.repo_name.as_str())
        .collect();
    assert_eq!(base_names, vec!["api", "client"]);

    let diff_uncommitted = ws_svc
        .get_task_diff(GetTaskDiffRequest {
            workspace_id: ws_id.clone(),
            task_id: task1_id.clone(),
            mode: TaskDiffMode::Uncommitted as i32,
            attempt_id: String::new(),
            workspace_repo_id: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(diff_uncommitted.repos.len(), 2);

    let diff_cp = ws_svc
        .get_task_diff(GetTaskDiffRequest {
            workspace_id: ws_id.clone(),
            task_id: task1_id.clone(),
            mode: TaskDiffMode::AttemptCheckpoint as i32,
            attempt_id: att_id,
            workspace_repo_id: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(diff_cp.repos.len(), 1);
    assert_eq!(diff_cp.repos[0].repo_name, "api");
    assert!(diff_cp.repos[0].unified_patch.contains("+agent-edit"));

    // 4. Dual-scope TerminalService: workspace_root (`<ws>/repos`) + task_scoped (`<task>/repos`),
    //    ListTerminals filtering across tasks, path-traversal guards, interactive AttachTerminal
    //    input + resize + detach + reconnect snapshot preservation!
    let mut terms = client.terminal_service();

    // Reject path traversal & scope mismatches.
    let bad_repo_err = terms
        .open_terminal(OpenTerminalRequest {
            scope: TerminalScope::WorkspaceRoot as i32,
            workspace_id: ws_id.clone(),
            task_id: String::new(),
            repo_name: "../tasks".to_owned(),
            cwd: String::new(),
            cols: 80,
            rows: 24,
            command: vec!["/bin/sh".to_owned()],
            label: "bad".to_owned(),
        })
        .await
        .unwrap_err();
    assert_eq!(bad_repo_err.code(), tonic::Code::InvalidArgument);

    let bad_scope_err = terms
        .open_terminal(OpenTerminalRequest {
            scope: TerminalScope::WorkspaceRoot as i32,
            workspace_id: ws_id.clone(),
            task_id: task1_id.clone(),
            repo_name: String::new(),
            cwd: String::new(),
            cols: 80,
            rows: 24,
            command: vec!["/bin/sh".to_owned()],
            label: "bad".to_owned(),
        })
        .await
        .unwrap_err();
    assert_eq!(bad_scope_err.code(), tonic::Code::InvalidArgument);

    let bad_task_cwd = terms
        .open_terminal(OpenTerminalRequest {
            scope: TerminalScope::TaskScoped as i32,
            workspace_id: ws_id.clone(),
            task_id: task1_id.clone(),
            repo_name: String::new(),
            cwd: "/tmp".to_owned(),
            cols: 80,
            rows: 24,
            command: vec!["/bin/sh".to_owned()],
            label: "bad".to_owned(),
        })
        .await
        .unwrap_err();
    assert_eq!(bad_task_cwd.code(), tonic::Code::InvalidArgument);

    // Open a workspace-root terminal at `<ws>/repos`, a task1 interactive terminal at
    // `<task1>/repos/api`, and a task2 terminal at `<task2>/repos`.
    let ws_term = terms
        .open_terminal(OpenTerminalRequest {
            scope: TerminalScope::WorkspaceRoot as i32,
            workspace_id: ws_id.clone(),
            task_id: String::new(),
            repo_name: String::new(),
            cwd: String::new(),
            cols: 80,
            rows: 24,
            command: vec!["/bin/sh".to_owned(), "-c".to_owned(), "sleep 30".to_owned()],
            label: "ws-root".to_owned(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(ws_term.scope, TerminalScope::WorkspaceRoot as i32);
    assert!(ws_term.cwd.ends_with("/repos"));
    assert!(ws_term.task_id.is_empty());

    let t1_term = terms
        .open_terminal(OpenTerminalRequest {
            scope: TerminalScope::TaskScoped as i32,
            workspace_id: ws_id.clone(),
            task_id: task1_id.clone(),
            repo_name: "api".to_owned(),
            cwd: String::new(),
            cols: 80,
            rows: 24,
            command: vec!["/bin/sh".to_owned()],
            label: "t1-api".to_owned(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(t1_term.scope, TerminalScope::TaskScoped as i32);
    assert_eq!(t1_term.task_id, task1_id);
    assert_eq!(t1_term.repo_name, "api");
    assert!(
        t1_term
            .cwd
            .ends_with(&format!("/tasks/{task1_id}/repos/api"))
    );

    let t2_term = terms
        .open_terminal(OpenTerminalRequest {
            scope: TerminalScope::TaskScoped as i32,
            workspace_id: ws_id.clone(),
            task_id: task2_id.clone(),
            repo_name: String::new(),
            cwd: String::new(),
            cols: 80,
            rows: 24,
            command: vec!["/bin/sh".to_owned(), "-c".to_owned(), "sleep 30".to_owned()],
            label: "t2-root".to_owned(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(t2_term.scope, TerminalScope::TaskScoped as i32);
    assert!(t2_term.cwd.ends_with(&format!("/tasks/{task2_id}/repos")));

    // ListTerminals filtering: workspace-wide returns all 3 in open order; task1 returns only t1_term.
    let all_ws_terms = terms
        .list_terminals(ListTerminalsRequest {
            workspace_id: ws_id.clone(),
            task_id: String::new(),
        })
        .await
        .unwrap()
        .into_inner()
        .terminals;
    let labels: Vec<&str> = all_ws_terms.iter().map(|t| t.label.as_str()).collect();
    assert_eq!(labels, vec!["ws-root", "t1-api", "t2-root"]);

    let t1_terms = terms
        .list_terminals(ListTerminalsRequest {
            workspace_id: ws_id.clone(),
            task_id: task1_id.clone(),
        })
        .await
        .unwrap()
        .into_inner()
        .terminals;
    assert_eq!(t1_terms.len(), 1);
    assert_eq!(t1_terms[0].terminal_id, t1_term.terminal_id);

    // Attach #1 to t1_term: send interactive command + resize, verify live output, then detach.
    let (in1_tx, in1_rx) = tokio::sync::mpsc::channel::<TerminalInput>(16);
    in1_tx
        .send(TerminalInput {
            payload: Some(InputPayload::Attach(TerminalAttachInit {
                terminal_id: t1_term.terminal_id.clone(),
                cols: 80,
                rows: 24,
            })),
        })
        .await
        .unwrap();
    let mut out1 = terms
        .attach_terminal(tokio_stream::wrappers::ReceiverStream::new(in1_rx))
        .await
        .unwrap()
        .into_inner();
    let first_frame = tokio::time::timeout(Duration::from_secs(3), out1.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(matches!(
        first_frame.payload,
        Some(OutputPayload::Snapshot(_))
    ));

    in1_tx
        .send(TerminalInput {
            payload: Some(InputPayload::Resize(TerminalResize {
                cols: 100,
                rows: 30,
            })),
        })
        .await
        .unwrap();
    in1_tx
        .send(TerminalInput {
            payload: Some(InputPayload::Data(b"echo SNAP_PERSIST_TOKEN_26\n".to_vec())),
        })
        .await
        .unwrap();

    let mut seen1 = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if let Ok(Some(Ok(frame))) =
            tokio::time::timeout(Duration::from_millis(250), out1.next()).await
        {
            if let Some(OutputPayload::Data(bytes)) = frame.payload {
                seen1.extend_from_slice(&bytes);
                if String::from_utf8_lossy(&seen1).contains("SNAP_PERSIST_TOKEN_26") {
                    break;
                }
            }
        }
    }
    assert!(String::from_utf8_lossy(&seen1).contains("SNAP_PERSIST_TOKEN_26"));
    // Detach client #1 without closing the terminal!
    drop(in1_tx);
    drop(out1);

    // Attach #2: host-side `libghostty-vt` snapshot MUST preserve `SNAP_PERSIST_TOKEN_26`,
    // and live input `exit 0` MUST emit `TerminalExit(0)`!
    let (in2_tx, in2_rx) = tokio::sync::mpsc::channel::<TerminalInput>(16);
    in2_tx
        .send(TerminalInput {
            payload: Some(InputPayload::Attach(TerminalAttachInit {
                terminal_id: t1_term.terminal_id.clone(),
                cols: 100,
                rows: 30,
            })),
        })
        .await
        .unwrap();
    let mut out2 = terms
        .attach_terminal(tokio_stream::wrappers::ReceiverStream::new(in2_rx))
        .await
        .unwrap()
        .into_inner();
    let snap2 = tokio::time::timeout(Duration::from_secs(3), out2.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let Some(OutputPayload::Snapshot(snap)) = snap2.payload else {
        panic!("expected initial snapshot on reconnect");
    };
    assert_eq!(snap.cols, 100);
    assert_eq!(snap.rows, 30);
    assert!(
        String::from_utf8_lossy(&snap.vt_bytes).contains("SNAP_PERSIST_TOKEN_26"),
        "reconnected libghostty-vt snapshot must preserve prior output"
    );

    in2_tx
        .send(TerminalInput {
            payload: Some(InputPayload::Data(b"echo BYE_26; exit 0\n".to_vec())),
        })
        .await
        .unwrap();
    let mut seen2 = Vec::new();
    let mut saw_exit = false;
    while let Ok(Some(Ok(frame))) = tokio::time::timeout(Duration::from_secs(3), out2.next()).await
    {
        match frame.payload {
            Some(OutputPayload::Data(bytes)) => seen2.extend_from_slice(&bytes),
            Some(OutputPayload::Exit(exit)) => {
                assert!(exit.has_exit_code);
                assert_eq!(exit.exit_code, 0);
                saw_exit = true;
                break;
            }
            _ => {}
        }
    }
    assert!(saw_exit);
    assert!(String::from_utf8_lossy(&seen2).contains("BYE_26"));

    // Attach #3 to the already-exited terminal: must immediately deliver snapshot + TerminalExit(0)!
    let attach_exited_req = tokio_stream::once(TerminalInput {
        payload: Some(InputPayload::Attach(TerminalAttachInit {
            terminal_id: t1_term.terminal_id.clone(),
            cols: 0,
            rows: 0,
        })),
    });
    let mut out3 = terms
        .attach_terminal(attach_exited_req)
        .await
        .unwrap()
        .into_inner();
    let mut exited_snap = Vec::new();
    let mut exited_code = None;
    while let Ok(Some(Ok(frame))) = tokio::time::timeout(Duration::from_secs(3), out3.next()).await
    {
        match frame.payload {
            Some(OutputPayload::Snapshot(s)) => exited_snap.extend_from_slice(&s.vt_bytes),
            Some(OutputPayload::Exit(e)) => {
                exited_code = Some((e.has_exit_code, e.exit_code));
                break;
            }
            _ => {}
        }
    }
    assert!(String::from_utf8_lossy(&exited_snap).contains("BYE_26"));
    assert_eq!(exited_code, Some((true, 0)));

    // Attach to an unknown terminal_id -> NotFound!
    let missing_attach = terms
        .attach_terminal(tokio_stream::once(TerminalInput {
            payload: Some(InputPayload::Attach(TerminalAttachInit {
                terminal_id: "term-does-not-exist".to_owned(),
                cols: 80,
                rows: 24,
            })),
        }))
        .await
        .unwrap_err();
    assert_eq!(missing_attach.code(), tonic::Code::NotFound);

    // Cleanly close remaining background terminals (plus the already-exited t1_term).
    assert!(
        terms
            .close_terminal(CloseTerminalRequest {
                terminal_id: t1_term.terminal_id,
            })
            .await
            .unwrap()
            .into_inner()
            .closed
    );
    assert!(
        terms
            .close_terminal(CloseTerminalRequest {
                terminal_id: ws_term.terminal_id,
            })
            .await
            .unwrap()
            .into_inner()
            .closed
    );
    assert!(
        terms
            .close_terminal(CloseTerminalRequest {
                terminal_id: t2_term.terminal_id,
            })
            .await
            .unwrap()
            .into_inner()
            .closed
    );

    stop_async(&fixture.paths()).await.unwrap();
}

#[tokio::test]
async fn grpc_list_files_and_workspace_chat_drift_for_slice1_ui() {
    let fixture = GrpcFixture::new(None);
    let (child, client) = fixture.start_and_connect().await;
    let _child = ChildGuard(Some(child));

    let codex_home = fixture.root.join("codex-home-27");
    fs::create_dir_all(&codex_home).unwrap();
    let (profile_id, scripted_pi, _codex_pi) =
        create_scripted_and_codex_profile(&client, &fixture, &codex_home).await;

    let (seed_urls, _) = fixture.seed_git_repos(&["api27", "web27", "shared27"]);

    let ws = client
        .workspace_service()
        .create_workspace(CreateWorkspaceRequest {
            command_id: "cmd-ws-27".to_owned(),
            profile_id: profile_id.clone(),
            name: "slice1-ui-ws".to_owned(),
            clone_urls: seed_urls,
            routing_rules_json: "{}".to_owned(),
        })
        .await
        .unwrap()
        .into_inner();
    let ws_id = ws.summary.unwrap().workspace_id;
    let repo_id = ws
        .repos
        .iter()
        .find(|r| r.repo_name == "api27")
        .unwrap()
        .workspace_repo_id
        .clone();

    // Workspace-root ListFiles lists tracked repo files and excludes .git and symlinks.
    let ws_repo_dir = fixture
        .root
        .join("workspaces")
        .join(&ws_id)
        .join("repos/api27");
    let outside = fixture.root.join("outside-secret.txt");
    fs::write(&outside, "secret").unwrap();
    std::os::unix::fs::symlink(&outside, ws_repo_dir.join("escape.txt")).unwrap();
    fs::create_dir_all(ws_repo_dir.join("node_modules/pkg")).unwrap();
    fs::write(ws_repo_dir.join("node_modules/pkg/index.js"), "ignored").unwrap();

    let ws_files = client
        .content_service()
        .list_files(ListFilesRequest {
            workspace_id: ws_id.clone(),
            scope: FileScope::WorkspaceRoot as i32,
            task_id: String::new(),
            workspace_repo_id: repo_id.clone(),
            rel_prefix: String::new(),
            max_entries: 100,
            query: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let ws_paths: Vec<&str> = ws_files
        .entries
        .iter()
        .map(|e| e.rel_path.as_str())
        .collect();
    assert!(ws_paths.contains(&"README.md"));
    assert!(!ws_paths.iter().any(|p| p.contains("escape.txt")));
    assert!(!ws_paths.iter().any(|p| p.contains("node_modules")));
    assert!(!ws_paths.iter().any(|p| p.contains(".git")));

    // Create workspace_chat, run one turn to record turn-scoped repo refs, then advance discovery repo.
    let chat = client
        .thread_service()
        .create_conversation(CreateConversationRequest {
            command_id: "cmd-chat-27".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            task_id: String::new(),
            parent_conversation_id: String::new(),
            pull_request_id: String::new(),
            kind: ConversationKind::WorkspaceChat as i32,
            title: "Explore".to_owned(),
            provider_instance_id: scripted_pi.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    let chat_id = chat.summary.unwrap().conversation_id;

    let enq = client
        .thread_service()
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-enq-27".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: chat_id.clone(),
            provider_instance_id: scripted_pi,
            model: "scripted-v1".to_owned(),
            effort: String::new(),
            options_json: serde_json::json!({
                "steps": [{ "kind": "delta", "text": "Looked at api." }]
            })
            .to_string(),
            prompt: "Inspect api".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap()
        .into_inner();
    let chat_attempt_id = enq.attempt.unwrap().attempt_id;
    wait_grpc_attempt_status(
        &client,
        &ws_id,
        &chat_id,
        &chat_attempt_id,
        AttemptStatus::Completed,
    )
    .await;

    // Before external move, drift reports no head_moved.
    let clean_drift = client
        .workspace_service()
        .get_workspace_chat_drift(GetWorkspaceChatDriftRequest {
            workspace_id: ws_id.clone(),
            conversation_id: chat_id.clone(),
            attempt_id: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(clean_drift.repos.len(), 3);
    assert!(clean_drift.repos.iter().all(|r| !r.head_moved));

    // Externally commit to workspace discovery clone -> GetWorkspaceChatDrift detects head_moved.
    fs::write(ws_repo_dir.join("README.md"), "# api27 updated\n").unwrap();
    git(&ws_repo_dir, &["add", "README.md"]);
    git(
        &ws_repo_dir,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "external move",
        ],
    );

    let moved_drift = client
        .workspace_service()
        .get_workspace_chat_drift(GetWorkspaceChatDriftRequest {
            workspace_id: ws_id.clone(),
            conversation_id: chat_id.clone(),
            attempt_id: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(moved_drift.repos.len(), 3);
    let moved_api = moved_drift
        .repos
        .iter()
        .find(|r| r.repo_name == "api27")
        .unwrap();
    assert!(moved_api.head_moved);
    assert!(moved_api.summary.contains("moved"));

    // Task repo ListFiles works cleanly on materialized task checkout.
    let task = client
        .workspace_service()
        .create_task(CreateTaskRequest {
            command_id: "cmd-task-27".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Task 27".to_owned(),
            source_chat_id: chat_id,
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let task_id = task.summary.unwrap().task_id;
    let task_files = client
        .content_service()
        .list_files(ListFilesRequest {
            workspace_id: ws_id,
            scope: FileScope::TaskRepo as i32,
            task_id,
            workspace_repo_id: repo_id,
            rel_prefix: String::new(),
            max_entries: 100,
            query: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    assert!(task_files.entries.iter().any(|e| e.rel_path == "README.md"));
    assert!(!task_files.read_only);

    stop_async(&fixture.paths()).await.unwrap();
}

#[tokio::test]
async fn grpc_cancel_task_cleanup_and_mnemonic_prefix_diffs_for_review_fixes() {
    let fixture = GrpcFixture::new(None);
    let (child, client) = fixture.start_and_connect().await;
    let _child = ChildGuard(Some(child));
    let codex_home = fixture.root.join("codex-home-rf");
    fs::create_dir_all(&codex_home).unwrap();
    let (profile_id, _scripted_pi, _codex_pi) =
        create_scripted_and_codex_profile(&client, &fixture, &codex_home).await;
    let (seed_urls, _) = fixture.seed_git_repos(&["app-rf"]);

    let ws = client
        .workspace_service()
        .create_workspace(CreateWorkspaceRequest {
            command_id: "cmd-ws-rf".to_owned(),
            profile_id,
            name: "Review Fix".to_owned(),
            clone_urls: seed_urls,
            routing_rules_json: "{}".to_owned(),
        })
        .await
        .unwrap()
        .into_inner();
    let ws_id = ws.summary.unwrap().workspace_id;
    assert_eq!(ws_id, "review-fix");
    let repo_id = ws.repos[0].workspace_repo_id.clone();

    let task = client
        .workspace_service()
        .create_task(CreateTaskRequest {
            command_id: "cmd-task-rf".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Cleanup & Diff Test".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let task_id = task.summary.unwrap().task_id;
    let task_repo_dir = fixture
        .root
        .join("workspaces")
        .join(&ws_id)
        .join(&task.repos[0].canonical_rel_path);

    // 1. Archive preview enters confirming -> CancelTaskCleanup returns task to active so saves and Delete work.
    let arch_preview = client
        .workspace_service()
        .archive_task(CleanupTaskRequest {
            command_id: "cmd-arch-prev".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            confirm: false,
            delete_artifacts: false,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(arch_preview.cleanup_phase, "confirming");

    // While confirming, DeleteTask preview is rejected.
    let del_blocked = client
        .workspace_service()
        .delete_task(CleanupTaskRequest {
            command_id: "cmd-del-blocked".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            confirm: false,
            delete_artifacts: false,
        })
        .await;
    assert!(del_blocked.is_err());

    let restored = client
        .workspace_service()
        .cancel_task_cleanup(GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(restored.summary.unwrap().cleanup_phase, "active");

    // Now Delete preview succeeds, and cancelling Delete returns to active too.
    let del_preview = client
        .workspace_service()
        .delete_task(CleanupTaskRequest {
            command_id: "cmd-del-prev".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            confirm: false,
            delete_artifacts: false,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(del_preview.cleanup_phase, "confirming");

    let restored2 = client
        .workspace_service()
        .cancel_task_cleanup(GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(restored2.summary.unwrap().cleanup_phase, "active");

    // 2. Enable diff.mnemonicprefix=true and add a non-ASCII file -> GetTaskDiff emits standard a/ b/ prefixes.
    git(&task_repo_dir, &["config", "diff.mnemonicprefix", "true"]);
    fs::write(task_repo_dir.join("README.md"), "# modified\n").unwrap();
    fs::write(task_repo_dir.join("café.txt"), "bonjour\n").unwrap();

    let diff = client
        .workspace_service()
        .get_task_diff(GetTaskDiffRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            mode: TaskDiffMode::AgainstBase as i32,
            attempt_id: String::new(),
            workspace_repo_id: repo_id,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(diff.repos.len(), 1);
    let patch = &diff.repos[0].unified_patch;
    assert!(patch.contains("diff --git a/README.md b/README.md"));
    assert!(!patch.contains("diff --git c/README.md"));
    assert!(patch.contains("+++ b/README.md"));
    assert!(patch.contains("caf"));

    stop_async(&fixture.paths()).await.unwrap();
}

#[tokio::test]
async fn grpc_list_provider_models_queries_codex_and_caches_results() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = GrpcFixture::new(None);
    let fake_codex = fixture.root.join("fake-codex-models");
    let count_file = fixture.root.join("codex-model-calls.txt");
    fs::create_dir_all(&fixture.root).unwrap();
    let script = format!(
        r#"#!/usr/bin/env python3
import json, sys
with open({count_file:?}, "a") as f:
    f.write("call\n")
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    m = msg.get("method")
    rid = msg.get("id")
    if m == "initialize":
        print(json.dumps({{"jsonrpc":"2.0","id":rid,"result":{{}}}}), flush=True)
    elif m == "model/list":
        print(json.dumps({{"jsonrpc":"2.0","id":rid,"result":{{"data":[
            {{"id":"gpt-6.2-sol","model":"gpt-6.2-sol","displayName":"GPT-6.2-Sol","description":"Fast coding model","hidden":False,"isDefault":True,"defaultReasoningEffort":"low","supportedReasoningEfforts":[{{"reasoningEffort":"low","description":"Fast"}},{{"reasoningEffort":"ultra","description":"Deepest"}}]}},
            {{"id":"gpt-6.2-astra","model":"gpt-6.2-astra","displayName":"GPT-6.2-Astra","description":"Most capable","hidden":False,"isDefault":False,"defaultReasoningEffort":"high","supportedReasoningEfforts":[{{"reasoningEffort":"high","description":"Deep"}}]}}
        ],"nextCursor":None}}}}), flush=True)
"#,
        count_file = count_file.to_string_lossy()
    );
    fs::write(&fake_codex, script).unwrap();
    let mut perms = fs::metadata(&fake_codex).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_codex, perms).unwrap();

    let (child, client) = fixture
        .start_and_connect_with_env(&[("DEVCROFT_NEXT_CODEX_BIN", fake_codex.to_str().unwrap())])
        .await;
    let _child = ChildGuard(Some(child));

    let codex_home = fixture.root.join("codex-home-models");
    fs::create_dir_all(&codex_home).unwrap();
    let (_profile_id, scripted_pi, codex_pi) =
        create_scripted_and_codex_profile(&client, &fixture, &codex_home).await;

    // 1. Query by persisted provider_instance_id
    let first = client
        .profile_service()
        .list_provider_models(ListProviderModelsRequest {
            provider_instance_id: codex_pi.clone(),
            provider: ProviderKind::Unspecified as i32,
            force_refresh: false,
        })
        .await
        .unwrap()
        .into_inner();
    assert!(first.live);
    assert_eq!(first.provider, ProviderKind::Codex as i32);
    assert_eq!(first.models.len(), 2);
    assert_eq!(first.models[0].slug, "gpt-6.2-sol");
    assert!(first.models[0].is_default);
    assert_eq!(first.models[0].supported_efforts.len(), 2);
    assert_eq!(first.models[0].supported_efforts[1].value, "ultra");

    // 2. Second call uses cache (still only 1 subprocess spawn)
    let second = client
        .profile_service()
        .list_provider_models(ListProviderModelsRequest {
            provider_instance_id: codex_pi.clone(),
            provider: ProviderKind::Unspecified as i32,
            force_refresh: false,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(second.models.len(), 2);
    assert_eq!(fs::read_to_string(&count_file).unwrap().lines().count(), 1);

    // 3. force_refresh bypasses cache and re-queries Codex
    let refreshed = client
        .profile_service()
        .list_provider_models(ListProviderModelsRequest {
            provider_instance_id: codex_pi,
            provider: ProviderKind::Unspecified as i32,
            force_refresh: true,
        })
        .await
        .unwrap()
        .into_inner();
    assert!(refreshed.live);
    assert_eq!(fs::read_to_string(&count_file).unwrap().lines().count(), 2);

    // 4. An unsaved profile gets static choices without launching a provider.
    let inline = client
        .profile_service()
        .list_provider_models(ListProviderModelsRequest {
            provider_instance_id: String::new(),
            provider: ProviderKind::Codex as i32,
            force_refresh: false,
        })
        .await
        .unwrap()
        .into_inner();
    assert!(!inline.live);
    assert!(inline.models.is_empty());
    assert_eq!(fs::read_to_string(&count_file).unwrap().lines().count(), 2);

    // 5. Scripted provider returns its built-in mock model catalog with effort options
    let scripted = client
        .profile_service()
        .list_provider_models(ListProviderModelsRequest {
            provider_instance_id: scripted_pi,
            provider: ProviderKind::Unspecified as i32,
            force_refresh: false,
        })
        .await
        .unwrap()
        .into_inner();
    assert!(scripted.live);
    assert_eq!(scripted.models.len(), 3);
    assert_eq!(scripted.models[0].slug, "scripted-v1");
    assert!(!scripted.models[0].supported_efforts.is_empty());

    stop_async(&fixture.paths()).await.unwrap();
}

#[tokio::test]
async fn grpc_list_provider_models_prevents_older_request_from_overwriting_forced_refresh() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = GrpcFixture::new(None);
    fs::create_dir_all(&fixture.root).unwrap();
    let fake_codex = fixture.root.join("fake-codex-ooo");
    let seq_file = fixture.root.join("ooo-seq.txt");
    let call1_started = fixture.root.join("call1.started");
    let release_call1 = fixture.root.join("call1.release");

    let script = format!(
        r#"#!/usr/bin/env python3
import fcntl, json, os, sys, time
with open({seq_file:?}, "a+") as f:
    fcntl.flock(f, fcntl.LOCK_EX)
    f.seek(0)
    count = len(f.readlines()) + 1
    f.write(f"{{count}}\n")
    f.flush()
    fcntl.flock(f, fcntl.LOCK_UN)

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    m = msg.get("method")
    rid = msg.get("id")
    if m == "initialize":
        print(json.dumps({{"jsonrpc":"2.0","id":rid,"result":{{}}}}), flush=True)
    elif m == "model/list":
        if count == 1:
            with open({call1_started:?}, "w") as sf:
                sf.write("started")
            deadline = time.time() + 10
            while not os.path.exists({release_call1:?}) and time.time() < deadline:
                time.sleep(0.02)
            model_id = "old-model"
        else:
            model_id = "new-model"
        print(json.dumps({{"jsonrpc":"2.0","id":rid,"result":{{"data":[
            {{"id":model_id,"model":model_id,"displayName":model_id,"description":"test","hidden":False,"isDefault":True,"defaultReasoningEffort":"high","supportedReasoningEfforts":[{{"reasoningEffort":"high","description":"Deep"}}]}}
        ],"nextCursor":None}}}}), flush=True)
"#,
        seq_file = seq_file.to_string_lossy(),
        call1_started = call1_started.to_string_lossy(),
        release_call1 = release_call1.to_string_lossy(),
    );
    fs::write(&fake_codex, script).unwrap();
    fs::set_permissions(&fake_codex, fs::Permissions::from_mode(0o755)).unwrap();

    let (child, client) = fixture
        .start_and_connect_with_env(&[("DEVCROFT_NEXT_CODEX_BIN", fake_codex.to_str().unwrap())])
        .await;
    let _child = ChildGuard(Some(child));

    let codex_home = fixture.root.join("codex-home-ooo");
    fs::create_dir_all(&codex_home).unwrap();
    let (_profile_id, _scripted_pi, codex_pi) =
        create_scripted_and_codex_profile(&client, &fixture, &codex_home).await;

    // 1. Start slow initial request (call 1 -> will return old-model after release).
    let client_slow = client.clone();
    let pi_slow = codex_pi.clone();
    let slow_task = tokio::spawn(async move {
        client_slow
            .profile_service()
            .list_provider_models(ListProviderModelsRequest {
                provider_instance_id: pi_slow,
                provider: ProviderKind::Unspecified as i32,
                force_refresh: false,
            })
            .await
            .unwrap()
            .into_inner()
    });

    // Wait until call 1 is actively inside model/list.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !call1_started.exists() {
        assert!(Instant::now() < deadline, "call 1 did not start in time");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // 2. Run forced refresh (call 2 -> returns new-model immediately and populates cache).
    let forced = client
        .profile_service()
        .list_provider_models(ListProviderModelsRequest {
            provider_instance_id: codex_pi.clone(),
            provider: ProviderKind::Unspecified as i32,
            force_refresh: true,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(forced.models[0].slug, "new-model");

    // 3. Release call 1 so it finishes AFTER call 2.
    fs::write(&release_call1, "go").unwrap();
    let slow_resp = slow_task.await.unwrap();
    assert_eq!(slow_resp.models[0].slug, "old-model");

    // 4. Subsequent cached lookup MUST still serve new-model, never overwritten by old-model.
    let cached = client
        .profile_service()
        .list_provider_models(ListProviderModelsRequest {
            provider_instance_id: codex_pi,
            provider: ProviderKind::Unspecified as i32,
            force_refresh: false,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(cached.models[0].slug, "new-model");

    stop_async(&fixture.paths()).await.unwrap();
}

#[tokio::test]
async fn grpc_m2_8_codex_parallel_child_delegation_subset_cwd_and_same_repo_serialization() {
    use devcroft_next_protocol::v1::WorkRequestSource;
    use std::os::unix::fs::PermissionsExt;

    let fixture = GrpcFixture::new(None);
    let (source_paths, _) = fixture.seed_git_repos(&["api", "web", "shared"]);

    let codex_home = fixture.root.join("codex-home-m28");
    fs::create_dir_all(&codex_home).unwrap();
    fs::write(codex_home.join("auth.json"), r#"{"token":"fake"}"#).unwrap();

    let log_file = fixture.root.join("fake-codex-m28-log.jsonl");
    let barrier_dir = fixture.root.join("fake-codex-m28-barrier");
    fs::create_dir_all(&barrier_dir).unwrap();
    let fake_codex = fixture.root.join("fake-codex-m28");

    let script = format!(
        r#"#!/usr/bin/env python3
import json, os, sys, time, urllib.request, urllib.error

LOG_PATH = {log_path:?}
BARRIER_DIR = {barrier_dir:?}

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def log_entry(entry):
    with open(LOG_PATH, "a") as f:
        f.write(json.dumps(entry) + "\n")

def mcp_call(url, auth_header, payload):
    data = json.dumps(payload).encode("utf-8")
    headers = {{"Content-Type": "application/json"}}
    if auth_header:
        headers["Authorization"] = auth_header
    req = urllib.request.Request(url, data=data, headers=headers, method="POST")
    try:
        with urllib.request.urlopen(req, timeout=5) as resp:
            raw = resp.read().decode("utf-8")
            return resp.status, (json.loads(raw) if raw else None)
    except urllib.error.HTTPError as e:
        raw = e.read().decode("utf-8")
        return e.code, (json.loads(raw) if raw else None)

mcp_url = ""
mcp_auth = ""
sandbox = ""
cwd = ""
writable_roots = []

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    mid = msg.get("id")
    params = msg.get("params") or {{}}
    if method == "initialize":
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"serverInfo": {{"name": "fake-codex-m28"}}}}}})
    elif method == "skills/extraRoots/set":
        send({{"jsonrpc": "2.0", "id": mid, "result": {{}}}})
    elif method in ("thread/start", "thread/resume"):
        cwd = params.get("cwd", "")
        sandbox = params.get("sandbox", "")
        cfg = params.get("config") or {{}}
        devcroft = (cfg.get("mcp_servers") or {{}}).get("devcroft") or {{}}
        mcp_url = devcroft.get("url", "")
        mcp_auth = (devcroft.get("http_headers") or {{}}).get("Authorization", "")
        tid = params.get("threadId") or f"thread-{{os.getpid()}}"
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"thread": {{"id": tid}}}}}})
    elif method == "turn/start":
        prompt_text = params["input"][0]["text"]
        sp = params.get("sandboxPolicy") or {{}}
        writable_roots = sp.get("writableRoots") or []
        turn_id = f"turn-{{os.getpid()}}"
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"turn": {{"id": turn_id}}}}}})

        task_root = os.environ.get("DEVCROFT_TASK_ROOT", "")
        started_ms = int(time.time() * 1000)

        if prompt_text == "MAIN_DELEGATE_3":
            s_a, b_a = mcp_call(mcp_url, mcp_auth, {{"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {{"name": "delegate_child", "arguments": {{"title": "Codex API 1", "prompt": "CHILD_API_1", "target_repos": ["api"], "batch_id": "codex-b1", "wake_parent": True, "tool_call_id": "c-del-a"}}}}}})
            s_b, b_b = mcp_call(mcp_url, mcp_auth, {{"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {{"name": "delegate_child", "arguments": {{"title": "Codex Web 1", "prompt": "CHILD_WEB_1", "target_repos": ["web"], "batch_id": "codex-b1", "wake_parent": True, "tool_call_id": "c-del-b"}}}}}})
            s_c, b_c = mcp_call(mcp_url, mcp_auth, {{"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {{"name": "delegate_child", "arguments": {{"title": "Codex API 2", "prompt": "CHILD_API_2", "target_repos": ["api"], "batch_id": "codex-b1", "wake_parent": True, "tool_call_id": "c-del-c"}}}}}})
            log_entry({{
                "role": "main_turn_1",
                "cwd": cwd,
                "task_root": task_root,
                "sandbox": sandbox,
                "writable_roots": writable_roots,
                "del_a_ok": (s_a == 200 and not b_a["result"]["isError"]),
                "del_b_ok": (s_b == 200 and not b_b["result"]["isError"]),
                "del_c_ok": (s_c == 200 and not b_c["result"]["isError"]),
            }})
            final_text = "Delegated API 1, Web 1, and API 2."

        elif prompt_text in ("CHILD_API_1", "CHILD_WEB_1"):
            me = "api1" if prompt_text == "CHILD_API_1" else "web1"
            peer = "web1" if me == "api1" else "api1"
            # Rendezvous barrier proving BOTH disjoint repo children execute concurrently!
            with open(os.path.join(BARRIER_DIR, f"{{me}}.ready"), "w") as f:
                f.write("ready")
            deadline = time.time() + 5.0
            saw_peer = False
            while time.time() < deadline:
                if os.path.exists(os.path.join(BARRIER_DIR, f"{{peer}}.ready")):
                    saw_peer = True
                    break
                time.sleep(0.02)

            # Read sibling `shared/README.md` via DEVCROFT_TASK_ROOT (sibling-read proof).
            sibling_text = ""
            if task_root:
                with open(os.path.join(task_root, "shared", "README.md")) as f:
                    sibling_text = f.read().strip()

            # Write into own locked repo (`cwd` IS `<task-root>/repos/<repo>` on Codex subset!).
            fname = "codex_api_1.txt" if me == "api1" else "codex_web_1.txt"
            with open(os.path.join(cwd, fname), "w") as f:
                f.write(f"written by {{me}}\n")

            # Report progress + test Codex dynamic lock behavior (already held ok, new repo rejected).
            s_p, b_p = mcp_call(mcp_url, mcp_auth, {{"jsonrpc": "2.0", "id": 10, "method": "tools/call", "params": {{"name": "report_progress", "arguments": {{"summary": f"{{me}} wrote {{fname}}", "percent": 80, "tool_call_id": f"prog-{{me}}"}}}}}})
            own_repo = "api" if me == "api1" else "web"
            s_own, b_own = mcp_call(mcp_url, mcp_auth, {{"jsonrpc": "2.0", "id": 11, "method": "tools/call", "params": {{"name": "acquire_repo_write_lock", "arguments": {{"repo": own_repo, "tool_call_id": f"lock-own-{{me}}"}}}}}})
            s_new, b_new = mcp_call(mcp_url, mcp_auth, {{"jsonrpc": "2.0", "id": 12, "method": "tools/call", "params": {{"name": "acquire_repo_write_lock", "arguments": {{"repo": "shared", "tool_call_id": f"lock-new-{{me}}"}}}}}})

            finished_ms = int(time.time() * 1000)
            if me == "api1":
                with open(os.path.join(BARRIER_DIR, "api1.done"), "w") as f:
                    f.write(str(finished_ms))

            log_entry({{
                "role": me,
                "cwd": cwd,
                "task_root": task_root,
                "sandbox": sandbox,
                "writable_roots": writable_roots,
                "saw_peer_concurrent": saw_peer,
                "sibling_text": sibling_text,
                "progress_ok": (s_p == 200 and not b_p["result"]["isError"]),
                "own_lock_already_held": b_own["result"]["structuredContent"].get("already_held"),
                "codex_new_lock_rejected": b_new["result"]["isError"],
                "started_ms": started_ms,
                "finished_ms": finished_ms,
            }})
            final_text = f"{{me}} completed cleanly"

        elif prompt_text == "CHILD_API_2":
            api1_already_done = os.path.exists(os.path.join(BARRIER_DIR, "api1.done"))
            with open(os.path.join(cwd, "codex_api_2.txt"), "w") as f:
                f.write("written by api2\n")
            log_entry({{
                "role": "api2",
                "cwd": cwd,
                "task_root": task_root,
                "sandbox": sandbox,
                "writable_roots": writable_roots,
                "api1_already_done": api1_already_done,
                "started_ms": started_ms,
            }})
            final_text = "api2 completed cleanly"

        else:
            # Automatic `child_completion_wake` on `task_main`!
            s_l, b_l = mcp_call(mcp_url, mcp_auth, {{"jsonrpc": "2.0", "id": 20, "method": "tools/call", "params": {{"name": "list_child_threads", "arguments": {{"batch_id": "codex-b1"}}}}}})
            children = b_l["result"]["structuredContent"]["children"]
            first_cid = children[0]["conversation_id"]
            s_r, b_r = mcp_call(mcp_url, mcp_auth, {{"jsonrpc": "2.0", "id": 21, "method": "tools/call", "params": {{"name": "read_child_result", "arguments": {{"child_conversation_id": first_cid}}}}}})
            log_entry({{
                "role": "main_wake",
                "cwd": cwd,
                "child_count": len(children),
                "first_child_lines_added": b_r["result"]["structuredContent"]["total_lines_added"],
                "first_child_progress_count": len(b_r["result"]["structuredContent"]["progress_updates"]),
                "prompt_preview": prompt_text[:80],
            }})
            final_text = "Main synthesized Codex child batch."

        send({{"jsonrpc": "2.0", "method": "item/agentMessage/delta", "params": {{"delta": final_text}}}})
        send({{"jsonrpc": "2.0", "method": "turn/completed", "params": {{"turn": {{"id": turn_id, "status": "completed"}}}}}})
        break
"#,
        log_path = log_file.to_string_lossy().as_ref(),
        barrier_dir = barrier_dir.to_string_lossy().as_ref(),
    );
    fs::write(&fake_codex, script).unwrap();
    let mut perms = fs::metadata(&fake_codex).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_codex, perms).unwrap();

    let fake_codex_str = fake_codex.to_string_lossy().into_owned();
    let (child, client) = fixture
        .start_and_connect_with_env(&[("DEVCROFT_NEXT_CODEX_BIN", fake_codex_str.as_str())])
        .await;
    let _guard = ChildGuard(Some(child));

    let profile = client
        .profile_service()
        .upsert_profile(UpsertProfileRequest {
            command_id: "cmd-m28-codex-prof".to_owned(),
            profile_id: String::new(),
            name: "Codex M2.8".to_owned(),
            gh_config_dir: String::new(),
            use_managed_github_config: false,
            git_author_name: "Dev".to_owned(),
            git_author_email: "dev@example.com".to_owned(),
            ssh_command: String::new(),
            instructions_md: String::new(),
            skills_dir: String::new(),
            provider_instances: vec![ProviderInstanceInput {
                provider_instance_id: String::new(),
                provider: ProviderKind::Codex as i32,
                display_name: "Fake Codex M2.8".to_owned(),
                default_model: "gpt-5.4".to_owned(),
                default_effort: "high".to_owned(),
                config_json: r#"{"approval_policy":"never","network_access":false}"#.to_owned(),
                ..Default::default()
            }],
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let codex_pi = profile.provider_instances[0].provider_instance_id.clone();
    seed_codex_test_auth(&fixture, &profile.directory_name, &codex_pi, &codex_home);

    let ws = client
        .workspace_service()
        .create_workspace(CreateWorkspaceRequest {
            command_id: "cmd-m28-codex-ws".to_owned(),
            profile_id: profile.profile_id,
            name: "Codex Delegation WS".to_owned(),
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
            command_id: "cmd-m28-codex-task".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Codex parallel child delegation".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let task_id = task.summary.unwrap().task_id;
    let main_conv = task.main_conversation_id;

    client
        .thread_service()
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m28-codex-turn1".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv.clone(),
            provider_instance_id: codex_pi,
            model: "gpt-5.4".to_owned(),
            effort: "high".to_owned(),
            options_json: r#"{"approval_policy":"never"}"#.to_owned(),
            prompt: "MAIN_DELEGATE_3".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap();

    // Wait until `task_main` finishes BOTH Turn 1 AND the automatic `child_completion_wake` (Turn 2)!
    let deadline = Instant::now() + Duration::from_secs(15);
    let main_final = loop {
        let snap = client
            .thread_service()
            .get_conversation(GetConversationRequest {
                workspace_id: ws_id.clone(),
                profile_id: String::new(),
                conversation_id: main_conv.clone(),
                limit: 100,
                before_item_seq: 0,
            })
            .await
            .unwrap()
            .into_inner();
        if snap.work_requests.len() == 2
            && snap.work_requests[1].status == WorkRequestStatus::Completed as i32
        {
            break snap;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for Codex main_wake completion, requests={:?}",
            snap.work_requests
        );
        tokio::time::sleep(Duration::from_millis(40)).await;
    };

    assert_eq!(
        main_final.work_requests[1].source_kind,
        WorkRequestSource::ChildCompletionWake as i32
    );
    assert_eq!(main_final.work_requests[1].wake_depth, 1);

    let raw_log = fs::read_to_string(&log_file).unwrap();
    let entries: Vec<serde_json::Value> = raw_log
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();

    let find_role = |role: &str| {
        entries
            .iter()
            .find(|e| e["role"] == role)
            .unwrap_or_else(|| panic!("missing log entry for role '{role}': {entries:#?}"))
    };

    let task_repos_root = fixture
        .root
        .join("workspaces")
        .join(&ws_id)
        .join("tasks")
        .join(&task_id)
        .join("repos")
        .canonicalize()
        .unwrap();
    let api_dir = task_repos_root.join("api");
    let web_dir = task_repos_root.join("web");

    let m1 = find_role("main_turn_1");
    assert_eq!(m1["del_a_ok"], true);
    assert_eq!(m1["del_b_ok"], true);
    assert_eq!(m1["del_c_ok"], true);
    assert_eq!(PathBuf::from(m1["cwd"].as_str().unwrap()), task_repos_root);

    // Verify Codex subset-repo `cwd`, `writableRoots`, `DEVCROFT_TASK_ROOT`, sibling read,
    // true concurrent overlap of `api1` & `web1`, and Codex dynamic lock guard!
    let api1 = find_role("api1");
    assert_eq!(PathBuf::from(api1["cwd"].as_str().unwrap()), api_dir);
    assert_eq!(
        PathBuf::from(api1["task_root"].as_str().unwrap()),
        task_repos_root
    );
    let api1_roots: Vec<PathBuf> = api1["writable_roots"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| PathBuf::from(v.as_str().unwrap()))
        .collect();
    assert!(api1_roots.contains(&api_dir));
    assert!(!api1_roots.contains(&web_dir));
    assert!(!api1_roots.contains(&task_repos_root));
    assert_eq!(
        api1["saw_peer_concurrent"], true,
        "api1 and web1 must execute concurrently in parallel"
    );
    assert_eq!(api1["sibling_text"], "# shared");
    assert_eq!(api1["progress_ok"], true);
    assert_eq!(api1["own_lock_already_held"], true);
    assert_eq!(api1["codex_new_lock_rejected"], true);

    let web1 = find_role("web1");
    assert_eq!(PathBuf::from(web1["cwd"].as_str().unwrap()), web_dir);
    assert_eq!(
        PathBuf::from(web1["task_root"].as_str().unwrap()),
        task_repos_root
    );
    let web1_roots: Vec<PathBuf> = web1["writable_roots"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| PathBuf::from(v.as_str().unwrap()))
        .collect();
    assert!(web1_roots.contains(&web_dir));
    assert!(!web1_roots.contains(&api_dir));
    assert!(!web1_roots.contains(&task_repos_root));
    assert_eq!(web1["saw_peer_concurrent"], true);
    assert_eq!(web1["sibling_text"], "# shared");
    assert_eq!(web1["progress_ok"], true);

    // Verify same-repo serialization: `api2` started strictly AFTER `api1` finished!
    let api2 = find_role("api2");
    assert_eq!(PathBuf::from(api2["cwd"].as_str().unwrap()), api_dir);
    assert_eq!(
        api2["api1_already_done"], true,
        "same-repo child api2 must wait until api1 confirms stop"
    );

    // Verify `main_wake` called `list_child_threads` and `read_child_result` cleanly.
    let wake = find_role("main_wake");
    assert_eq!(wake["child_count"], 3);
    assert_eq!(wake["first_child_lines_added"], 1);
    assert_eq!(wake["first_child_progress_count"], 1);

    // Verify all 3 files were written in the task checkouts and all locks released.
    assert!(api_dir.join("codex_api_1.txt").is_file());
    assert!(api_dir.join("codex_api_2.txt").is_file());
    assert!(web_dir.join("codex_web_1.txt").is_file());
    let task_done = client
        .workspace_service()
        .get_task(GetTaskRequest {
            workspace_id: ws_id,
            task_id,
        })
        .await
        .unwrap()
        .into_inner();
    assert!(
        task_done
            .repos
            .iter()
            .all(|r| r.write_lock_attempt_id.is_empty())
    );
    assert_eq!(task_done.child_conversations.len(), 3);

    stop_async(&fixture.paths()).await.unwrap();
}

#[tokio::test]
async fn grpc_m2_9_codex_full_layout_disposable_review_with_sibling_path_dep_and_followup() {
    use devcroft_next_protocol::v1::StartReviewRequest;
    use std::os::unix::fs::PermissionsExt;

    let fixture = GrpcFixture::new(None);
    let (source_paths, _) = fixture.seed_git_repos(&["api", "web", "shared"]);

    let codex_home = fixture.root.join("codex-home-m29");
    fs::create_dir_all(&codex_home).unwrap();
    fs::write(codex_home.join("auth.json"), r#"{"token":"fake"}"#).unwrap();

    let log_file = fixture.root.join("fake-codex-m29-log.jsonl");
    let fake_codex = fixture.root.join("fake-codex-m29");

    let script = format!(
        r#"#!/usr/bin/env python3
import json, os, subprocess, sys, urllib.request, urllib.error

LOG_PATH = {log_path:?}

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def log_entry(entry):
    with open(LOG_PATH, "a") as f:
        f.write(json.dumps(entry) + "\n")

def mcp_call(url, auth_header, payload):
    data = json.dumps(payload).encode("utf-8")
    headers = {{"Content-Type": "application/json"}}
    if auth_header:
        headers["Authorization"] = auth_header
    req = urllib.request.Request(url, data=data, headers=headers, method="POST")
    try:
        with urllib.request.urlopen(req, timeout=5) as resp:
            raw = resp.read().decode("utf-8")
            return resp.status, (json.loads(raw) if raw else None)
    except urllib.error.HTTPError as e:
        raw = e.read().decode("utf-8")
        return e.code, (json.loads(raw) if raw else None)

mcp_url = ""
mcp_auth = ""
sandbox = ""
cwd = ""
dev_instructions = ""

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    mid = msg.get("id")
    params = msg.get("params") or {{}}
    if method == "initialize":
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"serverInfo": {{"name": "fake-codex-m29"}}}}}})
    elif method == "skills/extraRoots/set":
        send({{"jsonrpc": "2.0", "id": mid, "result": {{}}}})
    elif method in ("thread/start", "thread/resume"):
        cwd = params.get("cwd", "")
        sandbox = params.get("sandbox", "")
        dev_instructions = params.get("developerInstructions") or ""
        cfg = params.get("config") or {{}}
        devcroft = (cfg.get("mcp_servers") or {{}}).get("devcroft") or {{}}
        mcp_url = devcroft.get("url", "")
        mcp_auth = (devcroft.get("http_headers") or {{}}).get("Authorization", "")
        tid = params.get("threadId") or f"thread-{{os.getpid()}}"
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"thread": {{"id": tid}}}}}})
    elif method == "turn/start":
        prompt_text = params["input"][0]["text"]
        sp = params.get("sandboxPolicy") or {{}}
        writable_roots = sp.get("writableRoots") or []
        turn_id = f"turn-{{os.getpid()}}"
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"turn": {{"id": turn_id}}}}}})

        task_root = os.environ.get("DEVCROFT_TASK_ROOT", "")

        if prompt_text.startswith("MAIN_EDIT_WITH_SECRET"):
            # Write cross-repo test script in `api` importing sibling `../shared/shared_mod.py`.
            check_script = (
                "import os, sys\n"
                "sys.path.insert(0, os.path.abspath(os.path.join(os.path.dirname(__file__), '..', 'shared')))\n"
                "import shared_mod\n"
                "print('COMBINED:' + shared_mod.SHARED_TOKEN)\n"
            )
            with open(os.path.join(cwd, "api", "run_check.py"), "w") as f:
                f.write(check_script)
            final_text = "Implemented api cross-repo check."
        else:
            # Independent `task_review` pass (Turn 1 or Follow-up Turn 2)!
            s_list, b_list = mcp_call(mcp_url, mcp_auth, {{"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {{}}}})
            tool_names = [t["name"] for t in b_list["result"]["tools"]]
            s_diff, b_diff = mcp_call(mcp_url, mcp_auth, {{"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {{"name": "read_task_diff", "arguments": {{}}}}}})
            diff_sc = b_diff["result"]["structuredContent"]

            # Execute cross-repo test inside disposable snapshot (`api/run_check.py` -> `../shared/shared_mod.py`)!
            proc = subprocess.run(
                [sys.executable, os.path.join(cwd, "api", "run_check.py")],
                cwd=os.path.join(cwd, "api"),
                capture_output=True,
                text=True,
                check=True,
            )
            prev_build_exists = os.path.exists(os.path.join(cwd, "api", "review_build_artifact.txt"))
            with open(os.path.join(cwd, "api", "review_build_artifact.txt"), "w") as f:
                f.write("built-in-disposable-snapshot\n")

            web_manual = ""
            web_path = os.path.join(cwd, "web", "manual_ui.txt")
            if os.path.exists(web_path):
                with open(web_path) as f:
                    web_manual = f.read().strip()

            log_entry({{
                "prompt": prompt_text,
                "cwd": cwd,
                "task_root": task_root,
                "sandbox": sandbox,
                "writable_roots": writable_roots,
                "leaked_secret": ("TOP_SECRET_IMPL_NOTE" in dev_instructions),
                "has_manifest_header": ("Pinned Repository Manifest" in dev_instructions),
                "tool_names": tool_names,
                "diff_ok": (s_diff == 200 and not b_diff["result"]["isError"]),
                "diff_repo_names": sorted([r["repo_name"] for r in diff_sc["repos"]]),
                "check_stdout": proc.stdout.strip(),
                "web_manual": web_manual,
                "prev_build_exists": prev_build_exists,
            }})
            final_text = f"Review passed: {{proc.stdout.strip()}}"

        send({{"jsonrpc": "2.0", "method": "item/agentMessage/delta", "params": {{"delta": final_text}}}})
        send({{"jsonrpc": "2.0", "method": "turn/completed", "params": {{"turn": {{"id": turn_id, "status": "completed"}}}}}})
        break
"#,
        log_path = log_file.to_string_lossy().as_ref(),
    );
    fs::write(&fake_codex, script).unwrap();
    let mut perms = fs::metadata(&fake_codex).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_codex, perms).unwrap();

    let fake_codex_str = fake_codex.to_string_lossy().into_owned();
    let (child, client) = fixture
        .start_and_connect_with_env(&[("DEVCROFT_NEXT_CODEX_BIN", fake_codex_str.as_str())])
        .await;
    let _guard = ChildGuard(Some(child));

    let profile = client
        .profile_service()
        .upsert_profile(UpsertProfileRequest {
            command_id: "cmd-m29-codex-prof".to_owned(),
            profile_id: String::new(),
            name: "Codex M2.9".to_owned(),
            gh_config_dir: String::new(),
            use_managed_github_config: false,
            git_author_name: "Dev".to_owned(),
            git_author_email: "dev@example.com".to_owned(),
            ssh_command: String::new(),
            instructions_md: String::new(),
            skills_dir: String::new(),
            provider_instances: vec![ProviderInstanceInput {
                provider_instance_id: String::new(),
                provider: ProviderKind::Codex as i32,
                display_name: "Fake Codex M2.9".to_owned(),
                default_model: "gpt-5.4".to_owned(),
                default_effort: "high".to_owned(),
                config_json: r#"{"approval_policy":"never","network_access":false}"#.to_owned(),
                ..Default::default()
            }],
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let codex_pi = profile.provider_instances[0].provider_instance_id.clone();
    seed_codex_test_auth(&fixture, &profile.directory_name, &codex_pi, &codex_home);

    let ws = client
        .workspace_service()
        .create_workspace(CreateWorkspaceRequest {
            command_id: "cmd-m29-codex-ws".to_owned(),
            profile_id: profile.profile_id,
            name: "Codex Review WS".to_owned(),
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
            command_id: "cmd-m29-codex-task".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Cross-repo snapshot review".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let task_id = task.summary.unwrap().task_id;
    let main_conv = task.main_conversation_id;

    let task_root = fixture
        .root
        .join("workspaces")
        .join(&ws_id)
        .join("tasks")
        .join(&task_id);
    let task_repos_root = task_root.join("repos");

    // 1. Run `task_main` with an implementation turn carrying a secret note (which must never
    //    appear in `task_review`) that writes `api/run_check.py`.
    let enq_main = client
        .thread_service()
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m29-main-turn1".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv.clone(),
            provider_instance_id: codex_pi.clone(),
            model: "gpt-5.4".to_owned(),
            effort: "high".to_owned(),
            options_json: r#"{"approval_policy":"never"}"#.to_owned(),
            prompt: "MAIN_EDIT_WITH_SECRET TOP_SECRET_IMPL_NOTE".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap()
        .into_inner();
    let main_att = enq_main.attempt.unwrap().attempt_id;
    wait_grpc_attempt_status(
        &client,
        &ws_id,
        &main_conv,
        &main_att,
        AttemptStatus::Completed,
    )
    .await;

    // 2. Add a clean manual git commit in `web` AND a dirty uncommitted module in `shared`!
    let web_dir = task_repos_root.join("web");
    fs::write(web_dir.join("manual_ui.txt"), "manual-web-v1\n").unwrap();
    git(&web_dir, &["add", "manual_ui.txt"]);
    git(&web_dir, &["commit", "-m", "manual web commit"]);

    let shared_dir = task_repos_root.join("shared");
    fs::write(
        shared_dir.join("shared_mod.py"),
        "SHARED_TOKEN = 'dirty-sibling-v1'\n",
    )
    .unwrap();

    // 3. Start independent review via gRPC `StartReview`!
    let rev_resp = client
        .thread_service()
        .start_review(StartReviewRequest {
            command_id: "cmd-m29-grpc-review-1".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            prompt: "REVIEW_TURN_1".to_owned(),
            provider_instance_id: codex_pi.clone(),
            model: "gpt-5.4".to_owned(),
            effort: "high".to_owned(),
            target_repos: Vec::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let rev_snap = rev_resp.conversation.unwrap();
    let rev_conv_id = rev_snap.summary.unwrap().conversation_id;
    let rev_att1 = rev_snap.attempts[0].attempt_id.clone();

    wait_grpc_attempt_status(
        &client,
        &ws_id,
        &rev_conv_id,
        &rev_att1,
        AttemptStatus::Completed,
    )
    .await;

    // Disposable snapshot working dir MUST be deleted after confirmed stop, and canonical `api`
    // MUST NEVER contain the reviewer's build artifact!
    let snapshot_dir = task_root.join("review-snapshots").join(&rev_conv_id);
    assert!(!snapshot_dir.exists());
    assert!(
        !task_repos_root
            .join("api/review_build_artifact.txt")
            .exists()
    );

    // 4. Mutate canonical `shared/shared_mod.py` after Turn 1, then send a follow-up prompt in
    //    `task_review` — it MUST re-materialize the EXACT original pinned manifest!
    fs::write(
        shared_dir.join("shared_mod.py"),
        "SHARED_TOKEN = 'mutated-canonical-v2'\n",
    )
    .unwrap();

    let rev_fup = client
        .thread_service()
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m29-grpc-review-turn2".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: rev_conv_id.clone(),
            provider_instance_id: codex_pi,
            model: "gpt-5.4".to_owned(),
            effort: "high".to_owned(),
            options_json: r#"{"approval_policy":"never"}"#.to_owned(),
            prompt: "REVIEW_TURN_2_FOLLOWUP".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap()
        .into_inner();
    let rev_att2 = rev_fup.attempt.unwrap().attempt_id;
    wait_grpc_attempt_status(
        &client,
        &ws_id,
        &rev_conv_id,
        &rev_att2,
        AttemptStatus::Completed,
    )
    .await;
    assert!(!snapshot_dir.exists());

    // 5. Inspect fake Codex logs for BOTH review turns!
    let entries: Vec<serde_json::Value> = fs::read_to_string(&log_file)
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(entries.len(), 2);

    let expected_canonical_repos = task_repos_root.canonicalize().unwrap();
    for (idx, expected_prompt) in ["REVIEW_TURN_1", "REVIEW_TURN_2_FOLLOWUP"]
        .iter()
        .enumerate()
    {
        let e = &entries[idx];
        assert_eq!(e["prompt"], *expected_prompt);
        let cwd_str = e["cwd"].as_str().unwrap();
        assert!(
            cwd_str.contains(&format!("review-snapshots/{rev_conv_id}")),
            "review cwd must be disposable snapshot dir, got {cwd_str}"
        );
        assert_eq!(e["task_root"], e["cwd"]);
        assert_eq!(e["sandbox"], "workspace-write");
        let wroots: Vec<&str> = e["writable_roots"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert!(wroots.contains(&cwd_str));
        assert!(
            !wroots
                .iter()
                .any(|r| r.starts_with(expected_canonical_repos.to_string_lossy().as_ref())),
            "review writable_roots must never include canonical task repos: {wroots:?}"
        );
        assert_eq!(e["leaked_secret"], false);
        assert_eq!(e["has_manifest_header"], true);
        assert_eq!(
            e["tool_names"],
            serde_json::json!([
                "search_wiki",
                "read_wiki_entry",
                "upsert_wiki_entry",
                "delete_wiki_entry",
                "read_task_diff",
                "list_artifacts",
                "read_artifact",
                "read_artifact_asset"
            ])
        );
        assert_eq!(e["diff_ok"], true);
        assert_eq!(
            e["diff_repo_names"],
            serde_json::json!(["api", "shared", "web"])
        );
        // Cross-repo `../shared` import resolved to the ORIGINAL pinned dirty `shared_mod.py`!
        assert_eq!(e["check_stdout"], "COMBINED:dirty-sibling-v1");
        assert_eq!(e["web_manual"], "manual-web-v1");
        // Fresh re-materialization on Turn 2 means Turn 1's disposable build artifact is gone!
        assert_eq!(e["prev_build_exists"], false);
    }

    let task_after = client
        .workspace_service()
        .get_task(GetTaskRequest {
            workspace_id: ws_id,
            task_id,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(task_after.review_conversations.len(), 1);
    assert_eq!(
        task_after.review_conversations[0].conversation_id,
        rev_conv_id
    );

    stop_async(&fixture.paths()).await.unwrap();
}

#[tokio::test]
async fn grpc_m2_10_three_repo_end_to_end_acceptance_matrix() {
    use devcroft_next_protocol::v1::{
        AddWorkspaceRepoRequest, AnswerRequestRequest, FileScope, ReadFileRequest,
        ResolveUncertainAttemptRequest, RetryAttemptRequest, SaveFileRequest, StartReviewRequest,
        TaskDiffMode, WorkspaceFileRef,
    };
    use std::os::unix::fs::PermissionsExt;

    let fixture = GrpcFixture::new(None);
    let (source_paths, _) = fixture.seed_git_repos(&["api", "web", "shared"]);
    let (extra_paths, _) = fixture.seed_git_repos(&["extra"]);
    let extra_clone_url = extra_paths[0].clone();

    let codex_home = fixture.root.join("codex-home-m210");
    fs::create_dir_all(&codex_home).unwrap();
    fs::write(codex_home.join("auth.json"), r#"{"token":"fake"}"#).unwrap();

    let log_file = fixture.root.join("fake-codex-m210-log.jsonl");
    let token_file = fixture.root.join("fake-codex-m210-mcp.json");
    let barrier_dir = fixture.root.join("fake-codex-m210-barrier");
    fs::create_dir_all(&barrier_dir).unwrap();
    let fake_codex = fixture.root.join("fake-codex-m210");

    let script = format!(
        r#"#!/usr/bin/env python3
import json, os, subprocess, sys, time, urllib.request, urllib.error

LOG_PATH = {log_path:?}
TOKEN_PATH = {token_path:?}
BARRIER_DIR = {barrier_dir:?}

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def log_entry(entry):
    with open(LOG_PATH, "a") as f:
        f.write(json.dumps(entry) + "\n")

def mcp_call(url, auth_header, payload):
    data = json.dumps(payload).encode("utf-8")
    headers = {{"Content-Type": "application/json"}}
    if auth_header:
        headers["Authorization"] = auth_header
    req = urllib.request.Request(url, data=data, headers=headers, method="POST")
    try:
        with urllib.request.urlopen(req, timeout=5) as resp:
            raw = resp.read().decode("utf-8")
            return resp.status, (json.loads(raw) if raw else None)
    except urllib.error.HTTPError as e:
        raw = e.read().decode("utf-8")
        return e.code, (json.loads(raw) if raw else None)

mcp_url = ""
mcp_auth = ""
cwd = ""
dev_instructions = ""

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    mid = msg.get("id")
    params = msg.get("params") or {{}}
    if method == "initialize":
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"serverInfo": {{"name": "fake-codex-m210"}}}}}})
    elif method == "skills/extraRoots/set":
        send({{"jsonrpc": "2.0", "id": mid, "result": {{}}}})
    elif method in ("thread/start", "thread/resume"):
        cwd = params.get("cwd", "")
        dev_instructions = params.get("developerInstructions") or ""
        cfg = params.get("config") or {{}}
        devcroft = (cfg.get("mcp_servers") or {{}}).get("devcroft") or {{}}
        mcp_url = devcroft.get("url", "")
        mcp_auth = (devcroft.get("http_headers") or {{}}).get("Authorization", "")
        tid = params.get("threadId") or f"thread-{{os.getpid()}}"
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"thread": {{"id": tid}}}}}})
    elif method == "turn/start":
        prompt_text = params["input"][0]["text"]
        turn_id = f"turn-{{os.getpid()}}"
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"turn": {{"id": turn_id}}}}}})
        task_root = os.environ.get("DEVCROFT_TASK_ROOT", "")

        if prompt_text == "M210_DIRECT_MULTI_REPO":
            # Save live MCP credentials so host test can fire a delayed call after settlement.
            with open(TOKEN_PATH, "w") as f:
                json.dump({{"url": mcp_url, "auth": mcp_auth}}, f)
            s_ok, _ = mcp_call(mcp_url, mcp_auth, {{"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {{}}}})
            with open(os.path.join(cwd, "shared", "dep_val.py"), "w") as f:
                f.write("VALUE = 'from-shared-v1'\n")
            with open(os.path.join(cwd, "api", "check_dep.py"), "w") as f:
                f.write(
                    "import os, sys\n"
                    "sys.path.insert(0, os.path.abspath(os.path.join(os.path.dirname(__file__), '..', 'shared')))\n"
                    "import dep_val\n"
                    "print('OK:' + dep_val.VALUE)\n"
                )
            log_entry({{"step": "direct_multi", "live_mcp_status": s_ok}})
            final_text = "Edited api and shared directly."

        elif prompt_text == "M210_DELEGATE_PARALLEL":
            # Fire a delayed MCP call using Attempt 1's settled token -> MUST be rejected (HTTP 403 / -32001)!
            with open(TOKEN_PATH) as f:
                stale = json.load(f)
            s_stale, b_stale = mcp_call(stale["url"], stale["auth"], {{"jsonrpc": "2.0", "id": 99, "method": "tools/call", "params": {{"name": "delegate_child", "arguments": {{"title": "Should Fail", "prompt": "noop", "target_repos": ["api"], "tool_call_id": "stale-del"}}}}}})
            s1, b1 = mcp_call(mcp_url, mcp_auth, {{"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {{"name": "delegate_child", "arguments": {{"title": "API Child 1", "prompt": "M210_CHILD_API_1", "target_repos": ["api"], "batch_id": "m210-b1", "wake_parent": False, "tool_call_id": "m210-d1"}}}}}})
            s2, b2 = mcp_call(mcp_url, mcp_auth, {{"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {{"name": "delegate_child", "arguments": {{"title": "Web Child 1", "prompt": "M210_CHILD_WEB_1", "target_repos": ["web"], "batch_id": "m210-b1", "wake_parent": False, "tool_call_id": "m210-d2"}}}}}})
            s3, b3 = mcp_call(mcp_url, mcp_auth, {{"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {{"name": "delegate_child", "arguments": {{"title": "API Child 2", "prompt": "M210_CHILD_API_2", "target_repos": ["api"], "batch_id": "m210-b1", "wake_parent": False, "tool_call_id": "m210-d3"}}}}}})
            log_entry({{
                "step": "delegate",
                "stale_status": s_stale,
                "stale_code": (b_stale or {{}}).get("error", {{}}).get("code"),
                "d1_ok": s1 == 200 and not b1["result"]["isError"],
                "d2_ok": s2 == 200 and not b2["result"]["isError"],
                "d3_ok": s3 == 200 and not b3["result"]["isError"],
            }})
            final_text = "Delegated 3 child threads."

        elif prompt_text in ("M210_CHILD_API_1", "M210_CHILD_WEB_1"):
            me = "api1" if prompt_text == "M210_CHILD_API_1" else "web1"
            peer = "web1" if me == "api1" else "api1"
            with open(os.path.join(BARRIER_DIR, f"{{me}}.ready"), "w") as f:
                f.write("ready")
            deadline = time.time() + 5.0
            saw_peer = False
            while time.time() < deadline:
                if os.path.exists(os.path.join(BARRIER_DIR, f"{{peer}}.ready")):
                    saw_peer = True
                    break
                time.sleep(0.02)
            with open(os.path.join(cwd, f"{{me}}_output.txt"), "w") as f:
                f.write(f"hello from {{me}}\n")
            if me == "api1":
                with open(os.path.join(BARRIER_DIR, "api1.done"), "w") as f:
                    f.write(str(int(time.time() * 1000)))
            log_entry({{"step": me, "saw_peer": saw_peer, "cwd": cwd}})
            final_text = f"{{me}} finished."

        elif prompt_text == "M210_CHILD_API_2":
            saw_api1_done = os.path.exists(os.path.join(BARRIER_DIR, "api1.done"))
            with open(os.path.join(cwd, "api2_output.txt"), "w") as f:
                f.write("hello from api2\n")
            log_entry({{"step": "api2", "saw_api1_done": saw_api1_done, "cwd": cwd}})
            final_text = "api2 finished after api1."

        elif prompt_text == "M210_ADVANCE_API":
            with open(os.path.join(cwd, "api", "post_review.txt"), "w") as f:
                f.write("newer checkpoint after review\n")
            final_text = "Advanced api past review pin."

        elif prompt_text == "M210_REVIEW_PASS":
            proc = subprocess.run(
                [sys.executable, os.path.join(cwd, "api", "check_dep.py")],
                cwd=os.path.join(cwd, "api"),
                capture_output=True,
                text=True,
                check=True,
            )
            log_entry({{
                "step": "review",
                "cwd": cwd,
                "stdout": proc.stdout.strip(),
                "has_manifest": "Pinned Repository Manifest" in dev_instructions,
            }})
            final_text = f"Snapshot review OK: {{proc.stdout.strip()}}"

        else:
            final_text = "ok"

        send({{"jsonrpc": "2.0", "method": "item/agentMessage/delta", "params": {{"delta": final_text}}}})
        send({{"jsonrpc": "2.0", "method": "turn/completed", "params": {{"turn": {{"id": turn_id, "status": "completed"}}}}}})
        break
"#,
        log_path = log_file.to_string_lossy().as_ref(),
        token_path = token_file.to_string_lossy().as_ref(),
        barrier_dir = barrier_dir.to_string_lossy().as_ref(),
    );
    fs::write(&fake_codex, script).unwrap();
    let mut perms = fs::metadata(&fake_codex).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_codex, perms).unwrap();

    let fake_codex_str = fake_codex.to_string_lossy().into_owned();
    let (mut child, client) = fixture
        .start_and_connect_with_env(&[("DEVCROFT_NEXT_CODEX_BIN", fake_codex_str.as_str())])
        .await;

    let profile = client
        .profile_service()
        .upsert_profile(UpsertProfileRequest {
            command_id: "cmd-m210-prof".to_owned(),
            profile_id: String::new(),
            name: "M2.10 Acceptance Profile".to_owned(),
            gh_config_dir: String::new(),
            use_managed_github_config: false,
            git_author_name: "Dev".to_owned(),
            git_author_email: "dev@example.com".to_owned(),
            ssh_command: String::new(),
            instructions_md: String::new(),
            skills_dir: String::new(),
            provider_instances: vec![
                ProviderInstanceInput {
                    provider_instance_id: String::new(),
                    provider: ProviderKind::Codex as i32,
                    display_name: "Codex M2.10".to_owned(),
                    default_model: "gpt-5.4".to_owned(),
                    default_effort: "high".to_owned(),
                    config_json: r#"{"approval_policy":"never","network_access":false}"#.to_owned(),
                    ..Default::default()
                },
                ProviderInstanceInput {
                    provider_instance_id: String::new(),
                    provider: ProviderKind::Scripted as i32,
                    display_name: "Scripted M2.10".to_owned(),
                    default_model: "scripted-v1".to_owned(),
                    default_effort: String::new(),
                    config_json: "{}".to_owned(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let codex_pi = profile
        .provider_instances
        .iter()
        .find(|p| p.provider == ProviderKind::Codex as i32)
        .unwrap()
        .provider_instance_id
        .clone();
    seed_codex_test_auth(&fixture, &profile.directory_name, &codex_pi, &codex_home);
    let scripted_pi = profile
        .provider_instances
        .iter()
        .find(|p| p.provider == ProviderKind::Scripted as i32)
        .unwrap()
        .provider_instance_id
        .clone();

    // Create 3-repo workspace (`api`, `web`, `shared`).
    let ws = client
        .workspace_service()
        .create_workspace(CreateWorkspaceRequest {
            command_id: "cmd-m210-ws".to_owned(),
            profile_id: profile.profile_id,
            name: "M2.10 3-Repo Acceptance".to_owned(),
            clone_urls: source_paths,
            routing_rules_json: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let ws_id = ws.summary.unwrap().workspace_id;

    // Create primary acceptance task (`task_1`) + parallel task (`task_2`) for Editor isolation.
    let task1 = client
        .workspace_service()
        .create_task(CreateTaskRequest {
            command_id: "cmd-m210-t1".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Three-repo delivery".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let task1_id = task1.summary.unwrap().task_id;
    let task1_main = task1.main_conversation_id.clone();
    let api_repo_id = task1
        .repos
        .iter()
        .find(|r| r.repo_name == "api")
        .unwrap()
        .workspace_repo_id
        .clone();

    let task2 = client
        .workspace_service()
        .create_task(CreateTaskRequest {
            command_id: "cmd-m210-t2".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Parallel editor isolation".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let task2_id = task2.summary.unwrap().task_id;
    let task2_main = task2.main_conversation_id.clone();

    // -------------------------------------------------------------------------
    // 1. Direct multi-repo edits in `task_main` (`api` + `shared`)
    // -------------------------------------------------------------------------
    let enq_direct = client
        .thread_service()
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m210-direct".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: task1_main.clone(),
            provider_instance_id: codex_pi.clone(),
            model: "gpt-5.4".to_owned(),
            effort: "high".to_owned(),
            options_json: r#"{"approval_policy":"never"}"#.to_owned(),
            prompt: "M210_DIRECT_MULTI_REPO".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap()
        .into_inner();
    let att_direct = enq_direct.attempt.unwrap().attempt_id;
    wait_grpc_attempt_status(
        &client,
        &ws_id,
        &task1_main,
        &att_direct,
        AttemptStatus::Completed,
    )
    .await;

    let diff_base = client
        .workspace_service()
        .get_task_diff(GetTaskDiffRequest {
            workspace_id: ws_id.clone(),
            task_id: task1_id.clone(),
            mode: TaskDiffMode::AgainstBase as i32,
            attempt_id: String::new(),
            workspace_repo_id: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let modified_diff_names: Vec<&str> = diff_base
        .repos
        .iter()
        .map(|r| r.repo_name.as_str())
        .collect();
    assert!(modified_diff_names.contains(&"api"));
    assert!(modified_diff_names.contains(&"shared"));
    assert!(!modified_diff_names.contains(&"web"));

    // -------------------------------------------------------------------------
    // 2 & 3. Delayed MCP call rejection across attempts + parallel `task_child` writers
    //        (`api` + `web`) + same-repo serialization (`api` #2)
    // -------------------------------------------------------------------------
    let enq_del = client
        .thread_service()
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m210-delegate".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: task1_main.clone(),
            provider_instance_id: codex_pi.clone(),
            model: "gpt-5.4".to_owned(),
            effort: "high".to_owned(),
            options_json: r#"{"approval_policy":"never"}"#.to_owned(),
            prompt: "M210_DELEGATE_PARALLEL".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap()
        .into_inner();
    wait_grpc_attempt_status(
        &client,
        &ws_id,
        &task1_main,
        &enq_del.attempt.unwrap().attempt_id,
        AttemptStatus::Completed,
    )
    .await;

    // Wait for all 3 delegated child threads to complete.
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let t = client
            .workspace_service()
            .get_task(GetTaskRequest {
                workspace_id: ws_id.clone(),
                task_id: task1_id.clone(),
            })
            .await
            .unwrap()
            .into_inner();
        if t.child_conversations.len() == 3
            && t.child_conversations
                .iter()
                .all(|c| c.active_attempt_status == AttemptStatus::Completed as i32)
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for 3 children"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let main_snap_after_del = client
        .thread_service()
        .get_conversation(GetConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: task1_main.clone(),
            limit: 100,
            before_item_seq: 0,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(
        main_snap_after_del
            .items
            .iter()
            .filter(|i| i.kind == "delegation_created")
            .count(),
        3
    );
    assert_eq!(
        main_snap_after_del
            .items
            .iter()
            .filter(|i| i.kind == "child_completed")
            .count(),
        3
    );

    // -------------------------------------------------------------------------
    // 4. Full-layout (`../shared`) disposable snapshot review + canonical advance staleness
    // -------------------------------------------------------------------------
    let rev_resp = client
        .thread_service()
        .start_review(StartReviewRequest {
            command_id: "cmd-m210-review".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task1_id.clone(),
            prompt: "M210_REVIEW_PASS".to_owned(),
            provider_instance_id: codex_pi.clone(),
            model: "gpt-5.4".to_owned(),
            effort: "high".to_owned(),
            target_repos: Vec::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let rev_snap = rev_resp.conversation.unwrap();
    let rev_conv_id = rev_snap.summary.unwrap().conversation_id;
    let rev_att = rev_snap.attempts[0].attempt_id.clone();
    wait_grpc_attempt_status(
        &client,
        &ws_id,
        &rev_conv_id,
        &rev_att,
        AttemptStatus::Completed,
    )
    .await;

    // Advance canonical `api` via a new checkpoint so `latest_checkpoint_oid` moves ahead of review's `pinned_oid`.
    let enq_adv = client
        .thread_service()
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m210-advance".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: task1_main.clone(),
            provider_instance_id: codex_pi.clone(),
            model: "gpt-5.4".to_owned(),
            effort: "high".to_owned(),
            options_json: r#"{"approval_policy":"never"}"#.to_owned(),
            prompt: "M210_ADVANCE_API".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap()
        .into_inner();
    wait_grpc_attempt_status(
        &client,
        &ws_id,
        &task1_main,
        &enq_adv.attempt.unwrap().attempt_id,
        AttemptStatus::Completed,
    )
    .await;

    let task1_after_rev = client
        .workspace_service()
        .get_task(GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: task1_id.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(task1_after_rev.review_conversations.len(), 1);
    let rev_manifest: serde_json::Value =
        serde_json::from_str(&task1_after_rev.review_conversations[0].pinned_refs_json).unwrap();
    let pinned_api_oid = rev_manifest[&api_repo_id]["pinned_oid"].as_str().unwrap();
    let latest_api_oid = &task1_after_rev
        .repos
        .iter()
        .find(|r| r.repo_name == "api")
        .unwrap()
        .latest_checkpoint_oid;
    assert_ne!(
        pinned_api_oid, latest_api_oid,
        "canonical api checkpoint must advance beyond review pinned_oid for Reviewed @ ... · Latest @ ... pill"
    );

    // -------------------------------------------------------------------------
    // 5. `AddWorkspaceRepo` deferral + `SaveFile` lock rejection + per-task Editor isolation + Retry
    //    (Runs on `task2_main` pinned to `scripted_pi` while `task1` stays isolated on `codex_pi`!)
    // -------------------------------------------------------------------------
    let hold_spec = serde_json::json!({
        "ack_delay_ms": 5,
        "requests": [{
            "native_request_id": "m210-hold-req",
            "kind": "permission",
            "title": "Pause root-writable turn",
            "detail": "Holding write lock on task2 while testing AddWorkspaceRepo deferral & SaveFile",
            "options": ["allow", "deny"]
        }],
        "post_request_chunks": [{"text": "Released hold.", "delay_ms": 5}]
    });
    let enq_hold = client
        .thread_service()
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m210-hold".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: task2_main.clone(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted-v1".to_owned(),
            effort: String::new(),
            options_json: hold_spec.to_string(),
            prompt: "Hold root write locks".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap()
        .into_inner();
    let att_hold = enq_hold.attempt.unwrap().attempt_id;
    wait_grpc_attempt_status(
        &client,
        &ws_id,
        &task2_main,
        &att_hold,
        AttemptStatus::WaitingForInput,
    )
    .await;

    // Add 4th repo `extra` while task2 is root-writable -> must defer as `pending` on task2!
    client
        .workspace_service()
        .add_workspace_repo(AddWorkspaceRepoRequest {
            command_id: "cmd-m210-add-extra".to_owned(),
            workspace_id: ws_id.clone(),
            clone_url: extra_clone_url,
        })
        .await
        .unwrap();
    let task2_during_hold = client
        .workspace_service()
        .get_task(GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: task2_id.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    let extra_during_hold = task2_during_hold
        .repos
        .iter()
        .find(|r| r.repo_name == "extra")
        .expect("extra repo row registered on task2");
    assert_eq!(extra_during_hold.checkout_phase, "pending");

    // `SaveFile` on task2's locked `api` MUST be rejected with FailedPrecondition, while task1's
    // isolated `api` checkout saves cleanly without interfering!
    let t2_read = client
        .content_service()
        .read_file(ReadFileRequest {
            file_ref: Some(WorkspaceFileRef {
                workspace_id: ws_id.clone(),
                scope: FileScope::TaskRepo as i32,
                task_id: task2_id.clone(),
                workspace_repo_id: api_repo_id.clone(),
                rel_path: "README.md".to_owned(),
            }),
        })
        .await
        .unwrap()
        .into_inner();
    assert!(t2_read.read_only);
    let locked_save = client
        .content_service()
        .save_file(SaveFileRequest {
            command_id: "cmd-m210-save-locked".to_owned(),
            file_ref: Some(WorkspaceFileRef {
                workspace_id: ws_id.clone(),
                scope: FileScope::TaskRepo as i32,
                task_id: task2_id.clone(),
                workspace_repo_id: api_repo_id.clone(),
                rel_path: "README.md".to_owned(),
            }),
            content: b"should-fail".to_vec(),
            expected_content_sha256: t2_read.content_sha256.clone(),
        })
        .await
        .unwrap_err();
    assert_eq!(locked_save.code(), tonic::Code::FailedPrecondition);

    let t1_read = client
        .content_service()
        .read_file(ReadFileRequest {
            file_ref: Some(WorkspaceFileRef {
                workspace_id: ws_id.clone(),
                scope: FileScope::TaskRepo as i32,
                task_id: task1_id.clone(),
                workspace_repo_id: api_repo_id.clone(),
                rel_path: "README.md".to_owned(),
            }),
        })
        .await
        .unwrap()
        .into_inner();
    assert!(!t1_read.read_only);
    client
        .content_service()
        .save_file(SaveFileRequest {
            command_id: "cmd-m210-save-t1".to_owned(),
            file_ref: Some(WorkspaceFileRef {
                workspace_id: ws_id.clone(),
                scope: FileScope::TaskRepo as i32,
                task_id: task1_id.clone(),
                workspace_repo_id: api_repo_id.clone(),
                rel_path: "README.md".to_owned(),
            }),
            content: b"task1-isolated-edit\n".to_vec(),
            expected_content_sha256: t1_read.content_sha256,
        })
        .await
        .unwrap();

    // Approve the held turn -> `extra` automatically materializes to `ready`!
    let hold_snap = client
        .thread_service()
        .get_conversation(GetConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: task2_main.clone(),
            limit: 50,
            before_item_seq: 0,
        })
        .await
        .unwrap()
        .into_inner();
    let rr_id = hold_snap.pending_requests[0].runtime_request_id.clone();
    client
        .thread_service()
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-m210-answer-hold".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: rr_id,
            decision: "allow".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_grpc_attempt_status(
        &client,
        &ws_id,
        &task2_main,
        &att_hold,
        AttemptStatus::Completed,
    )
    .await;

    let mat_deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let t = client
            .workspace_service()
            .get_task(GetTaskRequest {
                workspace_id: ws_id.clone(),
                task_id: task2_id.clone(),
            })
            .await
            .unwrap()
            .into_inner();
        if t.repos
            .iter()
            .any(|r| r.repo_name == "extra" && r.checkout_phase == "ready")
        {
            break;
        }
        assert!(
            Instant::now() < mat_deadline,
            "deferred extra repo never materialized"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // -------------------------------------------------------------------------
    // 6. Dirty-start crash checkpoint recovery + Retry + 7. Interrupted archive vs. delete recovery
    // -------------------------------------------------------------------------
    let task2_api_dir = fixture
        .root
        .join("workspaces")
        .join(&ws_id)
        .join("tasks")
        .join(&task2_id)
        .join("repos")
        .join("api");
    fs::write(task2_api_dir.join("dirty_before_crash.txt"), "dirty-v0\n").unwrap();

    let crash_spec = serde_json::json!({
        "ack_delay_ms": 5,
        "write_files_before_requests": [
            {"rel_path": "api/dirty_before_crash.txt", "content": "dirty-v0\nagent-crash-v1\n"}
        ],
        "requests": [{
            "native_request_id": "m210-crash-pause",
            "kind": "permission",
            "title": "Pause before SIGKILL",
            "detail": "Will kill daemon while holding write lock",
            "options": ["allow"]
        }],
        "post_request_chunks": [{"text": "Recovered and completed on retry.", "delay_ms": 5}]
    });
    let enq_crash = client
        .thread_service()
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m210-crash".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: task2_main.clone(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted-v1".to_owned(),
            effort: String::new(),
            options_json: crash_spec.to_string(),
            prompt: "Modify dirty api and crash".to_owned(),
            target_repos: vec!["api".to_owned()],
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap()
        .into_inner();
    let req_crash_id = enq_crash.work_request.unwrap().request_id;
    let att_crash = enq_crash.attempt.unwrap().attempt_id;
    wait_grpc_attempt_status(
        &client,
        &ws_id,
        &task2_main,
        &att_crash,
        AttemptStatus::WaitingForInput,
    )
    .await;

    // Create two clean tasks to test interrupted archive vs. delete cleanup recovery across restart.
    let t_arch = client
        .workspace_service()
        .create_task(CreateTaskRequest {
            command_id: "cmd-m210-arch".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Interrupted Archive Task".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: "Keep this archive record".to_owned(),
        })
        .await
        .unwrap()
        .into_inner();
    let t_arch_id = t_arch.summary.unwrap().task_id;
    let t_del = client
        .workspace_service()
        .create_task(CreateTaskRequest {
            command_id: "cmd-m210-del".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Interrupted Delete Task".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let t_del_id = t_del.summary.unwrap().task_id;

    // Hard-kill host daemon while `att_crash` holds `api`, and simulate interrupted cleanup phases.
    let _ = child.kill();
    let _ = child.wait();
    drop(client);

    {
        let ws_db_path = fixture
            .root
            .join("workspaces")
            .join(&ws_id)
            .join("workspace.db");
        let conn = rusqlite::Connection::open(&ws_db_path).unwrap();
        conn.execute(
            "UPDATE tasks SET cleanup_op = 'archive', cleanup_phase = 'deleting_files' WHERE task_id = ?1",
            rusqlite::params![t_arch_id],
        )
        .unwrap();
        conn.execute(
            "UPDATE tasks SET cleanup_op = 'delete', cleanup_phase = 'deleting_files' WHERE task_id = ?1",
            rusqlite::params![t_del_id],
        )
        .unwrap();
    }

    // Restart daemon -> startup reconciliation must:
    //  - mark `att_crash` as `uncertain` & retain `api` write lock + dirty-start checkpoint
    //  - finish `t_arch_id` to `cleanup_phase = 'archived'` preserving its conversation
    //  - finish `t_del_id` to full deletion (`NotFound`)
    let (child2, client2) = fixture
        .start_and_connect_with_env(&[("DEVCROFT_NEXT_CODEX_BIN", fake_codex_str.as_str())])
        .await;
    let _guard2 = ChildGuard(Some(child2));

    let t2_recovered = client2
        .workspace_service()
        .get_task(GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: task2_id.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(t2_recovered.summary.unwrap().uncertain_count, 1);
    assert_eq!(
        t2_recovered
            .repos
            .iter()
            .find(|r| r.repo_name == "api")
            .unwrap()
            .write_lock_attempt_id,
        att_crash
    );

    // Dirty-start crash checkpoint diff must capture the agent's delta on `dirty_before_crash.txt`!
    let crash_diff = client2
        .workspace_service()
        .get_task_diff(GetTaskDiffRequest {
            workspace_id: ws_id.clone(),
            task_id: task2_id.clone(),
            mode: TaskDiffMode::AttemptCheckpoint as i32,
            attempt_id: att_crash.clone(),
            workspace_repo_id: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    assert!(
        crash_diff
            .repos
            .iter()
            .any(|r| r.repo_name == "api" && r.unified_patch.contains("agent-crash-v1")),
        "dirty-start crash checkpoint must preserve agent's post-dirty delta"
    );

    // Resolve uncertain attempt -> releases `api` write lock, then RetryAttempt succeeds as attempt #2!
    let resolved = client2
        .thread_service()
        .resolve_uncertain_attempt(ResolveUncertainAttemptRequest {
            command_id: "cmd-m210-resolve".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            attempt_id: att_crash,
            resolution: "interrupted".to_owned(),
            note: "Confirmed safe after acceptance crash test".to_owned(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(resolved.released_repos, vec!["api".to_owned()]);

    let retried = client2
        .thread_service()
        .retry_attempt(RetryAttemptRequest {
            command_id: "cmd-m210-retry-after-resolve".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            request_id: req_crash_id,
        })
        .await
        .unwrap()
        .into_inner();
    let att_retry2 = retried.attempt.unwrap();
    assert_eq!(att_retry2.attempt_no, 2);
    wait_grpc_attempt_status(
        &client2,
        &ws_id,
        &task2_main,
        &att_retry2.attempt_id,
        AttemptStatus::WaitingForInput,
    )
    .await;
    let retry_snap = client2
        .thread_service()
        .get_conversation(GetConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: task2_main.clone(),
            limit: 50,
            before_item_seq: 0,
        })
        .await
        .unwrap()
        .into_inner();
    let retry_rr = retry_snap.pending_requests[0].runtime_request_id.clone();
    client2
        .thread_service()
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-m210-answer-retry".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: retry_rr,
            decision: "allow".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_grpc_attempt_status(
        &client2,
        &ws_id,
        &task2_main,
        &att_retry2.attempt_id,
        AttemptStatus::Completed,
    )
    .await;

    // Interrupted archive resumed to `archived` (keeping conversation readable); interrupted delete deleted!
    let arch_after = client2
        .workspace_service()
        .get_task(GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: t_arch_id.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(arch_after.summary.unwrap().cleanup_phase, "archived");
    assert!(
        !fixture
            .root
            .join("workspaces")
            .join(&ws_id)
            .join("tasks")
            .join(&t_arch_id)
            .exists()
    );
    let del_err = client2
        .workspace_service()
        .get_task(GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: t_del_id,
        })
        .await
        .unwrap_err();
    assert_eq!(del_err.code(), tonic::Code::NotFound);

    // Inspect fake Codex logs to confirm parallel disjoint execution, same-repo serialization,
    // and full-layout (`../shared`) disposable review!
    let log_entries: Vec<serde_json::Value> = fs::read_to_string(&log_file)
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let find_step = |name: &str| {
        log_entries
            .iter()
            .find(|e| e["step"].as_str() == Some(name))
            .unwrap_or_else(|| panic!("missing log step {name} in {log_entries:?}"))
    };
    assert_eq!(find_step("direct_multi")["live_mcp_status"], 200);
    assert_eq!(find_step("delegate")["stale_status"], 403);
    assert_eq!(find_step("delegate")["stale_code"], -32001);
    assert_eq!(find_step("delegate")["d1_ok"], true);
    assert_eq!(find_step("delegate")["d2_ok"], true);
    assert_eq!(find_step("delegate")["d3_ok"], true);
    assert_eq!(find_step("api1")["saw_peer"], true);
    assert_eq!(find_step("web1")["saw_peer"], true);
    assert_eq!(find_step("api2")["saw_api1_done"], true);
    assert_eq!(find_step("review")["stdout"], "OK:from-shared-v1");
    assert_eq!(find_step("review")["has_manifest"], true);

    stop_async(&fixture.paths()).await.unwrap();
}

#[tokio::test]
async fn grpc_m2_10_review_fixes_ui_delegate_child_and_review_baseline_staleness() {
    use devcroft_next_protocol::v1::{
        AnswerRequestRequest, DelegateChildRequest, DelegationStatus, StartReviewRequest,
        WorkRequestSource,
    };
    use std::os::unix::fs::PermissionsExt;

    let fixture = GrpcFixture::new(None);
    let (source_paths, _) = fixture.seed_git_repos(&["api", "web"]);

    let codex_home = fixture.root.join("codex-home-m210-fix");
    fs::create_dir_all(&codex_home).unwrap();
    fs::write(codex_home.join("auth.json"), r#"{"token":"fake"}"#).unwrap();

    let fake_codex = fixture.root.join("fake-codex-m210-fix");
    let script = r#"#!/usr/bin/env python3
import json, os, sys, urllib.request, urllib.error

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def mcp_call(url, auth_header, payload):
    data = json.dumps(payload).encode("utf-8")
    headers = {"Content-Type": "application/json"}
    if auth_header:
        headers["Authorization"] = auth_header
    req = urllib.request.Request(url, data=data, headers=headers, method="POST")
    with urllib.request.urlopen(req, timeout=5) as resp:
        raw = resp.read().decode("utf-8")
        return resp.status, (json.loads(raw) if raw else None)

mcp_url = ""
mcp_auth = ""
cwd = ""

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    mid = msg.get("id")
    params = msg.get("params") or {}
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {"serverInfo": {"name": "fake-codex-m210-fix"}}})
    elif method == "skills/extraRoots/set":
        send({"jsonrpc": "2.0", "id": mid, "result": {}})
    elif method in ("thread/start", "thread/resume"):
        cwd = params.get("cwd", "")
        cfg = params.get("config") or {}
        devcroft = (cfg.get("mcp_servers") or {}).get("devcroft") or {}
        mcp_url = devcroft.get("url", "")
        mcp_auth = (devcroft.get("http_headers") or {}).get("Authorization", "")
        tid = params.get("threadId") or f"thread-{os.getpid()}"
        send({"jsonrpc": "2.0", "id": mid, "result": {"thread": {"id": tid}}})
    elif method == "turn/start":
        prompt_text = params["input"][0]["text"]
        turn_id = f"turn-{os.getpid()}"
        send({"jsonrpc": "2.0", "id": mid, "result": {"turn": {"id": turn_id}}})
        if prompt_text == "UI_CHILD_BLOCKER":
            mcp_call(mcp_url, mcp_auth, {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "report_blocker", "arguments": {"reason": "Need DB migration approval", "suggested_options": ["Run migration", "Defer"], "tool_call_id": "blk-ui-1"}}})
            final_text = "Blocked awaiting migration approval."
        elif prompt_text == "ADVANCE_API_C2":
            with open(os.path.join(cwd, "api", "c2.txt"), "w") as f:
                f.write("checkpoint-c2\n")
            final_text = "Created checkpoint C2."
        else:
            final_text = "Review complete."
        send({"jsonrpc": "2.0", "method": "item/agentMessage/delta", "params": {"delta": final_text}})
        send({"jsonrpc": "2.0", "method": "turn/completed", "params": {"turn": {"id": turn_id, "status": "completed"}}})
        break
"#;
    fs::write(&fake_codex, script).unwrap();
    let mut perms = fs::metadata(&fake_codex).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&fake_codex, perms).unwrap();

    let fake_codex_str = fake_codex.to_string_lossy().into_owned();
    let (child, client) = fixture
        .start_and_connect_with_env(&[("DEVCROFT_NEXT_CODEX_BIN", fake_codex_str.as_str())])
        .await;
    let _guard = ChildGuard(Some(child));

    let profile = client
        .profile_service()
        .upsert_profile(UpsertProfileRequest {
            command_id: "cmd-m210-fix-prof".to_owned(),
            profile_id: String::new(),
            name: "M2.10 Fix Profile".to_owned(),
            gh_config_dir: String::new(),
            use_managed_github_config: false,
            git_author_name: "Dev".to_owned(),
            git_author_email: "dev@example.com".to_owned(),
            ssh_command: String::new(),
            instructions_md: String::new(),
            skills_dir: String::new(),
            provider_instances: vec![
                ProviderInstanceInput {
                    provider_instance_id: String::new(),
                    provider: ProviderKind::Codex as i32,
                    display_name: "Codex Fix".to_owned(),
                    default_model: "gpt-5.4".to_owned(),
                    default_effort: "high".to_owned(),
                    config_json: r#"{"approval_policy":"never","network_access":false}"#.to_owned(),
                    ..Default::default()
                },
                ProviderInstanceInput {
                    provider_instance_id: String::new(),
                    provider: ProviderKind::Scripted as i32,
                    display_name: "Scripted Fix".to_owned(),
                    default_model: "scripted-v1".to_owned(),
                    default_effort: String::new(),
                    config_json: "{}".to_owned(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let codex_pi = profile
        .provider_instances
        .iter()
        .find(|p| p.provider == ProviderKind::Codex as i32)
        .unwrap()
        .provider_instance_id
        .clone();
    seed_codex_test_auth(&fixture, &profile.directory_name, &codex_pi, &codex_home);
    let scripted_pi = profile
        .provider_instances
        .iter()
        .find(|p| p.provider == ProviderKind::Scripted as i32)
        .unwrap()
        .provider_instance_id
        .clone();

    let ws = client
        .workspace_service()
        .create_workspace(CreateWorkspaceRequest {
            command_id: "cmd-m210-fix-ws".to_owned(),
            profile_id: profile.profile_id,
            name: "M2.10 Fix WS".to_owned(),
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
            command_id: "cmd-m210-fix-task".to_owned(),
            workspace_id: ws_id.clone(),
            title: "UI delegation & review baseline".to_owned(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: Vec::new(),
            artifact_ids: Vec::new(),
            description: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let task_id = task.summary.unwrap().task_id;
    let main_conv = task.main_conversation_id;
    let api_repo_id = task
        .repos
        .iter()
        .find(|r| r.repo_name == "api")
        .unwrap()
        .workspace_repo_id
        .clone();

    // -------------------------------------------------------------------------
    // Finding 1: Developer-initiated `DelegateChild` persists `delegations` with
    // `wake_parent = false` and propagates approval, completion (+checkpoint stats),
    // and blocker cards back to `task_main` without auto-waking `task_main`.
    // -------------------------------------------------------------------------
    let child1_spec = serde_json::json!({
        "ack_delay_ms": 5,
        "write_files_before_requests": [
            {"rel_path": "api/ui_child.txt", "content": "line 1\nline 2\n"}
        ],
        "requests": [{
            "native_request_id": "ui-child-perm-1",
            "kind": "permission",
            "title": "Run api unit tests",
            "detail": "UI child requests permission",
            "options": ["allow", "deny"]
        }],
        "post_request_chunks": [{"text": "UI child finished api changes.", "delay_ms": 5}]
    });
    let del1 = client
        .thread_service()
        .delegate_child(DelegateChildRequest {
            command_id: "cmd-m210-ui-del1".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            title: "UI API Child".to_owned(),
            prompt: "Add ui_child.txt in api".to_owned(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted-v1".to_owned(),
            effort: String::new(),
            options_json: child1_spec.to_string(),
            target_repos: vec!["api".to_owned()],
        })
        .await
        .unwrap()
        .into_inner();
    assert!(!del1.deduplicated);
    let del1_rec = del1.delegation.unwrap();
    assert!(!del1_rec.wake_parent);
    assert!(del1_rec.parent_attempt_id.is_empty());
    let child1_conv = del1.conversation.unwrap().summary.unwrap().conversation_id;

    // Idempotent retry returns same delegation without duplicating.
    let del1_dup = client
        .thread_service()
        .delegate_child(DelegateChildRequest {
            command_id: "cmd-m210-ui-del1".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            title: "UI API Child".to_owned(),
            prompt: "Add ui_child.txt in api".to_owned(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted-v1".to_owned(),
            effort: String::new(),
            options_json: child1_spec.to_string(),
            target_repos: vec!["api".to_owned()],
        })
        .await
        .unwrap()
        .into_inner();
    assert!(del1_dup.deduplicated);
    assert_eq!(
        del1_dup.delegation.unwrap().delegation_id,
        del1_rec.delegation_id
    );

    // Wait for Child #1 to hit WaitingForInput -> Main must receive `child_approval_needed`!
    let child1_snap = loop {
        let s = client
            .thread_service()
            .get_conversation(GetConversationRequest {
                workspace_id: ws_id.clone(),
                profile_id: String::new(),
                conversation_id: child1_conv.clone(),
                limit: 50,
                before_item_seq: 0,
            })
            .await
            .unwrap()
            .into_inner();
        if !s.pending_requests.is_empty() {
            break s;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    };
    let main_during_approval = client
        .thread_service()
        .get_conversation(GetConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv.clone(),
            limit: 50,
            before_item_seq: 0,
        })
        .await
        .unwrap()
        .into_inner();
    assert!(
        main_during_approval
            .items
            .iter()
            .any(|i| i.kind == "delegation_created")
    );
    assert!(
        main_during_approval
            .items
            .iter()
            .any(|i| i.kind == "child_approval_needed")
    );

    // Approve Child #1 -> completes and posts `child_completed` card to Main with checkpoint diff stats!
    let rr_id = child1_snap.pending_requests[0].runtime_request_id.clone();
    let child1_att = child1_snap.attempts[0].attempt_id.clone();
    client
        .thread_service()
        .answer_request(AnswerRequestRequest {
            command_id: "cmd-m210-ui-ans1".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            runtime_request_id: rr_id,
            decision: "allow".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap();
    wait_grpc_attempt_status(
        &client,
        &ws_id,
        &child1_conv,
        &child1_att,
        AttemptStatus::Completed,
    )
    .await;

    // Launch Child #2 via `DelegateChild` that reports a blocker -> Main receives `child_blocker`!
    let del2 = client
        .thread_service()
        .delegate_child(DelegateChildRequest {
            command_id: "cmd-m210-ui-del2".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            title: "UI Blocker Child".to_owned(),
            prompt: "UI_CHILD_BLOCKER".to_owned(),
            provider_instance_id: codex_pi.clone(),
            model: "gpt-5.4".to_owned(),
            effort: "high".to_owned(),
            options_json: r#"{"approval_policy":"never"}"#.to_owned(),
            target_repos: vec!["web".to_owned()],
        })
        .await
        .unwrap()
        .into_inner();
    let child2_snap = del2.conversation.unwrap();
    let child2_conv = child2_snap.summary.unwrap().conversation_id;
    let child2_att = child2_snap.attempts[0].attempt_id.clone();
    wait_grpc_attempt_status(
        &client,
        &ws_id,
        &child2_conv,
        &child2_att,
        AttemptStatus::Completed,
    )
    .await;

    let main_after_children = client
        .thread_service()
        .get_conversation(GetConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv.clone(),
            limit: 100,
            before_item_seq: 0,
        })
        .await
        .unwrap()
        .into_inner();
    let completed_card = main_after_children
        .items
        .iter()
        .find(|i| i.kind == "child_completed")
        .expect("UI child must post child_completed card to Main");
    let completed_meta: serde_json::Value =
        serde_json::from_str(&completed_card.metadata_json).unwrap();
    assert_eq!(completed_meta["child_attempt_id"], child1_att);
    assert!(completed_meta["total_lines_added"].as_i64().unwrap() >= 2);
    assert!(
        main_after_children
            .items
            .iter()
            .any(|i| i.kind == "child_blocker"),
        "UI child blocker must propagate to Main"
    );
    assert!(
        !main_after_children
            .work_requests
            .iter()
            .any(|r| r.source_kind == WorkRequestSource::ChildCompletionWake as i32),
        "developer UI child delegation must NOT auto-wake Main (wake_parent=false)"
    );
    assert!(
        main_after_children
            .delegations
            .iter()
            .any(|d| d.delegation_id == del1_rec.delegation_id
                && d.status == DelegationStatus::Completed as i32)
    );
    assert!(
        main_after_children
            .delegations
            .iter()
            .any(|d| d.child_conversation_id == child2_conv
                && d.status == DelegationStatus::Blocked as i32)
    );

    // -------------------------------------------------------------------------
    // Finding 5: Review `baseline_checkpoint_oid` tracks canonical checkpoint at pin time
    // across dirty synthetic pins, clean manual commits, and subsequent agent checkpoints.
    // -------------------------------------------------------------------------
    let task_after_c1 = client
        .workspace_service()
        .get_task(GetTaskRequest {
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(task_after_c1.summary.unwrap().blocker_count, 1);
    let c1_oid = task_after_c1
        .repos
        .iter()
        .find(|r| r.repo_name == "api")
        .unwrap()
        .latest_checkpoint_oid
        .clone();
    assert!(!c1_oid.is_empty());

    let api_dir = fixture
        .root
        .join("workspaces")
        .join(&ws_id)
        .join("tasks")
        .join(&task_id)
        .join("repos")
        .join("api");

    // 1. Dirty manual edit on idle `api` -> synthetic pin differs from C1, baseline stays C1!
    fs::write(api_dir.join("manual_dirty.txt"), "dirty edit\n").unwrap();
    let rev_dirty = client
        .thread_service()
        .start_review(StartReviewRequest {
            command_id: "cmd-m210-rev-dirty".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            prompt: "Review dirty manual edit".to_owned(),
            provider_instance_id: codex_pi.clone(),
            model: "gpt-5.4".to_owned(),
            effort: "high".to_owned(),
            target_repos: vec!["api".to_owned()],
        })
        .await
        .unwrap()
        .into_inner();
    let rev_dirty_conv = rev_dirty.conversation.unwrap();
    let rev_dirty_summary = rev_dirty_conv.summary.unwrap();
    let rev_dirty_manifest: serde_json::Value =
        serde_json::from_str(&rev_dirty_summary.pinned_refs_json).unwrap();
    assert_eq!(rev_dirty_manifest[&api_repo_id]["dirty"], true);
    assert_ne!(rev_dirty_manifest[&api_repo_id]["pinned_oid"], c1_oid);
    assert_eq!(
        rev_dirty_manifest[&api_repo_id]["baseline_checkpoint_oid"],
        c1_oid
    );
    wait_grpc_attempt_status(
        &client,
        &ws_id,
        &rev_dirty_summary.conversation_id,
        &rev_dirty_conv.attempts[0].attempt_id,
        AttemptStatus::Completed,
    )
    .await;

    // 2. Clean manual commit M1 on idle `api` -> pinned_oid == M1 (!= C1), baseline stays C1!
    git(&api_dir, &["add", "-A"]);
    git(&api_dir, &["commit", "-m", "clean manual commit M1"]);
    let rev_clean = client
        .thread_service()
        .start_review(StartReviewRequest {
            command_id: "cmd-m210-rev-clean".to_owned(),
            workspace_id: ws_id.clone(),
            task_id: task_id.clone(),
            prompt: "Review clean manual commit".to_owned(),
            provider_instance_id: codex_pi.clone(),
            model: "gpt-5.4".to_owned(),
            effort: "high".to_owned(),
            target_repos: vec!["api".to_owned()],
        })
        .await
        .unwrap()
        .into_inner();
    let rev_clean_conv = rev_clean.conversation.unwrap();
    let rev_clean_summary = rev_clean_conv.summary.unwrap();
    let rev_clean_manifest: serde_json::Value =
        serde_json::from_str(&rev_clean_summary.pinned_refs_json).unwrap();
    assert_eq!(rev_clean_manifest[&api_repo_id]["dirty"], false);
    assert_ne!(rev_clean_manifest[&api_repo_id]["pinned_oid"], c1_oid);
    assert_eq!(
        rev_clean_manifest[&api_repo_id]["baseline_checkpoint_oid"],
        c1_oid
    );
    wait_grpc_attempt_status(
        &client,
        &ws_id,
        &rev_clean_summary.conversation_id,
        &rev_clean_conv.attempts[0].attempt_id,
        AttemptStatus::Completed,
    )
    .await;

    // 3. Subsequent agent checkpoint C2 advances `latest_checkpoint_oid` beyond baseline C1!
    let enq_c2 = client
        .thread_service()
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-m210-c2".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv.clone(),
            provider_instance_id: codex_pi,
            model: "gpt-5.4".to_owned(),
            effort: "high".to_owned(),
            options_json: r#"{"approval_policy":"never"}"#.to_owned(),
            prompt: "ADVANCE_API_C2".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap()
        .into_inner();
    wait_grpc_attempt_status(
        &client,
        &ws_id,
        &main_conv,
        &enq_c2.attempt.unwrap().attempt_id,
        AttemptStatus::Completed,
    )
    .await;

    let task_after_c2 = client
        .workspace_service()
        .get_task(GetTaskRequest {
            workspace_id: ws_id,
            task_id,
        })
        .await
        .unwrap()
        .into_inner();
    let c2_oid = &task_after_c2
        .repos
        .iter()
        .find(|r| r.repo_name == "api")
        .unwrap()
        .latest_checkpoint_oid;
    assert_ne!(c2_oid, &c1_oid);
    assert_ne!(
        c2_oid.as_str(),
        rev_dirty_manifest[&api_repo_id]["pinned_oid"]
            .as_str()
            .unwrap()
    );
    assert_ne!(
        c2_oid.as_str(),
        rev_clean_manifest[&api_repo_id]["pinned_oid"]
            .as_str()
            .unwrap()
    );

    stop_async(&fixture.paths()).await.unwrap();
}

#[tokio::test]
async fn github_sign_in_uses_a_private_profile_config_and_keeps_the_default_account() {
    use devcroft_next_protocol::v1::{GetGitHubAccountRequest, OpenGitHubLoginRequest};
    use std::os::unix::fs::PermissionsExt;

    let fixture = GrpcFixture::new(None);
    let default_config = fixture.home.join(".config/gh");
    fs::create_dir_all(&default_config).unwrap();
    fs::write(default_config.join("login"), "personal-user\n").unwrap();
    let bin = fixture._temp.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let gh = bin.join("gh");
    fs::write(&gh, r#"#!/bin/sh
set -eu
[ "$GH_PROMPT_DISABLED" = 1 ]
[ -z "${GH_TOKEN+x}${GITHUB_TOKEN+x}${GH_ENTERPRISE_TOKEN+x}${GITHUB_ENTERPRISE_TOKEN+x}${GH_HOST+x}${GH_REPO+x}" ]
case "$*" in
  'api user --hostname github.com --jq .login')
    if [ ! -f "$GH_CONFIG_DIR/login" ]; then exit 4; fi
    cat "$GH_CONFIG_DIR/login"
    ;;
  'auth login --hostname github.com --web --insecure-storage')
    [ "$PWD" = "$GH_CONFIG_DIR" ]
    [ "$GIT_CONFIG_GLOBAL" = "$GH_CONFIG_DIR/gitconfig" ]
    printf 'work-user\n' > "$GH_CONFIG_DIR/login"
    ;;
  *) exit 2 ;;
esac
"#).unwrap();
    fs::set_permissions(&gh, fs::Permissions::from_mode(0o700)).unwrap();
    let path = std::env::join_paths(
        std::iter::once(bin).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let (child, client) = fixture
        .start_and_connect_with_env(&[
            ("PATH", path.to_str().unwrap()),
            ("GH_CONFIG_DIR", ""),
            ("XDG_CONFIG_HOME", ""),
            ("GH_TOKEN", "ignored-test-token"),
            ("GH_REPO", "other/repo"),
        ])
        .await;
    let _guard = ChildGuard(Some(child));
    let mut profiles = client.profile_service();
    let mut terminals = client.terminal_service();
    let personal = profiles
        .upsert_profile(UpsertProfileRequest {
            command_id: "personal-profile".into(),
            name: "Personal".into(),
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let work = profiles
        .upsert_profile(UpsertProfileRequest {
            command_id: "work-profile".into(),
            name: "Work".into(),
            use_managed_github_config: true,
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let get = |profile_id: &str| GetGitHubAccountRequest {
        profile_id: profile_id.into(),
    };
    let login = |profile_id: &str| OpenGitHubLoginRequest {
        profile_id: profile_id.into(),
    };
    assert_eq!(
        profiles
            .get_git_hub_account(get(&work.profile_id))
            .await
            .unwrap()
            .into_inner()
            .login,
        ""
    );
    assert_eq!(
        terminals
            .open_git_hub_login(login(&personal.profile_id))
            .await
            .unwrap_err()
            .code(),
        tonic::Code::FailedPrecondition
    );
    let terminal = terminals
        .open_git_hub_login(login(&work.profile_id))
        .await
        .unwrap()
        .into_inner();
    let private_config = fixture
        .root
        .canonicalize()
        .unwrap()
        .join("profiles/work/gh");
    assert_eq!(Path::new(&terminal.cwd), private_config);
    assert_eq!(
        fs::metadata(&private_config).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while !private_config.join("login").is_file() {
        assert!(
            Instant::now() < deadline,
            "GitHub sign-in did not reach the fixture"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    for (profile, expected) in [(&work, "work-user"), (&personal, "personal-user")] {
        assert_eq!(
            profiles
                .get_git_hub_account(get(&profile.profile_id))
                .await
                .unwrap()
                .into_inner()
                .login,
            expected
        );
    }
    stop_async(&fixture.paths()).await.unwrap();
}

#[tokio::test]
async fn task_pull_requests_use_profile_github_config_and_keep_the_last_successful_head() {
    use std::os::unix::fs::PermissionsExt;

    use devcroft_next_protocol::v1::{
        LinkTaskPullRequestRequest, ListPullRequestsRequest, SyncPullRequestsRequest,
        UnlinkTaskPullRequestRequest,
    };
    use serde_json::{Value, json};

    let fixture = GrpcFixture::new(None);
    let (sources, _) = fixture.seed_git_repos(&["api"]);
    let origin = "https://github.com/example-org/api.git";
    let git_config = fixture._temp.path().join("gitconfig");
    fs::write(
        &git_config,
        format!("[url \"{}\"]\n  insteadOf = {origin}\n", sources[0]),
    )
    .unwrap();

    let bin = fixture._temp.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let gh = bin.join("gh");
    fs::write(&gh, r#"#!/bin/sh
set -eu
[ "$GH_PROMPT_DISABLED" = 1 ]
[ -z "${GITHUB_TOKEN+x}${GH_ENTERPRISE_TOKEN+x}${GITHUB_ENTERPRISE_TOKEN+x}${GH_HOST+x}${GH_REPO+x}${GIT_CONFIG_GLOBAL+x}" ]
case "$*" in
  'config get user --host github.com')
    [ -z "${GH_TOKEN+x}" ]
    cat "$GH_CONFIG_DIR/selected-user"
    exit
    ;;
  'auth token --hostname github.com --user work-user')
    [ -z "${GH_TOKEN+x}" ]
    cat "$GH_CONFIG_DIR/token"
    exit
    ;;
esac
[ "$#" = 7 ] && [ "$1 $2 $3 $4 $5 $6" = "pr view 42 --repo github.com/example-org/api --json" ]
if [ -f "$GH_CONFIG_DIR/selected-user" ]; then
    [ "$GH_TOKEN" = "work-fixture-token" ]
else
    [ -z "${GH_TOKEN+x}" ]
fi
[ -f "$GH_CONFIG_DIR/response" ]
echo view >> "$GH_CONFIG_DIR/calls"
if [ -f "$GH_CONFIG_DIR/hold" ]; then
    rm "$GH_CONFIG_DIR/hold"
    cp "$GH_CONFIG_DIR/response" "$GH_CONFIG_DIR/held-response"
    touch "$GH_CONFIG_DIR/started"
    for i in $(seq 1 100); do
        [ -f "$GH_CONFIG_DIR/release" ] && break
        sleep 0.02
    done
    cat "$GH_CONFIG_DIR/held-response"
elif [ -f "$GH_CONFIG_DIR/error" ]; then
    cat "$GH_CONFIG_DIR/error" >&2
    exit 1
else
    cat "$GH_CONFIG_DIR/response"
fi
"#).unwrap();
    fs::set_permissions(&gh, fs::Permissions::from_mode(0o700)).unwrap();
    let path = std::env::join_paths(
        std::iter::once(bin).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let configs = ["Work", "Personal"].map(|name| fixture._temp.path().join(name));
    let (child, client) = fixture
        .start_and_connect_with_env(&[
            ("PATH", path.to_str().unwrap()),
            ("GIT_CONFIG_GLOBAL", git_config.to_str().unwrap()),
            ("GH_CONFIG_DIR", configs[1].to_str().unwrap()),
            ("GH_TOKEN", "ignored-test-token"),
            ("GITHUB_TOKEN", "ignored-test-token"),
            ("GH_ENTERPRISE_TOKEN", "ignored-test-token"),
            ("GITHUB_ENTERPRISE_TOKEN", "ignored-test-token"),
            ("GH_REPO", "other/repo"),
            ("GH_HOST", "other.example"),
        ])
        .await;
    let _guard = ChildGuard(Some(child));

    let response = |head: &str, checks: Value| {
        json!({
            "number": 42, "url": "https://github.com/Example-Org/api/pull/42",
            "title": "Add CI", "author": {"login": "test-user"}, "state": "OPEN",
            "baseRefName": "main", "headRefName": "checks",
            "baseRefOid": "a".repeat(40), "headRefOid": head.repeat(40),
            "statusCheckRollup": checks,
        })
        .to_string()
    };
    let passed = response(
        "b",
        json!([{
            "__typename": "CheckRun", "name": "Build", "workflowName": "CI",
            "status": "COMPLETED", "conclusion": "SUCCESS"
        }]),
    );
    let failed = response(
        "c",
        json!([
            {"__typename": "StatusContext", "context": "integration", "state": "FAILURE"},
            {"__typename": "CheckRun", "name": "Package", "status": "IN_PROGRESS", "conclusion": ""}
        ]),
    );
    for config in &configs {
        fs::create_dir(config).unwrap();
        fs::write(config.join("hosts.yml"), "github.com: {}\n").unwrap();
        fs::write(config.join("response"), &passed).unwrap();
    }
    let mut workspaces = client.workspace_service();
    let mut scopes = Vec::new();
    for (name, config) in ["Work", "Personal"].into_iter().zip(&configs) {
        let profile = client
            .profile_service()
            .upsert_profile(UpsertProfileRequest {
                command_id: format!("pr-profile-{name}"),
                name: name.into(),
                gh_config_dir: if name == "Personal" {
                    String::new()
                } else {
                    config.to_string_lossy().into_owned()
                },
                ..Default::default()
            })
            .await
            .unwrap()
            .into_inner();
        let workspace = workspaces
            .create_workspace(CreateWorkspaceRequest {
                command_id: format!("pr-workspace-{name}"),
                profile_id: profile.profile_id,
                name: name.into(),
                clone_urls: vec![origin.into()],
                ..Default::default()
            })
            .await
            .unwrap()
            .into_inner();
        let workspace_id = workspace.summary.unwrap().workspace_id;
        let create_task = |suffix: &str| CreateTaskRequest {
            command_id: format!("pr-task-{name}-{suffix}"),
            workspace_id: workspace_id.clone(),
            title: format!("PR task {suffix}"),
            ..Default::default()
        };
        let task = workspaces
            .create_task(create_task("first"))
            .await
            .unwrap()
            .into_inner();
        let other = workspaces
            .create_task(create_task("second"))
            .await
            .unwrap()
            .into_inner();
        scopes.push((
            workspace_id,
            workspace.repos[0].workspace_repo_id.clone(),
            task.summary.unwrap().task_id,
            other.summary.unwrap().task_id,
        ));
    }

    let (workspace_id, repo_id, task_id, other_task) = &scopes[0];
    let mut content = client.content_service();
    let link = LinkTaskPullRequestRequest {
        command_id: "link-1".into(),
        workspace_id: workspace_id.clone(),
        task_id: task_id.clone(),
        workspace_repo_id: repo_id.clone(),
        pull_request: "https://github.com/EXAMPLE-ORG/api/pull/42#checks".into(),
    };
    for invalid in [
        LinkTaskPullRequestRequest {
            pull_request: "https://github.com/example-org/other/pull/42".into(),
            ..link.clone()
        },
        LinkTaskPullRequestRequest {
            pull_request: "https://github.com.example.net/example-org/api/pull/42".into(),
            ..link.clone()
        },
    ] {
        assert_eq!(
            content
                .link_task_pull_request(invalid)
                .await
                .unwrap_err()
                .code(),
            tonic::Code::InvalidArgument
        );
    }
    assert!(!configs[0].join("calls").exists());
    for selected_user in [None, Some("work-user\n")] {
        if let Some(login) = selected_user {
            fs::write(configs[0].join("selected-user"), login).unwrap();
        }
        let error = content
            .link_task_pull_request(link.clone())
            .await
            .unwrap_err();
        assert!(error.message().contains("custom config directory"));
        assert!(!configs[0].join("calls").exists());
        assert!(!configs[1].join("calls").exists());
    }
    fs::write(configs[0].join("token"), "work-fixture-token\n").unwrap();
    let id = content
        .link_task_pull_request(link.clone())
        .await
        .unwrap()
        .into_inner()
        .pull_request_id;
    for duplicate in [
        link.clone(),
        LinkTaskPullRequestRequest {
            command_id: "link-duplicate".into(),
            pull_request: "42".into(),
            ..link.clone()
        },
    ] {
        assert_eq!(
            content
                .link_task_pull_request(duplicate)
                .await
                .unwrap()
                .into_inner()
                .pull_request_id,
            id
        );
    }
    let move_link = LinkTaskPullRequestRequest {
        command_id: "move-pr".into(),
        task_id: other_task.clone(),
        ..link
    };
    assert_eq!(
        content
            .link_task_pull_request(move_link.clone())
            .await
            .unwrap_err()
            .code(),
        tonic::Code::FailedPrecondition
    );
    let calls = |config: &Path| {
        fs::read_to_string(config.join("calls"))
            .unwrap()
            .lines()
            .count()
    };
    assert_eq!(calls(&configs[0]), 1);
    assert!(!configs[1].join("calls").exists());

    let scope = GetTaskRequest {
        workspace_id: workspace_id.clone(),
        task_id: task_id.clone(),
    };
    let first = workspaces
        .get_task(scope.clone())
        .await
        .unwrap()
        .into_inner()
        .pull_requests
        .remove(0);
    assert_eq!(first.head_oid, "b".repeat(40));
    assert_eq!(first.base_oid, "a".repeat(40));
    assert_eq!(first.url, "https://github.com/example-org/api/pull/42");
    assert_eq!(
        serde_json::from_str::<Value>(&first.checks_json).unwrap(),
        json!([{"name": "CI / Build", "status": "passed"}])
    );

    let refresh = SyncPullRequestsRequest {
        command_id: "refresh-pr".into(),
        workspace_id: workspace_id.clone(),
        task_id: task_id.clone(),
    };
    fs::write(configs[0].join("hold"), "").unwrap();
    let mut parallel_client = client.content_service();
    let slow_refresh = refresh.clone();
    let slow = tokio::spawn(async move {
        parallel_client
            .sync_pull_requests(slow_refresh)
            .await
            .unwrap()
    });
    let deadline = Instant::now() + Duration::from_secs(3);
    while !configs[0].join("started").exists() {
        assert!(
            Instant::now() < deadline,
            "the held GitHub process did not start"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    fs::write(configs[0].join("response"), &failed).unwrap();
    let mut parallel_client = client.content_service();
    let fast_refresh = SyncPullRequestsRequest {
        command_id: "refresh-new-head".into(),
        ..refresh.clone()
    };
    let fast = tokio::spawn(async move {
        parallel_client
            .sync_pull_requests(fast_refresh)
            .await
            .unwrap()
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(calls(&configs[0]), 2);
    fs::write(configs[0].join("release"), "").unwrap();
    slow.await.unwrap();
    let second = fast.await.unwrap().into_inner().pull_requests.remove(0);
    assert_eq!(second.head_oid, "c".repeat(40));
    assert_eq!(
        serde_json::from_str::<Value>(&second.checks_json).unwrap(),
        json!([
            {"name": "integration", "status": "failed"}, {"name": "Package", "status": "pending"}
        ])
    );

    for (failure, expected) in [
        ("HTTP 401: gh auth login", "Sign in to GitHub"),
        ("HTTP 429: API rate limit exceeded", "rate limited"),
        ("HTTP 404: Not Found", "unavailable"),
        ("dial tcp: network unavailable", "Check the connection"),
    ] {
        fs::write(configs[0].join("error"), failure).unwrap();
        let stale = content
            .sync_pull_requests(refresh.clone())
            .await
            .unwrap()
            .into_inner()
            .pull_requests
            .remove(0);
        assert!(stale.refresh_error.contains(expected));
        assert_eq!(stale.head_oid, second.head_oid);
        assert_eq!(stale.checks_json, second.checks_json);
        assert_eq!(stale.synced_at_ms, second.synced_at_ms);
    }
    let projected = workspaces
        .get_task(scope.clone())
        .await
        .unwrap()
        .into_inner()
        .pull_requests
        .remove(0);
    assert_eq!(projected.head_oid, second.head_oid);
    assert!(projected.refresh_error.contains("Check the connection"));

    fs::remove_file(configs[0].join("error")).unwrap();
    fs::write(configs[0].join("response"), response("d", json!([]))).unwrap();
    let recovered = content
        .sync_pull_requests(refresh)
        .await
        .unwrap()
        .into_inner()
        .pull_requests
        .remove(0);
    assert_eq!(recovered.head_oid, "d".repeat(40));
    assert_eq!(recovered.checks_json, "[]");
    assert!(recovered.refresh_error.is_empty());

    let unlink = UnlinkTaskPullRequestRequest {
        command_id: "unlink-pr".into(),
        workspace_id: workspace_id.clone(),
        task_id: task_id.clone(),
        pull_request_id: id.clone(),
    };
    assert!(
        content
            .unlink_task_pull_request(unlink.clone())
            .await
            .unwrap()
            .into_inner()
            .unlinked
    );
    assert!(
        workspaces
            .get_task(scope)
            .await
            .unwrap()
            .into_inner()
            .pull_requests
            .is_empty()
    );
    assert!(
        content
            .list_pull_requests(ListPullRequestsRequest {
                workspace_id: workspace_id.clone(),
                task_id: task_id.clone(),
                ..Default::default()
            })
            .await
            .unwrap()
            .into_inner()
            .pull_requests
            .is_empty()
    );
    let workspace_prs_after_unlink = content
        .list_pull_requests(ListPullRequestsRequest {
            workspace_id: workspace_id.clone(),
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner()
        .pull_requests;
    assert_eq!(workspace_prs_after_unlink.len(), 1);
    assert!(workspace_prs_after_unlink[0].task_id.is_empty());
    assert_eq!(
        content
            .link_task_pull_request(move_link)
            .await
            .unwrap()
            .into_inner()
            .pull_request_id,
        id
    );
    assert!(
        content
            .unlink_task_pull_request(unlink)
            .await
            .unwrap()
            .into_inner()
            .unlinked
    );
    let linked = content
        .list_pull_requests(ListPullRequestsRequest {
            workspace_id: workspace_id.clone(),
            task_id: other_task.clone(),
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner()
        .pull_requests
        .remove(0);
    assert_eq!(linked.task_id, *other_task);

    let (workspace_id, workspace_repo_id, task_id, _) = &scopes[1];
    fs::write(configs[1].join("response"), response("e", Value::Null)).unwrap();
    content
        .link_task_pull_request(LinkTaskPullRequestRequest {
            command_id: "pr-personal".into(),
            workspace_id: workspace_id.clone(),
            task_id: task_id.clone(),
            workspace_repo_id: workspace_repo_id.clone(),
            pull_request: "42".into(),
        })
        .await
        .unwrap();
    assert_eq!(calls(&configs[1]), 1);
    let personal = workspaces
        .get_task(GetTaskRequest {
            workspace_id: workspace_id.clone(),
            task_id: task_id.clone(),
        })
        .await
        .unwrap()
        .into_inner()
        .pull_requests
        .remove(0);
    assert_eq!(personal.head_oid, "e".repeat(40));
    assert_eq!(personal.checks_json, "[]");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn grpc_wiki_versions_conflicts_events_and_index_rebuild() {
    use devcroft_next_protocol::v1::*;
    use prost::Message;

    let fixture = GrpcFixture::new(None);
    let (host, client) = fixture.start_and_connect().await;
    let host = ChildGuard(Some(host));
    let root = fixture.paths().wiki_dir();
    let mut wiki = client.wiki_service();
    let mut events = wiki
        .subscribe_wiki_events(SubscribeWikiEventsRequest {})
        .await
        .unwrap()
        .into_inner();
    assert!(events.message().await.unwrap().unwrap().resnapshot_required);
    assert!(
        wiki.list_entries(ListWikiEntriesRequest::default())
            .await
            .unwrap()
            .into_inner()
            .entries
            .is_empty()
    );

    fs::write(root.join("staged.txt"), "external staging").unwrap();
    git(&root, &["add", "staged.txt"]);
    let source = "---\ntitle: Setup\ntags: [onboarding]\n---\nUse the quartz connector.\n";
    let slug = "handbook/setup";
    let create = UpsertWikiEntryRequest {
        command_id: "wiki-create".into(),
        slug: slug.into(),
        source: source.into(),
        ..Default::default()
    };
    let created = wiki
        .upsert_entry(create.clone())
        .await
        .unwrap()
        .into_inner();
    assert_eq!(
        git(&root, &["show", "--format=", "--name-only", "HEAD"]).trim(),
        "entries/handbook/setup.md"
    );
    assert_eq!(
        git(&root, &["diff", "--cached", "--name-only"]).trim(),
        "staged.txt"
    );
    let change = tokio::time::timeout(Duration::from_secs(2), events.message())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(change.kind, "wiki_entry_changed");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&change.payload_json).unwrap()["slug"],
        slug
    );
    let created_hash = created.entry.unwrap().content_sha256;

    wiki.upsert_entry(UpsertWikiEntryRequest {
        command_id: "wiki-links".into(),
        slug: "links".into(),
        source: "[[handbook/setup]] and [setup](devcroft:wiki/handbook/setup).\n".into(),
        ..Default::default()
    })
    .await
    .unwrap();
    let current = wiki
        .get_entry(GetWikiEntryRequest { slug: slug.into() })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(
        current
            .backlinks
            .iter()
            .map(|entry| entry.slug.as_str())
            .collect::<Vec<_>>(),
        ["links"]
    );
    assert_eq!(current.markdown, "Use the quartz connector.\n");

    let external = format!("{source}{}", "outside ".repeat(12_000));
    fs::write(root.join("entries/handbook/setup.md"), &external).unwrap();
    let save = UpsertWikiEntryRequest {
        command_id: "wiki-edit".into(),
        slug: slug.into(),
        source: "# Edited\n".into(),
        expected_content_sha256: created_hash,
    };
    let error = wiki.upsert_entry(save.clone()).await.unwrap_err();
    assert_eq!(error.code(), tonic::Code::FailedPrecondition);
    let details = WikiEntryConflict::decode(error.details()).unwrap();
    assert!(details.stale);
    let observed = details.current.unwrap();
    assert_eq!(observed.source, external);
    let edited = wiki
        .upsert_entry(UpsertWikiEntryRequest {
            expected_content_sha256: observed.content_sha256,
            ..save
        })
        .await
        .unwrap()
        .into_inner();
    let versions = wiki
        .list_entry_history(ListWikiEntryHistoryRequest { slug: slug.into() })
        .await
        .unwrap()
        .into_inner()
        .versions;
    assert_eq!(
        versions
            .iter()
            .map(|version| version.change.as_str())
            .collect::<Vec<_>>(),
        ["edited", "created"]
    );
    assert!(
        versions
            .iter()
            .all(|version| version.author_kind == "human")
    );
    let diff = wiki
        .diff_entry_version(DiffWikiEntryVersionRequest {
            slug: slug.into(),
            commit_oid: edited.commit_oid.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(diff.old_source, source);
    assert_eq!(diff.new_source, "# Edited\n");

    let undo = wiki
        .revert_entry(RevertWikiEntryRequest {
            command_id: "wiki-undo".into(),
            slug: slug.into(),
            commit_oid: edited.commit_oid.clone(),
            undo_change: true,
            expected_content_sha256: edited.entry.unwrap().content_sha256,
        })
        .await
        .unwrap()
        .into_inner();
    assert_ne!(undo.commit_oid, created.commit_oid);
    assert_eq!(undo.entry.unwrap().source, source);
    assert_eq!(
        git(&root, &["diff", "--cached", "--name-only"]).trim(),
        "staged.txt"
    );

    drop(events);
    drop(host);
    fs::remove_file(root.join(".devcroft-wiki.db")).unwrap();
    let (host, client) = fixture.start_and_connect().await;
    let _host = ChildGuard(Some(host));
    let mut wiki = client.wiki_service();
    let replayed = wiki
        .upsert_entry(create.clone())
        .await
        .unwrap()
        .into_inner();
    assert!(replayed.deduplicated);
    assert_eq!(replayed.commit_oid, created.commit_oid);
    let conflict = wiki
        .upsert_entry(UpsertWikiEntryRequest {
            source: "different".into(),
            ..create
        })
        .await
        .unwrap_err();
    assert_eq!(conflict.code(), tonic::Code::InvalidArgument);
    let results = wiki
        .search_wiki(SearchWikiRequest {
            query: "quar conn".into(),
            tag: "onboarding".into(),
            limit: 10,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(results.entries[0].slug, slug);
    let version = wiki
        .get_entry(GetWikiEntryRequest { slug: slug.into() })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(version.backlinks[0].slug, "links");
    let removed = wiki
        .delete_entry(DeleteWikiEntryRequest {
            command_id: "wiki-delete".into(),
            slug: slug.into(),
            expected_content_sha256: version.content_sha256,
        })
        .await
        .unwrap()
        .into_inner();
    assert!(removed.entry.is_none());
    let restored = wiki
        .revert_entry(RevertWikiEntryRequest {
            command_id: "wiki-restore".into(),
            slug: slug.into(),
            commit_oid: removed.commit_oid,
            undo_change: true,
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(restored.entry.unwrap().source, source);
}

#[tokio::test]
async fn general_chat_grpc_enqueue_stream_delete_and_profile_unblock() {
    use devcroft_next_protocol::v1::{DeleteGeneralChatRequest, ProviderInstanceInput};
    let fixture = GrpcFixture::new(None);
    let (child, client) = fixture.start_and_connect().await;
    let _guard = ChildGuard(Some(child));

    let profile = client
        .profile_service()
        .upsert_profile(UpsertProfileRequest {
            command_id: "cmd-gc-prof".to_owned(),
            profile_id: String::new(),
            name: "GeneralOps".to_owned(),
            provider_instances: vec![ProviderInstanceInput {
                provider_instance_id: String::new(),
                provider: ProviderKind::Scripted as i32,
                display_name: "Scripted".to_owned(),
                default_model: "scripted-1".to_owned(),
                default_effort: String::new(),
                config_json: "{}".to_owned(),
                role_bindings: Vec::new(),
            }],
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let profile_id = profile.profile_id.clone();
    let pi_id = profile.provider_instances[0].provider_instance_id.clone();

    let mut threads = client.thread_service();
    let created = threads
        .create_conversation(CreateConversationRequest {
            command_id: "cmd-gc-create-grpc".to_owned(),
            workspace_id: String::new(),
            profile_id: profile_id.clone(),
            task_id: String::new(),
            parent_conversation_id: String::new(),
            pull_request_id: String::new(),
            kind: ConversationKind::General as i32,
            title: "System check".to_owned(),
            provider_instance_id: pi_id.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    let conv_id = created.summary.unwrap().conversation_id;

    let enq = threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-gc-enq-grpc".to_owned(),
            workspace_id: String::new(),
            profile_id: profile_id.clone(),
            conversation_id: conv_id.clone(),
            provider_instance_id: pi_id,
            model: "scripted-1".to_owned(),
            effort: String::new(),
            options_json: serde_json::json!({
                "script_spec": { "chunks": [{ "text": "Host looks healthy.", "delay_ms": 5 }] }
            })
            .to_string(),
            prompt: "Check host health".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap()
        .into_inner();
    assert!(!enq.deduplicated);

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let snap = threads
            .get_conversation(GetConversationRequest {
                workspace_id: String::new(),
                profile_id: profile_id.clone(),
                conversation_id: conv_id.clone(),
                limit: 50,
                before_item_seq: 0,
            })
            .await
            .unwrap()
            .into_inner();
        if snap
            .attempts
            .last()
            .is_some_and(|a| a.status == AttemptStatus::Completed as i32)
        {
            assert_eq!(snap.work_requests.len(), 1);
            assert!(
                snap.items
                    .iter()
                    .any(|i| i.content.contains("Host looks healthy."))
            );
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "gRPC general chat timed out"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Rename general chat via RenameConversation RPC.
    let renamed = threads
        .rename_conversation(devcroft_next_protocol::v1::RenameConversationRequest {
            command_id: "cmd-gc-rename-grpc".to_owned(),
            workspace_id: String::new(),
            profile_id: profile_id.clone(),
            conversation_id: conv_id.clone(),
            title: "Host Diagnostics".to_owned(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(renamed.title, "Host Diagnostics");

    // DeleteProfile is blocked while the general chat exists.
    let blocked = client
        .profile_service()
        .delete_profile(DeleteProfileRequest {
            command_id: "cmd-gc-del-prof-1".to_owned(),
            profile_id: profile_id.clone(),
        })
        .await
        .unwrap_err();
    assert_eq!(blocked.code(), tonic::Code::FailedPrecondition);

    // DeleteGeneralChat succeeds and unblocks DeleteProfile.
    let deleted = threads
        .delete_general_chat(DeleteGeneralChatRequest {
            command_id: "cmd-gc-del-grpc".to_owned(),
            profile_id: profile_id.clone(),
            conversation_id: conv_id,
        })
        .await
        .unwrap()
        .into_inner();
    assert!(deleted.deleted);

    let prof_deleted = client
        .profile_service()
        .delete_profile(DeleteProfileRequest {
            command_id: "cmd-gc-del-prof-2".to_owned(),
            profile_id,
        })
        .await
        .unwrap()
        .into_inner();
    assert!(prof_deleted.deleted);
}
