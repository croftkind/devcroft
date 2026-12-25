use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use devcroft_next_host::{
    checkouts::{
        CheckoutManager, RepoBranchState, RepoSelection, ReviewSnapshotRepoSpec,
        compute_repo_diff_against_base, compute_repo_stat_against_base,
        fetch_branch_ref_from_local_repo, inspect_repo_current_branch, inspect_repo_head,
        list_local_branches, materialize_review_snapshot, repo_current_branch,
        repo_diff_against_ref, repo_has_commit_object, repo_has_uncommitted_changes, repo_head_oid,
        repo_status_porcelain, resolve_base_branch_ref, resolve_default_base_ref,
        resolve_effective_base_oid, resolve_effective_base_oid_for_target,
        resolve_explicit_base_ref,
    },
    db::WorkspaceDb,
    error::HostError,
};

struct MultiRepoFixture {
    _temp: tempfile::TempDir,
    workspace_root: PathBuf,
    repos: Vec<RepoSeed>,
}

struct RepoSeed {
    workspace_repo_id: String,
    name: String,
    discovery_path: PathBuf,
    base_oid: String,
}

impl MultiRepoFixture {
    fn create(strategy_tag: &str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let remotes_root = temp.path().join("remotes");
        let workspace_root = temp
            .path()
            .join("workspaces")
            .join(format!("ws-{strategy_tag}"));
        fs::create_dir_all(&remotes_root).unwrap();
        fs::create_dir_all(workspace_root.join("repos")).unwrap();

        let mut repos = Vec::new();
        for name in ["api", "client", "shared"] {
            let bare = remotes_root.join(format!("{name}.git"));
            fs::create_dir_all(&bare).unwrap();
            run_git(&bare, ["init", "--bare", "--initial-branch=main"]);

            let seed = temp.path().join(format!("seed-{name}"));
            fs::create_dir_all(&seed).unwrap();
            run_git(&seed, ["init", "--initial-branch=main"]);
            run_git(&seed, ["config", "user.name", "Devcroft Test"]);
            run_git(&seed, ["config", "user.email", "test@devcroft.local"]);
            run_git(&seed, ["config", "commit.gpgsign", "false"]);
            fs::write(seed.join("README.md"), format!("# {name}\ninitial line\n")).unwrap();
            fs::write(
                seed.join("lib.txt"),
                format!("{name} base implementation\n"),
            )
            .unwrap();
            run_git(&seed, ["add", "."]);
            run_git(&seed, ["commit", "-m", "initial commit"]);
            run_git(&seed, ["remote", "add", "origin", &bare.to_string_lossy()]);
            run_git(&seed, ["push", "-u", "origin", "main"]);

            let discovery = workspace_root.join("repos").join(name);
            let clone_out = Command::new("git")
                .args([
                    "clone",
                    &bare.to_string_lossy(),
                    &discovery.to_string_lossy(),
                ])
                .output()
                .unwrap();
            assert!(
                clone_out.status.success(),
                "{}",
                String::from_utf8_lossy(&clone_out.stderr)
            );
            run_git(&discovery, ["config", "user.name", "Devcroft Test"]);
            run_git(&discovery, ["config", "user.email", "test@devcroft.local"]);

            // Add an uncommitted dirty change in `api`'s discovery clone; task checkouts
            // must leave it untouched in discovery and never leak it into task checkouts.
            if name == "api" {
                fs::write(discovery.join("DISCOVERY_DIRTY.txt"), "scratch notes\n").unwrap();
            }

            let base_oid = run_git(&discovery, ["rev-parse", "origin/main"])
                .trim()
                .to_owned();
            repos.push(RepoSeed {
                workspace_repo_id: format!("repo-{name}"),
                name: name.to_owned(),
                discovery_path: discovery,
                base_oid,
            });
        }

        Self {
            _temp: temp,
            workspace_root,
            repos,
        }
    }

    fn selection(&self, name: &str) -> RepoSelection {
        let seed = self.repos.iter().find(|r| r.name == name).unwrap();
        RepoSelection {
            workspace_repo_id: seed.workspace_repo_id.clone(),
            repo_name: seed.name.clone(),
            discovery_path: seed.discovery_path.clone(),
            default_branch: "main".to_owned(),
            requested_base_ref: None,
            requested_branch: None,
        }
    }
}

fn run_git<I, S>(dir: &Path, args: I) -> String
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {:?} failed in {}: {}",
        output.status,
        dir.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn verify_checkout_fixture_with_strategy(strategy: bool) {
    let fixture = MultiRepoFixture::create(if strategy { "cow" } else { "hardlink" });
    let host = devcroft_next_host::db::HostDb::open(
        fixture.workspace_root.parent().unwrap().parent().unwrap(),
    )
    .unwrap();
    let ws_db = WorkspaceDb::new(
        std::sync::Arc::new(host),
        "ws-1".into(),
        fixture.workspace_root.clone(),
    );
    ws_db
        .with_tx(|tx| {
            tx.execute("INSERT INTO profiles(profile_id,name,created_at_ms,updated_at_ms) VALUES ('prof-1','P',1,1)",[])?;
            tx.execute(
                "INSERT INTO main.workspaces (workspace_id, profile_id, name, created_at_ms, updated_at_ms)
                 VALUES ('ws-1', 'prof-1', 'Workspace 1', 1, 1)",
                [],
            )?;
            for seed in &fixture.repos {
                tx.execute(
                    "INSERT INTO main.workspace_repos (
                         workspace_repo_id, repo_name, clone_url, discovery_rel_path,
                         default_branch, created_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, 'main', 1)",
                    rusqlite::params![
                        seed.workspace_repo_id,
                        seed.name,
                        seed.discovery_path.to_string_lossy(),
                        format!("repos/{}", seed.name),
                    ],
                )?;
            }
            tx.execute(
                "INSERT INTO main.sessions (session_id, title, session_rel_path, created_at_ms, updated_at_ms)
                 VALUES ('task-a', 'Session A', 'tasks/task-a', 1, 1),
                        ('task-b', 'Session B', 'tasks/task-b', 1, 1)",
                [],
            )?;
            Ok(())
        })
        .unwrap();

    let manager = CheckoutManager::new(&ws_db);
    let task_a_root = fixture.workspace_root.join("sessions/task-a");
    let task_b_root = fixture.workspace_root.join("sessions/task-b");

    // 1. Session A selects api + client and fails on client; api succeeds.
    let initial_a = [fixture.selection("api"), fixture.selection("client")];
    let failed_outcome = manager
        .prepare_session_checkouts("task-a", &task_a_root, &initial_a, strategy, Some("client"))
        .unwrap();
    assert!(!failed_outcome.ready);
    assert_eq!(failed_outcome.materialized_repos, vec!["api"]);
    assert_eq!(failed_outcome.failed_repos, vec!["client"]);

    // Untouched `shared` must NOT exist or be symlinked inside Session A's repos directory yet.
    assert!(!task_a_root.join("repos/shared").exists());
    assert!(fs::symlink_metadata(task_a_root.join("repos/shared")).is_err());

    // 2. Retry Session A: `api` must be reused without re-cloning, `client` recovered.
    let retry_outcome = manager
        .prepare_session_checkouts("task-a", &task_a_root, &initial_a, strategy, None)
        .unwrap();
    assert!(retry_outcome.ready);
    assert_eq!(retry_outcome.reused_repos, vec!["api"]);
    assert_eq!(retry_outcome.materialized_repos, vec!["client"]);
    assert!(retry_outcome.failed_repos.is_empty());

    // 3. Discovery dirty file must NOT leak into Session A's `api` checkout.
    assert!(!task_a_root.join("repos/api/DISCOVERY_DIRTY.txt").exists());
    assert!(
        fixture.repos[0]
            .discovery_path
            .join("DISCOVERY_DIRTY.txt")
            .exists()
    );

    // 4. Lazily add `shared` to Session A.
    let add_outcome = manager
        .prepare_session_checkouts(
            "task-a",
            &task_a_root,
            &[fixture.selection("shared")],
            strategy,
            None,
        )
        .unwrap();
    assert!(add_outcome.ready);
    assert_eq!(add_outcome.materialized_repos, vec!["shared"]);
    assert!(task_a_root.join("repos/shared").is_dir());

    // 5. Session B concurrently checks out overlapping `api`.
    let b_outcome = manager
        .prepare_session_checkouts(
            "task-b",
            &task_b_root,
            &[fixture.selection("api")],
            strategy,
            None,
        )
        .unwrap();
    assert!(b_outcome.ready);

    // Verify persisted workspace-relative paths, base OIDs, and branch isolation.
    let checkouts_a = ws_db.list_session_repos("task-a").unwrap();
    assert_eq!(checkouts_a.len(), 3);
    for row in &checkouts_a {
        assert_eq!(row.checkout_phase, "ready");
        assert_eq!(row.branch_name, "devcroft/task-a");
        assert_eq!(
            row.canonical_rel_path,
            format!("sessions/task-a/repos/{}", row.repo_name)
        );
        let seed = fixture
            .repos
            .iter()
            .find(|r| r.name == row.repo_name)
            .unwrap();
        assert_eq!(row.base_oid, seed.base_oid);
    }

    // 6. Seed conversation -> work_request -> attempt so attempt_checkpoints FK is satisfied,
    //    then verify before/after checkpoints preserve `.git/index` and capture staged/unstaged/untracked files.
    let attempt_id = "att-task-a-1";
    ws_db
        .with_tx(|tx| {
            tx.execute(
                "INSERT INTO main.conversations (conversation_id, kind, session_id, title, created_at_ms, updated_at_ms)
                 VALUES ('conv-main-a', 'session_main', 'task-a', 'Main', 1, 1)",
                [],
            )?;
            tx.execute(
                "INSERT INTO main.work_requests (
                     request_id, command_id, conversation_id, source_kind, provider_instance_id,
                     model, prompt, status, created_at_ms, updated_at_ms
                 ) VALUES ('req-a-1', 'cmd-a-1', 'conv-main-a', 'user', 'pi-1', 'codex', 'edit api', 'running', 1, 1)",
                [],
            )?;
            tx.execute(
                "INSERT INTO main.attempts (attempt_id, request_id, attempt_no, status, cwd, created_at_ms)
                 VALUES (?1, 'req-a-1', 1, 'running', ?2, 1)",
                rusqlite::params![attempt_id, task_a_root.join("repos").to_string_lossy()],
            )?;
            Ok(())
        })
        .unwrap();

    let api_a = task_a_root.join("repos/api");
    let api_b = task_b_root.join("repos/api");
    run_git(&api_a, ["config", "user.name", "Devcroft Test"]);
    run_git(&api_a, ["config", "user.email", "test@devcroft.local"]);

    let (before_ref, before_oid) = manager
        .capture_checkpoint(
            &api_a,
            "sessions/task-a/repos/api",
            attempt_id,
            "repo-api",
            "before",
        )
        .unwrap();
    assert_eq!(
        run_git(&api_a, ["rev-parse", &format!("{before_ref}^{{tree}}")]).trim(),
        run_git(
            &api_a,
            [
                "rev-parse",
                &format!("{}^{{tree}}", fixture.repos[0].base_oid)
            ]
        )
        .trim()
    );
    assert_eq!(
        run_git(&api_a, ["rev-parse", &format!("{before_ref}^")]).trim(),
        fixture.repos[0].base_oid
    );

    // Create staged + unstaged + untracked changes in Session A's `api`
    fs::write(api_a.join("README.md"), "# api\nline from task A\n").unwrap();
    run_git(&api_a, ["add", "README.md"]);
    fs::write(api_a.join("lib.txt"), "task A unstaged change\n").unwrap();
    fs::write(api_a.join("UNTRACKED_A.txt"), "untracked file A\n").unwrap();

    // Modify Session B's `api` independently
    fs::write(api_b.join("lib.txt"), "task B conflicting edit\n").unwrap();

    // Capture `after` checkpoint and verify `.git/index` preserved ONLY `README.md` staged.
    let (after_ref, after_oid) = manager
        .capture_checkpoint(
            &api_a,
            "sessions/task-a/repos/api",
            attempt_id,
            "repo-api",
            "after",
        )
        .unwrap();
    assert_ne!(after_oid, before_oid);

    let porcelain_a = repo_status_porcelain(&api_a).unwrap();
    assert!(porcelain_a.contains("M  README.md"));
    assert!(porcelain_a.contains(" M lib.txt"));
    assert!(porcelain_a.contains("?? UNTRACKED_A.txt"));

    let ckpt_diff = run_git(&api_a, ["diff", "--name-only", &before_ref, &after_ref]);
    assert!(ckpt_diff.contains("README.md"));
    assert!(ckpt_diff.contains("lib.txt"));
    assert!(ckpt_diff.contains("UNTRACKED_A.txt"));

    let base_diff = repo_diff_against_ref(&api_a, &fixture.repos[0].base_oid).unwrap();
    assert!(base_diff.contains("line from task A"));
    assert!(base_diff.contains("task A unstaged change"));
    assert!(base_diff.contains("untracked file A"));

    // Session B must not see Session A's changes, and discovery `api` + `shared` stay untouched.
    let porcelain_b = repo_status_porcelain(&api_b).unwrap();
    assert!(!porcelain_b.contains("UNTRACKED_A.txt"));
    assert!(
        fs::read_to_string(api_b.join("lib.txt"))
            .unwrap()
            .contains("task B")
    );
    assert_eq!(
        repo_status_porcelain(&fixture.repos[0].discovery_path).unwrap(),
        "?? DISCOVERY_DIRTY.txt\n"
    );
    assert_eq!(
        repo_status_porcelain(&fixture.repos[2].discovery_path).unwrap(),
        ""
    );
}

