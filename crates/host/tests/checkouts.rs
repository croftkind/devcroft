use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use devcroft_next_host::{
    checkouts::{
        CheckoutManager, CheckoutStrategy, CopyOnWriteCloneStrategy, LinkedWorktreeStrategy,
        RepoSelection, repo_diff_against_ref, repo_status_porcelain,
    },
    db::WorkspaceDb,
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
fn checkout_lifecycle_passes_for_linked_worktrees_and_cow_clones() {
    verify_checkout_fixture_with_strategy(&LinkedWorktreeStrategy);
    verify_checkout_fixture_with_strategy(&CopyOnWriteCloneStrategy);
}
