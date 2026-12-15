use std::{
    fs,
    io::Write,
    os::unix::{fs::symlink, net::UnixStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use devcroft_next_client::{HostClient, Paths};
use devcroft_next_protocol::{CHANNEL, PROTOCOL_MAJOR, ProtocolVersion};

const HOST: &str = env!("CARGO_BIN_EXE_devcroft-next-host");

struct Fixture {
    temporary: tempfile::TempDir,
    home: PathBuf,
    preview: PathBuf,
    stable: PathBuf,
    config_dir: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temporary = tempfile::tempdir().unwrap();
        let home = temporary.path().join("home");
        let stable = temporary.path().join("stable");
        let config_dir = temporary.path().join("config");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir(&stable).unwrap();
        fs::write(stable.join("device.json"), "stable settings").unwrap();
        Self {
            preview: temporary.path().join("p".repeat(140)),
            temporary,
            home,
            stable,
            config_dir,
        }
    }

    fn command(&self, root: &Path) -> Command {
        let mut command = Command::new(HOST);
        command
            .env("HOME", &self.home)
            .env("DEVCROFT_NEXT_DATA_DIR", root)
            .env("DEVCROFT_NEXT_CONFIG_DIR", &self.config_dir)
            .env("DEVCROFT_DATA_DIR", &self.stable);
        command
    }

    fn start(&self, root: &Path) -> RunningHost {
        RunningHost(
            self.command(root)
                .arg("serve")
                .stdin(Stdio::null())
                .spawn()
                .unwrap(),
        )
    }

    fn status(&self, root: &Path) -> serde_json::Value {
        let output = self
            .command(root)
            .args(["status", "--json"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }

    fn wait_until_online(&self, root: &Path) -> String {
        let cutoff = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(id) = self.status(root)["host_id"].as_str() {
                return id.to_owned();
            }
            assert!(Instant::now() < cutoff, "preview host never became ready");
            thread::sleep(Duration::from_millis(25));
        }
    }

    fn stop(&self, root: &Path) {
        assert!(
            self.command(root)
                .arg("stop")
                .output()
                .unwrap()
                .status
                .success()
        );
    }
}

struct RunningHost(Child);

impl Drop for RunningHost {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn independent_roots_and_stale_socket_recovery_leave_stable_data_intact() {
    let fixture = Fixture::new();
    let root = &fixture.preview;
    assert_eq!(fixture.status(root)["connected"], false);
    assert!(!root.exists(), "status created a data root");

    let mut first = fixture.start(root);
    let host_id = fixture.wait_until_online(root);
    assert_eq!(fixture.status(root)["host_id"], host_id);

    let other = fixture.temporary.path().join("next-second");
    let mut second = fixture.start(&other);
    assert_ne!(fixture.wait_until_online(&other), host_id);
    fixture.stop(&other);
    assert!(second.0.wait().unwrap().success());

    first.0.kill().unwrap();
    first.0.wait().unwrap();
    assert_eq!(fixture.status(root)["connected"], false);
    let mut replacement = fixture.start(root);
    assert_eq!(fixture.wait_until_online(root), host_id);
    fixture.stop(root);
    assert!(replacement.0.wait().unwrap().success());
    assert_eq!(fixture.status(root)["connected"], false);
    assert_eq!(
        fs::read_to_string(fixture.stable.join("device.json")).unwrap(),
        "stable settings"
    );
    assert_eq!(fixture.stable.read_dir().unwrap().count(), 1);
}

#[test]
fn restart_replaces_the_host_for_the_selected_preview_root() {
    let fixture = Fixture::new();
    let root = &fixture.preview;
    let mut previous = fixture.start(root);
    let host_id = fixture.wait_until_online(root);
    let other_root = fixture.temporary.path().join("another-preview");
    let mut other = fixture.start(&other_root);
    let other_id = fixture.wait_until_online(&other_root);

    let output = fixture.command(root).arg("restart").output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(previous.0.wait().unwrap().success());
    assert_eq!(fixture.status(root)["host_id"], host_id);
    assert_eq!(fixture.status(&other_root)["host_id"], other_id);
    assert!(other.0.try_wait().unwrap().is_none());
    fixture.stop(root);
}

#[tokio::test]
async fn preview_shutdown_checks_the_channel_without_requiring_a_matching_major() {
    let fixture = Fixture::new();
    let root = &fixture.preview;
    let mut host = fixture.start(root);
    let host_id = fixture.wait_until_online(root);
    let paths = Paths::resolve(root, &fixture.stable, None).unwrap();
    let client = HostClient::connect_existing(&paths).await.unwrap().unwrap();
    let mut service = client.host_service();

    let other_major = ProtocolVersion {
        protocol_major: PROTOCOL_MAJOR + 1,
        channel: CHANNEL.to_owned(),
    };
    let wrong_channel = ProtocolVersion {
        channel: "stable".to_owned(),
        ..ProtocolVersion::current()
    };
    let err = service.stop(wrong_channel).await.unwrap_err();
    assert_eq!(err.code(), tonic::Code::FailedPrecondition);
    let err = service.hello(other_major.clone()).await.unwrap_err();
    assert_eq!(err.code(), tonic::Code::FailedPrecondition);

    let info = service.stop(other_major).await.unwrap().into_inner();
    assert_eq!(info.host_id, host_id);
    drop(service);
    drop(client);
    assert!(host.0.wait().unwrap().success());
}

#[test]
fn concurrent_launch_and_overlapping_alias() {
    let fixture = Fixture::new();
    let root = &fixture.preview;
    let mut candidates = [fixture.start(root), fixture.start(root)];
    fixture.wait_until_online(root);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = candidates
            .iter_mut()
            .find_map(|host| host.0.try_wait().unwrap())
        {
            assert!(
                !status.success(),
                "second host did not report a lock conflict"
            );
            break;
        }
        assert!(Instant::now() < deadline, "both hosts remained live");
        thread::sleep(Duration::from_millis(25));
    }
    fixture.stop(root);

    let alias = fixture.temporary.path().join("alias");
    symlink(&fixture.stable, &alias).unwrap();
    let attempted = fixture
        .command(&alias.join("preview"))
        .arg("serve")
        .output()
        .unwrap();
    assert!(!attempted.status.success());
    assert!(String::from_utf8_lossy(&attempted.stderr).contains("overlaps"));
    assert!(!fixture.stable.join("preview").exists());
}

#[test]
fn a_partial_client_does_not_block_other_requests() {
    let fixture = Fixture::new();
    let root = &fixture.preview;
    let mut host = fixture.start(root);
    let host_id = fixture.wait_until_online(root);
    let paths = Paths::resolve(root, &fixture.stable, None).unwrap();

    // Open a raw partial HTTP/2 client that writes incomplete preface bytes and stalls.
    let mut stalled = UnixStream::connect(&paths.socket).unwrap();
    stalled.write_all(b"PRI * HTTP/2.0").unwrap();

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let client = HostClient::connect_existing(&paths).await.unwrap().unwrap();
        let info = client.hello().await.unwrap();
        assert_eq!(info.host_id, host_id);

        let err = client
            .host_service()
            .hello(ProtocolVersion {
                protocol_major: PROTOCOL_MAJOR + 1,
                channel: CHANNEL.to_owned(),
            })
            .await
            .unwrap_err();
        assert_eq!(err.code(), tonic::Code::FailedPrecondition);
    });

    drop(stalled);
    fixture.stop(root);
    assert!(host.0.wait().unwrap().success());
}