#[test]
fn checkout_lifecycle_passes_for_cow_and_hardlink_clones() {
    verify_checkout_fixture_with_strategy(true);
    verify_checkout_fixture_with_strategy(false);
}

#[test]
fn clean_git_clone_skips_large_ignored_directories_and_staged_discovery_state() {
    use std::os::unix::fs::MetadataExt;

    let fixture = MultiRepoFixture::create("ignored");
    let api_discovery = &fixture.repos[0].discovery_path;

    // Seed .gitignore + large ignored directories + staged change in discovery clone.
    fs::write(api_discovery.join(".gitignore"), "node_modules/\ntarget/\n").unwrap();
    let nm_dir = api_discovery.join("node_modules/heavy-pkg");
    let target_dir = api_discovery.join("target/debug/deps");
    fs::create_dir_all(&nm_dir).unwrap();
    fs::create_dir_all(&target_dir).unwrap();
    let payload = "x".repeat(32 * 1024);
    for i in 0..40 {
        fs::write(nm_dir.join(format!("mod_{i}.js")), &payload).unwrap();
        fs::write(target_dir.join(format!("artifact_{i}.rlib")), &payload).unwrap();
    }
    fs::write(api_discovery.join("README.md"), "# staged dirty change\n").unwrap();
    run_git(api_discovery, ["add", "README.md"]);

    let host = devcroft_next_host::db::HostDb::open(
        fixture.workspace_root.parent().unwrap().parent().unwrap(),
    )
    .unwrap();
    let ws_db = WorkspaceDb::new(
        std::sync::Arc::new(host),
        "ws-ignored".into(),
        fixture.workspace_root.clone(),
    );
    ws_db
        .with_tx(|tx| {
            tx.execute("INSERT INTO profiles(profile_id,name,created_at_ms,updated_at_ms) VALUES ('prof-1','P',1,1)",[])?;
            tx.execute(
                "INSERT INTO main.workspaces (workspace_id, profile_id, name, created_at_ms, updated_at_ms)
                 VALUES ('ws-ignored', 'prof-1', 'Ignored WS', 1, 1)",
                [],
            )?;
            tx.execute(
                "INSERT INTO main.workspace_repos (
                     workspace_repo_id, repo_name, clone_url, discovery_rel_path, default_branch, created_at_ms
                 ) VALUES ('repo-api', 'api', ?1, 'repos/api', 'main', 1)",
                rusqlite::params![api_discovery.to_string_lossy()],
            )?;
            tx.execute(
                "INSERT INTO main.sessions (session_id, title, session_rel_path, created_at_ms, updated_at_ms)
                 VALUES ('task-cow', 'CoW', 'tasks/task-cow', 1, 1),
                        ('task-hl', 'Hardlink', 'tasks/task-hl', 1, 1)",
                [],
            )?;
            Ok(())
        })
        .unwrap();

    let manager = CheckoutManager::new(&ws_db);
    let sel = [fixture.selection("api")];

    let cow_root = fixture.workspace_root.join("sessions/task-cow");
    let cow_out = manager
        .prepare_session_checkouts("task-cow", &cow_root, &sel, true, None)
        .unwrap();
    assert!(cow_out.ready);

    let hl_root = fixture.workspace_root.join("sessions/task-hl");
    let hl_out = manager
        .prepare_session_checkouts("task-hl", &hl_root, &sel, false, None)
        .unwrap();
    assert!(hl_out.ready);

    let expected_origin = run_git(api_discovery, ["remote", "get-url", "origin"]);
    for checkout_dir in [cow_root.join("repos/api"), hl_root.join("repos/api")] {
        assert!(!checkout_dir.join("node_modules").exists());
        assert!(!checkout_dir.join("target").exists());
        assert!(!checkout_dir.join("DISCOVERY_DIRTY.txt").exists());
        assert_eq!(repo_status_porcelain(&checkout_dir).unwrap(), "");
        assert_eq!(
            fs::read_to_string(checkout_dir.join("README.md")).unwrap(),
            "# api\ninitial line\n"
        );
        assert_eq!(
            run_git(&checkout_dir, ["remote", "get-url", "origin"]),
            expected_origin
        );
    }

    // Discovery ignored directories and staged edit remain untouched.
    assert!(nm_dir.join("mod_0.js").is_file());
    assert!(target_dir.join("artifact_0.rlib").is_file());
    assert!(
        repo_status_porcelain(api_discovery)
            .unwrap()
            .contains("M  README.md")
    );

    // Verify The fallback hardlinked immutable objects while isolating mutable HEAD/config.
    let src_head = fs::metadata(api_discovery.join(".git/HEAD")).unwrap().ino();
    let hl_head = fs::metadata(hl_root.join("repos/api/.git/HEAD"))
        .unwrap()
        .ino();
    assert_ne!(src_head, hl_head, "HEAD must be an independent copy");

    let mut found_hardlinked_object = false;
    for entry in fs::read_dir(api_discovery.join(".git/objects")).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.len() == 2 && name_str.bytes().all(|b| b.is_ascii_hexdigit()) {
            for obj in fs::read_dir(entry.path()).unwrap() {
                let obj = obj.unwrap();
                let dst_obj = hl_root
                    .join("repos/api/.git/objects")
                    .join(&name)
                    .join(obj.file_name());
                if dst_obj.is_file()
                    && fs::metadata(obj.path()).unwrap().ino()
                        == fs::metadata(&dst_obj).unwrap().ino()
                {
                    found_hardlinked_object = true;
                    break;
                }
            }
        }
        if found_hardlinked_object {
            break;
        }
    }
    assert!(
        found_hardlinked_object,
        "The fallback must hardlink immutable git objects"
    );
}

