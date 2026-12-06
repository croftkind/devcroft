use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

use devcroft_next_agent_runtime::{ProviderDriver, ScrubbedEnv};
use devcroft_next_client::{HostClient, Paths};
use devcroft_next_host::{
    checkouts::CheckoutIoLocks,
    db::{EventBus, HostDb, WorkspaceRegistry},
    inbox::InboxManager,
    profiles::ProfileManager,
    pull_requests::PullRequestManager,
    terminal::TerminalManager,
    workspaces::{WorkspaceChatTurnContext, WorkspaceManager},
};
use devcroft_next_protocol::v1::{
    CreateTaskRequest, CreateWorkspaceRequest, GetTaskRequest, MaterializePrCheckoutRequest,
    OpenTerminalRequest, ProviderInstanceInput, ProviderKind, TerminalScope, UpsertProfileRequest,
};

fn run_git(cwd: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(args)
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {:?} in {} failed: {}",
        args,
        cwd.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn git_config_local(repo: &Path, key: &str) -> Option<String> {
    let out = Command::new("git")
        .current_dir(repo)
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["config", "--local", "--get", key])
        .output()
        .expect("git config --local --get");
    if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    } else {
        None
    }
}

fn init_bare_origin_with_commit(dir: &Path) -> (PathBuf, String) {
    let bare = dir.join("origin.git");
    fs::create_dir_all(&bare).unwrap();
    run_git(&bare, &["init", "--bare", "-b", "main"]);

    let seed = dir.join("seed");
    fs::create_dir_all(&seed).unwrap();
    run_git(&seed, &["init", "-b", "main"]);
    run_git(&seed, &["config", "user.name", "Seed"]);
    run_git(&seed, &["config", "user.email", "seed@example.com"]);
    fs::write(seed.join("README.md"), "initial\n").unwrap();
    run_git(&seed, &["add", "README.md"]);
    run_git(&seed, &["commit", "-m", "initial"]);
    run_git(&seed, &["remote", "add", "origin", bare.to_str().unwrap()]);
    run_git(&seed, &["push", "origin", "main"]);
    let head = run_git(&seed, &["rev-parse", "HEAD"]);
    (bare, head)
}

fn push_commit_to_bare(bare: &Path, scratch: &Path, filename: &str, branch: &str) -> String {
    let work = scratch.join(format!("push-{filename}"));
    run_git(
        scratch,
        &["clone", bare.to_str().unwrap(), work.to_str().unwrap()],
    );
    run_git(&work, &["config", "user.name", "Seed"]);
    run_git(&work, &["config", "user.email", "seed@example.com"]);
    if branch != "main" {
        run_git(&work, &["checkout", "-b", branch]);
    }
    fs::write(work.join(filename), format!("{filename}\n")).unwrap();
    run_git(&work, &["add", filename]);
    run_git(&work, &["commit", "-m", &format!("add {filename}")]);
    run_git(&work, &["push", "origin", branch]);
    run_git(&work, &["rev-parse", "HEAD"])
}

fn write_fake_ssh_script(dir: &Path) -> PathBuf {
    let script = dir.join("fake-ssh.sh");
    // Logs "$1" (profile marker) to "$2" (log file), then executes git's remote command
    // (always the final argument, e.g. `git-upload-pack '/path/to/origin.git'`).
    fs::write(
        &script,
        "#!/bin/sh\nset -e\nmarker=\"$1\"\nlogfile=\"$2\"\nshift 2\nprintf '%s\\n' \"$marker\" >> \"$logfile\"\nfor last in \"$@\"; do :; done\nexec /bin/sh -c \"$last\"\n",
    )
    .unwrap();
    let mut perms = fs::metadata(&script).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&script, perms).unwrap();
    script
}

