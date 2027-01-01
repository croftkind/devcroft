use crate::support;

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use devcroft_client::{HostClient, Paths, stop_async};
use devcroft_protocol::{
    CHANNEL, PROTOCOL_MAJOR, ProtocolVersion,
    v1::{
        AnswerRequestRequest, ArchiveArtifactRequest, ArtifactAsset, ArtifactRevisionSummary,
        ArtifactUploadHeader, ArtifactUploadPart, AttemptStatus, CleanupSessionRequest,
        CloseTerminalRequest, ConversationKind, CreateConversationRequest, CreateTaskRequest,
        CreateWorkspaceRequest, DeleteProfileRequest, DeleteWorkspaceRequest, EnqueueWorkRequest,
        FileScope, GetArtifactAssetRequest, GetArtifactRequest, GetConversationRequest,
        GetDataDirectoryRequest, GetProfileRequest, GetSessionDiffRequest, GetSessionRequest,
        GetUsageSummaryRequest, HealthRequest, ListArtifactRevisionsRequest, ListArtifactsRequest,
        ListInboxRequest, ListProfilesRequest, ListProviderModelsRequest, ListTerminalsRequest,
        MarkInboxReadRequest, OpenTerminalRequest, ProviderInstanceInput, ProviderKind,
        ReadFileRequest, ResolveUncertainAttemptRequest, RetryAttemptRequest, SaveFileRequest,
        SessionDiffMode, SetDataDirectoryRequest, SubscribeEventsRequest, SubscribeInboxRequest,
        TerminalAttachInit, TerminalInput, TerminalResize, TerminalScope, UpsertArtifactRequest,
        UpsertProfileRequest, WorkRequestStatus, WorkspaceFileRef,
        artifact_upload_part::Part as UploadPart, terminal_input::Payload as InputPayload,
        terminal_output::Payload as OutputPayload,
    },
};
use tokio_stream::StreamExt;
use uuid::Uuid;

const HOST: &str = env!("CARGO_BIN_EXE_devcroft-host");