#[test]
fn strict_explicit_base_ref_resolution_order_and_invalid_argument() {
    let fixture = MultiRepoFixture::create("strict-ref");
    let repo = &fixture.repos[0].discovery_path;
    let initial_oid = fixture.repos[0].base_oid.clone();

    // Create a remote-only branch `remote-feat` on origin.
    run_git(repo, ["checkout", "-b", "remote-feat"]);
    fs::write(repo.join("remote.txt"), "remote only\n").unwrap();
    run_git(repo, ["add", "remote.txt"]);
    run_git(
        repo,
        ["-c", "commit.gpgsign=false", "commit", "-m", "remote feat"],
    );
    let remote_only_oid = run_git(repo, ["rev-parse", "HEAD"]).trim().to_owned();
    run_git(repo, ["push", "-u", "origin", "remote-feat"]);
    run_git(repo, ["checkout", "main"]);
    run_git(repo, ["branch", "-D", "remote-feat"]);

    // Advance local `main` ahead of `origin/main` to verify local branch takes precedence over origin.
    fs::write(repo.join("local_main.txt"), "local ahead\n").unwrap();
    run_git(repo, ["add", "local_main.txt"]);
    run_git(
        repo,
        [
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "local main ahead",
        ],
    );
    let local_main_oid = run_git(repo, ["rev-parse", "HEAD"]).trim().to_owned();
    assert_ne!(local_main_oid, initial_oid);

    // 1. Exact OID (full & short) and HEAD.
    let (_, oid_full) = resolve_explicit_base_ref(repo, &initial_oid).unwrap();
    assert_eq!(oid_full, initial_oid);
    let (_, oid_short) = resolve_explicit_base_ref(repo, &initial_oid[..8]).unwrap();
    assert_eq!(oid_short, initial_oid);
    let (head_ref, head_oid) = resolve_explicit_base_ref(repo, "HEAD").unwrap();
    assert_eq!(head_ref, "HEAD");
    assert_eq!(head_oid, local_main_oid);

    // 2. Local branch beats origin/<branch>.
    let (local_ref, local_oid) = resolve_explicit_base_ref(repo, "main").unwrap();
    assert_eq!(local_ref, "main");
    assert_eq!(local_oid, local_main_oid);

    // Explicit `origin/main` resolves remote tracking ref.
    let (origin_ref, origin_oid) = resolve_explicit_base_ref(repo, "origin/main").unwrap();
    assert_eq!(origin_ref, "origin/main");
    assert_eq!(origin_oid, initial_oid);

    // 3. Remote-only branch resolves via refs/remotes/origin/<ref>.
    let (rem_ref, rem_oid) = resolve_explicit_base_ref(repo, "remote-feat").unwrap();
    assert_eq!(rem_ref, "origin/remote-feat");
    assert_eq!(rem_oid, remote_only_oid);

    // 4. Unresolvable explicit ref MUST fail with InvalidArgument (never fall back!).
    let missing = resolve_explicit_base_ref(repo, "nonexistent-branch-xyz").unwrap_err();
    assert!(matches!(missing, HostError::InvalidArgument(_)));
    let bad_oid = resolve_explicit_base_ref(repo, "deadbeefdeadbeef").unwrap_err();
    assert!(matches!(bad_oid, HostError::InvalidArgument(_)));

    // Default resolution (no explicit ref) still prefers origin/<default_branch>.
    let (def_ref, def_oid) = resolve_default_base_ref(repo, "main").unwrap();
    assert_eq!(def_ref, "origin/main");
    assert_eq!(def_oid, initial_oid);
}

#[test]
fn post_checkout_hooks_do_not_dirty_materialized_checkouts() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = MultiRepoFixture::create("hooks");
    let api_discovery = &fixture.repos[0].discovery_path;

    // Install an executable post-checkout hook that mutates a tracked file and creates an untracked file.
    let hook_path = api_discovery.join(".git/hooks/post-checkout");
    fs::write(
        &hook_path,
        "#!/bin/sh\necho 'hook dirty mutation' >> README.md\necho 'untracked' > hook-generated.txt\n",
    )
    .unwrap();
    fs::set_permissions(&hook_path, fs::Permissions::from_mode(0o755)).unwrap();

    let host = devcroft_next_host::db::HostDb::open(
        fixture.workspace_root.parent().unwrap().parent().unwrap(),
    )
    .unwrap();
    let ws_db = WorkspaceDb::new(
        std::sync::Arc::new(host),
        "ws-hooks".into(),
        fixture.workspace_root.clone(),
    );
    ws_db
        .with_tx(|tx| {
            tx.execute("INSERT INTO profiles(profile_id,name,created_at_ms,updated_at_ms) VALUES ('prof-1','P',1,1)",[])?;
            tx.execute(
                "INSERT INTO main.workspaces (workspace_id, profile_id, name, created_at_ms, updated_at_ms)
                 VALUES ('ws-hooks', 'prof-1', 'Hooks WS', 1, 1)",
                [],
            )?;
            tx.execute(
                "INSERT INTO main.workspace_repos (
                     workspace_repo_id, repo_name, clone_url, discovery_rel_path, default_branch, created_at_ms
                 ) VALUES ('repo-api', 'api', ?1, 'repos/api', 'main', 1)",
                rusqlite::params![api_discovery.to_string_lossy()],
            )?;
            tx.execute(
                "INSERT INTO main.sessions (session_id, title, session_rel_path, created_at_ms, updated_at_ms)
                 VALUES ('task-cow', 'CoW', 'tasks/task-cow', 1, 1),
                        ('task-hl', 'Hardlink', 'tasks/task-hl', 1, 1),
                        ('task-wt', 'Worktree', 'tasks/task-wt', 1, 1)",
                [],
            )?;
            Ok(())
        })
        .unwrap();

    let manager = CheckoutManager::new(&ws_db);
    let sel = [fixture.selection("api")];
    let cases: [(&str, bool); 2] = [("task-cow", true), ("task-hl", false)];

    for (session_id, strategy) in cases {
        let root = fixture.workspace_root.join("sessions").join(session_id);
        let outcome = manager
            .prepare_session_checkouts(session_id, &root, &sel, strategy, None)
            .unwrap();
        assert!(
            outcome.ready,
            "strategy {} failed",
            if strategy { "cow" } else { "hardlink" }
        );

        let checkout = root.join("repos/api");
        assert_eq!(
            repo_status_porcelain(&checkout).unwrap(),
            "",
            "strategy {} must publish a clean checkout despite post-checkout hook",
            if strategy { "cow" } else { "hardlink" }
        );
        assert_eq!(
            fs::read_to_string(checkout.join("README.md")).unwrap(),
            "# api\ninitial line\n"
        );
        assert!(!checkout.join("hook-generated.txt").exists());
    }
}