fn ssh_url_for_bare(bare: &Path) -> String {
    format!("ssh://git@fakehost{}", bare.to_str().unwrap())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn end_to_end_work_and_personal_git_ssh_github_isolation() {
    let temp = tempfile::tempdir().unwrap();
    let data_root = temp.path().join("data");
    fs::create_dir_all(&data_root).unwrap();

    let fake_ssh = write_fake_ssh_script(temp.path());
    let ssh_log = temp.path().join("ssh.log");

    let work_origin_dir = temp.path().join("work-origin");
    let (work_bare, _work_head) = init_bare_origin_with_commit(&work_origin_dir);
    let personal_origin_dir = temp.path().join("personal-origin");
    let (personal_bare, _personal_head) = init_bare_origin_with_commit(&personal_origin_dir);

    let work_ssh_cmd = format!("{} work-key {}", fake_ssh.display(), ssh_log.display());
    let personal_ssh_cmd = format!("{} personal-key {}", fake_ssh.display(), ssh_log.display());

    let host_db = Arc::new(HostDb::open(&data_root).unwrap());
    let registry = Arc::new(WorkspaceRegistry::new(
        data_root.clone(),
        Arc::clone(&host_db),
    ));
    let events = EventBus::new();
    let profiles = Arc::new(ProfileManager::new(
        Arc::clone(&host_db),
        Arc::clone(&registry),
        Arc::clone(&events),
    ));
    let terminals = TerminalManager::new(data_root.clone(), Arc::clone(&registry));
    let checkout_locks = CheckoutIoLocks::new();
    let workspaces = Arc::new(WorkspaceManager::new(
        Arc::clone(&host_db),
        Arc::clone(&registry),
        Arc::clone(&profiles),
        Arc::clone(&terminals),
        Arc::clone(&events),
        Arc::clone(&checkout_locks),
    ));
    let inbox = Arc::new(InboxManager::new(
        Arc::clone(&host_db),
        Arc::clone(&registry),
        Arc::clone(&events),
    ));
    let pull_requests = Arc::new(PullRequestManager::new(
        Arc::clone(&registry),
        Arc::clone(&profiles),
        Arc::clone(&inbox),
        Arc::clone(&events),
    ));

    // 1. Create distinct Work and Personal profiles with managed GitHub configs, SSH commands,
    //    signing settings, and distinct GitHub hosts.
    let work_profile = profiles
        .upsert(UpsertProfileRequest {
            command_id: "cmd-prof-work".into(),
            profile_id: String::new(),
            name: "Work".into(),
            gh_config_dir: String::new(),
            use_managed_github_config: true,
            github_host: "github.corp.example".into(),
            git_author_name: "Work Dev".into(),
            git_author_email: "work@corp.example".into(),
            ssh_command: work_ssh_cmd.clone(),
            git_signing_format: "ssh".into(),
            git_signing_key: "~/.ssh/id_work.pub".into(),
            instructions_md: String::new(),
            skills_dir: String::new(),
            provider_instances: vec![ProviderInstanceInput {
                provider_instance_id: String::new(),
                provider: ProviderKind::Codex as i32,
                display_name: "Work Codex".into(),
                default_model: "gpt-5".into(),
                default_effort: "high".into(),
                config_json: "{}".into(),
                role_bindings: vec![],
            }],
            agent_roles: vec![],
            routing_rules_md: String::new(),
            mcp_servers_json: String::new(),
        })
        .unwrap();

    let personal_profile = profiles
        .upsert(UpsertProfileRequest {
            command_id: "cmd-prof-personal".into(),
            profile_id: String::new(),
            name: "Personal".into(),
            gh_config_dir: String::new(),
            use_managed_github_config: true,
            github_host: String::new(),
            git_author_name: "Personal Dev".into(),
            git_author_email: "personal@home.example".into(),
            ssh_command: personal_ssh_cmd.clone(),
            git_signing_format: "openpgp".into(),
            git_signing_key: "DEADBEEF12345678".into(),
            instructions_md: String::new(),
            skills_dir: String::new(),
            provider_instances: vec![ProviderInstanceInput {
                provider_instance_id: String::new(),
                provider: ProviderKind::Codex as i32,
                display_name: "Personal Codex".into(),
                default_model: "gpt-5".into(),
                default_effort: "high".into(),
                config_json: "{}".into(),
                role_bindings: vec![],
            }],
            agent_roles: vec![],
            routing_rules_md: String::new(),
            mcp_servers_json: String::new(),
        })
        .unwrap();

    // 2. Create Work and Personal workspaces cloning over ssh:// so GIT_SSH_COMMAND is exercised.
    let work_ws = workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ws-work".into(),
            profile_id: work_profile.profile_id.clone(),
            name: "Work Repo".into(),
            clone_urls: vec![ssh_url_for_bare(&work_bare)],
            routing_rules_json: "{}".into(),
        })
        .unwrap();
    let work_ws_id = work_ws.summary.as_ref().unwrap().workspace_id.clone();

    let personal_ws = workspaces
        .create(CreateWorkspaceRequest {
            command_id: "cmd-ws-personal".into(),
            profile_id: personal_profile.profile_id.clone(),
            name: "Personal Repo".into(),
            clone_urls: vec![ssh_url_for_bare(&personal_bare)],
            routing_rules_json: "{}".into(),
        })
        .unwrap();
    let personal_ws_id = personal_ws.summary.as_ref().unwrap().workspace_id.clone();

    let log_after_clone = fs::read_to_string(&ssh_log).unwrap();
    assert!(log_after_clone.lines().any(|l| l == "work-key"));
    assert!(log_after_clone.lines().any(|l| l == "personal-key"));

    // 3. Verify discovery clone local `.git/config` has the exact profile identity.
    let work_ws_db = registry.open(&work_ws_id).unwrap();
    let work_discovery = work_ws_db
        .workspace_dir()
        .join(&work_ws.repos[0].discovery_rel_path);
    assert_eq!(
        git_config_local(&work_discovery, "user.name").as_deref(),
        Some("Work Dev")
    );
    assert_eq!(
        git_config_local(&work_discovery, "user.email").as_deref(),
        Some("work@corp.example")
    );
    assert_eq!(
        git_config_local(&work_discovery, "core.sshCommand").as_deref(),
        Some(work_ssh_cmd.as_str())
    );
    assert_eq!(
        git_config_local(&work_discovery, "gpg.format").as_deref(),
        Some("ssh")
    );
    assert_eq!(
        git_config_local(&work_discovery, "commit.gpgsign").as_deref(),
        Some("true")
    );
    let work_signing_key = git_config_local(&work_discovery, "user.signingkey").unwrap();
    assert!(
        !work_signing_key.starts_with("~/") && work_signing_key.ends_with("/.ssh/id_work.pub"),
        "expected expanded signing key path, got: {work_signing_key}"
    );

    let personal_ws_db = registry.open(&personal_ws_id).unwrap();
    let personal_discovery = personal_ws_db
        .workspace_dir()
        .join(&personal_ws.repos[0].discovery_rel_path);
    assert_eq!(
        git_config_local(&personal_discovery, "user.name").as_deref(),
        Some("Personal Dev")
    );
    assert_eq!(
        git_config_local(&personal_discovery, "user.email").as_deref(),
        Some("personal@home.example")
    );
    assert_eq!(
        git_config_local(&personal_discovery, "core.sshCommand").as_deref(),
        Some(personal_ssh_cmd.as_str())
    );
    assert_eq!(
        git_config_local(&personal_discovery, "gpg.format").as_deref(),
        Some("openpgp")
    );
    assert_eq!(
        git_config_local(&personal_discovery, "user.signingkey").as_deref(),
        Some("DEADBEEF12345678")
    );

    // 4. Push a new commit to work origin, verify WorkspaceManager::workspace_chat_sync_repo
    //    looks up the workspace profile and uses work-key, then push another commit and create
    //    a task; verify fetch uses work-key and the materialized task checkout receives Work's
    //    local `.git/config`.
    let push_scratch = temp.path().join("push-scratch");
    fs::create_dir_all(&push_scratch).unwrap();
    let synced_work_oid = push_commit_to_bare(&work_bare, &push_scratch, "synced.txt", "main");
    work_ws_db
        .with_conn(|conn| {
            conn.execute(
                "INSERT INTO conversations (
                     conversation_id, kind, title, created_at_ms, updated_at_ms
                 ) VALUES ('conv-sync', 'workspace_chat', 'Sync chat', 1000, 1000)",
                [],
            )?;
            conn.execute(
                "INSERT INTO work_requests (
                     request_id, command_id, conversation_id, source_kind, provider_instance_id,
                     model, effort, prompt, status, created_at_ms, updated_at_ms
                 ) VALUES (
                     'req-sync', 'cmd-req-sync', 'conv-sync', 'user', ?1,
                     'gpt-5', 'high', 'sync', 'running', 1000, 1000
                 )",
                rusqlite::params![work_profile.provider_instances[0].provider_instance_id],
            )?;
            conn.execute(
                "INSERT INTO attempts (
                     attempt_id, request_id, attempt_no, status, cwd, created_at_ms
                 ) VALUES ('att-sync', 'req-sync', 1, 'running', ?1, 1000)",
                rusqlite::params![work_discovery.to_string_lossy().as_ref()],
            )?;
            Ok(())
        })
        .unwrap();
    fs::write(&ssh_log, "").unwrap();
    let sync_res = workspaces
        .workspace_chat_sync_repo(
            &work_ws_id,
            &work_ws.repos[0].repo_name,
            "cmd-sync-work-repo",
            &WorkspaceChatTurnContext {
                conversation_id: "conv-sync".into(),
                attempt_id: "att-sync".into(),
            },
        )
        .unwrap();
    assert_eq!(sync_res.head_oid, synced_work_oid);
    assert!(sync_res.updated);
    assert!(
        fs::read_to_string(&ssh_log)
            .unwrap()
            .lines()
            .any(|l| l == "work-key"),
        "workspace_chat_sync_repo must use Work profile GIT_SSH_COMMAND"
    );

    let new_work_oid = push_commit_to_bare(&work_bare, &push_scratch, "feature.txt", "main");
    fs::write(&ssh_log, "").unwrap();

    let work_task = workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-task-work".into(),
            workspace_id: work_ws_id.clone(),
            title: "Work task".into(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: vec![],
            artifact_ids: vec![],
            description: String::new(),
        })
        .unwrap();
    let work_task_repo_path = work_ws_db
        .workspace_dir()
        .join(&work_task.repos[0].canonical_rel_path);
    assert_eq!(work_task.repos[0].base_oid, new_work_oid);
    assert!(
        fs::read_to_string(&ssh_log)
            .unwrap()
            .lines()
            .any(|l| l == "work-key"),
        "task base_ref fetch must use Work profile GIT_SSH_COMMAND"
    );
    assert_eq!(
        git_config_local(&work_task_repo_path, "user.email").as_deref(),
        Some("work@corp.example")
    );
    assert_eq!(
        git_config_local(&work_task_repo_path, "core.sshCommand").as_deref(),
        Some(work_ssh_cmd.as_str())
    );

    let personal_task = workspaces
        .create_task(CreateTaskRequest {
            command_id: "cmd-task-personal".into(),
            workspace_id: personal_ws_id.clone(),
            title: "Personal task".into(),
            source_chat_id: String::new(),
            source_attempt_id: String::new(),
            base_pins: vec![],
            artifact_ids: vec![],
            description: String::new(),
        })
        .unwrap();
    let personal_task_id = personal_task.summary.as_ref().unwrap().task_id.clone();

    // 5. Materialize a PR checkout for Work and verify GIT_SSH_COMMAND is passed on fetch.
    let pr_head_oid = push_commit_to_bare(&work_bare, &push_scratch, "pr-change.txt", "pr-branch");
    run_git(
        &work_bare,
        &["update-ref", "refs/pull/42/head", &pr_head_oid],
    );
    work_ws_db
        .with_conn(|conn| {
            conn.execute(
                "INSERT INTO pull_requests (
                     pull_request_id, workspace_repo_id, pr_number, title, author,
                     state, base_ref, head_ref, base_oid, head_oid, watched, checks_json,
                     synced_at_ms
                 ) VALUES (
                     'pr-42', ?1, 42, 'Test PR', 'work-user',
                     'open', 'main', 'pr-branch', ?2, ?3, 0, '[]', 1000
                 )",
                rusqlite::params![
                    work_ws.repos[0].workspace_repo_id,
                    new_work_oid,
                    pr_head_oid,
                ],
            )?;
            Ok(())
        })
        .unwrap();
    fs::write(&ssh_log, "").unwrap();
    let pr_mat = pull_requests
        .materialize_checkout(MaterializePrCheckoutRequest {
            command_id: "cmd-pr-mat-42".into(),
            workspace_id: work_ws_id.clone(),
            pull_request_id: "pr-42".into(),
        })
        .await
        .unwrap();
    assert!(!pr_mat.already_materialized);
    assert!(
        fs::read_to_string(&ssh_log)
            .unwrap()
            .lines()
            .any(|l| l == "work-key"),
        "PR checkout fetch must use Work profile GIT_SSH_COMMAND"
    );
    assert_eq!(
        git_config_local(Path::new(&pr_mat.checkout_path), "user.email").as_deref(),
        Some("work@corp.example")
    );

    // 6. Update Work profile's Git email & signing settings and verify discovery clone,
    //    active task checkout, AND materialized PR checkout `.git/config` are re-synced,
    //    while Personal is unchanged.
    profiles
        .upsert(UpsertProfileRequest {
            command_id: "cmd-prof-work-update".into(),
            profile_id: work_profile.profile_id.clone(),
            name: "Work".into(),
            gh_config_dir: String::new(),
            use_managed_github_config: true,
            github_host: "github.corp.example".into(),
            git_author_name: "Work Dev Updated".into(),
            git_author_email: "work-v2@corp.example".into(),
            ssh_command: work_ssh_cmd.clone(),
            git_signing_format: String::new(),
            git_signing_key: String::new(),
            instructions_md: String::new(),
            skills_dir: String::new(),
            provider_instances: vec![ProviderInstanceInput {
                provider_instance_id: work_profile.provider_instances[0]
                    .provider_instance_id
                    .clone(),
                provider: ProviderKind::Codex as i32,
                display_name: "Work Codex".into(),
                default_model: "gpt-5".into(),
                default_effort: "high".into(),
                config_json: "{}".into(),
                role_bindings: vec![],
            }],
            agent_roles: vec![],
            routing_rules_md: String::new(),
            mcp_servers_json: String::new(),
        })
        .unwrap();
    assert_eq!(
        git_config_local(&work_discovery, "user.email").as_deref(),
        Some("work-v2@corp.example")
    );
    assert_eq!(
        git_config_local(&work_task_repo_path, "user.email").as_deref(),
        Some("work-v2@corp.example")
    );
    assert_eq!(
        git_config_local(&work_task_repo_path, "commit.gpgsign"),
        None,
        "clearing signing key must remove stale commit.gpgsign"
    );
    assert_eq!(
        git_config_local(Path::new(&pr_mat.checkout_path), "user.email").as_deref(),
        Some("work-v2@corp.example"),
        "materialized PR checkout must be resynced on profile update"
    );
    assert_eq!(
        git_config_local(Path::new(&pr_mat.checkout_path), "commit.gpgsign"),
        None,
        "clearing signing key must clear materialized PR checkout commit.gpgsign"
    );
    assert_eq!(
        git_config_local(&personal_discovery, "user.email").as_deref(),
        Some("personal@home.example")
    );

    // 6b. Retry after a transient `.git/config.lock` failure using the SAME command_id must
    //     complete repo synchronization rather than skipping it on receipt replay.
    let lock_file = work_discovery.join(".git/config.lock");
    fs::write(&lock_file, "lock").unwrap();
    let retry_req = UpsertProfileRequest {
        command_id: "cmd-prof-work-lock-retry".into(),
        profile_id: work_profile.profile_id.clone(),
        name: "Work".into(),
        gh_config_dir: String::new(),
        use_managed_github_config: true,
        github_host: "github.corp.example".into(),
        git_author_name: "Work Dev Updated".into(),
        git_author_email: "work-v3@corp.example".into(),
        ssh_command: work_ssh_cmd.clone(),
        git_signing_format: String::new(),
        git_signing_key: String::new(),
        instructions_md: String::new(),
        skills_dir: String::new(),
        provider_instances: vec![ProviderInstanceInput {
            provider_instance_id: work_profile.provider_instances[0]
                .provider_instance_id
                .clone(),
            provider: ProviderKind::Codex as i32,
            display_name: "Work Codex".into(),
            default_model: "gpt-5".into(),
            default_effort: "high".into(),
            config_json: "{}".into(),
            role_bindings: vec![],
        }],
        agent_roles: vec![],
        routing_rules_md: String::new(),
        mcp_servers_json: String::new(),
    };
    assert!(
        profiles.upsert(retry_req.clone()).is_err(),
        "upsert must report error when .git/config.lock blocks sync"
    );
    assert_eq!(
        git_config_local(&work_discovery, "user.email").as_deref(),
        Some("work-v2@corp.example")
    );
    fs::remove_file(&lock_file).unwrap();
    profiles.upsert(retry_req).unwrap();
    assert_eq!(
        git_config_local(&work_discovery, "user.email").as_deref(),
        Some("work-v3@corp.example")
    );
    assert_eq!(
        git_config_local(&work_task_repo_path, "user.email").as_deref(),
        Some("work-v3@corp.example")
    );
    assert_eq!(
        git_config_local(Path::new(&pr_mat.checkout_path), "user.email").as_deref(),
        Some("work-v3@corp.example")
    );

    // 6c. Simulate pre-existing repositories with absent/stale local config and verify both
    //     startup reconciliation (`sync_all_profile_git_configs`) and checkout reuse repair them.
    run_git(
        &work_discovery,
        &["config", "--local", "--unset", "user.email"],
    );
    run_git(
        &work_task_repo_path,
        &["config", "--local", "user.email", "stale@old.example"],
    );
    run_git(
        Path::new(&pr_mat.checkout_path),
        &["config", "--local", "--unset", "user.email"],
    );
    fs::write(&lock_file, "lock").unwrap();
    profiles.sync_all_profile_git_configs();
    assert_eq!(
        git_config_local(&work_discovery, "user.email"),
        None,
        "locked discovery clone cannot be updated while lock exists"
    );
    assert_eq!(
        git_config_local(&work_task_repo_path, "user.email").as_deref(),
        Some("work-v3@corp.example"),
        "unlocked task checkout must still be reconciled despite earlier repo lock failure"
    );
    assert_eq!(
        git_config_local(Path::new(&pr_mat.checkout_path), "user.email").as_deref(),
        Some("work-v3@corp.example"),
        "unlocked PR checkout must still be reconciled despite earlier repo lock failure"
    );
    fs::remove_file(&lock_file).unwrap();
    // Next profile access retries pending reconciliation without requiring a new save or restart.
    let _ = profiles.get(&work_profile.profile_id).unwrap();
    assert_eq!(
        git_config_local(&work_discovery, "user.email").as_deref(),
        Some("work-v3@corp.example"),
        "previously locked discovery clone must be repaired on retry after lock removal"
    );

    // Verify the task checkout reuse path in `prepare_task_checkouts` also reapplies identity
    // when retrying a task whose checkout already exists on disk.
    run_git(
        &work_task_repo_path,
        &["config", "--local", "user.email", "stale-reuse@old.example"],
    );
    let work_task_id = work_task.summary.as_ref().unwrap().task_id.clone();
    work_ws_db
        .with_conn(|conn| {
            conn.execute(
                "UPDATE task_repos SET checkout_phase = 'failed' WHERE task_id = ?1",
                rusqlite::params![work_task_id],
            )?;
            Ok(())
        })
        .unwrap();
    let _ = workspaces
        .prepare_task(
            &GetTaskRequest {
                workspace_id: work_ws_id.clone(),
                task_id: work_task_id,
            },
            &[],
        )
        .unwrap();
    assert_eq!(
        git_config_local(&work_task_repo_path, "user.email").as_deref(),
        Some("work-v3@corp.example")
    );

    // 7. Verify integrated terminals receive workspace profile env over gRPC TerminalService,
    //    and that a conflicting ambient GH_HOST is overridden to github.com for Personal.
    let config_dir = temp.path().join("config");
    let stable_dir = temp.path().join("stable");
    let host_home = temp.path().join("host-home");
    fs::create_dir_all(&config_dir).unwrap();
    fs::create_dir_all(&stable_dir).unwrap();
    fs::create_dir_all(&host_home).unwrap();
    let paths = Paths::resolve(&data_root, &stable_dir, None).unwrap();
    let mut host_child = Command::new(env!("CARGO_BIN_EXE_devcroft-next-host"))
        .arg("serve")
        .env("HOME", &host_home)
        .env("GH_HOST", "github.corp.example")
        .env("DEVCROFT_NEXT_DATA_DIR", &data_root)
        .env("DEVCROFT_NEXT_CONFIG_DIR", &config_dir)
        .env("DEVCROFT_DATA_DIR", &stable_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn devcroft-next-host");
    let deadline = Instant::now() + Duration::from_secs(5);
    let client = loop {
        if let Ok(Some(client)) = HostClient::connect_existing(&paths).await
            && client.hello().await.is_ok()
        {
            break client;
        }
        assert!(Instant::now() < deadline, "host did not become ready");
        tokio::time::sleep(Duration::from_millis(25)).await;
    };
    let mut term_client = client.terminal_service();

    let work_env_out = temp.path().join("work-term-env.txt");
    let _work_term = term_client
        .open_terminal(OpenTerminalRequest {
            scope: TerminalScope::WorkspaceRoot as i32,
            workspace_id: work_ws_id.clone(),
            task_id: String::new(),
            repo_name: work_ws.repos[0].repo_name.clone(),
            cwd: String::new(),
            cols: 80,
            rows: 24,
            label: "work-env-check".into(),
            command: vec![
                "/bin/sh".into(),
                "-c".into(),
                format!(
                    "printf 'NAME=%s\\nEMAIL=%s\\nSSH=%s\\nGH=%s\\nHOST=%s\\n' \"$GIT_AUTHOR_NAME\" \"$GIT_AUTHOR_EMAIL\" \"$GIT_SSH_COMMAND\" \"$GH_CONFIG_DIR\" \"$GH_HOST\" > '{}'",
                    work_env_out.display()
                ),
            ],
        })
        .await
        .unwrap()
        .into_inner();

    let personal_env_out = temp.path().join("personal-term-env.txt");
    let _personal_term = term_client
        .open_terminal(OpenTerminalRequest {
            scope: TerminalScope::TaskScoped as i32,
            workspace_id: personal_ws_id.clone(),
            task_id: personal_task_id.clone(),
            repo_name: personal_ws.repos[0].repo_name.clone(),
            cwd: String::new(),
            cols: 80,
            rows: 24,
            label: "personal-env-check".into(),
            command: vec![
                "/bin/sh".into(),
                "-c".into(),
                format!(
                    "printf 'NAME=%s\\nEMAIL=%s\\nSSH=%s\\nGH=%s\\nHOST=%s\\n' \"$GIT_AUTHOR_NAME\" \"$GIT_AUTHOR_EMAIL\" \"$GIT_SSH_COMMAND\" \"$GH_CONFIG_DIR\" \"$GH_HOST\" > '{}'",
                    personal_env_out.display()
                ),
            ],
        })
        .await
        .unwrap()
        .into_inner();

    for _ in 0..100 {
        if work_env_out.exists() && personal_env_out.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let work_term_env = fs::read_to_string(&work_env_out).unwrap();
    assert!(
        work_term_env.contains("NAME=Work Dev Updated\n"),
        "{work_term_env}"
    );
    assert!(
        work_term_env.contains("EMAIL=work-v3@corp.example\n"),
        "{work_term_env}"
    );
    assert!(
        work_term_env.contains(&format!("SSH={work_ssh_cmd}\n")),
        "{work_term_env}"
    );
    assert!(
        work_term_env.contains("/profiles/work/gh\n"),
        "expected managed gh dir for Work terminal: {work_term_env}"
    );
    assert!(
        work_term_env.contains("HOST=github.corp.example\n"),
        "{work_term_env}"
    );

    let personal_term_env = fs::read_to_string(&personal_env_out).unwrap();
    assert!(
        personal_term_env.contains("NAME=Personal Dev\n"),
        "{personal_term_env}"
    );
    assert!(
        personal_term_env.contains("EMAIL=personal@home.example\n"),
        "{personal_term_env}"
    );
    assert!(
        personal_term_env.contains(&format!("SSH={personal_ssh_cmd}\n")),
        "{personal_term_env}"
    );
    assert!(
        personal_term_env.contains("/profiles/personal/gh\n"),
        "expected managed gh dir for Personal terminal: {personal_term_env}"
    );
    assert!(
        personal_term_env.contains("HOST=github.com\n"),
        "Personal terminal must override conflicting ambient GH_HOST with github.com: {personal_term_env}"
    );

    let _ = host_child.kill();
    let _ = host_child.wait();

    // 8. Verify agent-turn ScrubbedEnv expands `~` in GIT_SSH_COMMAND against real HOME
    //    and propagates managed GH_CONFIG_DIR + GH_HOST.
    let mut account =
        devcroft_next_agent_runtime::ProfileAccountConfig::for_driver(ProviderDriver::Codex);
    account.managed_home = Some(data_root.join("profiles/work/pi-1/codex"));
    account.gh_config_dir = Some(data_root.join("profiles/work/gh"));
    account.github_host = Some("github.corp.example".into());
    account.git_author_name = Some("Work Dev Updated".into());
    account.git_author_email = Some("work-v2@corp.example".into());
    account.ssh_command = Some("ssh -i ~/.ssh/id_work -o IdentitiesOnly=yes".into());
    let agent_env = ScrubbedEnv::build(&account, None, &BTreeMap::new());
    assert_eq!(
        agent_env.set.get("GH_CONFIG_DIR").map(String::as_str),
        Some(data_root.join("profiles/work/gh").to_str().unwrap())
    );
    assert_eq!(
        agent_env.set.get("GH_HOST").map(String::as_str),
        Some("github.corp.example")
    );
    let agent_ssh = agent_env.set.get("GIT_SSH_COMMAND").unwrap();
    assert!(
        !agent_ssh.contains("~/"),
        "expected ~ expanded: {agent_ssh}"
    );
    assert!(
        !agent_ssh.contains("profiles/work/pi-1/codex"),
        "must expand against real HOME, not managed_home: {agent_ssh}"
    );
}
