use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::Duration,
};

use devcroft_host::{
    checkouts::CheckoutIoLocks,
    content::ContentManager,
    db::{EventBus, HostDb, WorkspaceRegistry},
    error::HostError,
    inbox::InboxManager,
    mcp::{McpAttemptContext, McpServer},
    orchestrator::Orchestrator,
    profiles::ProfileManager,
    pull_requests::{PullRequestManager, PullRequestTestHooks},
    terminal::TerminalManager,
    threads::ThreadManager,
    wiki::WikiManager,
    workspaces::WorkspaceManager,
};
use devcroft_protocol::v1::{
    AttemptStatus, ConversationKind, CreateConversationRequest, CreateWorkspaceRequest,
    DeleteWorkspaceRequest, DiscardPrDraftCommentRequest, EnqueueWorkRequest,
    GetConversationRequest, GetPullRequestDiffRequest, ListInboxRequest,
    ListPrDraftCommentsRequest, ListPullRequestsRequest, MaterializePrCheckoutRequest,
    ProviderInstanceInput, ProviderKind, SetPullRequestWatchedRequest, SubmitPrReviewRequest,
    SyncPullRequestsRequest, UpsertPrDraftCommentRequest, UpsertProfileRequest,
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

fn init_git_repo(dir: &Path) -> String {
    fs::create_dir_all(dir).unwrap();
    let run = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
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
    run(&["init", "-b", "main"]);
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("src/lib.rs"), "pub fn answer() -> i32 { 41 }\n").unwrap();
    run(&["add", "."]);
    run(&["commit", "-m", "initial"]);
    run(&["rev-parse", "HEAD"])
}

fn commit_change(dir: &Path, content: &str, msg: &str) -> String {
    let run = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .output()
            .unwrap();
        assert!(out.status.success());
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    fs::write(dir.join("src/lib.rs"), content).unwrap();
    run(&["add", "."]);
    run(&["commit", "-m", msg]);
    run(&["rev-parse", "HEAD"])
}

fn install_fake_gh(bin_dir: &Path, state_dir: &Path) {
    fs::create_dir_all(bin_dir).unwrap();
    fs::create_dir_all(state_dir).unwrap();
    let script = format!(
        r#"#!/usr/bin/env python3
import json, os, sys
state_dir = {state_dir:?}
args = sys.argv[1:]

def read_json(name, default):
    p = os.path.join(state_dir, name)
    if not os.path.exists(p):
        return default
    with open(p) as f:
        return json.load(f)

def write_json(name, data):
    with open(os.path.join(state_dir, name), "w") as f:
        json.dump(data, f)

if args[:2] == ["config", "get"]:
    print("reviewer")
    sys.exit(0)
if args[:2] == ["auth", "token"]:
    print("fake-gh-token-123")
    sys.exit(0)
if args[:2] == ["api", "user"]:
    print("reviewer")
    sys.exit(0)
if args[:2] == ["pr", "list"]:
    print(json.dumps(read_json("pr_list.json", [])))
    sys.exit(0)
if args[:2] == ["pr", "view"]:
    num = int(args[2])
    for pr in read_json("pr_view.json", []):
        if pr["number"] == num:
            print(json.dumps(pr))
            sys.exit(0)
    sys.stderr.write("not found\n")
    sys.exit(1)
if args[:2] == ["pr", "diff"]:
    print("diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1 +1 @@\n-pub fn answer() -> i32 {{ 41 }}\n+pub fn answer() -> i32 {{ 42 }}\n")
    sys.exit(0)
if args[:1] == ["api"]:
    if "--method" in args and "POST" in args:
        endpoint = args[args.index("POST") + 1]
        payload = json.loads(sys.stdin.read() or "{{}}")
        if endpoint.endswith("/comments"):
            comments = read_json("review_comments.json", [])
            cid = 9001 + len(comments)
            comments.append({{
                "id": cid,
                "pull_request_review_id": "",
                "user": {{"login": "reviewer"}},
                "commit_id": payload.get("commit_id", ""),
                "path": payload.get("path", ""),
                "line": payload.get("line", 0),
                "side": payload.get("side", "RIGHT"),
                "body": payload.get("body", ""),
                "created_at": "2099-01-01T00:00:00Z",
                "html_url": f"https://github.com/example/api/pull/10#discussion_r{{cid}}",
            }})
            write_json("review_comments.json", comments)
            print(json.dumps({{"id": cid}}))
            sys.exit(0)
        if endpoint.endswith("/reviews"):
            reviews = read_json("reviews.json", [])
            rid = 8001 + len(reviews)
            reviews.append({{
                "id": rid,
                "user": {{"login": "reviewer"}},
                "state": payload.get("event", "COMMENT"),
                "body": payload.get("body", ""),
                "submitted_at": "2099-01-01T00:00:00Z",
            }})
            write_json("reviews.json", reviews)
            print(json.dumps({{"id": rid}}))
            sys.exit(0)
    endpoint = args[1]
    if endpoint.endswith("/issues/10/comments"):
        print(json.dumps(read_json("issue_comments.json", [])))
        sys.exit(0)
    if endpoint.endswith("/pulls/10/reviews"):
        print(json.dumps(read_json("reviews.json", [])))
        sys.exit(0)
    if endpoint.endswith("/pulls/10/comments"):
        print(json.dumps(read_json("review_comments.json", [])))
        sys.exit(0)

sys.stderr.write(f"unexpected gh args: {{args}}\n")
sys.exit(1)
"#
    );
    let gh_path = bin_dir.join("gh");
    fs::write(&gh_path, script).unwrap();
    fs::set_permissions(&gh_path, fs::Permissions::from_mode(0o755)).unwrap();
}