#[test]
fn force_added_ignored_files_are_preserved_in_dirty_start_checkpoints() {
    use devcroft_next_host::checkouts::{
        FinalizedCheckpoint, capture_baseline_checkpoint, finalize_checkpoint_on_disk,
    };

    let fixture = MultiRepoFixture::create("force-ignored");
    let repo = &fixture.repos[0].discovery_path;

    // Commit a `.gitignore` that ignores `config.local`.
    fs::write(repo.join(".gitignore"), "config.local\n").unwrap();
    run_git(repo, ["add", ".gitignore"]);
    run_git(
        repo,
        [
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "ignore config.local",
        ],
    );

    // User deliberately stages an ignored file with `git add -f`.
    fs::write(repo.join("config.local"), "token=v1\n").unwrap();
    run_git(repo, ["add", "-f", "config.local"]);

    let baseline = capture_baseline_checkpoint(repo, "att-force-ignored-1").unwrap();
    assert_ne!(
        baseline.before_oid, baseline.before_head_oid,
        "staged ignored file must produce a synthetic dirty-start baseline commit"
    );
    assert_eq!(
        run_git(
            repo,
            ["show", &format!("{}:config.local", baseline.before_ref)]
        )
        .trim(),
        "token=v1"
    );
    // Real `.git/index` must remain completely untouched.
    assert!(
        repo_status_porcelain(repo)
            .unwrap()
            .contains("A  config.local")
    );

    // Untouched repo still finalizes as Unchanged.
    let unchanged = finalize_checkpoint_on_disk(
        repo,
        "att-force-ignored-1",
        &baseline.before_oid,
        &baseline.before_head_oid,
    )
    .unwrap();
    assert!(matches!(unchanged, FinalizedCheckpoint::Unchanged));

    // Modifying the force-added ignored file MUST be captured in `after` (never pruned).
    fs::write(repo.join("config.local"), "token=v2\n").unwrap();
    let modified = finalize_checkpoint_on_disk(
        repo,
        "att-force-ignored-1",
        &baseline.before_oid,
        &baseline.before_head_oid,
    )
    .unwrap();
    let FinalizedCheckpoint::Changed { after_ref, .. } = modified else {
        panic!("expected Changed checkpoint after editing force-added ignored file");
    };
    assert_eq!(
        run_git(repo, ["show", &format!("{after_ref}:config.local")]).trim(),
        "token=v2"
    );
    assert_eq!(
        run_git(
            repo,
            ["diff", "--name-only", &baseline.before_ref, &after_ref]
        )
        .trim(),
        "config.local"
    );

    // Deleting the force-added ignored file on a subsequent attempt MUST also be captured.
    let baseline2 = capture_baseline_checkpoint(repo, "att-force-ignored-2").unwrap();
    fs::remove_file(repo.join("config.local")).unwrap();
    let deleted = finalize_checkpoint_on_disk(
        repo,
        "att-force-ignored-2",
        &baseline2.before_oid,
        &baseline2.before_head_oid,
    )
    .unwrap();
    let FinalizedCheckpoint::Changed {
        after_ref: after_ref2,
        ..
    } = deleted
    else {
        panic!("expected Changed checkpoint after deleting force-added ignored file");
    };
    assert_eq!(
        run_git(
            repo,
            ["diff", "--name-only", &baseline2.before_ref, &after_ref2]
        )
        .trim(),
        "config.local"
    );
}

#[test]
fn assume_unchanged_and_skip_worktree_index_flags_do_not_hide_checkpoint_edits() {
    use devcroft_next_host::checkouts::{
        FinalizedCheckpoint, capture_baseline_checkpoint, finalize_checkpoint_on_disk,
        repo_diff_against_ref,
    };

    let fixture = MultiRepoFixture::create("index-flags");
    // Use `shared` (`repos[2]`), which starts completely clean without `DISCOVERY_DIRTY.txt`.
    let repo = &fixture.repos[2].discovery_path;

    fs::write(repo.join("tracked.txt"), "before\n").unwrap();
    fs::write(repo.join("skip.txt"), "skip-before\n").unwrap();
    fs::write(repo.join("both.txt"), "both-before\n").unwrap();
    run_git(repo, ["add", "tracked.txt", "skip.txt", "both.txt"]);
    run_git(
        repo,
        [
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "seed files for index flags",
        ],
    );
    let base_head = run_git(repo, ["rev-parse", "HEAD"]).trim().to_owned();

    // Mark files with `--assume-unchanged` and `--skip-worktree` in the user's real index.
    run_git(
        repo,
        [
            "update-index",
            "--assume-unchanged",
            "tracked.txt",
            "both.txt",
        ],
    );
    run_git(
        repo,
        ["update-index", "--skip-worktree", "skip.txt", "both.txt"],
    );

    let baseline = capture_baseline_checkpoint(repo, "att-index-flags-1").unwrap();
    assert_eq!(
        baseline.before_oid, baseline.before_head_oid,
        "clean repo with only index flags set should reuse HEAD as baseline"
    );

    // Edit all three flagged tracked files in the working tree.
    fs::write(repo.join("tracked.txt"), "after\n").unwrap();
    fs::write(repo.join("skip.txt"), "skip-after\n").unwrap();
    fs::write(repo.join("both.txt"), "both-after\n").unwrap();

    let finalized = finalize_checkpoint_on_disk(
        repo,
        "att-index-flags-1",
        &baseline.before_oid,
        &baseline.before_head_oid,
    )
    .unwrap();
    let FinalizedCheckpoint::Changed { after_ref, .. } = finalized else {
        panic!("expected Changed checkpoint when assume-unchanged/skip-worktree files are edited");
    };

    let diff_names: Vec<String> = run_git(
        repo,
        ["diff", "--name-only", &baseline.before_ref, &after_ref],
    )
    .lines()
    .map(str::trim)
    .filter(|l| !l.is_empty())
    .map(str::to_owned)
    .collect();
    assert_eq!(diff_names, vec!["both.txt", "skip.txt", "tracked.txt"]);
    assert_eq!(
        run_git(repo, ["show", &format!("{after_ref}:tracked.txt")]).trim(),
        "after"
    );
    assert_eq!(
        run_git(repo, ["show", &format!("{after_ref}:skip.txt")]).trim(),
        "skip-after"
    );
    assert_eq!(
        run_git(repo, ["show", &format!("{after_ref}:both.txt")]).trim(),
        "both-after"
    );

    // `repo_diff_against_ref` must also observe edits to flagged tracked files.
    let base_diff = repo_diff_against_ref(repo, &base_head).unwrap();
    assert!(base_diff.contains("+after"));
    assert!(base_diff.contains("+skip-after"));
    assert!(base_diff.contains("+both-after"));

    // User's real `.git/index` flags MUST remain completely untouched.
    let ls_flags = run_git(repo, ["ls-files", "-v"]);
    assert!(
        ls_flags.lines().any(|l| l == "h tracked.txt"),
        "expected assume-unchanged flag preserved in user index: {ls_flags}"
    );
    assert!(
        ls_flags.lines().any(|l| l == "S skip.txt"),
        "expected skip-worktree flag preserved in user index: {ls_flags}"
    );
    assert!(
        ls_flags.lines().any(|l| l == "s both.txt"),
        "expected combined flags preserved in user index: {ls_flags}"
    );
}

#[test]
fn review_snapshot_binds_worktree_and_sanitizes_absolute_core_worktree_config() {
    let temp = tempfile::tempdir().unwrap();
    let canonical_repo = temp.path().join("canonical/api");
    fs::create_dir_all(&canonical_repo).unwrap();

    run_git(&canonical_repo, ["init", "-b", "main"]);
    run_git(&canonical_repo, ["config", "user.name", "Test"]);
    run_git(
        &canonical_repo,
        ["config", "user.email", "test@example.com"],
    );
    fs::write(canonical_repo.join("tracked.txt"), "v1-pinned\n").unwrap();
    fs::write(canonical_repo.join("keep.txt"), "pinned-keep\n").unwrap();
    run_git(&canonical_repo, ["add", "."]);
    run_git(
        &canonical_repo,
        ["-c", "commit.gpgsign=false", "commit", "-m", "initial"],
    );
    let pinned_oid = run_git(&canonical_repo, ["rev-parse", "HEAD"])
        .trim()
        .to_owned();

    // Configure an absolute `core.worktree`, an external `include.path` also setting
    // `core.worktree`, and an external `core.hooksPath` in canonical `.git/config`.
    let canonical_abs = canonical_repo.canonicalize().unwrap();
    let extra_cfg = temp.path().join("external-worktree.gitconfig");
    fs::write(
        &extra_cfg,
        format!("[core]\n\tworktree = {}\n", canonical_abs.display()),
    )
    .unwrap();
    let bad_hooks = temp.path().join("bad-hooks");
    fs::create_dir_all(&bad_hooks).unwrap();
    run_git(
        &canonical_repo,
        ["config", "core.worktree", &canonical_abs.to_string_lossy()],
    );
    run_git(
        &canonical_repo,
        ["config", "include.path", &extra_cfg.to_string_lossy()],
    );
    run_git(
        &canonical_repo,
        ["config", "core.hooksPath", &bad_hooks.to_string_lossy()],
    );

    // Simulate active in-progress implementation edits in the canonical checkout!
    fs::write(
        canonical_repo.join("tracked.txt"),
        "in-progress-canonical-edit\n",
    )
    .unwrap();
    fs::write(
        canonical_repo.join("wip_untracked.txt"),
        "must-survive-snapshot\n",
    )
    .unwrap();

    let snapshot_dir = temp.path().join("task-1/review-snapshots/conv-review-1");
    materialize_review_snapshot(
        &snapshot_dir,
        &[ReviewSnapshotRepoSpec {
            workspace_repo_id: "repo-api".to_owned(),
            repo_name: "api".to_owned(),
            canonical_path: canonical_repo.clone(),
            pinned_oid: pinned_oid.clone(),
        }],
    )
    .unwrap();

    // 1. Canonical implementation edits MUST survive completely untouched!
    assert_eq!(
        fs::read_to_string(canonical_repo.join("tracked.txt")).unwrap(),
        "in-progress-canonical-edit\n",
        "snapshot checkout must NEVER overwrite canonical files via copied core.worktree"
    );
    assert_eq!(
        fs::read_to_string(canonical_repo.join("wip_untracked.txt")).unwrap(),
        "must-survive-snapshot\n"
    );

    // 2. Pinned files MUST appear inside the snapshot directory!
    let snap_repo = snapshot_dir.join("api");
    assert_eq!(
        fs::read_to_string(snap_repo.join("tracked.txt")).unwrap(),
        "v1-pinned\n"
    );
    assert_eq!(
        fs::read_to_string(snap_repo.join("keep.txt")).unwrap(),
        "pinned-keep\n"
    );
    assert!(!snap_repo.join("wip_untracked.txt").exists());

    // 3. Subsequent plain Git commands inside the snapshot MUST stay bound to the snapshot
    //    (sanitized config has no `core.worktree`, `core.hooksPath`, or `include.path`)!
    let snap_toplevel = PathBuf::from(
        run_git(&snap_repo, ["rev-parse", "--show-toplevel"])
            .trim()
            .to_owned(),
    )
    .canonicalize()
    .unwrap();
    assert_eq!(snap_toplevel, snap_repo.canonicalize().unwrap());
    assert!(
        repo_status_porcelain(&snap_repo).unwrap().trim().is_empty(),
        "sanitized snapshot worktree must report clean git status"
    );
    for forbidden_key in ["core.worktree", "core.hooksPath", "include.path"] {
        let out = Command::new("git")
            .arg("-C")
            .arg(&snap_repo)
            .args(["config", "--local", "--get-all", forbidden_key])
            .output()
            .unwrap();
        assert!(
            !out.status.success(),
            "cloned snapshot config must strip '{forbidden_key}', got: {}",
            String::from_utf8_lossy(&out.stdout)
        );
    }
}