#[tokio::test]
async fn provider_sign_in_and_model_discovery_use_the_same_managed_home() {
    use devcroft_protocol::v1::OpenProviderLoginRequest;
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
            ("DEVCROFT_CODEX_BIN", codex.to_str().unwrap()),
            ("CODEX_HOME", global_dir.to_str().unwrap()),
            ("OPENAI_API_KEY", "placeholder"),
        ])
        .await;
    let _child = ChildGuard(Some(child));

    let profile = client
        .profile_service()
        .upsert_profile(UpsertProfileRequest {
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
    fs::write(managed.join("auth.json"), r#"{"OPENAI_API_KEY":"fixture"}"#).unwrap();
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

#[cfg(target_os = "macos")]
#[tokio::test]
#[ignore = "requires DEVCROFT_TEST_AGY_HOME signed in to Antigravity"]
async fn antigravity_live_subset_turn() {
    use devcroft_protocol::v1::ConversationSnapshot;

    let account = std::env::var("DEVCROFT_TEST_AGY_HOME").expect("signed-in Antigravity HOME");
    let fixture = GrpcFixture::new(None);
    let (source_paths, _) = fixture.seed_git_repos(&["api", "web", "shared"]);
    let (child, client) = fixture.start_and_connect().await;
    let _child = ChildGuard(Some(child));
    let profile = client
        .profile_service()
        .upsert_profile(UpsertProfileRequest {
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
    let task = fixture
        .session_with_checkouts(
            &client,
            workspace.clone(),
            "agy-task".into(),
            "Antigravity subset integration".into(),
        )
        .await;
    let session_id = task.summary.unwrap().session_id;
    let conversation = client
        .thread_service()
        .create_conversation(CreateConversationRequest {
            workspace_id: workspace.clone(),
            session_id: session_id.clone(),
            parent_conversation_id: task.main_conversation_id,
            kind: ConversationKind::SessionChild as i32,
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
        .join("sessions")
        .join(session_id)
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
    config_dir: PathBuf,
    ring_size: Option<usize>,
}

impl GrpcFixture {
    async fn session_with_checkouts(
        &self,
        client: &HostClient,
        workspace_id: String,
        session_id: String,
        title: String,
    ) -> devcroft_protocol::v1::Session {
        let repos = support::seed_idle_session(
            &self.root.join("workspaces").join(&workspace_id),
            &workspace_id,
            &session_id,
            &title,
        );
        client
            .workspace_service()
            .checkout_session_repos(devcroft_protocol::v1::CheckoutSessionReposRequest {
                workspace_id,
                session_id,
                repos,
            })
            .await
            .unwrap()
            .into_inner()
    }

    fn new(ring_size: Option<usize>) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let root = temp.path().join("sandbox");
        let config_dir = temp.path().join("config");
        fs::create_dir_all(&home).unwrap();
        Self {
            _temp: temp,
            home,
            root,
            config_dir,
            ring_size,
        }
    }

    fn paths(&self) -> Paths {
        Paths::resolve(&self.root).unwrap()
    }

    fn spawn_host_with_env(&self, extra_env: &[(&str, &str)]) -> Child {
        let mut cmd = Command::new(HOST);
        cmd.arg("serve")
            .env("HOME", &self.home)
            .env("DEVCROFT_DATA_DIR", &self.root)
            .env("DEVCROFT_CONFIG_DIR", &self.config_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(ring_size) = self.ring_size {
            cmd.env("DEVCROFT_EVENT_RING_SIZE", ring_size.to_string());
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
async fn unix_signals_stop_the_daemon_and_remove_its_socket() {
    let fixture = GrpcFixture::new(None);
    for signal in [libc::SIGTERM, libc::SIGINT] {
        let (child, _client) = fixture.start_and_connect().await;
        let mut guard = ChildGuard(Some(child));
        let child = guard.0.as_mut().unwrap();
        assert_eq!(unsafe { libc::kill(child.id() as i32, signal) }, 0);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success(), "signal {signal}: {status}");
                break;
            }
            assert!(Instant::now() < deadline, "daemon did not stop");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(!fixture.paths().socket.exists());
    }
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

    // Reject relative path without creating settings file.
    let relative_err = client
        .host_service()
        .set_data_directory(SetDataDirectoryRequest {
            data_dir: "relative".to_owned(),
        })
        .await
        .unwrap_err();
    assert_eq!(relative_err.code(), tonic::Code::InvalidArgument);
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
    let (source_paths, _) = fixture.seed_git_repos(&["api"]);
    let (child, client) = fixture.start_and_connect().await;
    let _guard = ChildGuard(Some(child));

    let mut profiles = client.profile_service();

    // Normalized profile directory names must also be unique.
    let norm_profile = profiles
        .upsert_profile(UpsertProfileRequest {
            name: "Foo Bar".into(),
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(norm_profile.directory_name, "foo-bar");
    for dup_name in ["FOO BAR", "foo-bar"] {
        assert_eq!(
            profiles
                .upsert_profile(UpsertProfileRequest {
                    name: dup_name.into(),
                    ..Default::default()
                })
                .await
                .unwrap_err()
                .code(),
            tonic::Code::InvalidArgument
        );
    }
    profiles
        .delete_profile(DeleteProfileRequest {
            profile_id: norm_profile.profile_id,
        })
        .await
        .unwrap();

    // Create Work profile and reject duplicate names.
    let create_req = UpsertProfileRequest {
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

    assert_eq!(
        profiles
            .upsert_profile(create_req)
            .await
            .unwrap_err()
            .code(),
        tonic::Code::InvalidArgument
    );

    // Update profile & verify ListProfiles / GetProfile / GetUsageSummary.
    let updated = profiles
        .upsert_profile(UpsertProfileRequest {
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
            ..Default::default()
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
            accent_color: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let ws_id = ws.summary.unwrap().workspace_id;

    let blocked_by_ws = profiles
        .delete_profile(DeleteProfileRequest {
            profile_id: created.profile_id.clone(),
        })
        .await
        .unwrap_err();
    assert_eq!(blocked_by_ws.code(), tonic::Code::FailedPrecondition);

    // Delete workspace, then create a general conversation referencing the profile -> still blocked!
    client
        .workspace_service()
        .delete_workspace(DeleteWorkspaceRequest {
            workspace_id: ws_id,
        })
        .await
        .unwrap();

    client
        .thread_service()
        .create_conversation(CreateConversationRequest {
            workspace_id: String::new(),
            profile_id: created.profile_id.clone(),
            session_id: String::new(),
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
            profile_id: created.profile_id.clone(),
        })
        .await
        .unwrap_err();
    assert_eq!(blocked_by_general.code(), tonic::Code::FailedPrecondition);

    // An unreferenced profile deletes cleanly.
    let personal_id = create_default_profile(&client, "Personal").await;
    let deleted = profiles
        .delete_profile(DeleteProfileRequest {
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
            accent_color: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = fixture
        .session_with_checkouts(
            &client,
            ws_id.clone(),
            "cmd-task-inbox".to_owned(),
            "Investigate crash".to_owned(),
        )
        .await;
    let session_id = task.summary.unwrap().session_id;
    let main_conv_id = task.main_conversation_id;

    // Create a child conversation too.
    let child_conv = client
        .thread_service()
        .create_conversation(CreateConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            session_id: session_id.clone(),
            parent_conversation_id: main_conv_id.clone(),
            pull_request_id: String::new(),
            kind: ConversationKind::SessionChild as i32,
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
    let ws_db_path = fixture.root.join("host.db");
    let conn = rusqlite::Connection::open(&ws_db_path).unwrap();
    devcroft_host::db::configure_scope(&conn, Some(&ws_id)).unwrap();
    conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
    conn.execute(
        "INSERT INTO main.work_requests (
             request_id, command_id, conversation_id, source_kind, provider_instance_id,
             model, prompt, status, created_at_ms, updated_at_ms
         ) VALUES ('req-uncertain', 'cmd-req-u', ?1, 'user', 'pi-codex', 'gpt-5.4', 'run', 'uncertain', 100, 100)",
        rusqlite::params![main_conv_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO main.attempts (
             attempt_id, request_id, attempt_no, status, cwd, locked_repos_json,
             error_message, created_at_ms
         ) VALUES ('att-uncertain', 'req-uncertain', 1, 'uncertain', '/tmp', '[\"api\"]', 'process could not be verified dead', 100)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO main.runtime_requests (
             runtime_request_id, attempt_id, conversation_id, native_request_id,
             kind, status, title, detail, created_at_ms
         ) VALUES ('rr-pending-1', 'att-uncertain', ?1, 'nat-1', 'permission', 'pending', 'Allow git commit?', 'Run git commit in api', 101)",
        rusqlite::params![main_conv_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO main.work_requests (
             request_id, command_id, conversation_id, source_kind, provider_instance_id,
             model, prompt, status, created_at_ms, updated_at_ms
         ) VALUES ('req-child-blocked', 'cmd-req-cb', ?1, 'parent_delegation', 'pi-codex', 'gpt-5.4', 'work', 'completed', 102, 102)",
        rusqlite::params![child_conv_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO main.delegations (
             delegation_id, command_id, session_id, parent_conversation_id,
             child_conversation_id, child_request_id, batch_id, wake_parent,
             status, result_summary, created_at_ms
         ) VALUES ('del-blocked-1', 'cmd-del-b1', ?1, ?2, ?3, 'req-child-blocked', 'batch-1', 1, 'blocked', 'Missing API schema decision', 103)",
        rusqlite::params![session_id, main_conv_id, child_conv_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO main.attempts (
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
    assert_eq!(rr_item.session_id, session_id);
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
    assert_eq!(completion.title, "Investigate crash");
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
    assert_eq!(newest.latest_completions.len(), 1);
    assert_eq!(newest.latest_completions[0].title, completion.title);
    assert_eq!(
        newest.latest_completions[0].inbox_item_id,
        completion.inbox_item_id
    );
    assert_eq!(newest.latest_completions[0].read_at_ms, 0);
    assert_eq!(newest.high_water_seq, listed.high_water_seq);

    let completion_read = inbox
        .mark_inbox_read(MarkInboxReadRequest {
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
    assert!(older.latest_completions.is_empty());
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
        assert_eq!(payload["item"]["inbox_item_id"], item.inbox_item_id);
        assert_eq!(payload["item"]["read_at_ms"], item.read_at_ms);
        assert_eq!(payload["unread_count"], unread);
    }

    // DeleteWorkspace must be blocked while uncertain attempt exists.
    let blocked_ws_del = client
        .workspace_service()
        .delete_workspace(DeleteWorkspaceRequest {
            workspace_id: ws_id.clone(),
        })
        .await
        .unwrap_err();
    assert_eq!(blocked_ws_del.code(), tonic::Code::FailedPrecondition);

    // Restart again: verify idempotency (no duplicates, read_at_ms preserved) and stale resolution.
    stop_async(&fixture.paths()).await.unwrap();
    let conn = rusqlite::Connection::open(&ws_db_path).unwrap();
    conn.execute(
        "UPDATE main.runtime_requests SET status = 'answered', resolved_at_ms = 200 WHERE runtime_request_id = 'rr-pending-1'",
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
    assert_eq!(
        open_after.latest_completions[0].read_at_ms,
        completion_read.read_at_ms
    );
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
async fn workspace_event_ring_overflow_sets_resnapshot_required() {
    let fixture = GrpcFixture::new(Some(3));
    let (source_paths, _) = fixture.seed_git_repos(&["api"]);
    let (child, client) = fixture.start_and_connect().await;
    let _guard = ChildGuard(Some(child));

    let profile_id = create_default_profile(&client, "Personal").await;
    let ws = client
        .workspace_service()
        .create_workspace(CreateWorkspaceRequest {
            command_id: "cmd-ws-conv".to_owned(),
            profile_id,
            name: "Personal WS".to_owned(),
            clone_urls: source_paths.clone(),
            accent_color: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let ws_id = ws.summary.as_ref().unwrap().workspace_id.clone();

    let idle = client
        .workspace_service()
        .create_workspace(CreateWorkspaceRequest {
            command_id: "idle-workspace".into(),
            profile_id: ws.summary.as_ref().unwrap().profile_id.clone(),
            name: "Idle".into(),
            clone_urls: source_paths,
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner()
        .summary
        .unwrap()
        .workspace_id;
    let idle_cursor = devcroft_host::db::open_sqlite(&fixture.root.join("host.db"))
        .unwrap()
        .query_row("SELECT MAX(seq) FROM stream_events", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap();
    client
        .task_service()
        .create_task(CreateTaskRequest {
            workspace_id: idle.clone(),
            title: "Retain me".into(),
            ..Default::default()
        })
        .await
        .unwrap();

    // Emit more workspace events than the size-3 event ring holds to verify resnapshot_required.
    let mut tasks = client.task_service();
    for index in 1..=6 {
        tasks
            .create_task(CreateTaskRequest {
                workspace_id: ws_id.clone(),
                title: format!("Ring event {index}"),
                ..Default::default()
            })
            .await
            .unwrap();
    }
    let mut stream = client
        .thread_service()
        .subscribe_events(SubscribeEventsRequest {
            workspace_id: ws_id,
            scope: "*".into(),
            after_seq: 1,
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    assert!(stream.next().await.unwrap().unwrap().resnapshot_required);

    let mut idle_stream = client
        .thread_service()
        .subscribe_events(SubscribeEventsRequest {
            workspace_id: idle,
            scope: "*".into(),
            after_seq: idle_cursor,
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let retained = tokio::time::timeout(Duration::from_secs(2), idle_stream.message())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(!retained.resnapshot_required);
    assert_eq!(retained.kind, "task_created");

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
) -> devcroft_protocol::v1::ConversationSnapshot {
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
) -> devcroft_protocol::v1::ConversationSnapshot {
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
            accent_color: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let ws_id = ws.summary.unwrap().workspace_id;

    let task = fixture
        .session_with_checkouts(
            &client,
            ws_id.clone(),
            "cmd-m24-crash-task".to_owned(),
            "Dirty crash lock retention".to_owned(),
        )
        .await;
    let session_id = task.summary.unwrap().session_id;
    let main_conv_id = task.main_conversation_id;
    let task_repos_dir = fixture
        .root
        .join("workspaces")
        .join(&ws_id)
        .join("sessions")
        .join(&session_id)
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
        .get_session(GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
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

    // Second session: Attempt A will be stamped with a confirmed-dead PID before restart so
    // startup recovery marks it `Interrupted` and auto-dispatches queued Request B on boot.
    let dead_session = fixture
        .session_with_checkouts(
            &client,
            ws_id.clone(),
            "cmd-rev-sq-dead".to_owned(),
            "Dead PID auto-resume session".to_owned(),
        )
        .await;
    let dead_session_id = dead_session.summary.unwrap().session_id;
    let dead_conv_id = dead_session.main_conversation_id;
    let dead_pause_spec = serde_json::json!({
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
    let dead_enq_a = client
        .thread_service()
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-rev-sq-a".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: dead_conv_id.clone(),
            provider_instance_id: scripted_pi.clone(),
            model: "scripted-v1".to_owned(),
            effort: String::new(),
            options_json: dead_pause_spec.to_string(),
            prompt: "Run A".to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await
        .unwrap()
        .into_inner();
    let dead_att_a_id = dead_enq_a.attempt.unwrap().attempt_id;
    wait_grpc_attempt_status(
        &client,
        &ws_id,
        &dead_conv_id,
        &dead_att_a_id,
        AttemptStatus::WaitingForInput,
    )
    .await;
    let queued_b_spec = serde_json::json!({
        "ack_delay_ms": 5,
        "chunks": [{"text": "Queued B ran after restart", "delay_ms": 5}],
        "write_files": [{"rel_path": "api/QUEUED_B_RAN.txt", "content": "resumed-on-startup\n"}]
    });
    let dead_enq_b = client
        .thread_service()
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-rev-sq-b".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: dead_conv_id.clone(),
            provider_instance_id: scripted_pi,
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
    let dead_req_b_id = dead_enq_b.work_request.unwrap().request_id;
    assert!(dead_enq_b.attempt.is_none());

    // Hard crash (SIGKILL) the host daemon!
    child.kill().unwrap();
    let _ = child.wait();
    drop(client);

    // Stamp dead_att_a_id with a guaranteed-dead PID while leaving att1 with NULL PID.
    let mut dead_proc = Command::new("/bin/sh")
        .args(["-c", "exit 0"])
        .spawn()
        .unwrap();
    let dead_pid = dead_proc.id() as i64;
    let _ = dead_proc.wait();
    {
        let conn = rusqlite::Connection::open(fixture.root.join("host.db")).unwrap();
        conn.execute(
            "UPDATE main.attempts SET process_pid = ?1, process_start_ms = 1 WHERE attempt_id = ?2",
            rusqlite::params![dead_pid, dead_att_a_id],
        )
        .unwrap();
    }

    // Restart the host -> dead_att_a_id recovers as Interrupted and auto-runs queued Request B,
    // while att1 recovers as Uncertain and retains all 3 locks!
    let (restarted_child, client) = fixture.start_and_connect().await;
    let _guard = ChildGuard(Some(restarted_child));

    let dead_after = wait_grpc_request_status(
        &client,
        &ws_id,
        &dead_conv_id,
        &dead_req_b_id,
        WorkRequestStatus::Completed,
    )
    .await;
    assert_eq!(
        dead_after
            .attempts
            .iter()
            .find(|a| a.attempt_id == dead_att_a_id)
            .unwrap()
            .status,
        AttemptStatus::Interrupted as i32
    );
    assert_eq!(
        fs::read_to_string(
            fixture
                .root
                .join("workspaces")
                .join(&ws_id)
                .join("sessions")
                .join(&dead_session_id)
                .join("repos/api/QUEUED_B_RAN.txt")
        )
        .unwrap(),
        "resumed-on-startup\n"
    );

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
        .get_session(GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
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
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            request_id: req1_id.clone(),
        })
        .await
        .unwrap_err();
    assert_eq!(retry_blocked.code(), tonic::Code::FailedPrecondition);

    let archive_blocked = client
        .workspace_service()
        .inspect_session_cleanup(GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
        })
        .await
        .unwrap_err();
    assert_eq!(archive_blocked.code(), tonic::Code::FailedPrecondition);

    // ResolveUncertainAttempt reconciles dirty-start checkpoints, prunes no-op repos, releases locks,
    // resolves Inbox, and auto-admits the queued follow-up!
    let resolve_req = ResolveUncertainAttemptRequest {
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

    let ws_db_path = fixture.root.join("host.db");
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

    // Approve attempt 2's permission request via AnswerRequest.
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
        .get_session(GetSessionRequest {
            workspace_id: ws_id,
            session_id,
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

#[cfg(unix)]
#[tokio::test]
async fn grpc_orchestrator_codex_adapter_subset_cwd_and_surviving_process_recovery() {
    use devcroft_protocol::v1::OpenProviderLoginRequest;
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
        prompt_text = prompt_text.rsplit("\n\n",1)[-1]
        sandbox_policy = params.get("sandboxPolicy") or {{}}
        info = {{
            "pid": os.getpid(),
            "cwd": os.getcwd(),
            "task_root": os.environ.get("DEVCROFT_SESSION_ROOT", ""),
            "tmpdir": os.environ.get("TMPDIR", ""),
            "sandbox_policy": sandbox_policy,
            "prompt": prompt_text,
        }}
        with open(record_path, "w") as f:
            json.dump(info, f)
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"turn": {{"id": turn_id}}}}}})
        if "SURVIVE_HOST_CRASH" in prompt_text:
            with open(os.path.join(os.getcwd(), "api", "SURVIVING.txt"), "w") as f:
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
            with open(os.path.join(os.getcwd(), "api", "CODEX_SUBSET.txt"), "w") as f:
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
    let env_vars = [("DEVCROFT_CODEX_BIN", fake_bin_str.as_str())];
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
            accent_color: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let ws_id = ws.summary.unwrap().workspace_id;

    let task = fixture
        .session_with_checkouts(
            &client,
            ws_id.clone(),
            "cmd-m24-codex-task".to_owned(),
            "Codex subset & surviving PID".to_owned(),
        )
        .await;
    let session_id = task.summary.unwrap().session_id;
    let main_conv_id = task.main_conversation_id;

    // Create a `session_child` conversation to test subset-repo lock (`api` only).
    let child_conv = client
        .thread_service()
        .create_conversation(CreateConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            session_id: session_id.clone(),
            parent_conversation_id: main_conv_id,
            pull_request_id: String::new(),
            kind: ConversationKind::SessionChild as i32,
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
        .join("sessions")
        .join(&session_id)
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
        task_repos_dir.canonicalize().unwrap()
    );
    assert_eq!(
        PathBuf::from(recorded["task_root"].as_str().unwrap())
            .canonicalize()
            .unwrap(),
        task_repos_dir.canonicalize().unwrap()
    );
    assert_eq!(recorded["sandbox_policy"]["type"], "dangerFullAccess");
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

    let task_uncertain = client
        .workspace_service()
        .get_session(GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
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
    // release the `api` write lock and resolve the Inbox item.
    let resolved = client
        .thread_service()
        .resolve_uncertain_attempt(ResolveUncertainAttemptRequest {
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
        .get_session(GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id,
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
async fn grpc_usage_summary_persists_only_for_the_reporting_instance() {
    use devcroft_protocol::v1::GetUsageSummaryRequest;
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
    let env = [("DEVCROFT_CODEX_BIN", fake_codex.to_str().unwrap())];
    let (child, client) = fixture.start_and_connect_with_env(&env).await;
    let _child = ChildGuard(Some(child));
    let mut profiles = client.profile_service();
    let profile = profiles
        .upsert_profile(UpsertProfileRequest {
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
        ..Default::default()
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
    let chat = fixture
        .session_with_checkouts(
            &client,
            workspace.clone(),
            "usage-session".into(),
            "Usage".into(),
        )
        .await
        .main_conversation_id;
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
    let badge = client
        .profile_service()
        .get_usage_summary(GetUsageSummaryRequest {
            provider_instance_id: used_id.clone(),
            ..request.clone()
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(badge.entries, [used.clone()]);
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
    let wake = conversation.cold_wake.unwrap();
    assert_eq!(wake.last_context_used_tokens, 15);
    assert_eq!(wake.last_context_capacity_tokens, 100);
    assert!(wake.last_activity_at_ms > 0);
    assert!(!wake.cache_likely_expired);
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
        if os.path.exists(log_path) and len(open(log_path).readlines()) == 3:
            send({{"jsonrpc": "2.0", "id": mid, "error": {{"code": -32602, "message": "missing rollout"}}}})
            continue
        thread_id = resumed_from or thread_id
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"thread": {{"id": thread_id}}}}}})
    elif method == "turn/start":
        prompt_text = ""
        for item in params.get("input", []):
            if isinstance(item, dict) and item.get("type") == "text":
                prompt_text += item.get("text", "")
        full = prompt_text
        prompt_text = full.rsplit("\n\n",1)[-1]
        append_log({{
            "thread_method": thread_method,
            "resumed_from": resumed_from,
            "cwd": os.getcwd(),
            "developer_instructions": dev_instructions,
            "prompt": prompt_text, "frame": full,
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
    let env_vars = [("DEVCROFT_CODEX_BIN", fake_bin_str.as_str())];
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
            accent_color: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let ws_id = ws.summary.unwrap().workspace_id;
    let task = fixture
        .session_with_checkouts(
            &client,
            ws_id.clone(),
            "cmd-rev-ho-task".to_owned(),
            "Queued handoff isolation".to_owned(),
        )
        .await;
    let session_id = task.summary.unwrap().session_id;
    let main_conv = task.main_conversation_id;

    // Create a Scripted child thread that holds `api` write lock while we queue TWO Codex turns
    // (`Prompt A` and `Prompt B`) on `session_main` BEFORE any native session exists!
    let blocker_child = client
        .thread_service()
        .create_conversation(CreateConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            session_id: session_id.clone(),
            parent_conversation_id: main_conv.clone(),
            pull_request_id: String::new(),
            kind: ConversationKind::SessionChild as i32,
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

    // Queue Prompt A (target: api) and Prompt B (target: api) on `session_main` while `api` is locked.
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

    // Queue C and D on a different repo to verify stable native session reuse.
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
            provider_instance_id: codex_pi.clone(),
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

    let rollover = devcroft_protocol::v1::RolloverConversationContextRequest {
        workspace_id: ws_id.clone(),
        conversation_id: main_conv.clone(),
    };
    assert_eq!(
        threads
            .rollover_conversation_context(rollover.clone())
            .await
            .unwrap_err()
            .code(),
        tonic::Code::FailedPrecondition
    );

    // Release the child's lock on `api` -> A, B, C, D execute strictly in order!
    threads
        .answer_request(AnswerRequestRequest {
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
    let before_rollover = wait_grpc_request_status(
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

    // Changing target repos keeps the native session and its root stable.
    assert_eq!(entries[2]["thread_method"], "thread/resume");
    assert_eq!(entries[2]["prompt"], "THIRD_QUEUED_PROMPT_C");
    assert_eq!(entries[2]["cwd"], entries[0]["cwd"]);
    let dev_c = entries[2]["developer_instructions"].as_str().unwrap();
    assert!(!dev_c.contains("FOURTH_QUEUED_PROMPT_D"));

    // Turn 4 (Prompt D on same `client` cwd): resume is rejected, so a fresh thread gets the handoff.
    assert!(entries[3]["resumed_from"].is_string());
    assert_eq!(entries[3]["thread_method"], "thread/start");
    assert_eq!(entries[3]["prompt"], "FOURTH_QUEUED_PROMPT_D");
    let history = |entry: &serde_json::Value| {
        let frame = entry["frame"].as_str().unwrap();
        assert!(
            !entry["developer_instructions"]
                .as_str()
                .unwrap()
                .contains("prior_conversation_handoff")
        );
        assert_eq!(frame.matches("<prior_conversation_handoff>").count(), 1);
        frame
            .split_inclusive("</prior_conversation_handoff>")
            .next()
            .unwrap()
            .to_owned()
    };
    for entry in &entries[..3] {
        assert!(
            !entry["frame"]
                .as_str()
                .unwrap()
                .contains("prior_conversation_handoff")
        );
    }
    let dev_d = history(&entries[3]);
    assert!(dev_d.contains("Git working tree was not refreshed"));
    assert!(dev_d.contains("THIRD_QUEUED_PROMPT_C"));
    assert!(dev_d.contains("REPLY_FOR:THIRD_QUEUED_PROMPT_C"));
    assert!(!dev_d.contains("FOURTH_QUEUED_PROMPT_D"));

    // No divider for the initial empty history or either successful resume.
    let deliveries: Vec<_> = before_rollover
        .items
        .iter()
        .filter(|item| item.kind == "context_handoff")
        .collect();
    assert_eq!(deliveries.len(), 1);
    let fallback: serde_json::Value = serde_json::from_str(&deliveries[0].metadata_json).unwrap();
    assert_eq!(fallback["reason"], "resume_fallback");
    assert_eq!(fallback["provider_instance_id"], codex_pi);
    let delivered = dev_d.as_str();
    assert_eq!(fallback["handoff"], delivered);
    assert_eq!(fallback["chars"], delivered.chars().count());

    let checkout = fixture
        .root
        .join("workspaces")
        .join(&ws_id)
        .join(&task.repos[0].canonical_rel_path);
    let branch = git(&checkout, &["branch", "--show-current"]);
    fs::write(checkout.join("unfinished.txt"), "WIP").unwrap();
    let checkpoint = client
        .rollover_conversation_context(rollover)
        .await
        .unwrap();
    assert_eq!(checkpoint.kind, "context_checkpoint");
    let saved: serde_json::Value = serde_json::from_str(&checkpoint.metadata_json).unwrap();
    assert_eq!(saved["source"], "deterministic");
    assert_eq!(saved["reason"], "rollover");
    let summary = saved["handoff"].as_str().unwrap();
    assert!(summary.contains("unfinished.txt"));
    assert_eq!(saved["chars"], summary.chars().count());
    assert_eq!(git(&checkout, &["branch", "--show-current"]), branch);
    assert_eq!(
        fs::read_to_string(checkout.join("unfinished.txt")).unwrap(),
        "WIP"
    );

    let next = threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "after-rollover".into(),
            workspace_id: ws_id.clone(),
            conversation_id: main_conv.clone(),
            provider_instance_id: codex_pi.clone(),
            effort: "low".into(),
            options_json: "{}".into(),
            prompt: "AFTER_ROLLOVER".into(),
            target_repos: vec!["client".into()],
            anchors_json: "[]".into(),
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner()
        .work_request
        .unwrap();
    let snapshot = wait_grpc_request_status(
        &client,
        &ws_id,
        &main_conv,
        &next.request_id,
        WorkRequestStatus::Completed,
    )
    .await;
    assert_eq!(snapshot.summary.unwrap().session_id, session_id);
    assert!(
        snapshot
            .items
            .iter()
            .any(|item| item.content == "FIRST_QUEUED_PROMPT_A")
    );
    assert!(snapshot.items.contains(&checkpoint));
    let log = fs::read_to_string(&log_file).unwrap();
    let turn: serde_json::Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
    assert_eq!(turn["thread_method"], "thread/start");
    assert!(turn["resumed_from"].is_null());
    assert_eq!(turn["cwd"], entries[3]["cwd"]);
    let handoff = history(&turn);
    for expected in [
        "## Goal",
        "FOURTH_QUEUED_PROMPT_D",
        "unfinished.txt",
        &branch,
    ] {
        assert!(
            handoff.contains(expected),
            "missing {expected} in {handoff}"
        );
    }
    assert!(!handoff.contains("AFTER_ROLLOVER"));

    assert_eq!(handoff, summary);
    assert_eq!(saved["handoff_state"]["version"], 1);
    assert!(saved["handoff_state"]["decisions"].is_null());
    assert!(!handoff.contains("Git working tree was not refreshed"));
    assert_eq!(
        snapshot
            .items
            .iter()
            .filter(|i| i.kind == "context_handoff")
            .count(),
        1,
        "an unchanged checkpoint should not appear twice"
    );

    // Switch away and back. Codex still has a native session, but it missed
    // the scripted turn. Neither delivery should enter the next transcript.
    for (provider, prompt, options_json) in [
        (
            &scripted_pi,
            "SWITCH_AWAY 🌍",
            serde_json::json!({"chunks":[{"text":"Scripted answer"}]}).to_string(),
        ),
        (&codex_pi, "SWITCH_BACK", "{}".to_owned()),
    ] {
        let request = threads
            .enqueue_work(EnqueueWorkRequest {
                command_id: prompt.to_owned(),
                workspace_id: ws_id.clone(),
                conversation_id: main_conv.clone(),
                provider_instance_id: provider.clone(),
                effort: "low".into(),
                options_json,
                prompt: prompt.into(),
                target_repos: vec!["client".into()],
                anchors_json: "[]".into(),
                ..Default::default()
            })
            .await
            .unwrap()
            .into_inner()
            .work_request
            .unwrap();
        let snapshot = wait_grpc_request_status(
            &client,
            &ws_id,
            &main_conv,
            &request.request_id,
            WorkRequestStatus::Completed,
        )
        .await;
        let attempt = snapshot
            .attempts
            .iter()
            .find(|a| a.request_id == request.request_id)
            .unwrap();
        let item = snapshot
            .items
            .iter()
            .find(|i| i.kind == "context_handoff" && i.attempt_id == attempt.attempt_id)
            .unwrap();
        let meta: serde_json::Value = serde_json::from_str(&item.metadata_json).unwrap();
        assert_eq!(meta["reason"], "provider_switch");
        assert_eq!(meta["provider_instance_id"], *provider);
        let text = meta["handoff"].as_str().unwrap();
        assert_eq!(meta["chars"], text.chars().count());
        assert!(
            text.starts_with("<prior_conversation_handoff>")
                && text.contains("FIRST_QUEUED_PROMPT_A")
        );
        assert!(text.contains("AFTER_ROLLOVER"));
        assert!(!text.contains(prompt));
        assert!(!text.contains("Handed off to"));
        if provider == &codex_pi {
            assert_eq!(item.content, "Handed off to Codex Test");
            assert!(text.contains("SWITCH_AWAY 🌍"));
            assert!(text.contains("Scripted answer"));
            let log = fs::read_to_string(&log_file).unwrap();
            let turn: serde_json::Value =
                serde_json::from_str(log.lines().last().unwrap()).unwrap();
            assert_eq!(history(&turn), text);
        }
    }

    stop_async(&fixture.paths()).await.unwrap();
}

#[tokio::test]
async fn grpc_artifact_topic_edits_are_atomic_and_preserve_history() {
    let fixture = GrpcFixture::new(None);
    let (child, client) = fixture.start_and_connect().await;
    let _guard = ChildGuard(Some(child));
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
    let mut content = client.artifact_service();
    use devcroft_protocol::v1::ChangeArtifactTopicRequest;
    let mut records = Vec::new();
    for topic in [None, Some("Toolbar"), Some("Website")] {
        records.push(
            content
                .upsert_artifact(UpsertArtifactRequest {
                    workspace_id: workspace_id.clone(),
                    title: "Design".into(),
                    mime_type: "text/markdown".into(),
                    topic: topic.map(String::from),
                    ..Default::default()
                })
                .await
                .unwrap()
                .into_inner()
                .artifact
                .unwrap(),
        );
    }
    records[1] = content
        .archive_artifact(ArchiveArtifactRequest {
            workspace_id: workspace_id.clone(),
            artifact_id: records[1].artifact_id.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    let edit = |ids: Vec<String>, source: &str, target: &str, merge| ChangeArtifactTopicRequest {
        workspace_id: workspace_id.clone(),
        artifact_ids: ids,
        source_topic: source.into(),
        topic: target.into(),
        merge,
    };
    let list = ListArtifactsRequest {
        workspace_id: workspace_id.clone(),
        include_archived: true,
        ..Default::default()
    };
    let first = records[0].artifact_id.clone();
    assert!(
        content
            .change_artifact_topic(edit(
                vec![first.clone(), "missing".into()],
                "",
                "Toolbar",
                false
            ))
            .await
            .is_err()
    );
    let before = content
        .list_artifacts(list.clone())
        .await
        .unwrap()
        .into_inner();
    assert!(before.artifacts.contains(&records[0]));
    let moved = content
        .change_artifact_topic(edit(vec![first], "", "toolbar", false))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(moved.topic, "Toolbar");
    content
        .change_artifact_topic(edit(vec![], "  TOOLbar ", "Controls", false))
        .await
        .unwrap();
    assert!(
        content
            .change_artifact_topic(edit(vec![], "Controls", "Website", false))
            .await
            .is_err()
    );
    content
        .change_artifact_topic(edit(vec![], "Controls", "Website", true))
        .await
        .unwrap();
    let merged = content
        .list_artifacts(list.clone())
        .await
        .unwrap()
        .into_inner();
    assert!(merged.artifacts.iter().all(|a| a.topic == "Website"));
    content
        .change_artifact_topic(edit(vec![], "Website", "", false))
        .await
        .unwrap();
    let after = content.list_artifacts(list).await.unwrap().into_inner();
    assert_eq!(after.artifacts.len(), 3);
    for mut record in records {
        record.topic.clear();
        assert!(after.artifacts.contains(&record));
    }
    stop_async(&fixture.paths()).await.unwrap();
}

#[tokio::test]
async fn grpc_artifact_revisions_history_and_archive_survive_restart() {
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
    let mut content = client.artifact_service();
    let publish = UpsertArtifactRequest {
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
        .upsert_artifact(UpsertArtifactRequest { ..change.clone() })
        .await
        .unwrap_err();
    assert_eq!(stale.code(), tonic::Code::FailedPrecondition);

    let workspace_dir = fixture.root.join("workspaces").join(&workspace_id);
    let artifact_dir = workspace_dir.join("artifacts").join(&first.artifact_id);
    let db = rusqlite::Connection::open(fixture.root.join("host.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER fail_artifact_revision BEFORE INSERT ON artifact_revisions
         BEGIN SELECT RAISE(ABORT, 'injected artifact commit failure'); END;",
    )
    .unwrap();
    let third = UpsertArtifactRequest {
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
    let guard = ChildGuard(Some(child));
    let mut content = client.artifact_service();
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
    let listing = ListArtifactsRequest {
        workspace_id: workspace_id.clone(),
        session_id: String::new(),
        include_archived: false,
    };
    let listed = content
        .list_artifacts(listing.clone())
        .await
        .unwrap()
        .into_inner();
    assert_eq!(listed.artifacts, vec![latest.artifact.unwrap()]);
    assert_eq!(listed.artifacts[0].archived_at_ms, None);

    let retried = content
        .upsert_artifact(third)
        .await
        .unwrap()
        .into_inner()
        .revision
        .unwrap();
    assert_eq!(retried.rev, 3);
    assert_eq!(retried.content, b"# Next\n");

    let history = ListArtifactRevisionsRequest {
        workspace_id: workspace_id.clone(),
        artifact_id: first.artifact_id.clone(),
    };
    let expected_history: Vec<_> = [&retried, &second, &first]
        .into_iter()
        .map(|revision| ArtifactRevisionSummary {
            rev: revision.rev,
            summary: revision.summary.clone(),
            created_at_ms: revision.created_at_ms,
            author: revision.author.clone(),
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
            workspace_id: workspace_id.clone(),
            title: "Invalid body".to_owned(),
            mime_type: "text/markdown".to_owned(),
            content: vec![0xff],
            ..Default::default()
        })
        .await
        .unwrap_err();
    assert_eq!(invalid_body.code(), tonic::Code::InvalidArgument);

    let archive_req = ArchiveArtifactRequest {
        workspace_id: workspace_id.clone(),
        artifact_id: first.artifact_id.clone(),
    };
    let archived = content
        .archive_artifact(archive_req.clone())
        .await
        .unwrap()
        .into_inner();
    assert!(archived.archived_at_ms.is_some());
    assert_eq!(archived.latest_rev, retried.rev);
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
            .archive_artifact(archive_req.clone())
            .await
            .unwrap()
            .into_inner(),
        archived
    );
    let db = rusqlite::Connection::open(fixture.root.join("host.db")).unwrap();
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
    let mut content = client.artifact_service();
    assert_eq!(
        content
            .archive_artifact(archive_req)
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
    for revision in [first, second, retried] {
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
            name: "Anchor fixture".to_owned(),
            provider_instances: vec![ProviderInstanceInput {
                provider: ProviderKind::Scripted as i32,
                display_name: "Scripted".to_owned(),
                config_json: r#"{"autoReply":true}"#.to_owned(),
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
    let mut content = client.artifact_service();
    let original = UpsertArtifactRequest {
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
            artifact_id: artifact_id.clone(),
            expected_rev: 1,
            content: "Revised instructions".as_bytes().to_vec(),
            ..original
        })
        .await
        .unwrap();
    let mut threads = client.thread_service();
    let conversation_id = fixture
        .session_with_checkouts(
            &client,
            ws.clone(),
            "anchor-session".into(),
            "Anchors".into(),
        )
        .await
        .main_conversation_id;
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
        provider_instance_id: provider_id.clone(),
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
            .any(|item| item.content.contains("Mock response generated locally"))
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
            "provider did not receive the attached quote; attempts: {:?}",
            snapshot.attempts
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
    let mut content = client.artifact_service();
    let publish = UpsertArtifactRequest {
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

    let update = UpsertArtifactRequest {
        artifact_id: first.artifact_id.clone(),
        expected_rev: first.rev,
        title: "Renamed".into(),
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
    let restore = devcroft_protocol::v1::RestoreArtifactRevisionRequest {
        workspace_id: read.workspace_id.clone(),
        artifact_id: first.artifact_id.clone(),
        rev: 1,
        expected_rev: 2,
        command_id: "restore-first".into(),
    };
    let restored = content
        .restore_artifact_revision(restore.clone())
        .await
        .unwrap()
        .into_inner();
    assert_eq!(restored.artifact.as_ref().unwrap().title, first.title);
    let revision = restored.revision.as_ref().unwrap();
    assert_eq!(revision.rev, 3);
    let conflict = content
        .restore_artifact_revision(devcroft_protocol::v1::RestoreArtifactRevisionRequest {
            rev: 2,
            expected_rev: 3,
            ..restore.clone()
        })
        .await
        .unwrap_err();
    assert_eq!(conflict.code(), tonic::Code::InvalidArgument);
    assert_eq!(revision.author.as_ref().unwrap().kind, "user");
    assert_eq!(revision.content, first.content);
    assert_eq!(revision.assets, first.assets);
    assert_eq!(revision.asset_sha256, first.asset_sha256);
    assert_eq!(
        content
            .get_artifact_asset(GetArtifactAssetRequest {
                rev: 3,
                ..read.clone()
            })
            .await
            .unwrap()
            .into_inner()
            .content,
        large
    );
    assert_eq!(
        content
            .restore_artifact_revision(devcroft_protocol::v1::RestoreArtifactRevisionRequest {
                command_id: "stale-restore".into(),
                ..restore.clone()
            })
            .await
            .unwrap_err()
            .code(),
        tonic::Code::FailedPrecondition
    );
    drop(guard);

    let (child, client) = fixture.start_and_connect().await;
    let _guard = ChildGuard(Some(child));
    let mut content = client.artifact_service();
    assert_eq!(
        content
            .restore_artifact_revision(restore)
            .await
            .unwrap()
            .into_inner(),
        restored
    );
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
async fn grpc_content_service_grouped_diffs_and_dual_scope_terminals() {
    let fixture = GrpcFixture::new(None);
    let (source_paths, _) = fixture.seed_git_repos(&["api", "client", "shared"]);
    let (child, client) = fixture.start_and_connect().await;
    let _guard = ChildGuard(Some(child));

    let profile = client
        .profile_service()
        .upsert_profile(UpsertProfileRequest {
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
            accent_color: String::new(),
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

    let task1 = fixture
        .session_with_checkouts(
            &client,
            ws_id.clone(),
            "cmd-grpc-26-t1".to_owned(),
            "Session One".to_owned(),
        )
        .await;
    let task1_id = task1.summary.unwrap().session_id;
    let main_conv_id = task1.main_conversation_id;

    let task2 = fixture
        .session_with_checkouts(
            &client,
            ws_id.clone(),
            "cmd-grpc-26-t2".to_owned(),
            "Session Two".to_owned(),
        )
        .await;
    let task2_id = task2.summary.unwrap().session_id;

    let dirty_sessions = || async {
        client
            .workspace_service()
            .list_dirty_sessions(devcroft_protocol::v1::GetWorkspaceRequest {
                workspace_id: ws_id.clone(),
            })
            .await
            .unwrap()
            .into_inner()
            .session_ids
    };
    assert!(dirty_sessions().await.is_empty());
    let task2_repo = fixture
        .root
        .join("workspaces")
        .join(&ws_id)
        .join(&task2.repos[0].canonical_rel_path);
    fs::write(task2_repo.join("local.txt"), "local work").unwrap();
    assert_eq!(dirty_sessions().await, [task2_id.clone()]);
    git(&task2_repo, &["add", "local.txt"]);
    assert_eq!(dirty_sessions().await, [task2_id.clone()]);
    git(
        &task2_repo,
        &[
            "-c",
            "user.name=Dev",
            "-c",
            "user.email=dev@example.com",
            "commit",
            "-qm",
            "Local commit",
        ],
    );
    assert!(dirty_sessions().await.is_empty());
    git(&task2_repo, &["reset", "--hard", "HEAD^"]);

    // 1. FileService: ReadFile / SaveFile + conflict detection + workspace-root AGENTS.md.
    let mut content = client.file_service();
    let client_readme_ref = WorkspaceFileRef {
        workspace_id: ws_id.clone(),
        scope: FileScope::SessionRepo as i32,
        session_id: task1_id.clone(),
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
            file_ref: Some(client_readme_ref.clone()),
            content: b"# client\nfrom-editor\n".to_vec(),
            expected_content_sha256: r1.content_sha256.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_ne!(s1.content_sha256, r1.content_sha256);
    assert_eq!(dirty_sessions().await, [task1_id.clone()]);

    let stale = content
        .save_file(SaveFileRequest {
            file_ref: Some(client_readme_ref),
            content: b"stale".to_vec(),
            expected_content_sha256: r1.content_sha256,
        })
        .await
        .unwrap_err();
    assert_eq!(stale.code(), tonic::Code::FailedPrecondition);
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
        scope: FileScope::SessionRepo as i32,
        session_id: task1_id.clone(),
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
            file_ref: Some(api_readme_ref.clone()),
            content: b"nope".to_vec(),
            expected_content_sha256: locked_read.content_sha256.clone(),
        })
        .await
        .unwrap_err();
    assert_eq!(locked_err.code(), tonic::Code::FailedPrecondition);
    assert!(locked_err.message().contains("repo_locked_by_agent"));

    // Cross-session editor isolation: while session 1 holds a write lock on `api`,
    // session 2's own `api` checkout remains unlocked and writable.
    let task2_api_ref = WorkspaceFileRef {
        workspace_id: ws_id.clone(),
        scope: FileScope::SessionRepo as i32,
        session_id: task2_id.clone(),
        workspace_repo_id: api_id.clone(),
        rel_path: "README.md".to_owned(),
    };
    let task2_api_read = content
        .read_file(ReadFileRequest {
            file_ref: Some(task2_api_ref.clone()),
        })
        .await
        .unwrap()
        .into_inner();
    assert!(!task2_api_read.read_only);
    content
        .save_file(SaveFileRequest {
            file_ref: Some(task2_api_ref),
            content: b"# task2 isolated edit\n".to_vec(),
            expected_content_sha256: task2_api_read.content_sha256,
        })
        .await
        .unwrap();

    // Registering a new workspace repo does not auto-checkout into existing sessions.
    let (extra_urls, _) = fixture.seed_git_repos(&["extra"]);
    let updated_ws = client
        .workspace_service()
        .add_workspace_repo(devcroft_protocol::v1::AddWorkspaceRepoRequest {
            workspace_id: ws_id.clone(),
            clone_url: extra_urls[0].clone(),
        })
        .await
        .unwrap()
        .into_inner();
    let extra_repo_id = updated_ws
        .repos
        .iter()
        .find(|repo| repo.repo_name == "extra")
        .unwrap()
        .workspace_repo_id
        .clone();
    let task2_before_extra = client
        .workspace_service()
        .get_session(GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: task2_id.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    assert!(
        !task2_before_extra
            .repos
            .iter()
            .any(|repo| repo.repo_name == "extra")
    );
    let task2_with_extra = client
        .workspace_service()
        .checkout_session_repos(devcroft_protocol::v1::CheckoutSessionReposRequest {
            workspace_id: ws_id.clone(),
            session_id: task2_id.clone(),
            repos: vec![devcroft_protocol::v1::CheckoutRepoSpec {
                workspace_repo_id: extra_repo_id,
                ..Default::default()
            }],
        })
        .await
        .unwrap()
        .into_inner();
    assert!(
        task2_with_extra
            .repos
            .iter()
            .any(|repo| repo.repo_name == "extra" && repo.checkout_phase == "ready")
    );

    // Approve and wait for completion.
    client
        .thread_service()
        .answer_request(AnswerRequestRequest {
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
        .get_session_diff(GetSessionDiffRequest {
            workspace_id: ws_id.clone(),
            session_id: task1_id.clone(),
            mode: SessionDiffMode::AgainstBase as i32,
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
        .get_session_diff(GetSessionDiffRequest {
            workspace_id: ws_id.clone(),
            session_id: task1_id.clone(),
            mode: SessionDiffMode::Uncommitted as i32,
            attempt_id: String::new(),
            workspace_repo_id: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(diff_uncommitted.repos.len(), 2);

    let diff_cp = ws_svc
        .get_session_diff(GetSessionDiffRequest {
            workspace_id: ws_id.clone(),
            session_id: task1_id.clone(),
            mode: SessionDiffMode::AttemptCheckpoint as i32,
            attempt_id: att_id,
            workspace_repo_id: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(diff_cp.repos.len(), 1);
    assert_eq!(diff_cp.repos[0].repo_name, "api");
    assert!(diff_cp.repos[0].unified_patch.contains("+agent-edit"));

    // 4. Dual-scope TerminalService: workspace_root (`<ws>/repos`) + session_scoped (`<task>/repos`),
    //    ListTerminals filtering across tasks, path-traversal guards, interactive AttachTerminal
    //    input + resize + detach + reconnect snapshot preservation!
    let mut terms = client.terminal_service();

    // Reject path traversal & scope mismatches.
    let bad_repo_err = terms
        .open_terminal(OpenTerminalRequest {
            scope: TerminalScope::WorkspaceRoot as i32,
            workspace_id: ws_id.clone(),
            session_id: String::new(),
            repo_name: "../sessions".to_owned(),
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
            session_id: task1_id.clone(),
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
            scope: TerminalScope::SessionScoped as i32,
            workspace_id: ws_id.clone(),
            session_id: task1_id.clone(),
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
            session_id: String::new(),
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
    assert!(ws_term.session_id.is_empty());

    let t1_term = terms
        .open_terminal(OpenTerminalRequest {
            scope: TerminalScope::SessionScoped as i32,
            workspace_id: ws_id.clone(),
            session_id: task1_id.clone(),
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
    assert_eq!(t1_term.scope, TerminalScope::SessionScoped as i32);
    assert_eq!(t1_term.session_id, task1_id);
    assert_eq!(t1_term.repo_name, "api");
    assert!(
        t1_term
            .cwd
            .ends_with(&format!("/sessions/{task1_id}/repos/api"))
    );

    let t2_term = terms
        .open_terminal(OpenTerminalRequest {
            scope: TerminalScope::SessionScoped as i32,
            workspace_id: ws_id.clone(),
            session_id: task2_id.clone(),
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
    assert_eq!(t2_term.scope, TerminalScope::SessionScoped as i32);
    assert!(
        t2_term
            .cwd
            .ends_with(&format!("/sessions/{task2_id}/repos"))
    );

    // ListTerminals filtering: workspace-wide returns all 3 in open order; task1 returns only t1_term.
    let all_ws_terms = terms
        .list_terminals(ListTerminalsRequest {
            workspace_id: ws_id.clone(),
            session_id: String::new(),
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
            session_id: task1_id.clone(),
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

    // Enable diff.mnemonicprefix=true and add a non-ASCII file -> GetSessionDiff emits standard a/ b/ prefixes.
    let task2_api_dir = fixture
        .root
        .join("workspaces")
        .join(&ws_id)
        .join(&task2.repos[0].canonical_rel_path);
    git(&task2_api_dir, &["config", "diff.mnemonicprefix", "true"]);
    fs::write(task2_api_dir.join("café.txt"), "bonjour\n").unwrap();
    let mnemonic_diff = client
        .workspace_service()
        .get_session_diff(GetSessionDiffRequest {
            workspace_id: ws_id.clone(),
            session_id: task2_id.clone(),
            mode: SessionDiffMode::AgainstBase as i32,
            attempt_id: String::new(),
            workspace_repo_id: api_id.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(mnemonic_diff.repos.len(), 1);
    let patch = &mnemonic_diff.repos[0].unified_patch;
    assert!(patch.contains("diff --git a/README.md b/README.md"));
    assert!(!patch.contains("diff --git c/README.md"));
    assert!(patch.contains("+++ b/README.md"));
    assert!(patch.contains("caf"));

    // Read-only cleanup inspection + gRPC archive_session and delete_session wire checks.
    let arch_preview = client
        .workspace_service()
        .inspect_session_cleanup(GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: task1_id.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(arch_preview.cleanup_phase, "active");
    let archived = client
        .workspace_service()
        .archive_session(CleanupSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: task1_id,
            delete_artifacts: false,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(archived.cleanup_phase, "archived");
    let deleted = client
        .workspace_service()
        .delete_session(CleanupSessionRequest {
            workspace_id: ws_id,
            session_id: task2_id,
            delete_artifacts: false,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(deleted.cleanup_phase, "deleted");

    stop_async(&fixture.paths()).await.unwrap();
}

#[tokio::test]
async fn grpc_list_provider_models_caches_and_prevents_stale_overwrite() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = GrpcFixture::new(None);
    fs::create_dir_all(&fixture.root).unwrap();
    let fake_codex = fixture.root.join("fake-codex-models");
    let count_file = fixture.root.join("codex-model-calls.txt");
    let gate_armed = fixture.root.join("gate.armed");
    let call_started = fixture.root.join("call.started");
    let release_call = fixture.root.join("call.release");

    let script = format!(
        r#"#!/usr/bin/env python3
import fcntl, json, os, sys, time
with open({count_file:?}, "a+") as f:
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
        if os.path.exists({gate_armed:?}):
            if not os.path.exists({call_started:?}):
                with open({call_started:?}, "w") as sf:
                    sf.write("started")
                deadline = time.time() + 10
                while not os.path.exists({release_call:?}) and time.time() < deadline:
                    time.sleep(0.02)
                models = [{{"id":"old-model","model":"old-model","displayName":"old-model","description":"test","hidden":False,"isDefault":True,"defaultReasoningEffort":"high","supportedReasoningEfforts":[{{"reasoningEffort":"high","description":"Deep"}}]}}]
            else:
                models = [{{"id":"new-model","model":"new-model","displayName":"new-model","description":"test","hidden":False,"isDefault":True,"defaultReasoningEffort":"high","supportedReasoningEfforts":[{{"reasoningEffort":"high","description":"Deep"}}]}}]
        else:
            models = [
                {{"id":"gpt-6.2-sol","model":"gpt-6.2-sol","displayName":"GPT-6.2-Sol","description":"Fast coding model","hidden":False,"isDefault":True,"defaultReasoningEffort":"low","supportedReasoningEfforts":[{{"reasoningEffort":"low","description":"Fast"}},{{"reasoningEffort":"ultra","description":"Deepest"}}]}},
                {{"id":"gpt-6.2-astra","model":"gpt-6.2-astra","displayName":"GPT-6.2-Astra","description":"Most capable","hidden":False,"isDefault":False,"defaultReasoningEffort":"high","supportedReasoningEfforts":[{{"reasoningEffort":"high","description":"Deep"}}]}}
            ]
        print(json.dumps({{"jsonrpc":"2.0","id":rid,"result":{{"data":models,"nextCursor":None}}}}), flush=True)
"#,
        count_file = count_file.to_string_lossy(),
        gate_armed = gate_armed.to_string_lossy(),
        call_started = call_started.to_string_lossy(),
        release_call = release_call.to_string_lossy(),
    );
    fs::write(&fake_codex, script).unwrap();
    fs::set_permissions(&fake_codex, fs::Permissions::from_mode(0o755)).unwrap();

    let (child, client) = fixture
        .start_and_connect_with_env(&[("DEVCROFT_CODEX_BIN", fake_codex.to_str().unwrap())])
        .await;
    let _child = ChildGuard(Some(child));

    let codex_home = fixture.root.join("codex-home-models");
    fs::create_dir_all(&codex_home).unwrap();
    fs::write(
        codex_home.join("auth.json"),
        r#"{"OPENAI_API_KEY":"fixture"}"#,
    )
    .unwrap();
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
            provider_instance_id: codex_pi.clone(),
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

    // 6. Out-of-order refresh: an older slow request finishing after a newer forced refresh
    // must never overwrite the newer cached catalog.
    let ooo_profile = client
        .profile_service()
        .upsert_profile(UpsertProfileRequest {
            name: "Models OOO".into(),
            provider_instances: vec![ProviderInstanceInput {
                provider: ProviderKind::Codex as i32,
                display_name: "Codex OOO".into(),
                default_model: "gpt-5.4".into(),
                default_effort: "high".into(),
                config_json: "{}".into(),
                ..Default::default()
            }],
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let ooo_pi = ooo_profile.provider_instances[0]
        .provider_instance_id
        .clone();
    let ooo_managed = fixture
        .root
        .join("profiles")
        .join(&ooo_profile.directory_name)
        .join(&ooo_pi)
        .join("codex/.codex");
    fs::create_dir_all(&ooo_managed).unwrap();
    fs::write(
        ooo_managed.join("auth.json"),
        r#"{"OPENAI_API_KEY":"fixture"}"#,
    )
    .unwrap();
    fs::write(&gate_armed, "1").unwrap();

    let client_slow = client.clone();
    let pi_slow = ooo_pi.clone();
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

    let deadline = Instant::now() + Duration::from_secs(5);
    while !call_started.exists() {
        assert!(Instant::now() < deadline, "slow call did not start in time");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let forced = client
        .profile_service()
        .list_provider_models(ListProviderModelsRequest {
            provider_instance_id: ooo_pi.clone(),
            provider: ProviderKind::Unspecified as i32,
            force_refresh: true,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(forced.models[0].slug, "new-model");

    fs::write(&release_call, "go").unwrap();
    let slow_resp = slow_task.await.unwrap();
    assert_eq!(slow_resp.models[0].slug, "old-model");

    let cached = client
        .profile_service()
        .list_provider_models(ListProviderModelsRequest {
            provider_instance_id: ooo_pi,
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
    use devcroft_protocol::v1::WorkRequestSource;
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
        prompt_text = params["input"][0]["text"].rsplit("\n\n",1)[-1]
        sp = params.get("sandboxPolicy") or {{}}
        writable_roots = sp.get("writableRoots") or []
        turn_id = f"turn-{{os.getpid()}}"
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"turn": {{"id": turn_id}}}}}})

        task_root = os.environ.get("DEVCROFT_SESSION_ROOT", "")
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

            # Read sibling `shared/README.md` via DEVCROFT_SESSION_ROOT (sibling-read proof).
            sibling_text = ""
            if task_root:
                with open(os.path.join(task_root, "shared", "README.md")) as f:
                    sibling_text = f.read().strip()

            # Write into own locked repo (`cwd` IS `<task-root>/repos/<repo>` on Codex subset!).
            fname = "codex_api_1.txt" if me == "api1" else "codex_web_1.txt"
            with open(os.path.join(cwd, "api" if me == "api1" else "web", fname), "w") as f:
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
                "codex_new_lock_status": b_new["result"]["structuredContent"].get("status"),
                "started_ms": started_ms,
                "finished_ms": finished_ms,
            }})
            final_text = f"{{me}} completed cleanly"

        elif prompt_text == "CHILD_API_2":
            api1_already_done = os.path.exists(os.path.join(BARRIER_DIR, "api1.done"))
            with open(os.path.join(cwd, "api", "codex_api_2.txt"), "w") as f:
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
            # Automatic `child_completion_wake` on `session_main`!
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
        .start_and_connect_with_env(&[("DEVCROFT_CODEX_BIN", fake_codex_str.as_str())])
        .await;
    let _guard = ChildGuard(Some(child));

    let profile = client
        .profile_service()
        .upsert_profile(UpsertProfileRequest {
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
            accent_color: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let ws_id = ws.summary.unwrap().workspace_id;

    let task = fixture
        .session_with_checkouts(
            &client,
            ws_id.clone(),
            "cmd-m28-codex-task".to_owned(),
            "Codex parallel child delegation".to_owned(),
        )
        .await;
    let session_id = task.summary.unwrap().session_id;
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

    // Wait until `session_main` finishes BOTH Turn 1 AND the automatic `child_completion_wake` (Turn 2)!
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
        .join("sessions")
        .join(&session_id)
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

    // Verify Codex subset-repo `cwd`, `writableRoots`, `DEVCROFT_SESSION_ROOT`, sibling read,
    // true concurrent overlap of `api1` & `web1`, and Codex dynamic lock guard!
    let api1 = find_role("api1");
    assert_eq!(
        PathBuf::from(api1["cwd"].as_str().unwrap()),
        task_repos_root
    );
    assert_eq!(
        PathBuf::from(api1["task_root"].as_str().unwrap()),
        task_repos_root
    );
    assert_eq!(api1["sandbox"], "danger-full-access");
    assert_eq!(
        api1["saw_peer_concurrent"], true,
        "api1 and web1 must execute concurrently in parallel"
    );
    assert_eq!(api1["sibling_text"], "# shared");
    assert_eq!(api1["progress_ok"], true);
    assert_eq!(api1["own_lock_already_held"], true);
    assert!(matches!(
        api1["codex_new_lock_status"].as_str(),
        Some("acquired" | "locked_by" | "busy")
    ));

    let web1 = find_role("web1");
    assert_eq!(
        PathBuf::from(web1["cwd"].as_str().unwrap()),
        task_repos_root
    );
    assert_eq!(
        PathBuf::from(web1["task_root"].as_str().unwrap()),
        task_repos_root
    );
    assert_eq!(web1["sandbox"], "danger-full-access");
    assert_eq!(web1["saw_peer_concurrent"], true);
    assert_eq!(web1["sibling_text"], "# shared");
    assert_eq!(web1["progress_ok"], true);

    // Verify same-repo serialization: `api2` started strictly AFTER `api1` finished!
    let api2 = find_role("api2");
    assert_eq!(
        PathBuf::from(api2["cwd"].as_str().unwrap()),
        task_repos_root
    );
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
        .get_session(GetSessionRequest {
            workspace_id: ws_id,
            session_id,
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
    use devcroft_protocol::v1::StartReviewRequest;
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
        prompt_text = params["input"][0]["text"].rsplit("\n\n",1)[-1]
        sp = params.get("sandboxPolicy") or {{}}
        writable_roots = sp.get("writableRoots") or []
        turn_id = f"turn-{{os.getpid()}}"
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"turn": {{"id": turn_id}}}}}})

        task_root = os.environ.get("DEVCROFT_SESSION_ROOT", "")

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
            # Independent `session_review` pass (Turn 1 or Follow-up Turn 2)!
            s_list, b_list = mcp_call(mcp_url, mcp_auth, {{"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {{}}}})
            tool_names = [t["name"] for t in b_list["result"]["tools"]]
            s_diff, b_diff = mcp_call(mcp_url, mcp_auth, {{"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {{"name": "read_session_diff", "arguments": {{}}}}}})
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
        .start_and_connect_with_env(&[("DEVCROFT_CODEX_BIN", fake_codex_str.as_str())])
        .await;
    let _guard = ChildGuard(Some(child));

    let profile = client
        .profile_service()
        .upsert_profile(UpsertProfileRequest {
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
            accent_color: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let ws_id = ws.summary.unwrap().workspace_id;

    let task = fixture
        .session_with_checkouts(
            &client,
            ws_id.clone(),
            "cmd-m29-codex-task".to_owned(),
            "Cross-repo snapshot review".to_owned(),
        )
        .await;
    let session_id = task.summary.unwrap().session_id;
    let main_conv = task.main_conversation_id;

    let task_root = fixture
        .root
        .join("workspaces")
        .join(&ws_id)
        .join("sessions")
        .join(&session_id);
    let task_repos_root = task_root.join("repos");

    // 1. Run `session_main` with an implementation turn carrying a secret note (which must never
    //    appear in `session_review`) that writes `api/run_check.py`.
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
            session_id: session_id.clone(),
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
    //    `session_review` — it MUST re-materialize the EXACT original pinned manifest!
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
        assert_eq!(e["sandbox"], "danger-full-access");
        assert_eq!(e["leaked_secret"], false);
        assert_eq!(e["has_manifest_header"], true);
        assert_eq!(
            e["tool_names"],
            serde_json::json!([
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
        .get_session(GetSessionRequest {
            workspace_id: ws_id,
            session_id,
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
async fn grpc_m2_10_review_fixes_ui_delegate_child_and_review_baseline_staleness() {
    use devcroft_protocol::v1::{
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
        prompt_text = params["input"][0]["text"].rsplit("\n\n",1)[-1]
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
        .start_and_connect_with_env(&[("DEVCROFT_CODEX_BIN", fake_codex_str.as_str())])
        .await;
    let _guard = ChildGuard(Some(child));

    let profile = client
        .profile_service()
        .upsert_profile(UpsertProfileRequest {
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
            accent_color: String::new(),
        })
        .await
        .unwrap()
        .into_inner();
    let ws_id = ws.summary.unwrap().workspace_id;

    let task = fixture
        .session_with_checkouts(
            &client,
            ws_id.clone(),
            "cmd-m210-fix-task".to_owned(),
            "UI delegation & review baseline".to_owned(),
        )
        .await;
    let session_id = task.summary.unwrap().session_id;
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
    // and blocker cards back to `session_main` without auto-waking `session_main`.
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
    let child_request = DelegateChildRequest {
        brief_source_ids: vec![],
        command_id: "cmd-m210-ui-del1".to_owned(),
        workspace_id: ws_id.clone(),
        session_id: session_id.clone(),
        title: "UI API Child".to_owned(),
        prompt: "Add ui_child.txt in api".to_owned(),
        provider_instance_id: scripted_pi.clone(),
        model: "scripted-v1".to_owned(),
        effort: String::new(),
        options_json: child1_spec.to_string(),
        target_repos: vec!["api".to_owned()],
    };
    let invalid = DelegateChildRequest {
        options_json: "[]".into(),
        ..child_request.clone()
    };
    let err = client
        .thread_service()
        .delegate_child(invalid)
        .await
        .unwrap_err();
    assert_eq!(err.code(), tonic::Code::InvalidArgument);
    let del1 = client
        .thread_service()
        .delegate_child(child_request.clone())
        .await
        .unwrap()
        .into_inner();
    let replay = client
        .thread_service()
        .delegate_child(child_request.clone())
        .await
        .unwrap()
        .into_inner();
    let changed = DelegateChildRequest {
        brief_source_ids: vec!["different".into()],
        ..child_request
    };
    let conflict = client
        .thread_service()
        .delegate_child(changed)
        .await
        .unwrap_err();
    assert!(conflict.message().contains("payload changed"));
    assert!(replay.deduplicated);
    assert_eq!(
        replay.delegation.as_ref().unwrap().delegation_id,
        del1.delegation.as_ref().unwrap().delegation_id
    );
    assert!(!del1.deduplicated);
    let del1_rec = del1.delegation.unwrap();
    assert!(!del1_rec.wake_parent);
    assert!(del1_rec.parent_attempt_id.is_empty());
    let child1_conv = del1.conversation.unwrap().summary.unwrap().conversation_id;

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
            brief_source_ids: vec![],
            command_id: "cmd-m210-ui-del2".to_owned(),
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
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
        .get_session(GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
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
        .join("sessions")
        .join(&session_id)
        .join("repos")
        .join("api");

    // 1. Dirty manual edit on idle `api` -> synthetic pin differs from C1, baseline stays C1!
    fs::write(api_dir.join("manual_dirty.txt"), "dirty edit\n").unwrap();
    let rev_dirty = client
        .thread_service()
        .start_review(StartReviewRequest {
            command_id: "cmd-m210-rev-dirty".to_owned(),
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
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
            session_id: session_id.clone(),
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
        .get_session(GetSessionRequest {
            workspace_id: ws_id,
            session_id,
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
    use devcroft_protocol::v1::{GetGitHubAccountRequest, OpenGitHubLoginRequest};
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
            name: "Personal".into(),
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let work = profiles
        .upsert_profile(UpsertProfileRequest {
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

    use devcroft_protocol::v1::{
        AddPullRequestRequest, GetTaskRequest, LinkTaskPullRequestRequest, ListPullRequestsRequest,
        SyncPullRequestsRequest, UnlinkTaskPullRequestRequest,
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
            "title": "Add CI", "author": {"login": "test-user"}, "state": "OPEN", "isDraft": true,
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
            "startedAt": "2026-01-01T10:00:55Z", "completedAt": "2026-01-01T10:01:06Z",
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
    let mut tasks = client.task_service();
    for (name, config) in ["Work", "Personal"].into_iter().zip(&configs) {
        let profile = client
            .profile_service()
            .upsert_profile(UpsertProfileRequest {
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
            workspace_id: workspace_id.clone(),
            title: format!("PR task {suffix}"),
            ..Default::default()
        };
        let task = tasks
            .create_task(create_task("first"))
            .await
            .unwrap()
            .into_inner();
        let other = tasks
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
    let mut content = client.pull_request_service();
    let add = AddPullRequestRequest {
        workspace_id: workspace_id.clone(),
        watched: false,
        workspace_repo_id: repo_id.clone(),
        pull_request: "https://github.com/EXAMPLE-ORG/api/pull/42#checks".into(),
    };
    for invalid in [
        AddPullRequestRequest {
            pull_request: "https://github.com/example-org/other/pull/42".into(),
            ..add.clone()
        },
        AddPullRequestRequest {
            pull_request: "https://github.com.example.net/example-org/api/pull/42".into(),
            ..add.clone()
        },
    ] {
        assert_eq!(
            content.add_pull_request(invalid).await.unwrap_err().code(),
            tonic::Code::InvalidArgument
        );
    }
    assert!(!configs[0].join("calls").exists());
    for selected_user in [None, Some("work-user\n")] {
        if let Some(login) = selected_user {
            fs::write(configs[0].join("selected-user"), login).unwrap();
        }
        let error = content.add_pull_request(add.clone()).await.unwrap_err();
        assert!(error.message().contains("custom config directory"));
        assert!(!configs[0].join("calls").exists());
        assert!(!configs[1].join("calls").exists());
    }
    fs::write(configs[0].join("token"), "work-fixture-token\n").unwrap();
    let id = content
        .add_pull_request(add.clone())
        .await
        .unwrap()
        .into_inner()
        .pull_request_id;
    for duplicate in [
        add.clone(),
        AddPullRequestRequest {
            pull_request: "42".into(),
            ..add.clone()
        },
    ] {
        assert_eq!(
            content
                .add_pull_request(duplicate)
                .await
                .unwrap()
                .into_inner()
                .pull_request_id,
            id
        );
    }
    let link = LinkTaskPullRequestRequest {
        workspace_id: workspace_id.clone(),
        task_id: task_id.clone(),
        pull_request_id: id.clone(),
        ..Default::default()
    };
    tasks.link_task_pull_request(link.clone()).await.unwrap();
    tasks
        .link_task_pull_request(LinkTaskPullRequestRequest {
            task_id: other_task.clone(),
            ..link
        })
        .await
        .unwrap();
    let calls = |config: &Path| {
        fs::read_to_string(config.join("calls"))
            .unwrap()
            .lines()
            .count()
    };
    let baseline = calls(&configs[0]);
    assert!(!configs[1].join("calls").exists());

    let scope = GetTaskRequest {
        workspace_id: workspace_id.clone(),
        task_id: task_id.clone(),
    };
    let task_pr = tasks
        .get_task(scope.clone())
        .await
        .unwrap()
        .into_inner()
        .pull_requests
        .remove(0);
    assert_eq!(task_pr.pull_request_id, id);
    assert!(task_pr.is_draft);
    let listing = ListPullRequestsRequest {
        workspace_id: workspace_id.clone(),
        ..Default::default()
    };
    let first = content
        .list_pull_requests(listing.clone())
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
        json!([{"name": "CI / Build", "status": "passed", "durationSeconds": 11}])
    );

    let session_id = "pr-source-session";
    let workspace_dir = fixture.root.join("workspaces").join(workspace_id);
    support::seed_idle_session(&workspace_dir, workspace_id, session_id, "PR source");
    devcroft_host::db::WorkspaceDb::new(
        std::sync::Arc::new(
            devcroft_host::db::HostDb::open(workspace_dir.parent().unwrap().parent().unwrap())
                .unwrap(),
        ),
        workspace_id.into(),
        workspace_dir,
    )
    .with_tx(|conn| {
        conn.execute(
            "UPDATE main.pull_requests SET session_id = ?1 WHERE pull_request_id = ?2",
            (session_id, &id),
        )?;
        Ok(())
    })
    .unwrap();

    let refresh = SyncPullRequestsRequest {
        workspace_id: workspace_id.clone(),
        session_id: session_id.into(),
    };
    fs::write(configs[0].join("hold"), "").unwrap();
    let mut parallel_client = client.pull_request_service();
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
    let mut parallel_client = client.pull_request_service();
    let fast_refresh = SyncPullRequestsRequest { ..refresh.clone() };
    let fast = tokio::spawn(async move {
        parallel_client
            .sync_pull_requests(fast_refresh)
            .await
            .unwrap()
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(calls(&configs[0]), baseline + 1);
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
    let projected = content
        .list_pull_requests(listing)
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
        workspace_id: workspace_id.clone(),
        task_id: task_id.clone(),
        pull_request_id: id.clone(),
    };
    assert!(
        tasks
            .unlink_task_pull_request(unlink)
            .await
            .unwrap()
            .into_inner()
            .unlinked
    );
    assert!(
        tasks
            .get_task(scope)
            .await
            .unwrap()
            .into_inner()
            .pull_requests
            .is_empty()
    );
    let linked = content
        .list_pull_requests(ListPullRequestsRequest {
            workspace_id: workspace_id.clone(),
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner()
        .pull_requests
        .remove(0);
    assert_eq!(linked.task_ids, vec![other_task.clone()]);

    let (workspace_id, workspace_repo_id, task_id, _) = &scopes[1];
    fs::write(configs[1].join("response"), response("e", Value::Null)).unwrap();
    let record = content
        .add_pull_request(AddPullRequestRequest {
            workspace_id: workspace_id.clone(),
            workspace_repo_id: workspace_repo_id.clone(),
            pull_request: "42".into(),
            watched: false,
        })
        .await
        .unwrap()
        .into_inner();
    tasks
        .link_task_pull_request(LinkTaskPullRequestRequest {
            workspace_id: workspace_id.clone(),
            task_id: task_id.clone(),
            pull_request_id: record.pull_request_id.clone(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(calls(&configs[1]) > 0);
    let personal = tasks
        .get_task(GetTaskRequest {
            workspace_id: workspace_id.clone(),
            task_id: task_id.clone(),
        })
        .await
        .unwrap()
        .into_inner()
        .pull_requests
        .remove(0);
    assert_eq!(personal.pull_request_id, record.pull_request_id);
    assert_eq!(personal.checks_json, "[]");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn grpc_wiki_versions_conflicts_events_and_index_rebuild() {
    use devcroft_protocol::v1::*;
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
    use devcroft_protocol::v1::{DeleteGeneralChatRequest, ProviderInstanceInput};
    let fixture = GrpcFixture::new(None);
    let (child, client) = fixture.start_and_connect().await;
    let _guard = ChildGuard(Some(child));

    let profile = client
        .profile_service()
        .upsert_profile(UpsertProfileRequest {
            profile_id: String::new(),
            name: "GeneralOps".to_owned(),
            provider_instances: vec![ProviderInstanceInput {
                provider_instance_id: String::new(),
                provider: ProviderKind::Scripted as i32,
                display_name: "Scripted".to_owned(),
                default_model: "scripted-1".to_owned(),
                default_effort: String::new(),
                config_json: "{}".to_owned(),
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
            workspace_id: String::new(),
            profile_id: profile_id.clone(),
            session_id: String::new(),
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

    // The stop RPC targets the execution owner, even after the foreground request settled.
    let launch = threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "launch-background".into(),
            profile_id: profile_id.clone(),
            conversation_id: conv_id.clone(),
            provider_instance_id: enq.work_request.unwrap().provider_instance_id,
            model: "scripted-1".into(),
            prompt: "run checks".into(),
            anchors_json: "[]".into(),
            options_json: serde_json::json!({"chunks":[{"text":"checking"}],
            "background_tasks":[{"task_id":"long","delay_ms":30000}]})
            .to_string(),
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let owner = launch.attempt.unwrap().attempt_id;
    let get = GetConversationRequest {
        conversation_id: conv_id.clone(),
        profile_id: profile_id.clone(),
        ..Default::default()
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let snapshot = threads
                .get_conversation(get.clone())
                .await
                .unwrap()
                .into_inner();
            if snapshot.summary.unwrap().active_attempt_status
                == AttemptStatus::BackgroundRunning as i32
            {
                assert_eq!(snapshot.background_tasks[0].task_id, "long");
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    let stop = devcroft_protocol::v1::StopBackgroundWorkRequest {
        profile_id: profile_id.clone(),
        owner_attempt_id: owner,
        ..Default::default()
    };
    assert!(
        !client
            .stop_background_work(stop.clone())
            .await
            .unwrap()
            .deduplicated
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let snapshot = threads
                .get_conversation(get.clone())
                .await
                .unwrap()
                .into_inner();
            if snapshot.summary.unwrap().active_attempt_status == AttemptStatus::Cancelled as i32 {
                assert!(snapshot.background_tasks.is_empty());
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();

    // Rename general chat via RenameConversation RPC.
    let renamed = threads
        .rename_conversation(devcroft_protocol::v1::RenameConversationRequest {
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
            profile_id: profile_id.clone(),
        })
        .await
        .unwrap_err();
    assert_eq!(blocked.code(), tonic::Code::FailedPrecondition);

    // DeleteGeneralChat succeeds and unblocks DeleteProfile.
    let deleted = threads
        .delete_general_chat(DeleteGeneralChatRequest {
            profile_id: profile_id.clone(),
            conversation_id: conv_id,
        })
        .await
        .unwrap()
        .into_inner();
    assert!(deleted.deleted);

    let prof_deleted = client
        .profile_service()
        .delete_profile(DeleteProfileRequest { profile_id })
        .await
        .unwrap()
        .into_inner();
    assert!(prof_deleted.deleted);
}

#[tokio::test]
async fn grpc_codex_background_work_followup_stop_and_recovery() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = GrpcFixture::new(None);
    let (source_paths, _) = fixture.seed_git_repos(&["api"]);
    let codex_home = fixture._temp.path().join("codex-home-bg");
    fs::create_dir_all(&codex_home).unwrap();
    let clean_marker = fixture._temp.path().join("codex-cleaned");
    let fake_codex = fixture._temp.path().join("fake-codex-bg.py");
    let script = format!(
        r#"#!/usr/bin/env python3
import json, os, sys, time

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

turn_no = 0
mode = "normal"
for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    mid = msg.get("id")
    method = msg.get("method")
    params = msg.get("params") or {{}}
    if method == "initialize":
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"serverInfo": {{"name": "fake-codex-bg"}}}}}})
    elif method == "skills/extraRoots/set":
        send({{"jsonrpc": "2.0", "id": mid, "result": {{}}}})
    elif method in ("thread/start", "thread/resume"):
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"thread": {{"id": "thr-bg"}}}}}})
    elif method == "account/rateLimits/read":
        send({{"jsonrpc": "2.0", "id": mid, "result": {{}}}})
    elif method == "turn/start":
        turn_no += 1
        prompt = params["input"][0]["text"].rsplit("\n\n",1)[-1]
        tid = f"turn-{{os.getpid()}}-{{turn_no}}"
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"turn": {{"id": tid}}}}}})
        if prompt == "START_BG":
            send({{"jsonrpc": "2.0", "method": "item/started", "params": {{"threadId": "thr-bg", "turnId": tid, "item": {{"id": "cmd-bg-1", "type": "commandExecution", "command": "sleep 30"}}}}}})
            send({{"jsonrpc": "2.0", "method": "item/agentMessage/delta", "params": {{"threadId": "thr-bg", "turnId": tid, "delta": "background started"}}}})
            send({{"jsonrpc": "2.0", "method": "turn/completed", "params": {{"threadId": "thr-bg", "turn": {{"id": tid, "status": "completed"}}}}}})
        elif prompt == "FOLLOWUP_BG":
            send({{"jsonrpc": "2.0", "method": "item/completed", "params": {{"threadId": "thr-bg", "turnId": "prev", "item": {{"id": "cmd-bg-1", "type": "commandExecution", "status": "completed"}}}}}})
            send({{"jsonrpc": "2.0", "method": "item/started", "params": {{"threadId": "thr-bg", "turnId": tid, "item": {{"id": "cmd-bg-2", "type": "commandExecution", "command": "sleep 60"}}}}}})
            send({{"jsonrpc": "2.0", "method": "item/agentMessage/delta", "params": {{"threadId": "thr-bg", "turnId": tid, "delta": "followup handled"}}}})
            send({{"jsonrpc": "2.0", "method": "turn/completed", "params": {{"threadId": "thr-bg", "turn": {{"id": tid, "status": "completed"}}}}}})
        elif prompt == "CRASH_BG":
            mode = "crash"
            send({{"jsonrpc": "2.0", "method": "item/started", "params": {{"threadId": "thr-bg", "turnId": tid, "item": {{"id": "cmd-bg-crash", "type": "commandExecution", "command": "sleep 20"}}}}}})
            send({{"jsonrpc": "2.0", "method": "item/agentMessage/delta", "params": {{"threadId": "thr-bg", "turnId": tid, "delta": "crash owner"}}}})
            send({{"jsonrpc": "2.0", "method": "turn/completed", "params": {{"threadId": "thr-bg", "turn": {{"id": tid, "status": "completed"}}}}}})
            time.sleep(15)
            break
    elif method == "thread/backgroundTerminals/clean":
        with open({clean_marker:?}, "w") as f:
            f.write("ok")
        send({{"jsonrpc": "2.0", "id": mid, "result": {{}}}})
        break
"#,
        clean_marker = clean_marker.to_string_lossy().as_ref(),
    );
    fs::write(&fake_codex, script).unwrap();
    fs::set_permissions(&fake_codex, fs::Permissions::from_mode(0o755)).unwrap();

    let fake_bin = fake_codex.to_string_lossy().into_owned();
    let env_vars = [("DEVCROFT_CODEX_BIN", fake_bin.as_str())];
    let (child, client) = fixture.start_and_connect_with_env(&env_vars).await;
    let mut host_guard = ChildGuard(Some(child));

    let (profile_id, _scripted_pi, codex_pi) =
        create_scripted_and_codex_profile(&client, &fixture, &codex_home).await;
    let ws = client
        .workspace_service()
        .create_workspace(CreateWorkspaceRequest {
            command_id: "cmd-codex-bg-ws".into(),
            profile_id,
            name: "Codex BG WS".into(),
            clone_urls: source_paths,
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner()
        .summary
        .unwrap()
        .workspace_id;
    let conv_id = fixture
        .session_with_checkouts(
            &client,
            ws.clone(),
            "codex-bg-ses".into(),
            "Codex BG".into(),
        )
        .await
        .main_conversation_id;

    let mut threads = client.thread_service();
    let enq1 = threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-codex-bg-1".into(),
            workspace_id: ws.clone(),
            conversation_id: conv_id.clone(),
            provider_instance_id: codex_pi.clone(),
            model: "gpt-5.4".into(),
            effort: "high".into(),
            options_json: r#"{"approval_policy":"never"}"#.into(),
            prompt: "START_BG".into(),
            anchors_json: "[]".into(),
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let owner = enq1.attempt.unwrap().attempt_id;
    let snap = wait_grpc_attempt_status(
        &client,
        &ws,
        &conv_id,
        &owner,
        AttemptStatus::BackgroundRunning,
    )
    .await;
    assert_eq!(snap.background_tasks.len(), 1);
    assert_eq!(snap.background_tasks[0].task_id, "cmd-bg-1");

    // Compatible follow-up runs on the same execution owner.
    let enq2 = threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-codex-bg-2".into(),
            workspace_id: ws.clone(),
            conversation_id: conv_id.clone(),
            provider_instance_id: codex_pi.clone(),
            model: "gpt-5.4".into(),
            effort: "high".into(),
            options_json: r#"{"approval_policy":"never"}"#.into(),
            prompt: "FOLLOWUP_BG".into(),
            anchors_json: "[]".into(),
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let req2_id = enq2.work_request.unwrap().request_id;
    wait_grpc_request_status(
        &client,
        &ws,
        &conv_id,
        &req2_id,
        WorkRequestStatus::Completed,
    )
    .await;
    let snap = wait_grpc_attempt_status(
        &client,
        &ws,
        &conv_id,
        &owner,
        AttemptStatus::BackgroundRunning,
    )
    .await;
    assert_eq!(
        snap.work_requests
            .iter()
            .find(|r| r.request_id == req2_id)
            .unwrap()
            .owner_attempt_id,
        owner
    );
    assert_eq!(snap.background_tasks.len(), 1);
    assert_eq!(snap.background_tasks[0].task_id, "cmd-bg-2");

    // StopBackgroundWork cleanly stops the session via thread/backgroundTerminals/clean.
    client
        .stop_background_work(devcroft_protocol::v1::StopBackgroundWorkRequest {
            workspace_id: ws.clone(),
            owner_attempt_id: owner.clone(),
            ..Default::default()
        })
        .await
        .unwrap();
    let snap =
        wait_grpc_attempt_status(&client, &ws, &conv_id, &owner, AttemptStatus::Cancelled).await;
    assert!(snap.background_tasks.is_empty());
    assert_eq!(fs::read_to_string(&clean_marker).unwrap(), "ok");

    // Host crash while Codex background work is alive recovers as Uncertain and retains locks.
    let enq3 = threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-codex-bg-3".into(),
            workspace_id: ws.clone(),
            conversation_id: conv_id.clone(),
            provider_instance_id: codex_pi,
            model: "gpt-5.4".into(),
            effort: "high".into(),
            options_json: r#"{"approval_policy":"never"}"#.into(),
            prompt: "CRASH_BG".into(),
            anchors_json: "[]".into(),
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let crash_owner = enq3.attempt.unwrap().attempt_id;
    let snap = wait_grpc_attempt_status(
        &client,
        &ws,
        &conv_id,
        &crash_owner,
        AttemptStatus::BackgroundRunning,
    )
    .await;
    let survivor_pid = snap
        .attempts
        .iter()
        .find(|a| a.attempt_id == crash_owner)
        .unwrap()
        .process_pid as i32;
    assert!(survivor_pid > 0);

    // Kill and restart host while fake codex is still alive.
    if let Some(mut c) = host_guard.0.take() {
        let _ = c.kill();
        let _ = c.wait();
    }
    let (child2, client2) = fixture.start_and_connect_with_env(&env_vars).await;
    let _host_guard2 = ChildGuard(Some(child2));
    let recovered = wait_grpc_attempt_status(
        &client2,
        &ws,
        &conv_id,
        &crash_owner,
        AttemptStatus::Uncertain,
    )
    .await;
    assert!(recovered.background_tasks.is_empty());
    unsafe {
        libc::kill(-survivor_pid, libc::SIGKILL);
        libc::kill(survivor_pid, libc::SIGKILL);
    }
}

#[tokio::test]
async fn grpc_antigravity_background_work_stop_and_requires_session_close_recovery() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = GrpcFixture::new(None);
    let (source_paths, _) = fixture.seed_git_repos(&["api"]);
    let agy_home = fixture._temp.path().join("agy-home-bg");
    fs::create_dir_all(agy_home.join(".gemini/antigravity-cli")).unwrap();
    let close_marker = fixture._temp.path().join("agy-closed");
    let fake_agy = fixture._temp.path().join("fake-agy-bg.py");
    let script = format!(
        r#"#!/usr/bin/env python3
import json, sys, time

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

drop_close = False
for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    mid = msg.get("id")
    method = msg.get("method")
    params = msg.get("params") or {{}}
    if method == "initialize":
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"protocolVersion": 1, "agentCapabilities": {{"loadSession": True, "sessionCapabilities": {{"close": {{}}}}}}}}}})
    elif method == "session/new":
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"sessionId": "agy-bg-1", "configOptions": [{{"category": "mode", "id": "mode", "currentValue": "auto", "options": [{{"value": "auto", "name": "Auto"}}]}}]}}}})
    elif method == "session/set_config_option":
        send({{"jsonrpc": "2.0", "id": mid, "result": {{}}}})
    elif method == "session/prompt":
        prompt = params["prompt"][0]["text"].rsplit("\n\n",1)[-1]
        if prompt == "START_BG":
            send({{"jsonrpc": "2.0", "method": "session/update", "params": {{"sessionId": "agy-bg-1", "update": {{"sessionUpdate": "tool_call", "toolCallId": "tc-bg-1", "name": "run_command", "kind": "execute", "status": "in_progress", "rawInput": {{"CommandLine": "sleep 30"}}}}}}}})
            send({{"jsonrpc": "2.0", "method": "session/update", "params": {{"sessionId": "agy-bg-1", "update": {{"sessionUpdate": "agent_message_chunk", "content": {{"type": "text", "text": "agy started"}}}}}}}})
            send({{"jsonrpc": "2.0", "id": mid, "result": {{"stopReason": "end_turn"}}}})
        elif prompt == "FOLLOWUP_BG":
            send({{"jsonrpc": "2.0", "method": "session/update", "params": {{"sessionId": "agy-bg-1", "update": {{"sessionUpdate": "tool_call_update", "toolCallId": "tc-bg-1", "status": "completed"}}}}}})
            send({{"jsonrpc": "2.0", "method": "session/update", "params": {{"sessionId": "agy-bg-1", "update": {{"sessionUpdate": "tool_call", "toolCallId": "tc-bg-2", "name": "run_command", "kind": "execute", "status": "in_progress", "rawInput": {{"CommandLine": "sleep 60"}}}}}}}})
            send({{"jsonrpc": "2.0", "method": "session/update", "params": {{"sessionId": "agy-bg-1", "update": {{"sessionUpdate": "agent_message_chunk", "content": {{"type": "text", "text": "agy followup"}}}}}}}})
            send({{"jsonrpc": "2.0", "id": mid, "result": {{"stopReason": "end_turn"}}}})
        elif prompt == "DROP_CLOSE":
            drop_close = True
            send({{"jsonrpc": "2.0", "method": "session/update", "params": {{"sessionId": "agy-bg-1", "update": {{"sessionUpdate": "tool_call", "toolCallId": "tc-drop", "name": "run_command", "kind": "execute", "status": "in_progress", "rawInput": {{"CommandLine": "sleep 30"}}}}}}}})
            send({{"jsonrpc": "2.0", "id": mid, "result": {{"stopReason": "end_turn"}}}})
        elif prompt == "CRASH_BG":
            send({{"jsonrpc": "2.0", "method": "session/update", "params": {{"sessionId": "agy-bg-1", "update": {{"sessionUpdate": "tool_call", "toolCallId": "tc-crash", "name": "run_command", "kind": "execute", "status": "in_progress", "rawInput": {{"CommandLine": "sleep 15"}}}}}}}})
            send({{"jsonrpc": "2.0", "id": mid, "result": {{"stopReason": "end_turn"}}}})
            time.sleep(10)
            break
    elif method == "session/close":
        if drop_close:
            sys.exit(0)
        with open({close_marker:?}, "w") as f:
            f.write("ok")
        send({{"jsonrpc": "2.0", "id": mid, "result": {{}}}})
        break
"#,
        close_marker = close_marker.to_string_lossy().as_ref(),
    );
    fs::write(&fake_agy, script).unwrap();
    fs::set_permissions(&fake_agy, fs::Permissions::from_mode(0o755)).unwrap();

    let fake_bin = fake_agy.to_string_lossy().into_owned();
    let env_vars = [("DEVCROFT_AGY_BIN", fake_bin.as_str())];
    let (child, client) = fixture.start_and_connect_with_env(&env_vars).await;
    let mut host_guard = ChildGuard(Some(child));

    let created = client
        .profile_service()
        .upsert_profile(UpsertProfileRequest {
            name: "Agy BG".into(),
            provider_instances: vec![ProviderInstanceInput {
                provider: ProviderKind::Antigravity as i32,
                display_name: "Antigravity".into(),
                config_json: serde_json::json!({
                    "home_dir": agy_home.to_string_lossy(),
                })
                .to_string(),
                ..Default::default()
            }],
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let agy_pi = created.provider_instances[0].provider_instance_id.clone();

    let ws = client
        .workspace_service()
        .create_workspace(CreateWorkspaceRequest {
            command_id: "cmd-agy-bg-ws".into(),
            profile_id: created.profile_id,
            name: "Agy BG WS".into(),
            clone_urls: source_paths,
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner()
        .summary
        .unwrap()
        .workspace_id;
    let conv_id = fixture
        .session_with_checkouts(&client, ws.clone(), "agy-bg-ses".into(), "Agy BG".into())
        .await
        .main_conversation_id;

    let mut threads = client.thread_service();
    let enq1 = threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-agy-bg-1".into(),
            workspace_id: ws.clone(),
            conversation_id: conv_id.clone(),
            provider_instance_id: agy_pi.clone(),
            options_json: r#"{"approval_policy":"never"}"#.into(),
            prompt: "START_BG".into(),
            anchors_json: "[]".into(),
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let owner = enq1.attempt.unwrap().attempt_id;
    let snap = wait_grpc_attempt_status(
        &client,
        &ws,
        &conv_id,
        &owner,
        AttemptStatus::BackgroundRunning,
    )
    .await;
    assert_eq!(snap.background_tasks.len(), 1);
    assert_eq!(snap.background_tasks[0].task_id, "tc-bg-1");

    // Compatible follow-up runs on the same owner and updates background tasks.
    let enq2 = threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-agy-bg-2".into(),
            workspace_id: ws.clone(),
            conversation_id: conv_id.clone(),
            provider_instance_id: agy_pi.clone(),
            options_json: r#"{"approval_policy":"never"}"#.into(),
            prompt: "FOLLOWUP_BG".into(),
            anchors_json: "[]".into(),
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let req2_id = enq2.work_request.unwrap().request_id;
    wait_grpc_request_status(
        &client,
        &ws,
        &conv_id,
        &req2_id,
        WorkRequestStatus::Completed,
    )
    .await;
    let snap = wait_grpc_attempt_status(
        &client,
        &ws,
        &conv_id,
        &owner,
        AttemptStatus::BackgroundRunning,
    )
    .await;
    assert_eq!(
        snap.work_requests
            .iter()
            .find(|r| r.request_id == req2_id)
            .unwrap()
            .owner_attempt_id,
        owner
    );
    assert_eq!(snap.background_tasks.len(), 1);
    assert_eq!(snap.background_tasks[0].task_id, "tc-bg-2");

    // Clean stop acknowledges session/close and settles as Cancelled.
    client
        .stop_background_work(devcroft_protocol::v1::StopBackgroundWorkRequest {
            workspace_id: ws.clone(),
            owner_attempt_id: owner.clone(),
            ..Default::default()
        })
        .await
        .unwrap();
    let snap =
        wait_grpc_attempt_status(&client, &ws, &conv_id, &owner, AttemptStatus::Cancelled).await;
    assert!(snap.background_tasks.is_empty());
    assert_eq!(fs::read_to_string(&close_marker).unwrap(), "ok");

    // Dropping session/close on stop preserves the PTY safety invariant -> Uncertain.
    let enq3 = threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-agy-bg-3".into(),
            workspace_id: ws.clone(),
            conversation_id: conv_id.clone(),
            provider_instance_id: agy_pi.clone(),
            options_json: r#"{"approval_policy":"never"}"#.into(),
            prompt: "DROP_CLOSE".into(),
            anchors_json: "[]".into(),
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let drop_owner = enq3.attempt.unwrap().attempt_id;
    wait_grpc_attempt_status(
        &client,
        &ws,
        &conv_id,
        &drop_owner,
        AttemptStatus::BackgroundRunning,
    )
    .await;
    client
        .stop_background_work(devcroft_protocol::v1::StopBackgroundWorkRequest {
            workspace_id: ws.clone(),
            owner_attempt_id: drop_owner.clone(),
            ..Default::default()
        })
        .await
        .unwrap();
    wait_grpc_attempt_status(
        &client,
        &ws,
        &conv_id,
        &drop_owner,
        AttemptStatus::Uncertain,
    )
    .await;

    // Resolve the uncertain attempt so we can also test host-restart recovery with requires_session_close.
    threads
        .resolve_uncertain_attempt(ResolveUncertainAttemptRequest {
            workspace_id: ws.clone(),
            attempt_id: drop_owner,
            resolution: "interrupted".into(),
            ..Default::default()
        })
        .await
        .unwrap();

    let enq4 = threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-agy-bg-4".into(),
            workspace_id: ws.clone(),
            conversation_id: conv_id.clone(),
            provider_instance_id: agy_pi,
            options_json: r#"{"approval_policy":"never"}"#.into(),
            prompt: "CRASH_BG".into(),
            anchors_json: "[]".into(),
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let crash_owner = enq4.attempt.unwrap().attempt_id;
    let snap = wait_grpc_attempt_status(
        &client,
        &ws,
        &conv_id,
        &crash_owner,
        AttemptStatus::BackgroundRunning,
    )
    .await;
    let agy_pid = snap
        .attempts
        .iter()
        .find(|a| a.attempt_id == crash_owner)
        .unwrap()
        .process_pid as i32;
    assert!(agy_pid > 0);

    // Kill BOTH the host AND the agy process before restarting; requires_session_close
    // must STILL recover the background_running attempt as Uncertain.
    if let Some(mut c) = host_guard.0.take() {
        let _ = c.kill();
        let _ = c.wait();
    }
    unsafe {
        libc::kill(-agy_pid, libc::SIGKILL);
        libc::kill(agy_pid, libc::SIGKILL);
    }
    let (child2, client2) = fixture.start_and_connect_with_env(&env_vars).await;
    let _host_guard2 = ChildGuard(Some(child2));
    wait_grpc_attempt_status(
        &client2,
        &ws,
        &conv_id,
        &crash_owner,
        AttemptStatus::Uncertain,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn media_rpc_round_trips_large_original_with_scoped_retries() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use devcroft_protocol::v1::{DeleteGeneralChatRequest, GetConversationMediaRequest};
    let fixture = GrpcFixture::new(None);
    let (child, client) = fixture.start_and_connect().await;
    let _guard = ChildGuard(Some(child));
    let (profile_id, provider_instance_id, _) =
        create_scripted_and_codex_profile(&client, &fixture, &fixture.home).await;
    let mut threads = client.thread_service();
    let mut ids = Vec::new();
    for title in ["Pictures", "Other"] {
        ids.push(
            threads
                .create_conversation(CreateConversationRequest {
                    kind: ConversationKind::General as i32,
                    title: title.into(),
                    profile_id: profile_id.clone(),
                    provider_instance_id: provider_instance_id.clone(),
                    ..Default::default()
                })
                .await
                .unwrap()
                .into_inner()
                .summary
                .unwrap()
                .conversation_id,
        );
    }
    let conversation_id = ids[0].clone();
    // Incompressible RGB pixels bring the actual PNG close to the 12 MiB
    // original limit and well over tonic's default 4 MiB decode limit.
    let mut pixels = image::RgbImage::new(2048, 2040);
    let mut seed = 0xa510c37du32;
    for byte in pixels.as_mut() {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        *byte = seed as u8;
    }
    let mut output = std::io::Cursor::new(Vec::new());
    pixels
        .write_to(&mut output, image::ImageFormat::Png)
        .unwrap();
    let png = output.into_inner();
    let limit = 12 * 1024 * 1024;
    assert!(
        (limit - 64 * 1024..=limit).contains(&png.len()),
        "{}",
        png.len()
    );
    let path = fixture.home.join("local.bin");
    std::fs::write(&path, &png).unwrap();
    let mut req = EnqueueWorkRequest {
        command_id: "original".into(),
        profile_id: profile_id.clone(),
        conversation_id: conversation_id.clone(),
        provider_instance_id,
        anchors_json: serde_json::json!([{"kind":"file_attachment","name":"file.bin","path":path}])
            .to_string(),
        ..Default::default()
    };
    req.options_json =
        serde_json::json!({"script_spec":{"chunks":[{"text":"image received"}]}}).to_string();
    let response = threads
        .enqueue_work(req.clone())
        .await
        .unwrap()
        .into_inner();
    let first = response.work_request.unwrap();
    wait_grpc_attempt_status(
        &client,
        "",
        &conversation_id,
        &response.attempt.unwrap().attempt_id,
        AttemptStatus::Completed,
    )
    .await;
    std::fs::remove_file(&path).unwrap();
    let replay = threads
        .enqueue_work(req.clone())
        .await
        .unwrap()
        .into_inner();
    assert!(replay.deduplicated);
    assert_eq!(
        replay.work_request.unwrap().anchors_json,
        first.anchors_json
    );
    let anchors: serde_json::Value = serde_json::from_str(&first.anchors_json).unwrap();
    let media_id = anchors[0]["media_id"].as_str().unwrap().to_owned();
    let mut get = GetConversationMediaRequest {
        requesting_conversation_id: conversation_id.clone(),
        media_id: media_id.clone(),
        ..Default::default()
    };
    let mut service = client.media_service();
    assert_eq!(
        service
            .get_conversation_media(get.clone())
            .await
            .unwrap()
            .into_inner()
            .content,
        png
    );
    get.max_edge_px = 120;
    let thumb = service
        .get_conversation_media(get.clone())
        .await
        .unwrap()
        .into_inner();
    assert!(thumb.content.len() < 64 * 1024);
    assert_eq!((thumb.content_width, thumb.content_height), (120, 120));
    get.requesting_conversation_id = ids[1].clone();
    assert!(service.get_conversation_media(get).await.is_err());
    req.conversation_id = ids[1].clone();
    req.command_id = "hijack".into();
    req.anchors_json = first.anchors_json;
    assert!(threads.enqueue_work(req.clone()).await.is_err());
    let blob = fixture
        .root
        .join("general-scratch/.devcroft-media")
        .join(format!("{media_id}.png"));
    assert!(blob.exists());
    // Simulate a pre-migration timeline. Neither paths nor filenames are RPC inputs.
    use devcroft_protocol::v1::{
        GetLegacyAttachmentImageRequest, get_legacy_attachment_image_request::Container,
    };
    let legacy = fixture
        .root
        .canonicalize()
        .unwrap()
        .join("general-scratch/attachments/old.png");
    std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
    let legacy_png = STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=").unwrap();
    std::fs::write(&legacy, &legacy_png).unwrap();
    let conn = rusqlite::Connection::open(fixture.root.join("host.db")).unwrap();
    let old=serde_json::json!([{"kind":"file_attachment","name":"old.png","path":legacy,"mime_type":"image/png"}]).to_string();
    conn.execute(
        "UPDATE timeline_items SET anchors_json=?1 WHERE conversation_id=?2 AND role='user'",
        rusqlite::params![old, conversation_id],
    )
    .unwrap();
    conn.execute(
        "UPDATE work_requests SET anchors_json=?1 WHERE request_id=?2",
        rusqlite::params![old, first.request_id],
    )
    .unwrap();
    let seq = conn
        .query_row(
            "SELECT item_seq FROM timeline_items WHERE conversation_id=?1 AND role='user'",
            [&conversation_id],
            |r| r.get(0),
        )
        .unwrap();
    for container in [
        Container::TimelineItemSeq(seq),
        Container::WorkRequestId(first.request_id.clone()),
    ] {
        let mut request = GetLegacyAttachmentImageRequest {
            conversation_id: conversation_id.clone(),
            container: Some(container),
            ..Default::default()
        };
        assert_eq!(
            service
                .get_legacy_attachment_image(request.clone())
                .await
                .unwrap()
                .into_inner()
                .content,
            legacy_png
        );
        request.conversation_id = ids[1].clone();
        assert!(service.get_legacy_attachment_image(request).await.is_err());
    }
    req.anchors_json = old;
    req.command_id = "raw-path".into();
    assert!(threads.enqueue_work(req.clone()).await.is_err());
    req.anchors_json=serde_json::json!([{"kind":"legacy_attachment","request_id":first.request_id,"anchor_index":0}]).to_string();
    req.command_id = "wrong-owner".into();
    assert!(threads.enqueue_work(req.clone()).await.is_err());
    req.command_id = "legacy-edit".into();
    req.conversation_id = conversation_id.clone();
    let reused = threads.enqueue_work(req).await.unwrap().into_inner();
    let saved = reused.work_request.unwrap().anchors_json;
    assert!(saved.contains("media_id") && !saved.contains("path"));
    wait_grpc_attempt_status(
        &client,
        "",
        &conversation_id,
        &reused.attempt.unwrap().attempt_id,
        AttemptStatus::Completed,
    )
    .await;
    threads
        .delete_general_chat(DeleteGeneralChatRequest {
            profile_id,
            conversation_id,
        })
        .await
        .unwrap();
    assert!(!blob.exists());
}