async fn mcp_post_json(addr: std::net::SocketAddr, token: &str, body: Value) -> (u16, Value) {
    let payload = serde_json::to_vec(&body).unwrap();
    let req = format!(
        "POST /mcp/{token} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream.write_all(req.as_bytes()).await.unwrap();
    stream.write_all(&payload).await.unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).await.unwrap();
    let text = String::from_utf8_lossy(&buf);
    let (head, body_str) = text.split_once("\r\n\r\n").unwrap();
    let status: u16 = head
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    (status, serde_json::from_str(body_str).unwrap())
}

#[tokio::test]
async fn pr_review_discovery_polling_checkout_mcp_drafting_and_submitting_reconciliation() {
    let temp = tempfile::tempdir().unwrap();
    let data_root = temp.path().join("data");
    let bin_dir = temp.path().join("bin");
    let state_dir = temp.path().join("gh-state");
    let gh_cfg_dir = temp.path().join("gh-cfg");
    fs::create_dir_all(&data_root).unwrap();
    fs::create_dir_all(&gh_cfg_dir).unwrap();
    install_fake_gh(&bin_dir, &state_dir);
    let gh_bin = bin_dir.join("gh");

    // Seed a local Git repo and create two commits (base + head1 + head2).
    let origin_repo = temp.path().join("origin-api");
    let base_oid = init_git_repo(&origin_repo);
    let head_oid_1 = commit_change(
        &origin_repo,
        "pub fn answer() -> i32 { 42 }\n",
        "pr commit 1",
    );
    let head_oid_2 = commit_change(
        &origin_repo,
        "pub fn answer() -> i32 { 43 }\n",
        "pr commit 2",
    );

    // Set up host managers.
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
    let pull_requests = Arc::new(PullRequestManager::new(
        Arc::clone(&registry),
        Arc::clone(&profiles),
        Arc::clone(&inbox),
        Arc::clone(&events),
    ));
    pull_requests.set_test_hooks(Some(Arc::new(PullRequestTestHooks {
        gh_binary: Some(gh_bin.clone()),
        ..Default::default()
    })));
    let mcp = McpServer::new(
        Arc::clone(&workspaces),
        Arc::clone(&content),
        WikiManager::new(data_root.join("wiki"), Arc::clone(&events)),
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

    let profile = profiles
        .upsert(UpsertProfileRequest {
            name: "Reviewer".to_owned(),
            gh_config_dir: gh_cfg_dir.to_string_lossy().into_owned(),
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
        .unwrap();
    let pi_id = profile.provider_instances[0].provider_instance_id.clone();

    let ws = workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-pr-ws".to_owned(),
            profile_id: profile.profile_id.clone(),
            name: "ReviewWS".to_owned(),
            clone_urls: vec![origin_repo.to_string_lossy().into_owned()],
            accent_color: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let repo_id = ws.repos[0].workspace_repo_id.clone();
    let repo_name = ws.repos[0].repo_name.clone();

    // Update the workspace_repos clone_url to a github.com URL so GitHubRepo::from_origin accepts it,
    // while keeping the local discovery clone intact with all commit objects.
    let ws_db = registry.open(&ws_id).unwrap();
    ws_db
        .with_tx(|tx| {
            tx.execute(
                "UPDATE main.workspace_repos SET clone_url = 'https://github.com/example/api.git' WHERE workspace_repo_id = ?1",
                [&repo_id],
            )?;
            Ok(())
        })
        .unwrap();

    // Seed fake GitHub PR list: #10 (participating via reviewRequests) & #11 (not participating).
    let make_pr = |num: i64, author: &str, head: &str, state: &str, participating: bool| {
        json!({
            "number": num,
            "url": format!("https://github.com/example/api/pull/{num}"),
            "title": format!("PR #{num} title"),
            "body": "PR description",
            "author": { "login": author },
            "state": state,
            "isDraft": false,
            "reviewDecision": "",
            "baseRefName": "main",
            "headRefName": format!("feat-{num}"),
            "baseRefOid": base_oid,
            "headRefOid": head,
            "statusCheckRollup": [],
            "assignees": [],
            "reviewRequests": if participating { json!([{ "login": "reviewer" }]) } else { json!([]) },
            "reviews": [],
            "comments": []
        })
    };
    let initial_prs = vec![
        make_pr(10, "alice", &head_oid_1, "OPEN", true),
        make_pr(11, "bob", &head_oid_1, "OPEN", false),
    ];
    fs::write(
        state_dir.join("pr_list.json"),
        serde_json::to_vec(&initial_prs).unwrap(),
    )
    .unwrap();
    fs::write(
        state_dir.join("pr_view.json"),
        serde_json::to_vec(&initial_prs).unwrap(),
    )
    .unwrap();

    // 1. Workspace-wide discovery & filters.
    let synced = pull_requests
        .sync(SyncPullRequestsRequest {
            workspace_id: ws_id.clone(),
            session_id: String::new(),
        })
        .await
        .unwrap();
    assert_eq!(synced.pull_requests.len(), 2);

    let by_author = pull_requests
        .list(ListPullRequestsRequest {
            workspace_id: ws_id.clone(),
            author: "alice".to_owned(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(by_author.pull_requests.len(), 1);
    let pr10 = by_author.pull_requests[0].clone();
    assert_eq!(pr10.pr_number, 10);
    assert!(pr10.participating);

    let participating = pull_requests
        .list(ListPullRequestsRequest {
            workspace_id: ws_id.clone(),
            participating_only: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(participating.pull_requests.len(), 1);
    assert_eq!(participating.pull_requests[0].pr_number, 10);

    // 2. Watch PR #10 -> routine head push should NOT spam Global Inbox;
    //    important events (approved, merged) DO emit Global Inbox notifications.
    let watched = pull_requests
        .set_watched(SetPullRequestWatchedRequest {
            workspace_id: ws_id.clone(),
            pull_request_id: pr10.pull_request_id.clone(),
            watched: true,
        })
        .unwrap();
    assert!(watched.watched);

    // Advance head_oid on PR #10 and poll watched PRs -> no notification.
    let updated_prs = vec![
        make_pr(10, "alice", &head_oid_2, "OPEN", true),
        make_pr(11, "bob", &head_oid_1, "OPEN", false),
    ];
    fs::write(
        state_dir.join("pr_view.json"),
        serde_json::to_vec(&updated_prs).unwrap(),
    )
    .unwrap();
    let polled = pull_requests.poll_watched_prs_once().await.unwrap();
    assert_eq!(polled, 1);

    let inbox_after_push = inbox
        .list(&ListInboxRequest {
            global_notifications: true,
            ..Default::default()
        })
        .unwrap();
    assert!(
        !inbox_after_push
            .items
            .iter()
            .any(|i| i.source_kind == "pull_request_update" && i.workspace_id == ws_id),
        "routine PR commit push must not notify global inbox: {:?}",
        inbox_after_push.items
    );

    // Approve PR #10 and poll -> emits Global Inbox notification.
    let mut approved_pr10 = make_pr(10, "alice", &head_oid_2, "OPEN", true);
    approved_pr10["reviewDecision"] = json!("APPROVED");
    let approved_prs = vec![
        approved_pr10,
        make_pr(11, "bob", &head_oid_1, "OPEN", false),
    ];
    fs::write(
        state_dir.join("pr_view.json"),
        serde_json::to_vec(&approved_prs).unwrap(),
    )
    .unwrap();
    let polled = pull_requests.poll_watched_prs_once().await.unwrap();
    assert_eq!(polled, 1);

    let global_inbox = inbox
        .list(&ListInboxRequest {
            global_notifications: true,
            ..Default::default()
        })
        .unwrap();
    assert!(
        global_inbox.items.iter().any(|i| {
            i.source_kind == "pull_request_update"
                && i.workspace_id == ws_id
                && i.title == "PR #10 approved"
        }),
        "expected PR #10 approved in global inbox: {:?}",
        global_inbox.items
    );

    // 3. Create pr_review conversation, enqueue work with PrDiff anchor -> runs read-only.
    let pr_conv = threads
        .create_conversation(CreateConversationRequest {
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            session_id: String::new(),
            parent_conversation_id: String::new(),
            pull_request_id: pr10.pull_request_id.clone(),
            kind: ConversationKind::PrReview as i32,
            title: "Review PR #10".to_owned(),
            provider_instance_id: pi_id.clone(),
        })
        .unwrap();
    let pr_conv_id = pr_conv.summary.unwrap().conversation_id;

    let pr_anchor = json!([{
        "kind": "pr_diff",
        "pull_request_id": pr10.pull_request_id,
        "head_oid": head_oid_2,
        "file_path": "src/lib.rs",
        "side": "RIGHT",
        "line_start": 1,
        "line_end": 1,
        "quote": "pub fn answer() -> i32 { 43 }"
    }])
    .to_string();
    orchestrator
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-pr-enq".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: pr_conv_id.clone(),
            provider_instance_id: pi_id.clone(),
            model: "scripted-1".to_owned(),
            effort: String::new(),
            options_json: json!({
                "script_spec": { "chunks": [{ "text": "Reviewed line 1.", "delay_ms": 5 }] }
            })
            .to_string(),
            prompt: "Review this line".to_owned(),
            target_repos: Vec::new(),
            anchors_json: pr_anchor,
            expected_revision: 0,
        })
        .await
        .unwrap();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let snap = threads
            .get_conversation(&GetConversationRequest {
                workspace_id: ws_id.clone(),
                profile_id: String::new(),
                conversation_id: pr_conv_id.clone(),
                limit: 50,
                before_item_seq: 0,
            })
            .unwrap();
        if snap
            .attempts
            .last()
            .is_some_and(|a| a.status == AttemptStatus::Completed as i32)
        {
            assert!(snap.attempts[0].locked_repos.is_empty());
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "pr_review timed out"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    super::support::assert_screenshot_followup(
        &orchestrator,
        &threads,
        &ws_id,
        &pr_conv_id,
        &pi_id,
    )
    .await;

    // 4. MCP pr_review tools: read_pr_diff, draft_pr_comment (never auto-posts), materialize_pr_checkout.
    let addr = mcp.start().await.unwrap();
    let lease = mcp
        .register_attempt(McpAttemptContext {
            provider: "scripted".into(),
            workspace_id: ws_id.clone(),
            profile_id: None,
            pull_request_id: Some(pr10.pull_request_id.clone()),
            conversation_id: pr_conv_id.clone(),
            conversation_kind: "pr_review".into(),
            session_id: None,
            attempt_id: "att-pr-mcp".into(),
            ..Default::default()
        })
        .unwrap();

    let (_, diff_res) = mcp_post_json(
        addr,
        &lease.token,
        json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "read_pr_diff", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(diff_res["result"]["isError"], false, "{diff_res}");
    assert_eq!(
        diff_res["result"]["structuredContent"]["files"][0]["path"],
        "src/lib.rs"
    );

    let (_, draft_res) = mcp_post_json(
        addr,
        &lease.token,
        json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": {
                "name": "draft_pr_comment",
                "arguments": {
                    "file_path": "src/lib.rs",
                    "line_start": 1,
                    "body": "Consider documenting why 43 is returned."
                }
            }
        }),
    )
    .await;
    assert_eq!(draft_res["result"]["isError"], false, "{draft_res}");
    let agent_draft_id = draft_res["result"]["structuredContent"]["draft_id"]
        .as_str()
        .unwrap()
        .to_owned();
    // Agent drafting NEVER posts to GitHub.
    assert!(!state_dir.join("review_comments.json").exists());

    let (_, mat_res) = mcp_post_json(
        addr,
        &lease.token,
        json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": { "name": "materialize_pr_checkout", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(mat_res["result"]["isError"], false, "{mat_res}");
    let checkout_path = PathBuf::from(
        mat_res["result"]["structuredContent"]["checkout_path"]
            .as_str()
            .unwrap(),
    );
    assert!(checkout_path.join("src/lib.rs").is_file());
    assert_eq!(
        fs::read_to_string(checkout_path.join("src/lib.rs")).unwrap(),
        "pub fn answer() -> i32 { 43 }\n"
    );
    mcp.fence_attempt_immediate(&pr_conv_id, "att-pr-mcp", true);

    // Also test GetPullRequestDiff & MaterializePrCheckout idempotency.
    let diff = pull_requests
        .get_diff(GetPullRequestDiffRequest {
            workspace_id: ws_id.clone(),
            pull_request_id: pr10.pull_request_id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(diff.files.len(), 1);
    let mat2 = pull_requests
        .materialize_checkout(MaterializePrCheckoutRequest {
            workspace_id: ws_id.clone(),
            pull_request_id: pr10.pull_request_id.clone(),
        })
        .await
        .unwrap();
    assert!(mat2.already_materialized);

    // 5. Outdated head_oid rejection.
    let stale_draft = pull_requests
        .upsert_draft_comment(UpsertPrDraftCommentRequest {
            workspace_id: ws_id.clone(),
            pull_request_id: pr10.pull_request_id.clone(),
            draft_id: String::new(),
            author_kind: "user".to_owned(),
            head_oid: head_oid_1.clone(),
            file_path: "src/lib.rs".to_owned(),
            line_start: 1,
            line_end: 1,
            side: "RIGHT".to_owned(),
            body: "Stale comment".to_owned(),
        })
        .unwrap();
    let stale_err = pull_requests
        .submit_review(SubmitPrReviewRequest {
            command_id: "cmd-submit-stale".to_owned(),
            workspace_id: ws_id.clone(),
            pull_request_id: pr10.pull_request_id.clone(),
            draft_ids: vec![stale_draft.draft_id.clone()],
            event: String::new(),
            body: String::new(),
            mode: "single_comment".to_owned(),
        })
        .await
        .unwrap_err();
    assert!(
        stale_err.to_string().contains("outdated"),
        "expected outdated error, got: {stale_err}"
    );
    let discarded = pull_requests
        .discard_draft_comment(DiscardPrDraftCommentRequest {
            workspace_id: ws_id.clone(),
            pull_request_id: pr10.pull_request_id.clone(),
            draft_id: stale_draft.draft_id,
        })
        .unwrap();
    assert_eq!(discarded.status, "discarded");

    // 6. Durable `'submitting'` crash reconciliation (simulated crash after GitHub POST, before SQLite commit).
    pull_requests.set_test_hooks(Some(Arc::new(PullRequestTestHooks {
        after_github_submit_before_commit: Some(Arc::new(|_, _| {
            Err(HostError::FailedPrecondition("simulated host crash".into()))
        })),
        gh_binary: Some(gh_bin.clone()),
    })));
    let crash_res = pull_requests
        .submit_review(SubmitPrReviewRequest {
            command_id: "cmd-submit-crash".to_owned(),
            workspace_id: ws_id.clone(),
            pull_request_id: pr10.pull_request_id.clone(),
            draft_ids: vec![agent_draft_id.clone()],
            event: String::new(),
            body: String::new(),
            mode: "single_comment".to_owned(),
        })
        .await;
    assert!(crash_res.is_err());
    pull_requests.set_test_hooks(Some(Arc::new(PullRequestTestHooks {
        gh_binary: Some(gh_bin),
        ..Default::default()
    })));

    // Draft is still `'submitting'` in SQLite, while GitHub already recorded comment 9001.
    let mid_drafts = pull_requests
        .list_draft_comments(ListPrDraftCommentsRequest {
            workspace_id: ws_id.clone(),
            pull_request_id: pr10.pull_request_id.clone(),
        })
        .unwrap();
    let crashed_draft = mid_drafts
        .drafts
        .iter()
        .find(|d| d.draft_id == agent_draft_id)
        .unwrap();
    assert_eq!(crashed_draft.status, "submitting");

    // Interrupted submissions require manual verification, even if a matching comment exists.
    let reconciled = pull_requests.release_interrupted_drafts().unwrap();
    assert_eq!(reconciled, 1);

    let after_drafts = pull_requests
        .list_draft_comments(ListPrDraftCommentsRequest {
            workspace_id: ws_id.clone(),
            pull_request_id: pr10.pull_request_id.clone(),
        })
        .unwrap();
    let settled_draft = after_drafts
        .drafts
        .iter()
        .find(|d| d.draft_id == agent_draft_id)
        .unwrap();
    assert_eq!(settled_draft.status, "draft");
    assert!(settled_draft.github_comment_id.is_empty());
    assert!(settled_draft.submit_error.contains("Check GitHub"));

    // 7. Pruning on PR merge.
    let merged_prs = vec![
        make_pr(10, "alice", &head_oid_2, "MERGED", true),
        make_pr(11, "bob", &head_oid_1, "OPEN", false),
    ];
    fs::write(
        state_dir.join("pr_view.json"),
        serde_json::to_vec(&merged_prs).unwrap(),
    )
    .unwrap();
    pull_requests.poll_watched_prs_once().await.unwrap();
    let inbox_after_merge = inbox
        .list(&ListInboxRequest {
            global_notifications: true,
            ..Default::default()
        })
        .unwrap();
    assert!(
        inbox_after_merge.items.iter().any(|i| {
            i.source_kind == "pull_request_update"
                && i.workspace_id == ws_id
                && i.title == "PR #10 merged"
        }),
        "expected PR #10 merged in global inbox: {:?}",
        inbox_after_merge.items
    );
    assert!(
        !ws_db
            .workspace_dir()
            .join("pr-checkouts")
            .join(&repo_name)
            .join("10")
            .exists(),
        "PR checkout should be pruned once PR is merged"
    );

    // 8. DeleteWorkspace resolves workspace PR inbox items in Global Inbox.
    workspaces
        .delete(DeleteWorkspaceRequest {
            workspace_id: ws_id.clone(),
        })
        .unwrap();
    let inbox_after = inbox
        .list(&ListInboxRequest {
            global_notifications: true,
            ..Default::default()
        })
        .unwrap();
    assert!(
        inbox_after
            .items
            .iter()
            .all(|i| !(i.workspace_id == ws_id && i.resolved_at_ms == 0)),
        "DeleteWorkspace must resolve global PR inbox items: {:?}",
        inbox_after.items
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_discovers_linked_worktrees_and_syncs_stacked_pull_requests() {
    use devcroft_protocol::v1::{
        CheckoutRepoSpec, CheckoutSessionReposRequest, CreateSessionRequest, GetSessionRequest,
    };

    let tmp = tempfile::tempdir().unwrap();
    let data_root = tmp.path().join("data");
    let source_repo = tmp.path().join("ledgercroft");
    let base_oid = init_git_repo(&source_repo);

    let fake_bin = tmp.path().join("bin");
    let state_dir = tmp.path().join("gh-state");
    let gh_cfg_dir = tmp.path().join("gh-config");
    fs::create_dir_all(&gh_cfg_dir).unwrap();
    install_fake_gh(&fake_bin, &state_dir);

    let host_db = Arc::new(HostDb::open(&data_root).unwrap());
    let registry = Arc::new(WorkspaceRegistry::new(
        data_root.clone(),
        Arc::clone(&host_db),
    ));
    let events = Arc::new(EventBus::new());
    let profiles = Arc::new(ProfileManager::new(
        Arc::clone(&host_db),
        Arc::clone(&registry),
        Arc::clone(&events),
    ));
    let inbox = Arc::new(InboxManager::new(
        Arc::clone(&host_db),
        Arc::clone(&registry),
        Arc::clone(&events),
    ));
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
    let pull_requests = Arc::new(PullRequestManager::new(
        Arc::clone(&registry),
        Arc::clone(&profiles),
        Arc::clone(&inbox),
        Arc::clone(&events),
    ));
    pull_requests.set_test_hooks(Some(Arc::new(PullRequestTestHooks {
        gh_binary: Some(fake_bin.join("gh")),
        ..Default::default()
    })));
    let mcp = McpServer::new(
        Arc::clone(&workspaces),
        Arc::clone(&content),
        WikiManager::new(data_root.join("wiki"), Arc::clone(&events)),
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

    let profile = profiles
        .upsert(UpsertProfileRequest {
            name: "Personal".to_owned(),
            gh_config_dir: gh_cfg_dir.to_string_lossy().into_owned(),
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
        .unwrap();
    let pi_id = profile.provider_instances[0].provider_instance_id.clone();

    let ws = workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-stacked-ws".to_owned(),
            profile_id: profile.profile_id.clone(),
            name: "Ledgercroft".to_owned(),
            clone_urls: vec![source_repo.to_string_lossy().into_owned()],
            accent_color: String::new(),
        })
        .unwrap();
    let ws_id = ws.summary.as_ref().unwrap().workspace_id.clone();
    let repo_id = ws.repos[0].workspace_repo_id.clone();
    let ws_db = registry.open(&ws_id).unwrap();
    ws_db
        .with_tx(|tx| {
            tx.execute(
                "UPDATE main.workspace_repos SET clone_url = 'https://github.com/example/ledgercroft.git' WHERE workspace_repo_id = ?1",
                [&repo_id],
            )?;
            Ok(())
        })
        .unwrap();

    let created = orchestrator
        .create_session(CreateSessionRequest {
            command_id: "cmd-stacked-ses".to_owned(),
            workspace_id: ws_id.clone(),
            title: "Stacked PRs".to_owned(),
            initial_prompt: "Implement stacked PRs".to_owned(),
            provider_instance_id: pi_id,
            ..Default::default()
        })
        .await
        .unwrap();
    let session_id = created.summary.as_ref().unwrap().session_id.clone();

    let session = workspaces
        .checkout_session_repos(CheckoutSessionReposRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
            repos: vec![CheckoutRepoSpec {
                workspace_repo_id: repo_id.clone(),
                base_ref: String::new(),
                branch_name: String::new(),
                ..Default::default()
            }],
        })
        .unwrap();
    let primary_repo = &session.repos[0];
    let primary_branch = primary_repo.branch_name.clone();
    let primary_path = ws_db.workspace_dir().join(&primary_repo.canonical_rel_path);
    let head_oid_1 = commit_change(&primary_path, "pub fn answer() -> i32 { 42 }\n", "slice 1");

    // Create a linked git worktree inside the same session on a stacked branch.
    let wt_path = primary_path.parent().unwrap().join("ledgercroft-v2");
    let wt_out = Command::new("git")
        .args([
            "worktree",
            "add",
            "-b",
            "feat/native-ledger-v2",
            wt_path.to_str().unwrap(),
            &primary_branch,
        ])
        .current_dir(&primary_path)
        .output()
        .unwrap();
    assert!(
        wt_out.status.success(),
        "git worktree add failed: {}",
        String::from_utf8_lossy(&wt_out.stderr)
    );
    let head_oid_2 = commit_change(&wt_path, "pub fn answer() -> i32 { 43 }\n", "slice 2");

    // 1. get_session should discover the linked worktree and return both checkout cards.
    let request = GetSessionRequest {
        workspace_id: ws_id.clone(),
        session_id: session_id.clone(),
    };
    let refreshed = std::thread::scope(|scope| {
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(4));
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let barrier = barrier.clone();
                let workspaces = workspaces.clone();
                let request = request.clone();
                scope.spawn(move || {
                    barrier.wait();
                    workspaces.get_session(&request).unwrap()
                })
            })
            .collect();
        let sessions: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        for session in &sessions {
            assert_eq!(session.repos.len(), 2);
            assert_eq!(
                session.repos[1].workspace_repo_id,
                sessions[0].repos[1].workspace_repo_id
            );
        }
        sessions.into_iter().next().unwrap()
    });
    assert_eq!(refreshed.repos.len(), 2);
    assert!(
        refreshed
            .repos
            .iter()
            .any(|r| r.branch_name == primary_branch)
    );
    assert!(
        refreshed
            .repos
            .iter()
            .any(|r| { r.branch_name == "feat/native-ledger-v2" && r.source_repo_id == repo_id })
    );

    // 2. Seed two stacked PRs (#23 on primary_branch -> main, #24 on feat/native-ledger-v2 -> primary_branch).
    let make_stacked_pr = |num: i64, base_ref: &str, head_ref: &str, head_oid: &str| {
        json!({
            "number": num,
            "url": format!("https://github.com/example/ledgercroft/pull/{num}"),
            "title": format!("Slice PR #{num}"),
            "body": "Stacked PR",
            "author": { "login": "reviewer" },
            "state": "OPEN",
            "isDraft": false,
            "reviewDecision": "",
            "baseRefName": base_ref,
            "headRefName": head_ref,
            "baseRefOid": base_oid,
            "headRefOid": head_oid,
            "statusCheckRollup": [],
            "assignees": [],
            "reviewRequests": [],
            "reviews": [],
            "comments": []
        })
    };
    let mut prs = vec![
        make_stacked_pr(23, "main", &primary_branch, &head_oid_1),
        make_stacked_pr(24, &primary_branch, "feat/native-ledger-v2", &head_oid_2),
    ];
    fs::write(
        state_dir.join("pr_list.json"),
        serde_json::to_vec(&prs).unwrap(),
    )
    .unwrap();
    fs::write(
        state_dir.join("pr_view.json"),
        serde_json::to_vec(&prs).unwrap(),
    )
    .unwrap();

    // Remove the linked worktree and switch the single checkout to feat/native-ledger-v2
    // so we also verify that:
    // (a) removing the worktree prunes the stale worktree card, and
    // (b) session PR sync STILL discovers and links BOTH stacked PRs (#23 and #24)
    //     even when only feat/native-ledger-v2 is currently checked out.
    let rm_out = Command::new("git")
        .args(["worktree", "remove", wt_path.to_str().unwrap()])
        .current_dir(&primary_path)
        .output()
        .unwrap();
    assert!(rm_out.status.success());
    let co_out = Command::new("git")
        .args(["checkout", "feat/native-ledger-v2"])
        .current_dir(&primary_path)
        .output()
        .unwrap();
    assert!(co_out.status.success());

    let after_rm = workspaces
        .get_session(&GetSessionRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
        })
        .unwrap();
    assert_eq!(after_rm.repos.len(), 1);
    assert_eq!(after_rm.repos[0].branch_name, "feat/native-ledger-v2");

    let synced = pull_requests
        .sync(SyncPullRequestsRequest {
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
        })
        .await
        .unwrap();
    let mut pr_numbers: Vec<i64> = synced.pull_requests.iter().map(|p| p.pr_number).collect();
    pr_numbers.sort();
    assert_eq!(pr_numbers, vec![23, 24]);

    let request = GetSessionRequest {
        workspace_id: ws_id,
        session_id,
    };
    let final_session = workspaces.get_session(&request).unwrap();
    assert_eq!(final_session.summary.unwrap().open_pr_status, "open");
    let mut session_pr_numbers: Vec<i64> = final_session
        .pull_requests
        .iter()
        .map(|p| p.pr_number)
        .collect();
    session_pr_numbers.sort();
    assert_eq!(session_pr_numbers, vec![23, 24]);

    assert!(synced.pull_requests.iter().all(|pr| !pr.watched));
    for (index, state, draft, decision, poll_count, expected) in [
        (0, "OPEN", true, "", 2, "open"),
        (
            1,
            "OPEN",
            false,
            "CHANGES_REQUESTED",
            2,
            "changes_requested",
        ),
        (1, "MERGED", false, "CHANGES_REQUESTED", 2, "draft"),
        (0, "CLOSED", true, "", 1, ""),
    ] {
        prs[index]["state"] = json!(state);
        prs[index]["isDraft"] = json!(draft);
        prs[index]["reviewDecision"] = json!(decision);
        fs::write(
            state_dir.join("pr_view.json"),
            serde_json::to_vec(&prs).unwrap(),
        )
        .unwrap();
        assert_eq!(
            pull_requests.poll_watched_prs_once().await.unwrap(),
            poll_count
        );
        let session = workspaces.get_session(&request).unwrap();
        assert_eq!(session.summary.unwrap().open_pr_status, expected);
    }
    assert_eq!(pull_requests.poll_watched_prs_once().await.unwrap(), 0);
}