#[test]
fn review_snapshot_sanitizes_worktree_config_and_disables_worktree_extension() {
    let temp = tempfile::tempdir().unwrap();
    let canonical_repo = temp.path().join("canonical/api");
    fs::create_dir_all(&canonical_repo).unwrap();

    run_git(&canonical_repo, ["init", "-b", "main"]);
    run_git(&canonical_repo, ["config", "user.name", "Test"]);
    run_git(
        &canonical_repo,
        ["config", "user.email", "test@example.com"],
    );
    fs::write(canonical_repo.join("tracked.txt"), "v1-pinned\n").unwrap();
    run_git(&canonical_repo, ["add", "."]);
    run_git(
        &canonical_repo,
        ["-c", "commit.gpgsign=false", "commit", "-m", "initial"],
    );
    let pinned_oid = run_git(&canonical_repo, ["rev-parse", "HEAD"])
        .trim()
        .to_owned();

    // Put the worktree-redirecting settings strictly inside `.git/config.worktree` enabled by
    // `extensions.worktreeConfig = true` (leaving `.git/config` free of `core.worktree`).
    let canonical_abs = canonical_repo.canonicalize().unwrap();
    let extra_cfg = temp.path().join("worktree-include.gitconfig");
    fs::write(
        &extra_cfg,
        format!("[core]\n\tworktree = {}\n", canonical_abs.display()),
    )
    .unwrap();
    run_git(
        &canonical_repo,
        ["config", "extensions.worktreeConfig", "true"],
    );
    run_git(
        &canonical_repo,
        [
            "config",
            "--worktree",
            "core.worktree",
            &canonical_abs.to_string_lossy(),
        ],
    );
    run_git(
        &canonical_repo,
        [
            "config",
            "--worktree",
            "include.path",
            &extra_cfg.to_string_lossy(),
        ],
    );
    assert!(canonical_repo.join(".git/config.worktree").is_file());

    // Simulate active in-progress edits in the canonical checkout.
    fs::write(canonical_repo.join("tracked.txt"), "canonical-wip\n").unwrap();
    fs::write(canonical_repo.join("wip.txt"), "stay-canonical\n").unwrap();

    let snapshot_dir = temp
        .path()
        .join("task-wt-cfg/review-snapshots/conv-review-wt");
    materialize_review_snapshot(
        &snapshot_dir,
        &[ReviewSnapshotRepoSpec {
            workspace_repo_id: "repo-api".to_owned(),
            repo_name: "api".to_owned(),
            canonical_path: canonical_repo.clone(),
            pinned_oid,
        }],
    )
    .unwrap();

    // Canonical checkout edits survive untouched.
    assert_eq!(
        fs::read_to_string(canonical_repo.join("tracked.txt")).unwrap(),
        "canonical-wip\n"
    );
    assert_eq!(
        fs::read_to_string(canonical_repo.join("wip.txt")).unwrap(),
        "stay-canonical\n"
    );

    // Snapshot has pinned content, no `.git/config.worktree`, no `extensions.worktreeConfig`,
    // and plain `git` resolves strictly to the snapshot worktree.
    let snap_repo = snapshot_dir.join("api");
    assert_eq!(
        fs::read_to_string(snap_repo.join("tracked.txt")).unwrap(),
        "v1-pinned\n"
    );
    assert!(!snap_repo.join("wip.txt").exists());
    assert!(
        !snap_repo.join(".git/config.worktree").exists(),
        "cloned snapshot must not inherit .git/config.worktree"
    );
    let snap_toplevel = PathBuf::from(
        run_git(&snap_repo, ["rev-parse", "--show-toplevel"])
            .trim()
            .to_owned(),
    )
    .canonicalize()
    .unwrap();
    assert_eq!(snap_toplevel, snap_repo.canonicalize().unwrap());
    assert!(repo_status_porcelain(&snap_repo).unwrap().trim().is_empty());

    let ext_out = Command::new("git")
        .arg("-C")
        .arg(&snap_repo)
        .args([
            "config",
            "--local",
            "--get-all",
            "extensions.worktreeConfig",
        ])
        .output()
        .unwrap();
    assert!(
        !ext_out.status.success(),
        "cloned snapshot must unset extensions.worktreeConfig, got: {}",
        String::from_utf8_lossy(&ext_out.stdout)
    );
}

#[test]
fn review_snapshot_disables_sparse_checkout_and_pins_full_tree() {
    use devcroft_next_host::checkouts::pin_idle_repo_for_review;

    let temp = tempfile::tempdir().unwrap();
    let canonical_repo = temp.path().join("canonical/api");
    fs::create_dir_all(canonical_repo.join("visible")).unwrap();
    fs::create_dir_all(canonical_repo.join("excluded")).unwrap();

    run_git(&canonical_repo, ["init", "-b", "main"]);
    run_git(&canonical_repo, ["config", "user.name", "Test"]);
    run_git(
        &canonical_repo,
        ["config", "user.email", "test@example.com"],
    );
    fs::write(canonical_repo.join("visible/a.txt"), "visible-v1\n").unwrap();
    fs::write(canonical_repo.join("excluded/b.txt"), "excluded-v1\n").unwrap();
    run_git(&canonical_repo, ["add", "."]);
    run_git(
        &canonical_repo,
        ["-c", "commit.gpgsign=false", "commit", "-m", "initial"],
    );
    let head_oid = run_git(&canonical_repo, ["rev-parse", "HEAD"])
        .trim()
        .to_owned();

    // Enable sparse checkout in canonical repo so `excluded/b.txt` is omitted on disk.
    run_git(&canonical_repo, ["sparse-checkout", "set", "visible"]);
    assert!(canonical_repo.join("visible/a.txt").is_file());
    assert!(!canonical_repo.join("excluded/b.txt").exists());
    assert!(canonical_repo.join(".git/info/sparse-checkout").is_file());

    // 1. Pinning a clean sparse-checkout repo must pin `HEAD` without treating sparse-excluded
    //    files as deleted, and materializing the snapshot must restore the full tracked tree.
    let clean_pin = pin_idle_repo_for_review(
        &canonical_repo,
        "conv-sparse-clean",
        "api",
        &head_oid,
        |_| Ok(false),
    )
    .unwrap();
    assert!(
        !clean_pin.dirty,
        "clean sparse checkout must not appear dirty"
    );
    assert_eq!(clean_pin.pin_source, "head");
    assert_eq!(clean_pin.pinned_oid, head_oid);

    let clean_snapshot_dir = temp
        .path()
        .join("task-sparse/review-snapshots/conv-sparse-clean");
    materialize_review_snapshot(
        &clean_snapshot_dir,
        &[ReviewSnapshotRepoSpec {
            workspace_repo_id: "repo-api".to_owned(),
            repo_name: "api".to_owned(),
            canonical_path: canonical_repo.clone(),
            pinned_oid: clean_pin.pinned_oid.clone(),
        }],
    )
    .unwrap();

    let clean_snap_repo = clean_snapshot_dir.join("api");
    assert_eq!(
        fs::read_to_string(clean_snap_repo.join("visible/a.txt")).unwrap(),
        "visible-v1\n"
    );
    assert_eq!(
        fs::read_to_string(clean_snap_repo.join("excluded/b.txt")).unwrap(),
        "excluded-v1\n",
        "review snapshot must materialize tracked files omitted by canonical sparse checkout"
    );
    assert!(!clean_snap_repo.join(".git/info/sparse-checkout").exists());
    assert!(!clean_snap_repo.join(".git/config.worktree").exists());
    assert_eq!(
        run_git(
            &clean_snap_repo,
            [
                "config",
                "--local",
                "--bool",
                "--get",
                "core.sparseCheckout"
            ]
        )
        .trim(),
        "false"
    );
    for forbidden_key in ["core.sparseCheckoutCone", "extensions.worktreeConfig"] {
        let out = Command::new("git")
            .arg("-C")
            .arg(&clean_snap_repo)
            .args(["config", "--local", "--get-all", forbidden_key])
            .output()
            .unwrap();
        assert!(
            !out.status.success(),
            "cloned snapshot must strip '{forbidden_key}', got: {}",
            String::from_utf8_lossy(&out.stdout)
        );
    }
    let clean_snap_toplevel = PathBuf::from(
        run_git(&clean_snap_repo, ["rev-parse", "--show-toplevel"])
            .trim()
            .to_owned(),
    )
    .canonicalize()
    .unwrap();
    assert_eq!(clean_snap_toplevel, clean_snap_repo.canonicalize().unwrap());
    assert!(
        repo_status_porcelain(&clean_snap_repo)
            .unwrap()
            .trim()
            .is_empty()
    );

    // 2. Editing a visible file in the sparse-checkout canonical repo and pinning must preserve
    //    both the dirty edit to `visible/a.txt` AND the untouched sparse-excluded `excluded/b.txt`.
    fs::write(canonical_repo.join("visible/a.txt"), "visible-v2-dirty\n").unwrap();
    let dirty_pin = pin_idle_repo_for_review(
        &canonical_repo,
        "conv-sparse-dirty",
        "api",
        &head_oid,
        |_| Ok(false),
    )
    .unwrap();
    assert!(dirty_pin.dirty);
    assert_eq!(dirty_pin.pin_source, "worktree_snapshot");

    let dirty_snapshot_dir = temp
        .path()
        .join("task-sparse/review-snapshots/conv-sparse-dirty");
    materialize_review_snapshot(
        &dirty_snapshot_dir,
        &[ReviewSnapshotRepoSpec {
            workspace_repo_id: "repo-api".to_owned(),
            repo_name: "api".to_owned(),
            canonical_path: canonical_repo.clone(),
            pinned_oid: dirty_pin.pinned_oid,
        }],
    )
    .unwrap();

    let dirty_snap_repo = dirty_snapshot_dir.join("api");
    assert_eq!(
        fs::read_to_string(dirty_snap_repo.join("visible/a.txt")).unwrap(),
        "visible-v2-dirty\n"
    );
    assert_eq!(
        fs::read_to_string(dirty_snap_repo.join("excluded/b.txt")).unwrap(),
        "excluded-v1\n",
        "dirty pin of a sparse checkout must preserve excluded tracked files"
    );
    assert!(
        repo_status_porcelain(&dirty_snap_repo)
            .unwrap()
            .trim()
            .is_empty()
    );

    // Canonical sparse checkout remains undisturbed.
    assert!(!canonical_repo.join("excluded/b.txt").exists());
    assert_eq!(
        fs::read_to_string(canonical_repo.join("visible/a.txt")).unwrap(),
        "visible-v2-dirty\n"
    );
}

