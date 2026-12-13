use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command, sync::Arc};

use devcroft_next_host::{
    checkouts::CheckoutIoLocks,
    db::{EventBus, HostDb, WorkspaceRegistry},
    inbox::InboxManager,
    profiles::ProfileManager,
    pull_requests::PullRequestManager,
    terminal::TerminalManager,
    workspaces::WorkspaceManager,
};
use devcroft_next_protocol::v1::{
    AddPullRequestRequest, CreateWorkspaceRequest, DeletePrWatchRuleRequest,
    DiscoverOpenPullRequestsRequest, ListPrWatchRulesRequest, ListPullRequestsRequest,
    ProviderInstanceInput, ProviderKind, SyncPrWatchRulesRequest, UpsertPrWatchRuleRequest,
    UpsertProfileRequest,
};
use serde_json::json;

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
    fs::write(dir.join("README.md"), "# repo\n").unwrap();
    run(&["add", "."]);
    run(&["-c", "commit.gpgsign=false", "commit", "-m", "initial"]);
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

if args[:2] == ["config", "get"]:
    print("emruz")
    sys.exit(0)
if args[:2] == ["auth", "token"]:
    print("fake-gh-token-456")
    sys.exit(0)
if args[:2] == ["api", "user"]:
    print("emruz")
    sys.exit(0)
if args[0] == "api" and "graphql" in args:
    print(json.dumps(dict(data=dict(repository=dict(p0=dict(reviewThreads=dict(
        nodes=[dict(isResolved=False), dict(isResolved=True)], pageInfo=dict(hasNextPage=False))))))))
    sys.exit(0)
if args[:2] == ["pr", "list"]:
    repo_flag = args[args.index("--repo") + 1] if "--repo" in args else ""
    prs = read_json("pr_list.json", [])
    matched = [p for p in prs if not repo_flag or repo_flag.lower() in p.get("url", "").lower()]
    print(json.dumps(matched))
    sys.exit(0)
if args[:2] == ["pr", "view"]:
    num = int(args[2])
    repo_flag = args[args.index("--repo") + 1] if "--repo" in args else ""
    prs = read_json("pr_list.json", [])
    for p in prs:
        if p["number"] == num and (not repo_flag or repo_flag.lower() in p.get("url", "").lower()):
            print(json.dumps(p))
            sys.exit(0)
    sys.stderr.write("not found\n")
    sys.exit(1)

