use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use devcroft_next_host::{
    checkouts::{
        CheckoutManager, CheckoutStrategy, CopyOnWriteCloneStrategy, HardlinkCloneStrategy,
        LinkedWorktreeStrategy, RepoSelection, repo_diff_against_ref, repo_status_porcelain,
        resolve_default_base_ref, resolve_explicit_base_ref,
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
        let workspace_root = temp.path().join(format!("ws-{strategy_tag}"));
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

fn verify_checkout_fixture_with_strategy(strategy: &dyn CheckoutStrategy) {
    let fixture = MultiRepoFixture::create(strategy.id());
    let ws_db = WorkspaceDb::open("ws-1", fixture.workspace_root.clone()).unwrap();
    ws_db
        .with_tx(|tx| {
            tx.execute(
                "INSERT INTO workspace_meta (workspace_id, profile_id, name, created_at_ms, updated_at_ms)
                 VALUES ('ws-1', 'prof-1', 'Workspace 1', 1, 1)",
                [],
            )?;
            for seed in &fixture.repos {
                tx.execute(
                    "INSERT INTO workspace_repos (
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
                "INSERT INTO tasks (task_id, title, task_rel_path, created_at_ms, updated_at_ms)
                 VALUES ('task-a', 'Task A', 'tasks/task-a', 1, 1),
                        ('task-b', 'Task B', 'tasks/task-b', 1, 1)",
                [],
            )?;
            Ok(())
        })
        .unwrap();

    let manager = CheckoutManager::new(&ws_db);
    let task_a_root = fixture.workspace_root.join("tasks/task-a");
    let task_b_root = fixture.workspace_root.join("tasks/task-b");

    // 1. Task A selects api + client and fails on client; api succeeds.
    let initial_a = [fixture.selection("api"), fixture.selection("client")];
    let failed_outcome = manager
        .prepare_task_checkouts("task-a", &task_a_root, &initial_a, strategy, Some("client"))
        .unwrap();
    assert!(!failed_outcome.ready);
    assert_eq!(failed_outcome.materialized_repos, vec!["api"]);
    assert_eq!(failed_outcome.failed_repos, vec!["client"]);

    // Untouched `shared` must NOT exist or be symlinked inside Task A's repos directory yet.
    assert!(!task_a_root.join("repos/shared").exists());
    assert!(fs::symlink_metadata(task_a_root.join("repos/shared")).is_err());

    // 2. Retry Task A: `api` must be reused without re-cloning, `client` recovered.
    let retry_outcome = manager
        .prepare_task_checkouts("task-a", &task_a_root, &initial_a, strategy, None)
        .unwrap();
    assert!(retry_outcome.ready);
    assert_eq!(retry_outcome.reused_repos, vec!["api"]);
    assert_eq!(retry_outcome.materialized_repos, vec!["client"]);
    assert!(retry_outcome.failed_repos.is_empty());

    // 3. Discovery dirty file must NOT leak into Task A's `api` checkout.
    assert!(!task_a_root.join("repos/api/DISCOVERY_DIRTY.txt").exists());
    assert!(
        fixture.repos[0]
            .discovery_path
            .join("DISCOVERY_DIRTY.txt")
            .exists()
    );

    // 4. Lazily add `shared` to Task A.
    let add_outcome = manager
        .add_repo_to_task(
            "task-a",
            &task_a_root,
            fixture.selection("shared"),
            strategy,
        )
        .unwrap();
    assert!(add_outcome.ready);
    assert_eq!(add_outcome.materialized_repos, vec!["shared"]);
    assert!(task_a_root.join("repos/shared").is_dir());

    // 5. Task B concurrently checks out overlapping `api`.
    let b_outcome = manager
        .prepare_task_checkouts(
            "task-b",
            &task_b_root,
            &[fixture.selection("api")],
            strategy,
            None,
        )
        .unwrap();
    assert!(b_outcome.ready);

    // Verify persisted workspace-relative paths, base OIDs, and branch isolation.
    let checkouts_a = ws_db.list_task_repos("task-a").unwrap();
    assert_eq!(checkouts_a.len(), 3);
    for row in &checkouts_a {
        assert_eq!(row.checkout_phase, "ready");
        assert_eq!(row.branch_name, "devcroft-next/task-a");
        assert_eq!(
            row.canonical_rel_path,
            format!("tasks/task-a/repos/{}", row.repo_name)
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
                "INSERT INTO conversations (conversation_id, kind, task_id, title, created_at_ms, updated_at_ms)
                 VALUES ('conv-main-a', 'task_main', 'task-a', 'Main', 1, 1)",
                [],
            )?;
            tx.execute(
                "INSERT INTO work_requests (
                     request_id, command_id, conversation_id, source_kind, provider_instance_id,
                     model, prompt, status, created_at_ms, updated_at_ms
                 ) VALUES ('req-a-1', 'cmd-a-1', 'conv-main-a', 'user', 'pi-1', 'codex', 'edit api', 'running', 1, 1)",
                [],
            )?;
            tx.execute(
                "INSERT INTO attempts (attempt_id, request_id, attempt_no, status, cwd, created_at_ms)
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
            "tasks/task-a/repos/api",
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

    // Create staged + unstaged + untracked changes in Task A's `api`
    fs::write(api_a.join("README.md"), "# api\nline from task A\n").unwrap();
    run_git(&api_a, ["add", "README.md"]);
    fs::write(api_a.join("lib.txt"), "task A unstaged change\n").unwrap();
    fs::write(api_a.join("UNTRACKED_A.txt"), "untracked file A\n").unwrap();

    // Modify Task B's `api` independently
    fs::write(api_b.join("lib.txt"), "task B conflicting edit\n").unwrap();

    // Capture `after` checkpoint and verify `.git/index` preserved ONLY `README.md` staged.
    let (after_ref, after_oid) = manager
        .capture_checkpoint(
            &api_a,
            "tasks/task-a/repos/api",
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

    // Task B must not see Task A's changes, and discovery `api` + `shared` stay untouched.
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
fn checkout_lifecycle_passes_for_linked_worktrees_cow_and_hardlink_clones() {
    verify_checkout_fixture_with_strategy(&LinkedWorktreeStrategy);
    verify_checkout_fixture_with_strategy(&CopyOnWriteCloneStrategy);
    verify_checkout_fixture_with_strategy(&HardlinkCloneStrategy);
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

    let ws_db = WorkspaceDb::open("ws-ignored", fixture.workspace_root.clone()).unwrap();
    ws_db
        .with_tx(|tx| {
            tx.execute(
                "INSERT INTO workspace_meta (workspace_id, profile_id, name, created_at_ms, updated_at_ms)
                 VALUES ('ws-ignored', 'prof-1', 'Ignored WS', 1, 1)",
                [],
            )?;
            tx.execute(
                "INSERT INTO workspace_repos (
                     workspace_repo_id, repo_name, clone_url, discovery_rel_path, default_branch, created_at_ms
                 ) VALUES ('repo-api', 'api', ?1, 'repos/api', 'main', 1)",
                rusqlite::params![api_discovery.to_string_lossy()],
            )?;
            tx.execute(
                "INSERT INTO tasks (task_id, title, task_rel_path, created_at_ms, updated_at_ms)
                 VALUES ('task-cow', 'CoW', 'tasks/task-cow', 1, 1),
                        ('task-hl', 'Hardlink', 'tasks/task-hl', 1, 1)",
                [],
            )?;
            Ok(())
        })
        .unwrap();

    let manager = CheckoutManager::new(&ws_db);
    let sel = [fixture.selection("api")];

    let cow_root = fixture.workspace_root.join("tasks/task-cow");
    let cow_out = manager
        .prepare_task_checkouts("task-cow", &cow_root, &sel, &CopyOnWriteCloneStrategy, None)
        .unwrap();
    assert!(cow_out.ready);

    let hl_root = fixture.workspace_root.join("tasks/task-hl");
    let hl_out = manager
        .prepare_task_checkouts("task-hl", &hl_root, &sel, &HardlinkCloneStrategy, None)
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

    // Verify HardlinkCloneStrategy hardlinked immutable objects while isolating mutable HEAD/config.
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
        "HardlinkCloneStrategy must hardlink immutable git objects"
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

    let ws_db = WorkspaceDb::open("ws-hooks", fixture.workspace_root.clone()).unwrap();
    ws_db
        .with_tx(|tx| {
            tx.execute(
                "INSERT INTO workspace_meta (workspace_id, profile_id, name, created_at_ms, updated_at_ms)
                 VALUES ('ws-hooks', 'prof-1', 'Hooks WS', 1, 1)",
                [],
            )?;
            tx.execute(
                "INSERT INTO workspace_repos (
                     workspace_repo_id, repo_name, clone_url, discovery_rel_path, default_branch, created_at_ms
                 ) VALUES ('repo-api', 'api', ?1, 'repos/api', 'main', 1)",
                rusqlite::params![api_discovery.to_string_lossy()],
            )?;
            tx.execute(
                "INSERT INTO tasks (task_id, title, task_rel_path, created_at_ms, updated_at_ms)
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
    let cases: [(&str, &dyn CheckoutStrategy); 3] = [
        ("task-cow", &CopyOnWriteCloneStrategy),
        ("task-hl", &HardlinkCloneStrategy),
        ("task-wt", &LinkedWorktreeStrategy),
    ];

    for (task_id, strategy) in cases {
        let root = fixture.workspace_root.join("tasks").join(task_id);
        let outcome = manager
            .prepare_task_checkouts(task_id, &root, &sel, strategy, None)
            .unwrap();
        assert!(outcome.ready, "strategy {} failed", strategy.id());

        let checkout = root.join("repos/api");
        assert_eq!(
            repo_status_porcelain(&checkout).unwrap(),
            "",
            "strategy {} must publish a clean checkout despite post-checkout hook",
            strategy.id()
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