#[test]
fn review_snapshot_captures_outside_cone_modified_and_untracked_files_in_sparse_and_sparse_index_repos()
 {
    use devcroft_next_host::checkouts::{compute_repo_diff_uncommitted, pin_idle_repo_for_review};

    for (label, sparse_index) in [("sparse", false), ("sparse-index", true)] {
        let temp = tempfile::tempdir().unwrap();
        let canonical_repo = temp.path().join(format!("canonical/{label}"));
        fs::create_dir_all(canonical_repo.join("visible")).unwrap();
        fs::create_dir_all(canonical_repo.join("excluded")).unwrap();

        run_git(&canonical_repo, ["init", "-b", "main"]);
        run_git(&canonical_repo, ["config", "user.name", "Test"]);
        run_git(
            &canonical_repo,
            ["config", "user.email", "test@example.com"],
        );
        fs::write(canonical_repo.join("visible/a.txt"), "visible-v1\n").unwrap();
        fs::write(canonical_repo.join("excluded/b.txt"), "excluded-b-v1\n").unwrap();
        fs::write(canonical_repo.join("excluded/c.txt"), "excluded-c-v1\n").unwrap();
        run_git(&canonical_repo, ["add", "."]);
        run_git(
            &canonical_repo,
            ["-c", "commit.gpgsign=false", "commit", "-m", "initial"],
        );
        let head_oid = run_git(&canonical_repo, ["rev-parse", "HEAD"])
            .trim()
            .to_owned();

        if sparse_index {
            run_git(
                &canonical_repo,
                ["sparse-checkout", "init", "--cone", "--sparse-index"],
            );
        }
        run_git(&canonical_repo, ["sparse-checkout", "set", "visible"]);
        assert!(canonical_repo.join("visible/a.txt").is_file());
        assert!(!canonical_repo.join("excluded/b.txt").exists());
        assert!(!canonical_repo.join("excluded/c.txt").exists());

        let index_before = fs::read(canonical_repo.join(".git/index")).unwrap();

        // 1. Manually materialize and modify a tracked file outside the sparse cone while
        //    leaving sibling omitted file `excluded/c.txt` absent on disk.
        fs::create_dir_all(canonical_repo.join("excluded")).unwrap();
        fs::write(
            canonical_repo.join("excluded/b.txt"),
            "excluded-b-outside-cone-edit\n",
        )
        .unwrap();

        let mod_pin = pin_idle_repo_for_review(
            &canonical_repo,
            &format!("conv-{label}-mod"),
            "api",
            &head_oid,
            |_| Ok(false),
        )
        .unwrap();
        assert!(
            mod_pin.dirty,
            "{label}: modified tracked file outside sparse cone must be detected as dirty"
        );
        assert_eq!(mod_pin.pin_source, "worktree_snapshot");
        assert_ne!(mod_pin.pinned_oid, head_oid);

        let mod_diff = compute_repo_diff_uncommitted(&canonical_repo).unwrap();
        assert!(mod_diff.dirty);
        assert!(
            mod_diff
                .unified_patch
                .contains("excluded-b-outside-cone-edit")
        );
        assert!(!mod_diff.unified_patch.contains("excluded/c.txt"));

        let mod_snap_dir = temp
            .path()
            .join(format!("task-{label}/review-snapshots/conv-{label}-mod"));
        materialize_review_snapshot(
            &mod_snap_dir,
            &[ReviewSnapshotRepoSpec {
                workspace_repo_id: "repo-api".to_owned(),
                repo_name: "api".to_owned(),
                canonical_path: canonical_repo.clone(),
                pinned_oid: mod_pin.pinned_oid,
            }],
        )
        .unwrap();
        let mod_snap_repo = mod_snap_dir.join("api");
        assert_eq!(
            fs::read_to_string(mod_snap_repo.join("visible/a.txt")).unwrap(),
            "visible-v1\n"
        );
        assert_eq!(
            fs::read_to_string(mod_snap_repo.join("excluded/b.txt")).unwrap(),
            "excluded-b-outside-cone-edit\n",
            "{label}: snapshot must contain outside-cone tracked modification"
        );
        assert_eq!(
            fs::read_to_string(mod_snap_repo.join("excluded/c.txt")).unwrap(),
            "excluded-c-v1\n",
            "{label}: omitted sibling tracked file must survive outside-cone pin"
        );
        assert!(
            repo_status_porcelain(&mod_snap_repo)
                .unwrap()
                .trim()
                .is_empty()
        );

        // Canonical `.git/index` and sparse working tree must remain untouched.
        assert_eq!(
            fs::read(canonical_repo.join(".git/index")).unwrap(),
            index_before,
            "{label}: canonical .git/index must remain byte-for-byte unchanged"
        );
        assert!(!canonical_repo.join("excluded/c.txt").exists());
        assert_eq!(
            fs::read_to_string(canonical_repo.join("excluded/b.txt")).unwrap(),
            "excluded-b-outside-cone-edit\n"
        );

        // 2. Remove the modified file and create a nonignored untracked file outside the cone
        //    (both `excluded/b.txt` and `excluded/c.txt` absent on disk).
        fs::remove_file(canonical_repo.join("excluded/b.txt")).unwrap();
        fs::write(
            canonical_repo.join("excluded/new.txt"),
            "outside-cone-untracked\n",
        )
        .unwrap();

        let untracked_pin = pin_idle_repo_for_review(
            &canonical_repo,
            &format!("conv-{label}-untracked"),
            "api",
            &head_oid,
            |_| Ok(false),
        )
        .unwrap();
        assert!(
            untracked_pin.dirty,
            "{label}: untracked file outside sparse cone must be detected as dirty"
        );
        assert_eq!(untracked_pin.pin_source, "worktree_snapshot");
        assert_ne!(untracked_pin.pinned_oid, head_oid);

        let untracked_diff = compute_repo_diff_uncommitted(&canonical_repo).unwrap();
        assert!(untracked_diff.dirty);
        assert!(
            untracked_diff
                .unified_patch
                .contains("outside-cone-untracked")
        );
        assert!(!untracked_diff.unified_patch.contains("excluded/b.txt"));
        assert!(!untracked_diff.unified_patch.contains("excluded/c.txt"));

        let untracked_snap_dir = temp.path().join(format!(
            "task-{label}/review-snapshots/conv-{label}-untracked"
        ));
        materialize_review_snapshot(
            &untracked_snap_dir,
            &[ReviewSnapshotRepoSpec {
                workspace_repo_id: "repo-api".to_owned(),
                repo_name: "api".to_owned(),
                canonical_path: canonical_repo.clone(),
                pinned_oid: untracked_pin.pinned_oid,
            }],
        )
        .unwrap();
        let untracked_snap_repo = untracked_snap_dir.join("api");
        assert_eq!(
            fs::read_to_string(untracked_snap_repo.join("visible/a.txt")).unwrap(),
            "visible-v1\n"
        );
        assert_eq!(
            fs::read_to_string(untracked_snap_repo.join("excluded/new.txt")).unwrap(),
            "outside-cone-untracked\n",
            "{label}: snapshot must contain nonignored untracked file outside sparse cone"
        );
        assert_eq!(
            fs::read_to_string(untracked_snap_repo.join("excluded/b.txt")).unwrap(),
            "excluded-b-v1\n",
            "{label}: omitted tracked file excluded/b.txt must survive untracked outside-cone pin"
        );
        assert_eq!(
            fs::read_to_string(untracked_snap_repo.join("excluded/c.txt")).unwrap(),
            "excluded-c-v1\n",
            "{label}: omitted tracked file excluded/c.txt must survive untracked outside-cone pin"
        );
        assert!(
            repo_status_porcelain(&untracked_snap_repo)
                .unwrap()
                .trim()
                .is_empty()
        );

        // Canonical `.git/index` and sparse working tree must remain untouched.
        assert_eq!(
            fs::read(canonical_repo.join(".git/index")).unwrap(),
            index_before,
            "{label}: canonical .git/index must remain byte-for-byte unchanged after untracked pin"
        );
        assert!(!canonical_repo.join("excluded/b.txt").exists());
        assert!(!canonical_repo.join("excluded/c.txt").exists());
        assert_eq!(
            fs::read_to_string(canonical_repo.join("excluded/new.txt")).unwrap(),
            "outside-cone-untracked\n"
        );
    }
}