#[test]
fn saved_custom_data_directory_is_resolved_by_cli_and_overridden_by_env() {
    let fixture = Fixture::new();
    let saved_root = fixture.temporary.path().join("custom-devcroft-next");
    let config_file = fixture.config_dir.join("settings.json");

    devcroft_next_client::save_data_dir_selection_at(
        &config_file,
        Some(&saved_root),
        &fixture.stable,
        None,
    )
    .unwrap();

    // Launch host WITHOUT DEVCROFT_NEXT_DATA_DIR — must resolve the saved custom root.
    let mut host = RunningHost(
        Command::new(HOST)
            .arg("serve")
            .env("HOME", &fixture.home)
            .env_remove("DEVCROFT_NEXT_DATA_DIR")
            .env("DEVCROFT_NEXT_CONFIG_DIR", &fixture.config_dir)
            .env("DEVCROFT_DATA_DIR", &fixture.stable)
            .stdin(Stdio::null())
            .spawn()
            .unwrap(),
    );

    let deadline = Instant::now() + Duration::from_secs(5);
    let host_id = loop {
        let out = Command::new(HOST)
            .args(["status", "--json"])
            .env("HOME", &fixture.home)
            .env_remove("DEVCROFT_NEXT_DATA_DIR")
            .env("DEVCROFT_NEXT_CONFIG_DIR", &fixture.config_dir)
            .env("DEVCROFT_DATA_DIR", &fixture.stable)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        if let Some(id) = json["host_id"].as_str() {
            assert_eq!(json["data_dir_overridden_by_env"], false);
            assert_eq!(
                PathBuf::from(json["data_dir"].as_str().unwrap()),
                saved_root.canonicalize().unwrap()
            );
            break id.to_owned();
        }
        assert!(
            Instant::now() < deadline,
            "host never came online on saved root"
        );
        thread::sleep(Duration::from_millis(25));
    };

    // DEVCROFT_NEXT_DATA_DIR takes precedence over saved selection.
    let env_status = fixture.status(&fixture.preview);
    assert_eq!(env_status["connected"], false);
    assert_eq!(env_status["data_dir_overridden_by_env"], true);
    assert_ne!(env_status["host_id"], host_id);

    // Stop host via saved selection.
    let stop_out = Command::new(HOST)
        .arg("stop")
        .env("HOME", &fixture.home)
        .env_remove("DEVCROFT_NEXT_DATA_DIR")
        .env("DEVCROFT_NEXT_CONFIG_DIR", &fixture.config_dir)
        .env("DEVCROFT_DATA_DIR", &fixture.stable)
        .output()
        .unwrap();
    assert!(stop_out.status.success());
    assert!(host.0.wait().unwrap().success());
    assert!(saved_root.join("host.db").is_file());
}