sys.stderr.write(f"unexpected gh args: {{args}}\n")
sys.exit(1)
"#
    );
    let gh_path = bin_dir.join("gh");
    fs::write(&gh_path, script).unwrap();
    fs::set_permissions(&gh_path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[tokio::test]
async fn add_pull_request_and_watch_rules_lifecycle() {
    let temp = tempfile::tempdir().unwrap();
    let data_root = temp.path().join("data");
    let bin_dir = temp.path().join("bin");
    let state_dir = temp.path().join("gh-state");
    let gh_cfg_dir = temp.path().join("gh-cfg");
    fs::create_dir_all(&data_root).unwrap();
    fs::create_dir_all(&gh_cfg_dir).unwrap();
    install_fake_gh(&bin_dir, &state_dir);

    let orig_path = std::env::var_os("PATH").unwrap_or_default();
    let mut new_paths = vec![bin_dir.clone()];
    new_paths.extend(std::env::split_paths(&orig_path));
    // Safe: this integration test runs in its own single-test binary process.
    unsafe {
        std::env::set_var("PATH", std::env::join_paths(new_paths).unwrap());
    }

    let repo_a = temp.path().join("cluster-service");
    let repo_b = temp.path().join("shared-proto");
    let oid_a = init_git_repo(&repo_a);
    let oid_b = init_git_repo(&repo_b);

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
    let workspaces = WorkspaceManager::new(
        Arc::clone(&host_db),
        Arc::clone(&registry),
        Arc::clone(&profiles),
        Arc::clone(&terminals),
        Arc::clone(&events),
        CheckoutIoLocks::new(),
    );
    let pull_requests = PullRequestManager::new(
        Arc::clone(&registry),
        Arc::clone(&profiles),
        Arc::clone(&inbox),
        Arc::clone(&events),
    );

    let profile = profiles
        .upsert(UpsertProfileRequest {
            command_id: "cmd-profile".into(),
            profile_id: String::new(),
            name: "Work".into(),
            gh_config_dir: gh_cfg_dir.to_string_lossy().into_owned(),
            use_managed_github_config: false,
            git_author_name: "Emruz".into(),
            git_author_email: "emruz@example.com".into(),
            ssh_command: String::new(),
            skills_dir: String::new(),
            instructions_md: String::new(),
            provider_instances: vec![ProviderInstanceInput {
                provider_instance_id: String::new(),
                provider: ProviderKind::Codex as i32,
                display_name: "Codex".into(),
                default_model: "gpt-5".into(),
                default_effort: "high".into(),
                config_json: "{}".into(),
                role_bindings: vec![],
            }],
            agent_roles: vec![],
            ..Default::default()
        })
        .unwrap();

    let ws = workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ws".into(),
            profile_id: profile.profile_id.clone(),
            name: "cluster-service".into(),
            clone_urls: vec![
                repo_a.to_string_lossy().into_owned(),
                repo_b.to_string_lossy().into_owned(),
            ],
            routing_rules_json: "{}".into(),
        })
        .unwrap();
    let ws_id = ws.summary.unwrap().workspace_id;
    let ws_repo_a = ws
        .repos
        .iter()
        .find(|r| r.repo_name == "cluster-service")
        .unwrap()
        .workspace_repo_id
        .clone();
    let ws_repo_b = ws
        .repos
        .iter()
        .find(|r| r.repo_name == "shared-proto")
        .unwrap()
        .workspace_repo_id
        .clone();

    // Point workspace_repos clone_url to github.com origins.
    let ws_db = registry.open(&ws_id).unwrap();
    ws_db
        .with_tx(|tx| {
            tx.execute(
                "UPDATE workspace_repos SET clone_url = ?1 WHERE workspace_repo_id = ?2",
                ["https://github.com/qdrant/cluster-service.git", &ws_repo_a],
            )?;
            tx.execute(
                "UPDATE workspace_repos SET clone_url = ?1 WHERE workspace_repo_id = ?2",
                ["https://github.com/qdrant/shared-proto.git", &ws_repo_b],
            )?;
            Ok(())
        })
        .unwrap();

    let make_pr = |repo: &str,
                   number: i64,
                   title: &str,
                   author: &str,
                   oid: &str,
                   is_draft: bool,
                   review_req: Option<&str>,
                   labels: &[&str]| {
        json!({
            "number": number,
            "url": format!("https://github.com/qdrant/{repo}/pull/{number}"),
            "title": title,
            "body": "PR description",
            "author": { "login": author },
            "state": "OPEN",
            "isDraft": is_draft,
            "reviewDecision": "REVIEW_REQUIRED",
            "baseRefName": "main",
            "headRefName": format!("feat/{number}"),
            "baseRefOid": oid,
            "headRefOid": oid,
            "statusCheckRollup": [],
            "assignees": [],
            "reviewRequests": review_req.map(|u| vec![json!({ "login": u })]).unwrap_or_default(),
            "reviews": [{"author":{"login":"reviewer"}}],
            "additions": 12, "deletions": 3,
            "comments": [],
            "labels": labels.iter().map(|l| json!({ "name": l })).collect::<Vec<_>>()
        })
    };

    let seed_prs = vec![
        make_pr(
            "cluster-service",
            82,
            "Add Prometheus histograms",
            "emruz",
            &oid_a,
            false,
            None,
            &["observability"],
        ),
        make_pr(
            "shared-proto",
            41,
            "Define KeyVersion metadata",
            "sarah-m",
            &oid_b,
            false,
            Some("emruz"),
            &["proto"],
        ),
        make_pr(
            "shared-proto",
            42,
            "WIP draft proto change",
            "alex-k",
            &oid_b,
            true,
            Some("emruz"),
            &["urgent"],
        ),
        make_pr(
            "shared-proto",
            43,
            "Add RateLimitExceeded detail",
            "alex-k",
            &oid_b,
            false,
            None,
            &["urgent"],
        ),
    ];
    fs::write(
        state_dir.join("pr_list.json"),
        serde_json::to_vec(&seed_prs).unwrap(),
    )
    .unwrap();

    // 1. Discover open PRs before tracking anything.
    let discovered = pull_requests
        .discover_open_pull_requests(DiscoverOpenPullRequestsRequest {
            workspace_id: ws_id.clone(),
            workspace_repo_id: String::new(),
        })
        .await
        .unwrap();
    assert_eq!(discovered.viewer_login, "emruz");
    assert_eq!(discovered.pull_requests.len(), 4);
    assert!(discovered.pull_requests.iter().all(|p| !p.already_tracked));
    assert!(
        discovered
            .pull_requests
            .iter()
            .find(|p| p.pr_number == 41)
            .unwrap()
            .review_requested
    );

    // 2. Add PR manually by full GitHub URL (with watch=true) + replay idempotency.
    let added_82 = pull_requests
        .add_pull_request(AddPullRequestRequest {
            command_id: "cmd-add-82".into(),
            workspace_id: ws_id.clone(),
            workspace_repo_id: String::new(),
            pull_request: "https://github.com/qdrant/cluster-service/pull/82".into(),
            watched: true,
        })
        .await
        .unwrap();
    assert_eq!(added_82.pr_number, 82);
    assert_eq!(added_82.workspace_repo_id, ws_repo_a);
    assert!(added_82.watched);
    assert!(added_82.authored_by_me);
    assert_eq!(added_82.labels, ["observability"]);
    assert_eq!((added_82.additions, added_82.deletions), (12, 3));
    assert_eq!(added_82.unresolved_threads, 1);

    let replayed_82 = pull_requests
        .add_pull_request(AddPullRequestRequest {
            command_id: "cmd-add-82".into(),
            workspace_id: ws_id.clone(),
            workspace_repo_id: String::new(),
            pull_request: "https://github.com/qdrant/cluster-service/pull/82".into(),
            watched: true,
        })
        .await
        .unwrap();
    assert_eq!(replayed_82.pull_request_id, added_82.pull_request_id);

    // 3. Add PR manually by repo#number shorthand.
    let added_43 = pull_requests
        .add_pull_request(AddPullRequestRequest {
            command_id: "cmd-add-43".into(),
            workspace_id: ws_id.clone(),
            workspace_repo_id: String::new(),
            pull_request: "shared-proto#43".into(),
            watched: false,
        })
        .await
        .unwrap();
    assert_eq!(added_43.pr_number, 43);
    assert_eq!(added_43.workspace_repo_id, ws_repo_b);
    assert!(!added_43.watched);

    // 4. Configure watch rules: review_requested (ready PRs only, auto_watch=true)
    //    and a disabled rule for label "urgent".
    let rule_review = pull_requests
        .upsert_watch_rule(UpsertPrWatchRuleRequest {
            command_id: "cmd-rule-1".into(),
            workspace_id: ws_id.clone(),
            rule_id: String::new(),
            rule_kind: "review_requested".into(),
            workspace_repo_id: String::new(),
            match_value: String::new(),
            auto_watch: true,
            include_drafts: false,
            enabled: true,
        })
        .unwrap();
    let rule_label = pull_requests
        .upsert_watch_rule(UpsertPrWatchRuleRequest {
            command_id: "cmd-rule-2".into(),
            workspace_id: ws_id.clone(),
            rule_id: String::new(),
            rule_kind: "label".into(),
            workspace_repo_id: ws_repo_b.clone(),
            match_value: "urgent".into(),
            auto_watch: true,
            include_drafts: true,
            enabled: false,
        })
        .unwrap();

    let listed_rules = pull_requests
        .list_watch_rules(ListPrWatchRulesRequest {
            workspace_id: ws_id.clone(),
        })
        .unwrap();
    assert_eq!(listed_rules.rules.len(), 2);

    // 5. Sync watch rules: PR #41 matches review_requested (non-draft), PR #42 is skipped (draft),
    //    disabled label rule does not fire.
    let sync_res = pull_requests
        .sync_watch_rules(SyncPrWatchRulesRequest {
            command_id: "cmd-sync-rules-1".into(),
            workspace_id: ws_id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(sync_res.added_count, 1);
    assert_eq!(sync_res.watched_count, 1);
    let pr_41 = sync_res
        .pull_requests
        .iter()
        .find(|p| p.pr_number == 41)
        .expect("PR #41 should be added by review_requested rule");
    assert!(pr_41.watched);
    assert!(pr_41.review_requested);
    assert_eq!(pr_41.unresolved_threads, 1);
    assert!(
        !sync_res.pull_requests.iter().any(|p| p.pr_number == 42),
        "Draft PR #42 should not be added when include_drafts=false"
    );

    // 6. Enable the label rule (which has include_drafts=true) and run background poller:
    //    PR #42 should now be automatically discovered and watched!
    pull_requests
        .upsert_watch_rule(UpsertPrWatchRuleRequest {
            command_id: "cmd-rule-2-enable".into(),
            workspace_id: ws_id.clone(),
            rule_id: rule_label.rule_id.clone(),
            rule_kind: "label".into(),
            workspace_repo_id: ws_repo_b.clone(),
            match_value: "urgent".into(),
            auto_watch: true,
            include_drafts: true,
            enabled: true,
        })
        .unwrap();

    pull_requests.poll_watched_prs_once().await.unwrap();
    let all_prs = pull_requests
        .list(ListPullRequestsRequest {
            workspace_id: ws_id.clone(),
            ..Default::default()
        })
        .unwrap();
    let pr_42 = all_prs
        .pull_requests
        .iter()
        .find(|p| p.pr_number == 42)
        .expect("PR #42 should be auto-discovered by poller");
    assert!(pr_42.watched);

    // 7. Delete a rule.
    let del = pull_requests
        .delete_watch_rule(DeletePrWatchRuleRequest {
            command_id: "cmd-del-rule".into(),
            workspace_id: ws_id.clone(),
            rule_id: rule_review.rule_id,
        })
        .unwrap();
    assert!(del.deleted);
    assert_eq!(
        pull_requests
            .list_watch_rules(ListPrWatchRulesRequest {
                workspace_id: ws_id.clone(),
            })
            .unwrap()
            .rules
            .len(),
        1
    );

    // Discover a chat-created PR from an empty session, excluding a fork with the same head.
    ws_db.with_tx(|tx| {
        tx.execute("INSERT INTO sessions(session_id, session_rel_path, created_at_ms, updated_at_ms)
                    VALUES ('chat', 'sessions/chat', 1, 1)", [])?;
        tx.execute("INSERT INTO session_repos(session_id, workspace_repo_id, strategy, canonical_rel_path,
                    branch_name, base_ref, base_oid, checkout_phase, updated_at_ms)
                    VALUES ('chat', ?1, 'clone', 'repo', 'feat/95', 'main', ?2, 'ready', 1)", [&ws_repo_a, &oid_a])?;
        Ok(())
    }).unwrap();
    let chat_pr = make_pr(
        "cluster-service",
        95,
        "From chat",
        "emruz",
        &oid_a,
        false,
        None,
        &[],
    );
    let mut fork = chat_pr.clone();
    fork["number"] = json!(96);
    fork["isCrossRepository"] = json!(true);
    fs::write(
        state_dir.join("pr_list.json"),
        serde_json::to_vec(&[chat_pr, fork, seed_prs[0].clone()]).unwrap(),
    )
    .unwrap();
    let linked = pull_requests
        .sync(devcroft_next_protocol::v1::SyncPullRequestsRequest {
            command_id: "sync-chat".into(),
            workspace_id: ws_id,
            session_id: "chat".into(),
        })
        .await
        .unwrap()
        .pull_requests;
    assert_eq!(linked.len(), 1);
    assert_eq!(linked[0].pr_number, 95);
    assert_eq!(linked[0].session_id, "chat");
}