fn collect_git_object_files(repo_path: &Path) -> BTreeSet<PathBuf> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeSet<PathBuf>) {
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(root, &path, out);
                } else if let Ok(rel) = path.strip_prefix(root) {
                    out.insert(rel.to_path_buf());
                }
            }
        }
    }
    let objects_dir = repo_path.join(".git/objects");
    let mut out = BTreeSet::new();
    walk(&objects_dir, &objects_dir, &mut out);
    out
}

#[test]
fn compute_repo_stat_against_base_does_not_write_git_objects() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    run_git(&repo, ["init", "--initial-branch=main"]);
    fs::write(repo.join("tracked.txt"), "line1\nline2\n").unwrap();
    run_git(&repo, ["add", "tracked.txt"]);
    run_git(
        &repo,
        [
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "initial",
        ],
    );
    let base_oid = repo_head_oid(&repo).unwrap();

    // Modified tracked file (+2, -1), 3-line untracked text file (+3), untracked binary file (+0).
    fs::write(repo.join("tracked.txt"), "line1\nline2-edited\nline3\n").unwrap();
    fs::write(repo.join("untracked.txt"), "u1\nu2\nu3\n").unwrap();
    fs::write(
        repo.join("untracked.bin"),
        [0x89, b'P', b'N', b'G', 0x00, b'\n', b'x'],
    )
    .unwrap();

    let objects_before = collect_git_object_files(&repo);
    let index_before = fs::read(repo.join(".git/index")).unwrap();

    let stat = compute_repo_stat_against_base(&repo, &base_oid).unwrap();
    assert_eq!(stat.head_oid, base_oid);
    assert_eq!(stat.lines_added, 5);
    assert_eq!(stat.lines_deleted, 1);
    assert!(stat.dirty);
    assert!(stat.has_diff);
    assert_eq!(
        collect_git_object_files(&repo),
        objects_before,
        "compute_repo_stat_against_base must not write loose objects into .git/objects"
    );
    assert_eq!(
        fs::read(repo.join(".git/index")).unwrap(),
        index_before,
        "compute_repo_stat_against_base must not mutate .git/index"
    );

    // Staged + opposing unstaged edit: worktree matches base_oid while index diverges.
    fs::remove_file(repo.join("untracked.txt")).unwrap();
    fs::remove_file(repo.join("untracked.bin")).unwrap();
    fs::write(repo.join("tracked.txt"), "line1\nstaged-change\n").unwrap();
    run_git(&repo, ["add", "tracked.txt"]);
    fs::write(repo.join("tracked.txt"), "line1\nline2\n").unwrap();

    let objects_after_stage = collect_git_object_files(&repo);
    let opposing_stat = compute_repo_stat_against_base(&repo, &base_oid).unwrap();
    assert_eq!(opposing_stat.head_oid, base_oid);
    assert_eq!(opposing_stat.lines_added, 1);
    assert_eq!(opposing_stat.lines_deleted, 1);
    assert!(opposing_stat.dirty);
    assert!(opposing_stat.has_diff);
    assert_eq!(
        collect_git_object_files(&repo),
        objects_after_stage,
        "staged + opposing unstaged stat check must not write loose objects into .git/objects"
    );
}

#[test]
fn repo_has_uncommitted_changes_detects_untracked_and_modified() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    run_git(&repo, ["init", "--initial-branch=main"]);
    fs::write(repo.join("README.md"), "hello\n").unwrap();
    run_git(&repo, ["add", "README.md"]);
    run_git(
        &repo,
        [
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "initial",
        ],
    );

    assert!(!repo_has_uncommitted_changes(&repo).unwrap());

    // Nested untracked file inside a subdirectory (must be detected under --untracked-files=normal).
    fs::create_dir_all(repo.join("nested/sub")).unwrap();
    fs::write(repo.join("nested/sub/new.txt"), "untracked\n").unwrap();
    assert!(repo_has_uncommitted_changes(&repo).unwrap());

    fs::remove_dir_all(repo.join("nested")).unwrap();
    assert!(!repo_has_uncommitted_changes(&repo).unwrap());

    // Modified tracked file.
    fs::write(repo.join("README.md"), "hello modified\n").unwrap();
    assert!(repo_has_uncommitted_changes(&repo).unwrap());
}

#[test]
fn stacked_branch_diff_uses_base_branch_not_main() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    run_git(&repo, ["init", "--initial-branch=main"]);
    run_git(&repo, ["config", "user.name", "Test"]);
    run_git(&repo, ["config", "user.email", "test@example.com"]);
    run_git(&repo, ["config", "commit.gpgsign", "false"]);

    fs::write(repo.join("base.txt"), "main\n").unwrap();
    run_git(&repo, ["add", "."]);
    run_git(&repo, ["commit", "-m", "main commit"]);
    let main_oid = repo_head_oid(&repo).unwrap();

    // First PR branch stacked on main.
    run_git(&repo, ["checkout", "-b", "feat/part-1"]);
    fs::write(repo.join("part1.txt"), "part 1 change\n").unwrap();
    run_git(&repo, ["add", "."]);
    run_git(&repo, ["commit", "-m", "part 1"]);
    let part1_oid = repo_head_oid(&repo).unwrap();

    // Second PR branch stacked on feat/part-1.
    run_git(&repo, ["checkout", "-b", "feat/part-2"]);
    fs::write(repo.join("part2.txt"), "part 2 change\n").unwrap();
    run_git(&repo, ["add", "."]);
    run_git(&repo, ["commit", "-m", "part 2"]);

    assert_eq!(repo_current_branch(&repo).as_deref(), Some("feat/part-2"));
    let branches = list_local_branches(&repo);
    assert!(branches.contains(&"main".to_owned()));
    assert!(branches.contains(&"feat/part-1".to_owned()));
    assert!(branches.contains(&"feat/part-2".to_owned()));

    // Effective base against feat/part-1 must resolve to part1_oid (not main_oid).
    let effective_base = resolve_effective_base_oid(&repo, "feat/part-1", &main_oid);
    assert_eq!(effective_base, part1_oid);

    let diff = compute_repo_diff_against_base(&repo, &effective_base).unwrap();
    assert!(diff.unified_patch.contains("part2.txt"));
    assert!(!diff.unified_patch.contains("part1.txt"));
    assert_eq!(diff.lines_added, 1);
    assert_eq!(diff.lines_deleted, 0);
}

#[test]
fn branch_and_tag_name_collision_returns_clean_branch_name() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    run_git(&repo, ["init", "--initial-branch=main"]);
    run_git(&repo, ["config", "user.name", "Test"]);
    run_git(&repo, ["config", "user.email", "test@example.com"]);
    run_git(&repo, ["config", "commit.gpgsign", "false"]);

    fs::write(repo.join("a.txt"), "init\n").unwrap();
    run_git(&repo, ["add", "."]);
    run_git(&repo, ["commit", "-m", "init"]);

    // Create a branch and tag with the exact same name `part`.
    run_git(&repo, ["checkout", "-b", "part"]);
    run_git(&repo, ["-c", "tag.gpgSign=false", "tag", "part"]);

    assert_eq!(
        inspect_repo_current_branch(&repo).unwrap(),
        RepoBranchState::Branch("part".to_owned())
    );
    assert_eq!(repo_current_branch(&repo).as_deref(), Some("part"));
    let branches = list_local_branches(&repo);
    assert!(branches.contains(&"part".to_owned()));
    assert!(!branches.iter().any(|b| b == "heads/part"));

    let head = inspect_repo_head(&repo).unwrap();
    assert!(!head.detached);
    assert_eq!(head.ref_name, "part");
}