#[test]
fn auto_start_writes_host_log_and_reports_binary_sha256_without_false_env_override() {
    let fixture = Fixture::new();
    let saved_root = fixture.temporary.path().join("autostart-devcroft-next");
    let config_file = fixture.config_dir.join("settings.json");

    devcroft_next_client::save_data_dir_selection_at(
        &config_file,
        Some(&saved_root),
        &fixture.stable,
        None,
    )
    .unwrap();

    // `restart` uses `connect_or_start_async` internally without `DEVCROFT_NEXT_DATA_DIR`.
    let out = Command::new(HOST)
        .arg("restart")
        .env("HOME", &fixture.home)
        .env_remove("DEVCROFT_NEXT_DATA_DIR")
        .env("DEVCROFT_NEXT_CONFIG_DIR", &fixture.config_dir)
        .env("DEVCROFT_DATA_DIR", &fixture.stable)
        .env("DEVCROFT_NEXT_HOST", HOST)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let status_out = Command::new(HOST)
        .args(["status", "--json"])
        .env("HOME", &fixture.home)
        .env_remove("DEVCROFT_NEXT_DATA_DIR")
        .env("DEVCROFT_NEXT_CONFIG_DIR", &fixture.config_dir)
        .env("DEVCROFT_DATA_DIR", &fixture.stable)
        .output()
        .unwrap();
    assert!(status_out.status.success());
    let json: serde_json::Value = serde_json::from_slice(&status_out.stdout).unwrap();
    assert_eq!(json["connected"], true);
    assert_eq!(json["data_dir_overridden_by_env"], false);
    let expected_sha = devcroft_next_client::file_sha256_hex(Path::new(HOST)).unwrap();
    assert_eq!(json["host_binary_sha256"], expected_sha);

    let log_file = saved_root.join("logs").join("host.log");
    assert!(
        log_file.is_file(),
        "expected host log at {}",
        log_file.display()
    );
    let log_contents = fs::read_to_string(&log_file).unwrap();
    assert!(
        log_contents.contains("Starting devcroft-next-host"),
        "unexpected host log contents: {log_contents}"
    );

    let stop_out = Command::new(HOST)
        .arg("stop")
        .env("HOME", &fixture.home)
        .env_remove("DEVCROFT_NEXT_DATA_DIR")
        .env("DEVCROFT_NEXT_CONFIG_DIR", &fixture.config_dir)
        .env("DEVCROFT_DATA_DIR", &fixture.stable)
        .output()
        .unwrap();
    assert!(stop_out.status.success());
}

