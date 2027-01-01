use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
};

use devcroft_host::{
    checkouts::{CheckoutIoLocks, repo_head_oid},
    content::ContentManager,
    db::{EventBus, HostDb, WorkspaceRegistry},
    error::HostError,
    inbox::InboxManager,
    mcp::McpServer,
    orchestrator::Orchestrator,
    profiles::ProfileManager,
    pull_requests::PullRequestManager,
    terminal::TerminalManager,
    wiki::WikiManager,
    workspaces::WorkspaceManager,
};
use devcroft_protocol::v1::{
    CheckoutRepoSpec, CheckoutSessionReposRequest, CreatePullRequestRequest, CreateSessionRequest,
    CreateWorkspaceRequest, GetSessionDiffRequest, GetSessionRequest, ProviderInstanceInput,
    ProviderKind, SessionDiffMode, StartReviewRequest, UpdateSessionRepoBaseRequest,
    UpsertProfileRequest,
};
use serde_json::Value;

fn run_git(dir: &Path, args: &[&str]) -> String {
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
        "git {:?} in {} failed: {}",
        args,
        dir.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

struct StackedHostHarness {
    _temp: tempfile::TempDir,
    bare_origin: PathBuf,
    registry: Arc<WorkspaceRegistry>,
    workspaces: Arc<WorkspaceManager>,
    pull_requests: Arc<PullRequestManager>,
    orchestrator: Arc<Orchestrator>,
    events: Arc<EventBus>,
    ws_id: String,
    repo_id: String,
    pi_id: String,
}

impl StackedHostHarness {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let data_root = temp.path().join("data");
        fs::create_dir_all(&data_root).unwrap();

        let bare_origin = temp.path().join("api.git");
        fs::create_dir_all(&bare_origin).unwrap();
        run_git(&bare_origin, &["init", "--bare", "--initial-branch=main"]);

        let seed = temp.path().join("seed-api");
        fs::create_dir_all(&seed).unwrap();
        run_git(&seed, &["init", "--initial-branch=main"]);
        run_git(&seed, &["config", "commit.gpgsign", "false"]);
        fs::write(seed.join("base.txt"), "main base\n").unwrap();
        run_git(&seed, &["add", "."]);
        run_git(&seed, &["commit", "-m", "main base"]);
        run_git(
            &seed,
            &["remote", "add", "origin", &bare_origin.to_string_lossy()],
        );
        run_git(&seed, &["push", "-u", "origin", "main"]);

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
                name: "Stacked".to_owned(),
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
                name: "StackedWS".to_owned(),
                clone_urls: vec![bare_origin.to_string_lossy().into_owned()],
                accent_color: String::new(),
            })
            .unwrap();
        let ws_id = ws.summary.unwrap().workspace_id;
        let repo_id = ws.repos[0].workspace_repo_id.clone();

        Self {
            _temp: temp,
            bare_origin,
            registry,
            workspaces,
            pull_requests,
            orchestrator,
            events,
            ws_id,
            repo_id,
            pi_id,
        }
    }

    async fn pinned_review_base(&self, session_id: &str) -> String {
        let review = self
            .orchestrator
            .start_review(StartReviewRequest {
                command_id: "cmd-stacked-review".to_owned(),
                workspace_id: self.ws_id.clone(),
                session_id: session_id.to_owned(),
                prompt: "Review part 2".to_owned(),
                provider_instance_id: self.pi_id.clone(),
                model: "scripted-1".to_owned(),
                effort: String::new(),
                target_repos: vec![self.repo_id.clone()],
            })
            .await
            .unwrap();

        let conv = review.conversation.unwrap();
        let pinned: Value = serde_json::from_str(&conv.summary.unwrap().pinned_refs_json).unwrap();
        pinned[&self.repo_id]["base_oid"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    async fn create_checked_out_session(&self, cmd_suffix: &str) -> (String, PathBuf, PathBuf) {
        let session = self
            .orchestrator
            .create_session(CreateSessionRequest {
                command_id: format!("cmd-sess-{cmd_suffix}"),
                workspace_id: self.ws_id.clone(),
                title: format!("Stacked Session {cmd_suffix}"),
                provider_instance_id: self.pi_id.clone(),
                initial_prompt: "Start stacked session".to_owned(),
                ..Default::default()
            })
            .await
            .unwrap();
        let session_id = session.summary.unwrap().session_id;

        let checked = self
            .workspaces
            .checkout_session_repos(CheckoutSessionReposRequest {
                workspace_id: self.ws_id.clone(),
                session_id: session_id.clone(),
                repos: vec![CheckoutRepoSpec {
                    workspace_repo_id: self.repo_id.clone(),
                    base_ref: String::new(),
                    branch_name: "feat/part-1".to_owned(),
                    ..Default::default()
                }],
            })
            .unwrap();

        let ws_dir = self.registry.workspace_dir(&self.ws_id).unwrap();
        let repo_path = ws_dir.join(&checked.repos[0].canonical_rel_path);
        let discovery_path = ws_dir.join("repos/api");
        (session_id, repo_path, discovery_path)
    }
}

#[tokio::test]
async fn update_session_repo_base_persists_emits_event_fetches_discovery_only_and_validates() {
    let h = StackedHostHarness::new();
    let (session_id, repo_path, discovery_path) = h.create_checked_out_session("base-rpc").await;

    // Commit part 1 on feat/part-1, then stack feat/part-2 on top of feat/part-1.
    run_git(&repo_path, &["config", "commit.gpgsign", "false"]);
    fs::write(repo_path.join("part1.txt"), "part 1\n").unwrap();
    run_git(&repo_path, &["add", "."]);
    run_git(&repo_path, &["commit", "-m", "part 1"]);
    let part1_oid = repo_head_oid(&repo_path).unwrap();

    run_git(&repo_path, &["checkout", "-b", "feat/part-2"]);
    fs::write(repo_path.join("part2.txt"), "part 2\n").unwrap();
    run_git(&repo_path, &["add", "."]);
    run_git(&repo_path, &["commit", "-m", "part 2"]);

    // Reject revision expressions, HEAD, and selecting current branch as its own base.
    for bad in ["main~1", "HEAD", "feat/part-2", "refs/heads/feat/part-2"] {
        let err = h
            .workspaces
            .update_session_repo_base(&UpdateSessionRepoBaseRequest {
                workspace_id: h.ws_id.clone(),
                session_id: session_id.clone(),
                workspace_repo_id: h.repo_id.clone(),
                base_ref: bad.to_owned(),
            })
            .unwrap_err();
        assert!(
            matches!(err, HostError::InvalidArgument(_)),
            "expected InvalidArgument for '{bad}', got {err:?}"
        );
    }

    // Subscribe to workspace events before updating base to feat/part-1.
    let mut rx = h.events.subscribe_workspace(&h.ws_id);
    let updated = h
        .workspaces
        .update_session_repo_base(&UpdateSessionRepoBaseRequest {
            workspace_id: h.ws_id.clone(),
            session_id: session_id.clone(),
            workspace_repo_id: h.repo_id.clone(),
            base_ref: "feat/part-1".to_owned(),
        })
        .unwrap();

    assert_eq!(updated.repos[0].base_ref, "feat/part-1");
    assert_eq!(updated.repos[0].base_oid, part1_oid);
    assert_eq!(updated.repos[0].branch_name, "feat/part-2");

    // Verify `session_updated` event was published with persisted base info.
    let ev = rx.try_recv().expect("expected session_updated event");
    assert_eq!(ev.kind, "session_updated");
    let payload: Value = serde_json::from_str(&ev.payload_json).unwrap();
    assert_eq!(payload["session_id"], session_id);
    assert_eq!(payload["base_ref"], "feat/part-1");
    assert_eq!(payload["base_oid"], part1_oid);

    // Verify DB persistence and diff against feat/part-1 (only part2.txt, not part1.txt).
    let diff = h
        .workspaces
        .get_session_diff(&GetSessionDiffRequest {
            workspace_id: h.ws_id.clone(),
            session_id: session_id.clone(),
            mode: SessionDiffMode::AgainstBase as i32,
            workspace_repo_id: h.repo_id.clone(),
            attempt_id: String::new(),
        })
        .unwrap();
    assert_eq!(diff.repos.len(), 1);
    assert_eq!(diff.repos[0].base_ref, "feat/part-1");
    assert_eq!(diff.repos[0].branch_name, "feat/part-2");
    assert!(diff.repos[0].unified_patch.contains("part2.txt"));
    assert!(!diff.repos[0].unified_patch.contains("part1.txt"));

    // Create a discovery-only branch whose commits do not exist in the session clone yet.
    run_git(&discovery_path, &["config", "commit.gpgsign", "false"]);
    run_git(&discovery_path, &["checkout", "-b", "feat/discovery-base"]);
    fs::write(discovery_path.join("disc.txt"), "discovery only\n").unwrap();
    run_git(&discovery_path, &["add", "."]);
    run_git(&discovery_path, &["commit", "-m", "discovery commit"]);

    // Updating base to discovery-only branch must fetch it into the session checkout so diffs work.
    let updated_disc = h
        .workspaces
        .update_session_repo_base(&UpdateSessionRepoBaseRequest {
            workspace_id: h.ws_id.clone(),
            session_id: session_id.clone(),
            workspace_repo_id: h.repo_id.clone(),
            base_ref: "feat/discovery-base".to_owned(),
        })
        .unwrap();
    assert_eq!(updated_disc.repos[0].base_ref, "feat/discovery-base");

    // Subsequent get_session_diff must succeed without bad-object failure.
    let disc_diff = h
        .workspaces
        .get_session_diff(&GetSessionDiffRequest {
            workspace_id: h.ws_id.clone(),
            session_id: session_id.clone(),
            mode: SessionDiffMode::AgainstBase as i32,
            workspace_repo_id: h.repo_id.clone(),
            attempt_id: String::new(),
        })
        .unwrap();
    assert_eq!(disc_diff.repos.len(), 1);
    assert_eq!(disc_diff.repos[0].base_ref, "feat/discovery-base");
}

#[tokio::test]
async fn get_session_syncs_branch_identity_independently_of_diff_stats_and_handles_detached_head() {
    let h = StackedHostHarness::new();
    let (session_id, repo_path, _) = h.create_checked_out_session("branch-sync").await;

    // Corrupt stored base_oid and set base_ref to a nonexistent ref so diff stats fail.
    let ws_db = h.registry.open(&h.ws_id).unwrap();
    ws_db
        .with_tx(|tx| {
            tx.execute(
                "UPDATE main.session_repos SET base_ref = 'missing-ref', base_oid = '0000000000000000000000000000000000000000'
                 WHERE session_id = ?1 AND workspace_repo_id = ?2",
                rusqlite::params![&session_id, &h.repo_id],
            )?;
            Ok(())
        })
        .unwrap();

    // Switch to a new branch; get_session must still sync branch_name and local_branches even
    // though diff statistics cannot be computed against the invalid base OID.
    run_git(&repo_path, &["checkout", "-b", "feat/unstat-branch"]);
    let fetched = h
        .workspaces
        .get_session(&GetSessionRequest {
            workspace_id: h.ws_id.clone(),
            session_id: session_id.clone(),
        })
        .unwrap();
    assert_eq!(fetched.repos[0].branch_name, "feat/unstat-branch");
    assert!(
        fetched.repos[0]
            .local_branches
            .contains(&"feat/unstat-branch".to_owned())
    );

    // Detach HEAD: get_session must clear stale branch_name rather than keeping the old branch.
    run_git(&repo_path, &["checkout", "--detach", "HEAD"]);
    let detached = h
        .workspaces
        .get_session(&GetSessionRequest {
            workspace_id: h.ws_id.clone(),
            session_id: session_id.clone(),
        })
        .unwrap();
    assert_eq!(detached.repos[0].branch_name, "");
}

#[tokio::test]
async fn create_pull_request_rejects_detached_head_without_pushing_to_stored_branch() {
    let h = StackedHostHarness::new();
    let (session_id, repo_path, _) = h.create_checked_out_session("detached-pr").await;

    // Commit on feat/part-1 and push nothing to bare_origin yet; then detach HEAD on a new commit.
    run_git(&repo_path, &["config", "commit.gpgsign", "false"]);
    fs::write(repo_path.join("detached.txt"), "detached work\n").unwrap();
    run_git(&repo_path, &["add", "."]);
    run_git(&repo_path, &["commit", "-m", "detached commit"]);
    run_git(&repo_path, &["checkout", "--detach", "HEAD"]);

    // Point workspace_repos.clone_url to GitHub format while keeping git remote pointing to local bare_origin.
    let ws_db = h.registry.open(&h.ws_id).unwrap();
    ws_db
        .with_tx(|tx| {
            tx.execute(
                "UPDATE main.workspace_repos SET clone_url = 'https://github.com/example/api.git' WHERE workspace_repo_id = ?1",
                [&h.repo_id],
            )?;
            Ok(())
        })
        .unwrap();

    let err = h
        .pull_requests
        .create_pull_request(CreatePullRequestRequest {
            workspace_id: h.ws_id.clone(),
            session_id: session_id.clone(),
            workspace_repo_id: h.repo_id.clone(),
            title: "Should fail on detached HEAD".to_owned(),
            body: String::new(),
            base_ref: "main".to_owned(),
            draft: false,
            task_ids: Vec::new(),
        })
        .await
        .unwrap_err();
    assert!(
        matches!(err, HostError::FailedPrecondition(ref msg) if msg.contains("detached HEAD")),
        "expected detached HEAD rejection, got {err:?}"
    );

    // Confirm nothing was pushed to bare_origin's refs/heads/feat/part-1!
    let remote_refs = run_git(&h.bare_origin, &["for-each-ref", "--format=%(refname)"]);
    assert!(
        !remote_refs.contains("refs/heads/feat/part-1"),
        "detached HEAD must never push to stored branch on remote: {remote_refs}"
    );
}

#[tokio::test]
async fn start_review_pins_effective_merge_base_consistent_with_session_diff() {
    let h = StackedHostHarness::new();
    let (session_id, repo_path, _) = h.create_checked_out_session("review-base").await;

    // Parent branch feat/part-1 has P1; child feat/part-2 branches from P1.
    run_git(&repo_path, &["config", "commit.gpgsign", "false"]);
    fs::write(repo_path.join("part1.txt"), "p1\n").unwrap();
    run_git(&repo_path, &["add", "."]);
    run_git(&repo_path, &["commit", "-m", "p1"]);

    run_git(&repo_path, &["checkout", "-b", "feat/part-2"]);
    fs::write(repo_path.join("part2.txt"), "p2\n").unwrap();
    run_git(&repo_path, &["add", "."]);
    run_git(&repo_path, &["commit", "-m", "p2"]);

    // Persist base_ref = feat/part-1 (persisted base_oid = P1).
    h.workspaces
        .update_session_repo_base(&UpdateSessionRepoBaseRequest {
            workspace_id: h.ws_id.clone(),
            session_id: session_id.clone(),
            workspace_repo_id: h.repo_id.clone(),
            base_ref: "feat/part-1".to_owned(),
        })
        .unwrap();

    // Parent branch feat/part-1 advances with P1b, and child merges feat/part-1.
    run_git(&repo_path, &["checkout", "feat/part-1"]);
    fs::write(repo_path.join("part1b.txt"), "p1b\n").unwrap();
    run_git(&repo_path, &["add", "."]);
    run_git(&repo_path, &["commit", "-m", "p1b"]);
    let p1b_oid = repo_head_oid(&repo_path).unwrap();

    run_git(&repo_path, &["checkout", "feat/part-2"]);
    run_git(
        &repo_path,
        &["merge", "--no-ff", "feat/part-1", "-m", "merge parent"],
    );

    // Sidebar diff resolves effective base to P1b (excluding P1b from child's diff).
    let diff = h
        .workspaces
        .get_session_diff(&GetSessionDiffRequest {
            workspace_id: h.ws_id.clone(),
            session_id: session_id.clone(),
            mode: SessionDiffMode::AgainstBase as i32,
            workspace_repo_id: h.repo_id.clone(),
            attempt_id: String::new(),
        })
        .unwrap();
    assert_eq!(diff.repos[0].base_oid, p1b_oid);

    // Independent review must pin the same effective base OID (P1b), NOT stale persisted P1!
    assert_eq!(h.pinned_review_base(&session_id).await, p1b_oid);
}

#[tokio::test]
async fn continue_branch_from_session_and_origin_keeps_isolated_clean_heads() {
    let h = StackedHostHarness::new();
    let (source_id, source, _) = h.create_checked_out_session("source").await;
    run_git(&source, &["config", "commit.gpgsign", "false"]);
    fs::write(source.join("feature"), "committed").unwrap();
    run_git(&source, &["add", "."]);
    run_git(&source, &["commit", "-m", "feature"]);
    let oid = repo_head_oid(&source).unwrap();
    fs::write(source.join("feature"), "dirty").unwrap();
    fs::write(source.join("private"), "untracked").unwrap();
    let spec = CheckoutRepoSpec {
        workspace_repo_id: h.repo_id.clone(),
        branch_name: "feat/part-1".into(),
        continue_branch: true,
        ..Default::default()
    };
    let request = CreateSessionRequest {
        command_id: "continue".into(),
        workspace_id: h.ws_id.clone(),
        provider_instance_id: h.pi_id.clone(),
        initial_prompt: "Continue work".into(),
        continuation: Some(spec.clone()),
        ..Default::default()
    };
    // No fallback to main, and a failed launch does not consume the session ID.
    assert!(
        h.orchestrator
            .create_session(request.clone())
            .await
            .is_err()
    );
    let session = h
        .orchestrator
        .create_session(CreateSessionRequest {
            continuation: Some(CheckoutRepoSpec {
                source_session_id: source_id.clone(),
                ..spec.clone()
            }),
            ..request
        })
        .await
        .unwrap();
    let repo = &session.repos[0];
    let ws = h.registry.workspace_dir(&h.ws_id).unwrap();
    let path = ws.join(&repo.canonical_rel_path);
    assert_ne!(source, path);
    assert_eq!(repo.branch_name, "feat/part-1");
    assert!(repo.upstream.is_empty());
    assert_eq!(repo_head_oid(&path).unwrap(), oid);
    assert_eq!(
        fs::read_to_string(path.join("feature")).unwrap(),
        "committed"
    );
    assert!(!path.join("private").exists());
    assert_eq!(run_git(&path, &["status", "--porcelain"]), "");
    assert_eq!(fs::read_to_string(source.join("feature")).unwrap(), "dirty");

    run_git(&source, &["push", "origin", "HEAD:refs/heads/feat/pr"]);
    let checkout = CheckoutSessionReposRequest {
        session_id: session.summary.unwrap().session_id,
        workspace_id: h.ws_id.clone(),
        repos: vec![CheckoutRepoSpec {
            branch_name: "feat/pr".into(),
            ..spec
        }],
    };
    let updated = h
        .workspaces
        .checkout_session_repos(checkout.clone())
        .unwrap();
    let pr = updated
        .repos
        .iter()
        .find(|r| r.branch_name == "feat/pr")
        .unwrap();
    assert_eq!(pr.upstream, "origin/feat/pr");
    assert_eq!(
        repo_head_oid(&ws.join(&pr.canonical_rel_path)).unwrap(),
        oid
    );
    assert_ne!(pr.base_oid, oid);
    assert!(h.workspaces.checkout_session_repos(checkout).is_err());
}

#[tokio::test]
async fn continued_pr_uses_pull_ref_even_when_origin_branch_points_elsewhere() {
    let h = StackedHostHarness::new();
    let (_, source, _) = h.create_checked_out_session("pr-source").await;
    run_git(&source, &["config", "commit.gpgsign", "false"]);
    run_git(&source, &["push", "origin", "HEAD:refs/heads/feature"]);
    run_git(
        &source,
        &["commit", "--allow-empty", "-m", "fork contribution"],
    );
    run_git(&source, &["push", "origin", "HEAD:refs/pull/76/head"]);
    let result = h
        .orchestrator
        .create_session(CreateSessionRequest {
            command_id: "pr-continuation".into(),
            workspace_id: h.ws_id.clone(),
            provider_instance_id: h.pi_id.clone(),
            initial_prompt: "Continue PR".into(),
            continuation: Some(CheckoutRepoSpec {
                workspace_repo_id: h.repo_id.clone(),
                branch_name: "feature".into(),
                continue_branch: true,
                pr_number: 76,
                base_ref: "origin/main".into(),
                ..Default::default()
            }),
            ..Default::default()
        })
        .await
        .unwrap();
    let repo = &result.repos[0];
    let path = h
        .registry
        .workspace_dir(&h.ws_id)
        .unwrap()
        .join(&repo.canonical_rel_path);
    assert_eq!(
        repo_head_oid(&path).unwrap(),
        repo_head_oid(&source).unwrap()
    );
    assert_eq!(repo.branch_name, "feature");
    assert!(repo.upstream.is_empty());
}

#[tokio::test]
async fn stacked_pr_diff_includes_dirty_work_and_local_checkout_is_isolated() {
    let h = StackedHostHarness::new();
    let (session_id, path, _) = h.create_checked_out_session("stack-pr").await;
    let main = repo_head_oid(&path).unwrap();
    run_git(&path, &["config", "commit.gpgsign", "false"]);
    fs::write(path.join("parent.txt"), "parent\n").unwrap();
    run_git(&path, &["add", "."]);
    run_git(&path, &["commit", "-m", "parent"]);
    let parent = repo_head_oid(&path).unwrap();
    run_git(&path, &["checkout", "-b", "feat/part-2"]);
    fs::write(path.join("child.txt"), "one\ntwo\n").unwrap();
    run_git(&path, &["add", "."]);
    run_git(&path, &["commit", "-m", "child"]);
    let child = repo_head_oid(&path).unwrap();
    fs::write(path.join("dirty.txt"), "dirty\n").unwrap();
    h.registry.open(&h.ws_id).unwrap().with_tx(|tx| {
        for (n, base, head, base_oid, head_oid) in [
            (1, "main", "feat/part-1", &main, &parent),
            (2, "feat/part-1", "feat/part-2", &parent, &child),
        ] {
            tx.execute(
                "INSERT INTO main.pull_requests (pull_request_id,workspace_repo_id,pr_number,title,author,state,base_ref,head_ref,base_oid,head_oid,session_id,synced_at_ms,additions,deletions)
                 VALUES (?1,?2,?3,'title','author','merged',?4,?5,?6,?7,?8,1,?3,0)",
                rusqlite::params![format!("pr-{n}"), h.repo_id, n, base, head, base_oid, head_oid, session_id],
            )?;
        }
        Ok(())
    }).unwrap();
    let session = h
        .workspaces
        .get_session(&GetSessionRequest {
            workspace_id: h.ws_id.clone(),
            session_id: session_id.clone(),
        })
        .unwrap();
    assert_eq!(session.pull_requests[0].additions, 1);
    let repo = &session.repos[0];
    assert_eq!(repo.base_ref, "origin/main");
    assert_eq!(repo.diff_base_ref, "feat/part-1");
    assert_eq!(repo.base_oid, parent);
    assert_eq!(repo.lines_added, 3);
    let diff = || {
        h.workspaces
            .get_session_diff(&GetSessionDiffRequest {
                workspace_id: h.ws_id.clone(),
                session_id: session_id.clone(),
                mode: SessionDiffMode::AgainstBase as i32,
                workspace_repo_id: h.repo_id.clone(),
                ..Default::default()
            })
            .unwrap()
            .repos
            .remove(0)
    };
    let changes = diff();
    assert_eq!(changes.base_ref, "feat/part-1");
    assert_eq!(changes.lines_added, 3);
    assert!(changes.unified_patch.contains("dirty.txt"));
    assert!(!changes.unified_patch.contains("parent.txt"));

    let updated = h
        .workspaces
        .checkout_session_repos(CheckoutSessionReposRequest {
            workspace_id: h.ws_id.clone(),
            session_id: session_id.clone(),
            repos: vec![CheckoutRepoSpec {
                workspace_repo_id: h.repo_id.clone(),
                branch_name: "feat/part-1".into(),
                continue_branch: true,
                source_session_id: session_id.clone(),
                ..Default::default()
            }],
        })
        .unwrap();
    assert_eq!(updated.repos.len(), 2);
    let extra = updated
        .repos
        .iter()
        .find(|r| r.branch_name == "feat/part-1")
        .unwrap();
    let copy = h
        .registry
        .workspace_dir(&h.ws_id)
        .unwrap()
        .join(&extra.canonical_rel_path);
    assert_eq!(repo_head_oid(&copy).unwrap(), parent);
    assert!(!copy.join("dirty.txt").exists());
    assert_eq!(repo_head_oid(&path).unwrap(), child);
    run_git(&path, &["branch", "-D", "feat/part-1"]);
    assert_eq!(diff().base_oid, parent);
    assert_eq!(h.pinned_review_base(&session_id).await, parent);
}

#[tokio::test]
async fn pr_switch_reuses_clean_checkout_and_preserves_local_commits() {
    let h = StackedHostHarness::new();
    let (session_id, path, _) = h.create_checked_out_session("pr-switch").await;
    run_git(&path, &["config", "commit.gpgsign", "false"]);
    let original = repo_head_oid(&path).unwrap();
    run_git(&path, &["checkout", "-b", "review"]);
    run_git(&path, &["commit", "--allow-empty", "-m", "review"]);
    let published = repo_head_oid(&path).unwrap();
    run_git(&path, &["push", "origin", "HEAD:refs/pull/76/head"]);
    run_git(&path, &["commit", "--allow-empty", "-m", "unpublished"]);
    let local = repo_head_oid(&path).unwrap();
    run_git(&path, &["switch", "feat/part-1"]);
    let db = h.registry.open(&h.ws_id).unwrap();
    db.with_tx(|tx| {
        tx.execute(
            "INSERT INTO main.pull_requests (pull_request_id,workspace_repo_id,pr_number,title,author,state,base_ref,head_ref,base_oid,head_oid,session_id,synced_at_ms)
             VALUES ('pr-76',?1,76,'title','author','open','main','review',?2,?3,?4,1)",
            rusqlite::params![h.repo_id, original, published, session_id],
        )?;
        Ok(())
    }).unwrap();
    let request = devcroft_protocol::v1::SwitchSessionPrBranchRequest {
        workspace_id: h.ws_id.clone(),
        session_id: session_id.clone(),
        workspace_repo_id: h.repo_id.clone(),
        pull_request_id: "pr-76".into(),
        expected_branch: "feat/part-1".into(),
    };
    let switch = || h.workspaces.switch_session_pr_branch(&request);
    fs::write(path.join("draft"), "draft").unwrap();
    assert!(
        switch()
            .unwrap_err()
            .to_string()
            .contains("Commit or stash")
    );
    assert_eq!(fs::read_to_string(path.join("draft")).unwrap(), "draft");
    fs::remove_file(path.join("draft")).unwrap();
    run_git(&path, &["switch", "-c", "other"]);
    assert!(
        switch()
            .unwrap_err()
            .to_string()
            .contains("Checkout changed")
    );
    run_git(&path, &["switch", "feat/part-1"]);
    let owner: String = db
        .with_conn(|conn| {
            Ok(conn.query_row("SELECT attempt_id FROM attempts LIMIT 1", [], |r| r.get(0))?)
        })
        .unwrap();
    let lock = |owner: Option<&str>| {
        db.with_tx(|tx| {
            tx.execute(
                "UPDATE main.session_repos SET write_lock_attempt_id = ?1 WHERE session_id = ?2",
                rusqlite::params![owner, session_id],
            )?;
            Ok(())
        })
        .unwrap();
    };
    lock(Some(&owner));
    assert!(switch().unwrap_err().to_string().contains("agent"));
    lock(None);
    assert_eq!(repo_head_oid(&path).unwrap(), original);
    let updated = switch().unwrap();
    assert_eq!(updated.repos.len(), 1);
    assert_eq!(updated.repos[0].workspace_repo_id, h.repo_id);
    assert_eq!(updated.repos[0].branch_name, "review");
    assert_eq!(repo_head_oid(&path).unwrap(), local);

    // Missing local branch: use the PR head even when origin/review differs.
    run_git(&path, &["branch", "-m", "preserved"]);
    run_git(&path, &["switch", "feat/part-1"]);
    run_git(&path, &["push", "origin", "HEAD:refs/heads/review"]);
    assert_eq!(switch().unwrap().repos[0].branch_name, "review");
    assert_eq!(repo_head_oid(&path).unwrap(), published);
}