#[test]
fn detached_head_distinguished_from_git_errors() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    run_git(&repo, ["init", "--initial-branch=main"]);
    run_git(&repo, ["config", "user.name", "Test"]);
    run_git(&repo, ["config", "user.email", "test@example.com"]);
    run_git(&repo, ["config", "commit.gpgsign", "false"]);

    fs::write(repo.join("a.txt"), "init\n").unwrap();
    run_git(&repo, ["add", "."]);
    run_git(&repo, ["commit", "-m", "init"]);

    run_git(&repo, ["checkout", "--detach", "HEAD"]);
    assert_eq!(
        inspect_repo_current_branch(&repo).unwrap(),
        RepoBranchState::Detached
    );
    assert_eq!(repo_current_branch(&repo), None);

    let not_a_repo = temp.path().join("plain-dir");
    fs::create_dir_all(&not_a_repo).unwrap();
    assert!(inspect_repo_current_branch(&not_a_repo).is_err());
    assert_eq!(repo_current_branch(&not_a_repo), None);
}

#[test]
fn resolve_base_branch_ref_rejects_revision_expressions_and_preserves_remote() {
    let temp = tempfile::tempdir().unwrap();
    let bare = temp.path().join("origin.git");
    fs::create_dir_all(&bare).unwrap();
    run_git(&bare, ["init", "--bare", "--initial-branch=main"]);

    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    run_git(&repo, ["init", "--initial-branch=main"]);
    run_git(&repo, ["config", "user.name", "Test"]);
    run_git(&repo, ["config", "user.email", "test@example.com"]);
    run_git(&repo, ["config", "commit.gpgsign", "false"]);

    fs::write(repo.join("a.txt"), "v1\n").unwrap();
    run_git(&repo, ["add", "."]);
    run_git(&repo, ["commit", "-m", "v1"]);
    let v1_oid = repo_head_oid(&repo).unwrap();
    run_git(&repo, ["remote", "add", "origin", &bare.to_string_lossy()]);
    run_git(&repo, ["push", "-u", "origin", "main"]);
    run_git(&repo, ["-c", "tag.gpgSign=false", "tag", "v1"]);

    // Advance local main ahead of origin/main.
    fs::write(repo.join("a.txt"), "v2\n").unwrap();
    run_git(&repo, ["add", "."]);
    run_git(&repo, ["commit", "-m", "v2"]);
    let v2_oid = repo_head_oid(&repo).unwrap();

    // Reject revision expressions, raw OIDs, HEAD, tags, and flags.
    for bad in [
        "main~1",
        "main^",
        "HEAD",
        &v1_oid,
        "refs/tags/v1",
        "-main",
        "",
    ] {
        assert!(
            matches!(
                resolve_base_branch_ref(&repo, bad),
                Err(HostError::InvalidArgument(_))
            ),
            "expected '{bad}' to be rejected"
        );
    }

    // Remote ref preserves origin/main and resolves to origin/main (v1), not local main (v2).
    let remote = resolve_base_branch_ref(&repo, "origin/main").unwrap();
    assert_eq!(remote.base_ref, "origin/main");
    assert_eq!(remote.full_ref, "refs/remotes/origin/main");
    assert_eq!(remote.oid, v1_oid);

    let full_remote = resolve_base_branch_ref(&repo, "refs/remotes/origin/main").unwrap();
    assert_eq!(full_remote.base_ref, "origin/main");
    assert_eq!(full_remote.oid, v1_oid);

    // Local ref resolves to local main (v2).
    let local = resolve_base_branch_ref(&repo, "main").unwrap();
    assert_eq!(local.base_ref, "main");
    assert_eq!(local.full_ref, "refs/heads/main");
    assert_eq!(local.oid, v2_oid);

    let full_local = resolve_base_branch_ref(&repo, "refs/heads/main").unwrap();
    assert_eq!(full_local.base_ref, "main");
    assert_eq!(full_local.oid, v2_oid);
}

#[test]
fn stacked_branch_divergent_parent_and_deleted_ref_fallback() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    run_git(&repo, ["init", "--initial-branch=main"]);
    run_git(&repo, ["config", "user.name", "Test"]);
    run_git(&repo, ["config", "user.email", "test@example.com"]);
    run_git(&repo, ["config", "commit.gpgsign", "false"]);

    fs::write(repo.join("base.txt"), "main\n").unwrap();
    run_git(&repo, ["add", "."]);
    run_git(&repo, ["commit", "-m", "main"]);
    let main_oid = repo_head_oid(&repo).unwrap();

    // Parent branch part-1 with commit P1.
    run_git(&repo, ["checkout", "-b", "feat/part-1"]);
    fs::write(repo.join("part1.txt"), "p1\n").unwrap();
    run_git(&repo, ["add", "."]);
    run_git(&repo, ["commit", "-m", "p1"]);
    let p1_oid = repo_head_oid(&repo).unwrap();

    // Child branch part-2 forked from P1.
    run_git(&repo, ["checkout", "-b", "feat/part-2"]);
    fs::write(repo.join("part2.txt"), "p2\n").unwrap();
    run_git(&repo, ["add", "."]);
    run_git(&repo, ["commit", "-m", "p2"]);
    let p2_oid = repo_head_oid(&repo).unwrap();

    // Parent advances independently with P1b (divergent parent).
    run_git(&repo, ["checkout", "feat/part-1"]);
    fs::write(repo.join("part1_extra.txt"), "p1b\n").unwrap();
    run_git(&repo, ["add", "."]);
    run_git(&repo, ["commit", "-m", "p1b"]);
    let p1b_oid = repo_head_oid(&repo).unwrap();

    // Back on child: effective base against divergent parent must be merge-base (P1),
    // so diff does not include reverse-diff of P1b.
    run_git(&repo, ["checkout", "feat/part-2"]);
    let divergent_base = resolve_effective_base_oid(&repo, "feat/part-1", &main_oid);
    assert_eq!(divergent_base, p1_oid);
    let diff = compute_repo_diff_against_base(&repo, &divergent_base).unwrap();
    assert!(diff.unified_patch.contains("part2.txt"));
    assert!(!diff.unified_patch.contains("part1_extra.txt"));

    // Child incorporates parent P1b via merge: effective base advances to P1b.
    run_git(
        &repo,
        ["merge", "--no-ff", "feat/part-1", "-m", "merge part-1"],
    );
    let merged_head = repo_head_oid(&repo).unwrap();
    let incorporated_base = resolve_effective_base_oid(&repo, "feat/part-1", &p1_oid);
    assert_eq!(incorporated_base, p1b_oid);
    assert_eq!(
        resolve_effective_base_oid_for_target(&repo, "feat/part-1", &merged_head, &p1_oid),
        p1b_oid
    );
    // And for an older checkpoint OID (p2_oid), target-aware resolution still returns P1.
    assert_eq!(
        resolve_effective_base_oid_for_target(&repo, "feat/part-1", &p2_oid, &main_oid),
        p1_oid
    );

    // If base branch ref is deleted, effective base falls back cleanly to stored fallback OID.
    run_git(&repo, ["branch", "-D", "feat/part-1"]);
    let fallback = resolve_effective_base_oid(&repo, "feat/part-1", &p1b_oid);
    assert_eq!(fallback, p1b_oid);
    assert!(repo_has_commit_object(&repo, &fallback));
}

#[test]
fn fetch_branch_ref_from_local_repo_transfers_missing_objects() {
    let temp = tempfile::tempdir().unwrap();
    let discovery = temp.path().join("discovery");
    fs::create_dir_all(&discovery).unwrap();
    run_git(&discovery, ["init", "--initial-branch=main"]);
    run_git(&discovery, ["config", "user.name", "Test"]);
    run_git(&discovery, ["config", "user.email", "test@example.com"]);
    run_git(&discovery, ["config", "commit.gpgsign", "false"]);
    fs::write(discovery.join("a.txt"), "main\n").unwrap();
    run_git(&discovery, ["add", "."]);
    run_git(&discovery, ["commit", "-m", "main"]);

    let checkout = temp.path().join("checkout");
    let out = Command::new("git")
        .args([
            "clone",
            &discovery.to_string_lossy(),
            &checkout.to_string_lossy(),
        ])
        .output()
        .unwrap();
    assert!(out.status.success());

    // Add a new branch in discovery that does not exist in checkout.
    run_git(&discovery, ["checkout", "-b", "feat/discovery-only"]);
    fs::write(discovery.join("only.txt"), "from discovery\n").unwrap();
    run_git(&discovery, ["add", "."]);
    run_git(&discovery, ["commit", "-m", "discovery only"]);
    let discovery_oid = repo_head_oid(&discovery).unwrap();

    assert!(!repo_has_commit_object(&checkout, &discovery_oid));
    fetch_branch_ref_from_local_repo(&checkout, &discovery, "refs/heads/feat/discovery-only")
        .unwrap();
    assert!(repo_has_commit_object(&checkout, &discovery_oid));
    let resolved = resolve_base_branch_ref(&checkout, "feat/discovery-only").unwrap();
    assert_eq!(resolved.oid, discovery_oid);
}