#[test]
fn seed_refuses_default_dir_and_populates_isolated_dev_data_idempotently() {
    use devcroft_next_protocol::v1::{
        ConversationKind, GetPullRequestDiffRequest, ListConversationsRequest, ListInboxRequest,
        ListPrDraftCommentsRequest, ListPullRequestCommentsRequest, ListPullRequestsRequest,
        MaterializePrCheckoutRequest, SyncPullRequestsRequest,
    };

    let fixture = Fixture::new();

    // Must refuse to seed without explicit DEVCROFT_NEXT_DATA_DIR.
    let refused = Command::new(HOST)
        .arg("seed")
        .env("HOME", &fixture.home)
        .env_remove("DEVCROFT_NEXT_DATA_DIR")
        .env("DEVCROFT_NEXT_CONFIG_DIR", &fixture.config_dir)
        .env("DEVCROFT_DATA_DIR", &fixture.stable)
        .env("DEVCROFT_NEXT_HOST", HOST)
        .output()
        .unwrap();
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("DEVCROFT_NEXT_DATA_DIR"),
        "expected DEVCROFT_NEXT_DATA_DIR guard, got: {}",
        String::from_utf8_lossy(&refused.stderr)
    );

    let dev_root = fixture.temporary.path().join("dev-seed");
    let first = fixture
        .command(&dev_root)
        .env("DEVCROFT_NEXT_HOST", HOST)
        .arg("seed")
        .output()
        .unwrap();
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert!(String::from_utf8_lossy(&first.stdout).contains("Seeded dev data"));

    // Second run without --reset is an idempotent no-op.
    let second = fixture
        .command(&dev_root)
        .env("DEVCROFT_NEXT_HOST", HOST)
        .arg("seed")
        .output()
        .unwrap();
    assert!(second.status.success());
    assert!(String::from_utf8_lossy(&second.stdout).contains("already seeded"));

    // Verify populated data through gRPC.
    let paths = Paths::resolve(&dev_root, &fixture.stable, None).unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let client = HostClient::connect_existing(&paths).await.unwrap().unwrap();
        let profiles = client
            .profile_service()
            .list_profiles(devcroft_next_protocol::v1::ListProfilesRequest {})
            .await
            .unwrap()
            .into_inner()
            .profiles;
        assert_eq!(profiles.len(), 2);

        // Every seeded mock scripted account reports observed usage, limits, tokens, and context.
        for profile in &profiles {
            let general_chats = client
                .thread_service()
                .list_conversations(ListConversationsRequest {
                    profile_id: profile.profile_id.clone(),
                    kind: ConversationKind::General as i32,
                    ..Default::default()
                })
                .await
                .unwrap()
                .into_inner()
                .conversations;
            assert_eq!(general_chats.len(), 1, "{}", profile.name);

            let usage = client
                .profile_service()
                .get_usage_summary(devcroft_next_protocol::v1::GetUsageSummaryRequest {
                    profile_id: profile.profile_id.clone(),
                    refresh_codex: false,
                })
                .await
                .unwrap()
                .into_inner();
            assert!(!usage.entries.is_empty());
            for entry in &usage.entries {
                assert_eq!(entry.status, "observed");
                let parsed: serde_json::Value = serde_json::from_str(&entry.summary_json).unwrap();
                assert!(parsed["plan"].as_str().is_some());
                assert_eq!(parsed["windows"].as_array().unwrap().len(), 2);
                assert!(parsed["turn"]["inputTokens"].as_u64().unwrap() > 0);
                assert!(parsed["turn"]["outputTokens"].as_u64().unwrap() > 0);
                assert!(parsed["turn"]["cachedReadTokens"].as_u64().unwrap() > 0);
                assert!(parsed["context"]["capacityTokens"].as_u64().unwrap() > 0);
            }
        }

        let workspaces = client
            .workspace_service()
            .list_workspaces(devcroft_next_protocol::v1::ListWorkspacesRequest::default())
            .await
            .unwrap()
            .into_inner()
            .workspaces;
        assert_eq!(workspaces.len(), 2);

        // Verify persisted per-turn usage_json on seeded conversations.
        let work_ws_id = workspaces
            .iter()
            .find(|w| w.name == "cluster-platform")
            .unwrap()
            .workspace_id
            .clone();
        let convs = client
            .thread_service()
            .list_conversations(devcroft_next_protocol::v1::ListConversationsRequest {
                workspace_id: work_ws_id.clone(),
                ..Default::default()
            })
            .await
            .unwrap()
            .into_inner()
            .conversations;
        let arch = convs
            .iter()
            .find(|c| c.title == "Architecture exploration")
            .unwrap();
        let snap = client
            .thread_service()
            .get_conversation(devcroft_next_protocol::v1::GetConversationRequest {
                workspace_id: work_ws_id.clone(),
                conversation_id: arch.conversation_id.clone(),
                ..Default::default()
            })
            .await
            .unwrap()
            .into_inner();
        let attempt_usage: serde_json::Value =
            serde_json::from_str(snap.attempts[0].usage_json.as_deref().unwrap()).unwrap();
        assert_eq!(attempt_usage["turn"]["inputTokens"], 82_450);
        assert_eq!(attempt_usage["turn"]["cachedReadTokens"], 61_200);
        assert_eq!(attempt_usage["context"]["capacityTokens"], 1_000_000);

        let mut content = client.content_service();
        let prs = content
            .list_pull_requests(ListPullRequestsRequest {
                workspace_id: work_ws_id.clone(),
                ..Default::default()
            })
            .await
            .unwrap()
            .into_inner()
            .pull_requests;
        let [pr] = prs.as_slice() else {
            panic!("expected one sample PR")
        };
        assert_eq!(pr.pr_number, 42);
        assert_eq!(pr.task_ids.len(), 1);
        let diff = content
            .get_pull_request_diff(GetPullRequestDiffRequest {
                workspace_id: work_ws_id.clone(),
                pull_request_id: pr.pull_request_id.clone(),
            })
            .await
            .unwrap()
            .into_inner();
        assert_eq!(diff.files[0].path, "src/routes.rs");
        let comments = content
            .list_pull_request_comments(ListPullRequestCommentsRequest {
                workspace_id: work_ws_id.clone(),
                pull_request_id: pr.pull_request_id.clone(),
            })
            .await
            .unwrap()
            .into_inner();
        assert_eq!(comments.comments.len(), 1);
        let drafts = content
            .list_pr_draft_comments(ListPrDraftCommentsRequest {
                workspace_id: work_ws_id.clone(),
                pull_request_id: pr.pull_request_id.clone(),
            })
            .await
            .unwrap()
            .into_inner();
        assert_eq!(drafts.drafts.len(), 1);
        let checkout = content
            .materialize_pr_checkout(MaterializePrCheckoutRequest {
                command_id: "try-demo-pr-checkout".to_owned(),
                workspace_id: work_ws_id.clone(),
                pull_request_id: pr.pull_request_id.clone(),
            })
            .await
            .unwrap()
            .into_inner();
        assert_eq!(checkout.head_oid, pr.head_oid);
        let routes =
            fs::read_to_string(Path::new(&checkout.checkout_path).join("src/routes.rs")).unwrap();
        assert!(routes.contains("/healthz"));
        let synced = content
            .sync_pull_requests(SyncPullRequestsRequest {
                workspace_id: work_ws_id.clone(),
                session_id: pr.session_id.clone(),
                ..Default::default()
            })
            .await
            .unwrap()
            .into_inner();
        assert_eq!(synced.pull_requests, [pr.clone()]);

        for (global_notifications, expected_title) in [
            (false, "Approve the README update?"),
            (false, "Which retry strategy should we use?"),
            (true, pr.title.as_str()),
        ] {
            let inbox = client
                .inbox_service()
                .list_inbox_feed(ListInboxRequest {
                    workspace_id: work_ws_id.clone(),
                    global_notifications,
                    ..Default::default()
                })
                .await
                .unwrap()
                .into_inner();
            assert!(
                inbox.items.iter().any(|item| item.title == expected_title),
                "missing inbox item {expected_title}"
            );
        }

        let wiki = client
            .wiki_service()
            .list_entries(devcroft_next_protocol::v1::ListWikiEntriesRequest::default())
            .await
            .unwrap()
            .into_inner()
            .entries;
        assert_eq!(wiki.len(), 3);
    });

    fixture.stop(&dev_root);
}

