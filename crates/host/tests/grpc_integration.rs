use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use devcroft_next_client::{HostClient, Paths, probe_async, stop_async};
use devcroft_next_protocol::{
    CHANNEL, PROTOCOL_MAJOR, ProtocolVersion,
    v1::{
        AnswerRequestRequest, CancelRunRequest, CreateTaskRequest, CreateWorkspaceRequest,
        GetTaskRequest, GetThreadRequest, GetWorkspaceRequest, ListWorkspacesRequest,
        OpenTerminalRequest, RunStatus, RuntimeRequestStatus, StartRunRequest,
        SubscribeEventsRequest, TerminalAttachInit, TerminalInput, WriteMode,
        terminal_input::Payload as InputPayload, terminal_output::Payload as OutputPayload,
    },
};
use serde_json::json;
use tokio_stream::StreamExt;
use uuid::Uuid;

const HOST: &str = env!("CARGO_BIN_EXE_devcroft-next-host");

struct GrpcFixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    stable: PathBuf,
    ring_size: Option<usize>,
}

impl GrpcFixture {
    fn new(ring_size: Option<usize>) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("preview-next");
        let stable = temp.path().join("stable-devcroft");
        fs::create_dir_all(&stable).unwrap();
        Self {
            _temp: temp,
            root,
            stable,
            ring_size,
        }
    }

    fn paths(&self) -> Paths {
        Paths::resolve(&self.root, &self.stable, None).unwrap()
    }

    fn spawn_host(&self) -> Child {
        let mut cmd = Command::new(HOST);
        cmd.arg("serve")
            .env("DEVCROFT_NEXT_DATA_DIR", &self.root)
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

#[tokio::test]
async fn workspace_checkout_rpc_pins_bases_and_retries_a_partial_checkout_after_restart() {
    let fixture = GrpcFixture::new(None);
    let mut source_paths = Vec::new();
    let mut bases = Vec::new();
    for name in ["api", "client", "shared"] {
        let repo = fixture._temp.path().join(name);
        fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        fs::write(repo.join("README.md"), name).unwrap();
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
        bases.push(git(&repo, &["rev-parse", "HEAD"]));
        source_paths.push(repo.to_string_lossy().into_owned());
    }

    let (child, client) = fixture.start_and_connect().await;
    let _guard = ChildGuard(Some(child));
    let mut service = client.workspace_service();
    let create = CreateWorkspaceRequest {
        command_id: "create-product".to_owned(),
        name: "Product".to_owned(),
        clone_urls: source_paths,
    };
    let mut invalid = create.clone();
    invalid.clone_urls[2] = fixture
        ._temp
        .path()
        .join("missing")
        .to_string_lossy()
        .into_owned();
    assert!(service.create_workspace(invalid).await.is_err());
    assert!(
        service
            .list_workspaces(ListWorkspacesRequest {})
            .await
            .unwrap()
            .into_inner()
            .workspaces
            .is_empty()
    );
    assert_eq!(
        fs::read_dir(fixture.root.join("workspaces"))
            .unwrap()
            .count(),
        0
    );

    let workspace = service
        .create_workspace(create.clone())
        .await
        .unwrap()
        .into_inner();
    let workspace_id = workspace.summary.unwrap().workspace_id;
    let duplicate = service.create_workspace(create).await.unwrap().into_inner();
    assert_eq!(duplicate.summary.unwrap().workspace_id, workspace_id);
    assert_eq!(
        fs::read_dir(fixture.root.join("workspaces"))
            .unwrap()
            .count(),
        1
    );

    let workspace_path = fixture.root.join("workspaces").join(&workspace_id);
    let discovery_root = workspace_path.join("repos");
    for (index, name) in ["api", "client", "shared"].into_iter().enumerate() {
        assert_eq!(
            git(&discovery_root.join(name), &["rev-parse", "HEAD"]),
            bases[index]
        );
    }
    let original_client = discovery_root.join("client");
    let moved_client = discovery_root.join("client-unavailable");
    fs::rename(&original_client, &moved_client).unwrap();
    let create_task = CreateTaskRequest {
        command_id: "create-product-task".to_owned(),
        workspace_id: workspace_id.clone(),
        title: "Update API and client".to_owned(),
        description: "Track selected repositories".to_owned(),
        repository_ids: workspace.repositories[..2]
            .iter()
            .map(|repo| repo.repository_id.clone())
            .collect(),
    };
    let failed = service
        .create_task(create_task.clone())
        .await
        .unwrap()
        .into_inner();
    let summary = failed.summary.unwrap();
    let task_id = summary.task_id;
    assert_eq!(summary.preparation_phase, "failed");
    assert_eq!(failed.checkouts[0].phase, "ready");
    assert_eq!(failed.checkouts[0].base_commit, bases[0]);
    assert_eq!(failed.checkouts[1].phase, "failed");
    assert!(!failed.checkouts[1].error.is_empty());
    let task_repos = workspace_path.join("tasks").join(&task_id).join("repos");
    assert_eq!(
        git(&task_repos.join("api"), &["rev-parse", "HEAD"]),
        bases[0]
    );
    fs::write(task_repos.join("api").join("local-work.txt"), "keep").unwrap();
    assert!(!task_repos.join("shared").exists());

    fs::rename(&moved_client, &original_client).unwrap();
    stop_async(&fixture.paths()).await.unwrap();
    // Simulate interruption after publishing api's checkout and before recording Ready.
    let db = rusqlite::Connection::open(fixture.root.join("state.db")).unwrap();
    db.execute(
        "UPDATE task_checkouts SET phase = 'pending' WHERE task_id = ?1 AND workspace_repo_id = ?2",
        rusqlite::params![task_id, workspace.repositories[0].repository_id],
    )
    .unwrap();
    drop(db);
    let client_repository_id = &workspace.repositories[1].repository_id;
    let interrupted_checkout =
        task_repos.join(format!(".checkout-{client_repository_id}-interrupted"));
    fs::create_dir_all(interrupted_checkout.join("repo")).unwrap();
    fs::write(
        interrupted_checkout.join(".devcroft-checkout-creation"),
        client_repository_id,
    )
    .unwrap();
    let interrupted = fixture.root.join("workspaces/ws-interrupted");
    fs::create_dir_all(interrupted.join("repos/api")).unwrap();
    fs::write(
        interrupted.join(".devcroft-workspace-creation"),
        "ws-interrupted",
    )
    .unwrap();
    fs::write(
        workspace_path.join(".devcroft-workspace-creation"),
        &workspace_id,
    )
    .unwrap();
    let unmanaged = fixture.root.join("workspaces/ws-unmanaged");
    fs::create_dir(&unmanaged).unwrap();
    let (child, client) = fixture.start_and_connect().await;
    let _restarted = ChildGuard(Some(child));
    assert!(!interrupted.exists());
    assert!(unmanaged.is_dir());
    assert!(workspace_path.is_dir());
    let mut service = client.workspace_service();
    let get_task = GetTaskRequest {
        workspace_id: workspace_id.clone(),
        task_id: task_id.clone(),
    };
    let reopened = service
        .get_task(get_task.clone())
        .await
        .unwrap()
        .into_inner();
    assert_eq!(reopened.summary.unwrap().preparation_phase, "failed");
    assert_eq!(reopened.checkouts[0].phase, "pending");
    let ready = service
        .retry_task_checkouts(get_task)
        .await
        .unwrap()
        .into_inner();
    assert_eq!(ready.summary.unwrap().preparation_phase, "ready");
    assert!(!interrupted_checkout.exists());
    assert_eq!(ready.checkouts[1].base_commit, bases[1]);
    assert_eq!(
        git(&task_repos.join("client"), &["rev-parse", "HEAD"]),
        bases[1]
    );
    assert_eq!(
        fs::read_to_string(task_repos.join("api").join("local-work.txt")).unwrap(),
        "keep"
    );
    assert!(!discovery_root.join("api").join("local-work.txt").exists());
    assert!(!task_repos.join("shared").exists());

    let replay = service
        .create_task(create_task.clone())
        .await
        .unwrap()
        .into_inner();
    assert_eq!(replay.summary.unwrap().task_id, task_id);
    let mut different = create_task;
    different.title = "Different task".to_owned();
    assert!(service.create_task(different).await.is_err());
    let reopened_workspace = service
        .get_workspace(GetWorkspaceRequest { workspace_id })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(reopened_workspace.tasks.len(), 1);
}

#[tokio::test]
async fn grpc_unary_streams_idempotency_single_writer_and_version_mismatch() {
    let fixture = GrpcFixture::new(Some(12));
    let (child, client) = fixture.start_and_connect().await;
    let mut _guard = ChildGuard(Some(child));

    // 1. Hello & Version mismatch
    let info = client.hello().await.unwrap();
    assert!(!info.host_id.is_empty());
    let bad_major = client
        .host_service()
        .hello(ProtocolVersion {
            protocol_major: PROTOCOL_MAJOR + 1,
            channel: CHANNEL.to_owned(),
        })
        .await
        .unwrap_err();
    assert_eq!(bad_major.code(), tonic::Code::FailedPrecondition);

    let bad_channel = client
        .host_service()
        .hello(ProtocolVersion {
            protocol_major: PROTOCOL_MAJOR,
            channel: "other".to_owned(),
        })
        .await
        .unwrap_err();
    assert_eq!(bad_channel.code(), tonic::Code::FailedPrecondition);

    let mut thread_client = client.thread_service();
    let thread_id = "thread-integration";
    let task_id = "task-integration";

    let snap0 = thread_client
        .get_thread(GetThreadRequest {
            thread_id: thread_id.to_owned(),
            limit: 50,
            before_item_seq: 0,
        })
        .await
        .unwrap()
        .into_inner();
    let start_seq = snap0.high_water_seq;

    let mut event_stream = thread_client
        .subscribe_events(SubscribeEventsRequest {
            scope: format!("thread:{thread_id}"),
            after_seq: start_seq,
        })
        .await
        .unwrap()
        .into_inner();

    // 2. Command-ID idempotency (same payload -> deduplicated; different payload -> InvalidArgument)
    let cmd_a = format!("cmd-{}", Uuid::new_v4());
    let spec_a = json!({
        "ack_delay_ms": 10,
        "chunks": [{ "text": "step 1 ", "delay_ms": 10 }],
        "requests": [{
            "native_request_id": "nat-perm-1",
            "kind": "permission",
            "title": "Allow write?",
            "detail": "Needs confirmation",
            "options": ["approve", "deny"],
            "duplicate_once": true
        }],
        "post_request_chunks": [{ "text": "done A", "delay_ms": 10 }]
    })
    .to_string();

    let start_req_a = StartRunRequest {
        command_id: cmd_a.clone(),
        thread_id: thread_id.to_owned(),
        task_id: task_id.to_owned(),
        provider_instance_id: "scripted-1".to_owned(),
        model: "scripted".to_owned(),
        write_mode: WriteMode::Write as i32,
        prompt: "Write feature A".to_owned(),
        expected_revision: 0,
        script_spec_json: spec_a.clone(),
    };
    let resp_a1 = thread_client
        .start_run(start_req_a.clone())
        .await
        .unwrap()
        .into_inner();
    assert!(!resp_a1.deduplicated);
    let run_a_id = resp_a1.run.as_ref().unwrap().run_id.clone();

    let resp_a2 = thread_client
        .start_run(start_req_a)
        .await
        .unwrap()
        .into_inner();
    assert!(resp_a2.deduplicated);
    assert_eq!(resp_a2.run.as_ref().unwrap().run_id, run_a_id);

    let conflict_err = thread_client
        .start_run(StartRunRequest {
            command_id: cmd_a,
            thread_id: thread_id.to_owned(),
            task_id: task_id.to_owned(),
            provider_instance_id: "scripted-1".to_owned(),
            model: "scripted".to_owned(),
            write_mode: WriteMode::Write as i32,
            prompt: "Different prompt same command_id".to_owned(),
            expected_revision: 0,
            script_spec_json: spec_a,
        })
        .await
        .unwrap_err();
    assert_eq!(conflict_err.code(), tonic::Code::InvalidArgument);

    // Wait until run A pauses for approval (`nat-perm-1`), verifying duplicate native request IDs deduplicate!
    let request_a_id = loop {
        let snap = thread_client
            .get_thread(GetThreadRequest {
                thread_id: thread_id.to_owned(),
                limit: 50,
                before_item_seq: 0,
            })
            .await
            .unwrap()
            .into_inner();
        if snap.pending_requests.len() == 1
            && snap
                .runs
                .iter()
                .any(|r| r.run_id == run_a_id && r.status == RunStatus::WaitingForInput as i32)
        {
            break snap.pending_requests[0].request_id.clone();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };

    // 3. Single-writer queueing + concurrent read-only run
    let spec_fast = json!({
        "ack_delay_ms": 5,
        "chunks": [{ "text": "fast result", "delay_ms": 5 }]
    })
    .to_string();

    let resp_b = thread_client
        .start_run(StartRunRequest {
            command_id: format!("cmd-{}", Uuid::new_v4()),
            thread_id: thread_id.to_owned(),
            task_id: task_id.to_owned(),
            provider_instance_id: "scripted-1".to_owned(),
            model: "scripted".to_owned(),
            write_mode: WriteMode::Write as i32,
            prompt: "Queued write B".to_owned(),
            expected_revision: 0,
            script_spec_json: spec_fast.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    let run_b_id = resp_b.run.as_ref().unwrap().run_id.clone();
    assert_eq!(
        resp_b.run.as_ref().unwrap().status,
        RunStatus::Queued as i32
    );

    let resp_ro = thread_client
        .start_run(StartRunRequest {
            command_id: format!("cmd-{}", Uuid::new_v4()),
            thread_id: thread_id.to_owned(),
            task_id: task_id.to_owned(),
            provider_instance_id: "scripted-1".to_owned(),
            model: "scripted".to_owned(),
            write_mode: WriteMode::ReadOnly as i32,
            prompt: "Concurrent read-only".to_owned(),
            expected_revision: 0,
            script_spec_json: spec_fast,
        })
        .await
        .unwrap()
        .into_inner();
    let run_ro_id = resp_ro.run.as_ref().unwrap().run_id.clone();

    // Read-only run must complete WHILE write run A is waiting and write run B stays queued!
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let snap = thread_client
            .get_thread(GetThreadRequest {
                thread_id: thread_id.to_owned(),
                limit: 50,
                before_item_seq: 0,
            })
            .await
            .unwrap()
            .into_inner();
        let ro_done = snap
            .runs
            .iter()
            .any(|r| r.run_id == run_ro_id && r.status == RunStatus::Completed as i32);
        let b_still_queued = snap
            .runs
            .iter()
            .any(|r| r.run_id == run_b_id && r.status == RunStatus::Queued as i32);
        if ro_done {
            assert!(b_still_queued);
            break;
        }
        assert!(
            Instant::now() < deadline,
            "read-only run did not finish concurrently"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Answer run A request; duplicate answer with new command_id fails out-of-order!
    let ans_resp = thread_client
        .answer_request(AnswerRequestRequest {
            command_id: format!("cmd-{}", Uuid::new_v4()),
            request_id: request_a_id.clone(),
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(
        ans_resp.request.as_ref().unwrap().status,
        RuntimeRequestStatus::Answered as i32
    );

    let stale_ans_err = thread_client
        .answer_request(AnswerRequestRequest {
            command_id: format!("cmd-{}", Uuid::new_v4()),
            request_id: request_a_id,
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap_err();
    assert_eq!(stale_ans_err.code(), tonic::Code::FailedPrecondition);

    // Wait for both A and promoted B to complete.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let snap = thread_client
            .get_thread(GetThreadRequest {
                thread_id: thread_id.to_owned(),
                limit: 50,
                before_item_seq: 0,
            })
            .await
            .unwrap()
            .into_inner();
        let a_done = snap
            .runs
            .iter()
            .any(|r| r.run_id == run_a_id && r.status == RunStatus::Completed as i32);
        let b_done = snap
            .runs
            .iter()
            .any(|r| r.run_id == run_b_id && r.status == RunStatus::Completed as i32);
        if a_done && b_done {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "queued write run B did not complete"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Verify live event stream saw deltas and persisted events.
    let mut saw_delta = false;
    let mut max_seq = start_seq;
    while let Ok(Some(Ok(evt))) =
        tokio::time::timeout(Duration::from_millis(100), event_stream.next()).await
    {
        if evt.kind == "stream_delta" {
            saw_delta = true;
        }
        if evt.seq > max_seq {
            max_seq = evt.seq;
        }
    }
    assert!(saw_delta);
    assert!(max_seq > start_seq);

    // 4. Cancel run + late completion ignored
    let spec_cancel = json!({
        "ack_delay_ms": 5,
        "chunks": [{ "text": "partial", "delay_ms": 5 }],
        "requests": [{
            "native_request_id": "nat-cancel-1",
            "kind": "question",
            "title": "Waiting",
            "detail": "",
            "options": []
        }],
        "late_complete_after_cancel_ms": 60
    })
    .to_string();
    let cancel_start = thread_client
        .start_run(StartRunRequest {
            command_id: format!("cmd-{}", Uuid::new_v4()),
            thread_id: thread_id.to_owned(),
            task_id: task_id.to_owned(),
            provider_instance_id: "scripted-1".to_owned(),
            model: "scripted".to_owned(),
            write_mode: WriteMode::Write as i32,
            prompt: "Cancel me".to_owned(),
            expected_revision: 0,
            script_spec_json: spec_cancel,
        })
        .await
        .unwrap()
        .into_inner();
    let cancel_run_id = cancel_start.run.as_ref().unwrap().run_id.clone();

    let cancel_req_id = loop {
        let snap = thread_client
            .get_thread(GetThreadRequest {
                thread_id: thread_id.to_owned(),
                limit: 50,
                before_item_seq: 0,
            })
            .await
            .unwrap()
            .into_inner();
        if let Some(req) = snap
            .pending_requests
            .iter()
            .find(|r| r.run_id == cancel_run_id)
        {
            break req.request_id.clone();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };

    let cancel_resp = thread_client
        .cancel_run(CancelRunRequest {
            command_id: format!("cmd-{}", Uuid::new_v4()),
            run_id: cancel_run_id.clone(),
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(
        cancel_resp.run.as_ref().unwrap().status,
        RunStatus::Cancelled as i32
    );

    // Wait past late_complete_after_cancel_ms and confirm status stayed Cancelled and request is gone.
    tokio::time::sleep(Duration::from_millis(120)).await;
    let snap_after_cancel = thread_client
        .get_thread(GetThreadRequest {
            thread_id: thread_id.to_owned(),
            limit: 100,
            before_item_seq: 0,
        })
        .await
        .unwrap()
        .into_inner();
    let cancelled_run = snap_after_cancel
        .runs
        .iter()
        .find(|r| r.run_id == cancel_run_id)
        .unwrap();
    assert_eq!(cancelled_run.status, RunStatus::Cancelled as i32);
    assert!(
        snap_after_cancel
            .pending_requests
            .iter()
            .all(|r| r.run_id != cancel_run_id)
    );
    let expired_answer_err = thread_client
        .answer_request(AnswerRequestRequest {
            command_id: format!("cmd-{}", Uuid::new_v4()),
            request_id: cancel_req_id,
            decision: "approve".to_owned(),
            answer_json: "{}".to_owned(),
        })
        .await
        .unwrap_err();
    assert_eq!(expired_answer_err.code(), tonic::Code::FailedPrecondition);

    // 5. SubscribeEvents cursor replay vs ring-buffer overflow resnapshot
    let mut replay_stream = thread_client
        .subscribe_events(SubscribeEventsRequest {
            scope: format!("thread:{thread_id}"),
            after_seq: snap_after_cancel.high_water_seq.saturating_sub(2),
        })
        .await
        .unwrap()
        .into_inner();
    let first_replayed = tokio::time::timeout(Duration::from_secs(2), replay_stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(!first_replayed.resnapshot_required);
    assert!(first_replayed.seq > snap_after_cancel.high_water_seq.saturating_sub(2));

    let mut overflow_stream = thread_client
        .subscribe_events(SubscribeEventsRequest {
            scope: format!("thread:{thread_id}"),
            after_seq: 1,
        })
        .await
        .unwrap()
        .into_inner();
    let overflow_msg = tokio::time::timeout(Duration::from_secs(2), overflow_stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(overflow_msg.resnapshot_required);

    // 6. Bidirectional AttachTerminal + Snapshot recovery + non-blocking unary RPCs under PTY flood
    let mut term_client = client.terminal_service();
    let term_info = term_client
        .open_terminal(OpenTerminalRequest {
            cwd: std::env::temp_dir().to_string_lossy().into_owned(),
            cols: 80,
            rows: 24,
            command: vec!["/bin/sh".to_owned()],
            label: "integration-pty".to_owned(),
        })
        .await
        .unwrap()
        .into_inner();

    let (in_tx, in_rx) = tokio::sync::mpsc::channel::<TerminalInput>(64);
    in_tx
        .send(TerminalInput {
            payload: Some(InputPayload::Attach(TerminalAttachInit {
                terminal_id: term_info.terminal_id.clone(),
                cols: 80,
                rows: 24,
            })),
        })
        .await
        .unwrap();
    let mut out_stream = term_client
        .attach_terminal(tokio_stream::wrappers::ReceiverStream::new(in_rx))
        .await
        .unwrap()
        .into_inner();

    let first_out = out_stream.next().await.unwrap().unwrap();
    assert!(matches!(
        first_out.payload,
        Some(OutputPayload::Snapshot(_))
    ));

    // Echo marker and read it back.
    in_tx
        .send(TerminalInput {
            payload: Some(InputPayload::Data(b"echo DEVCROFT_PTY_OK\n".to_vec())),
        })
        .await
        .unwrap();

    let mut collected = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if let Ok(Some(Ok(msg))) =
            tokio::time::timeout(Duration::from_millis(100), out_stream.next()).await
        {
            if let Some(OutputPayload::Data(bytes)) = msg.payload {
                collected.extend_from_slice(&bytes);
                if String::from_utf8_lossy(&collected).contains("DEVCROFT_PTY_OK") {
                    break;
                }
            }
        }
    }
    assert!(String::from_utf8_lossy(&collected).contains("DEVCROFT_PTY_OK"));

    // Flood PTY output while calling Hello concurrently to verify HTTP/2 multiplexing prevents HoL blocking.
    in_tx
        .send(TerminalInput {
            payload: Some(InputPayload::Data(
                b"i=0; while [ $i -lt 500 ]; do echo \"flood_line_$i\"; i=$((i+1)); done\n"
                    .to_vec(),
            )),
        })
        .await
        .unwrap();
    let t0 = Instant::now();
    let hello_under_load = client.hello().await.unwrap();
    assert_eq!(hello_under_load.host_id, info.host_id);
    assert!(
        t0.elapsed() < Duration::from_millis(500),
        "unary RPC blocked behind PTY stream"
    );

    // Reattach a second client and verify initial snapshot preserves previous output.
    drop(in_tx);
    drop(out_stream);
    tokio::time::sleep(Duration::from_millis(80)).await;
    let (in_tx2, in_rx2) = tokio::sync::mpsc::channel::<TerminalInput>(8);
    in_tx2
        .send(TerminalInput {
            payload: Some(InputPayload::Attach(TerminalAttachInit {
                terminal_id: term_info.terminal_id.clone(),
                cols: 80,
                rows: 24,
            })),
        })
        .await
        .unwrap();
    let mut out_stream2 = term_client
        .attach_terminal(tokio_stream::wrappers::ReceiverStream::new(in_rx2))
        .await
        .unwrap()
        .into_inner();
    let reattach_snap = out_stream2.next().await.unwrap().unwrap();
    match reattach_snap.payload {
        Some(OutputPayload::Snapshot(snap)) => {
            let text = String::from_utf8_lossy(&snap.vt_bytes);
            assert!(
                text.contains("DEVCROFT_PTY_OK") || text.contains("flood_line_"),
                "reattach snapshot missing terminal history: {text:?}"
            );
        }
        other => panic!("expected Snapshot on reattach, got {other:?}"),
    }
    drop(in_tx2);

    stop_async(&fixture.paths()).await.unwrap();
    let status = _guard.0.take().unwrap().wait().unwrap();
    assert!(status.success());
}

#[tokio::test]
async fn killing_host_between_dispatch_and_ack_reconciles_to_uncertain_without_replay() {
    let fixture = GrpcFixture::new(None);
    let (mut child, client) = fixture.start_and_connect().await;
    let mut thread_client = client.thread_service();
    let thread_id = "thread-crash-recovery";
    let task_id = "task-crash-recovery";

    let spec_slow_ack = json!({
        "ack_delay_ms": 5000,
        "chunks": [{ "text": "should never replay", "delay_ms": 10 }]
    })
    .to_string();

    let start_resp = thread_client
        .start_run(StartRunRequest {
            command_id: format!("cmd-{}", Uuid::new_v4()),
            thread_id: thread_id.to_owned(),
            task_id: task_id.to_owned(),
            provider_instance_id: "scripted-1".to_owned(),
            model: "scripted".to_owned(),
            write_mode: WriteMode::Write as i32,
            prompt: "Uncertain prompt".to_owned(),
            expected_revision: 0,
            script_spec_json: spec_slow_ack,
        })
        .await
        .unwrap()
        .into_inner();
    let run_id = start_resp.run.as_ref().unwrap().run_id.clone();
    assert_eq!(
        start_resp.run.as_ref().unwrap().status,
        RunStatus::Dispatching as i32
    );

    // Kill host process BEFORE provider acknowledges.
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(probe_async(&fixture.paths()).await.unwrap().is_none());

    // Restart host; reconciliation must mark the unacked run UNCERTAIN, keep 1 user item, and free the writer slot.
    let (child2, client2) = fixture.start_and_connect().await;
    let mut _guard2 = ChildGuard(Some(child2));
    let mut thread_client2 = client2.thread_service();

    let snap = thread_client2
        .get_thread(GetThreadRequest {
            thread_id: thread_id.to_owned(),
            limit: 50,
            before_item_seq: 0,
        })
        .await
        .unwrap()
        .into_inner();

    assert_eq!(snap.items.len(), 1, "must contain exactly one user message");
    assert_eq!(snap.items[0].content, "Uncertain prompt");
    assert_eq!(snap.runs.len(), 1);
    assert_eq!(snap.runs[0].run_id, run_id);
    assert_eq!(snap.runs[0].status, RunStatus::Uncertain as i32);

    // A fresh write run on the same task can proceed because UNCERTAIN released the writer slot.
    let spec_fast = json!({
        "ack_delay_ms": 5,
        "chunks": [{ "text": "recovered", "delay_ms": 5 }]
    })
    .to_string();
    let follow_up = thread_client2
        .start_run(StartRunRequest {
            command_id: format!("cmd-{}", Uuid::new_v4()),
            thread_id: thread_id.to_owned(),
            task_id: task_id.to_owned(),
            provider_instance_id: "scripted-1".to_owned(),
            model: "scripted".to_owned(),
            write_mode: WriteMode::Write as i32,
            prompt: "Follow-up after uncertain".to_owned(),
            expected_revision: 0,
            script_spec_json: spec_fast,
        })
        .await
        .unwrap()
        .into_inner();
    assert_eq!(
        follow_up.run.as_ref().unwrap().status,
        RunStatus::Dispatching as i32
    );

    stop_async(&fixture.paths()).await.unwrap();
    assert!(_guard2.0.take().unwrap().wait().unwrap().success());
}