#[test]
fn seed_creates_a_workspace_for_an_existing_profile() {
    use devcroft_next_protocol::v1::{
        ListProfilesRequest, ListWorkspacesRequest, UpsertProfileRequest,
    };

    let fixture = Fixture::new();
    let dev_root = fixture.temporary.path().join("profile-only");
    let _host = fixture.start(&dev_root);
    fixture.wait_until_online(&dev_root);
    let paths = Paths::resolve(&dev_root, &fixture.stable, None).unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let client = HostClient::connect_existing(&paths).await.unwrap().unwrap();
        let profile = client
            .profile_service()
            .upsert_profile(UpsertProfileRequest {
                command_id: "create-dev-profile".to_owned(),
                name: "Existing profile".to_owned(),
                ..Default::default()
            })
            .await
            .unwrap()
            .into_inner();

        let seed = fixture.command(&dev_root).arg("seed").output().unwrap();
        assert!(
            seed.status.success(),
            "{}",
            String::from_utf8_lossy(&seed.stderr)
        );

        let profiles = client
            .profile_service()
            .list_profiles(ListProfilesRequest {})
            .await
            .unwrap()
            .into_inner()
            .profiles;
        assert_eq!(profiles, [profile.clone()]);

        let workspaces = client
            .workspace_service()
            .list_workspaces(ListWorkspacesRequest::default())
            .await
            .unwrap()
            .into_inner()
            .workspaces;
        assert_eq!(workspaces.len(), 1);
        assert_eq!(workspaces[0].name, "cluster-platform");
        assert_eq!(workspaces[0].profile_id, profile.profile_id);
        assert_eq!(workspaces[0].repo_count, 3);
    });
}
