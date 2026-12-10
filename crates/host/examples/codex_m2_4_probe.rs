use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use devcroft_next_host::{
    checkouts::CheckoutIoLocks,
    db::{EventBus, HostDb, WorkspaceRegistry},
    inbox::InboxManager,
    orchestrator::Orchestrator,
    profiles::ProfileManager,
    terminal::TerminalManager,
    threads::ThreadManager,
    workspaces::WorkspaceManager,
};
use devcroft_next_protocol::v1::{
    AttemptStatus, CreateSessionRequest, CreateWorkspaceRequest, EnqueueWorkRequest,
    GetConversationRequest, GetSessionRequest, ProviderInstanceInput, ProviderKind,
    UpsertProfileRequest,
};
use serde::Serialize;

#[derive(Debug, Serialize)]
struct LiveCodexM24Report {
    codex_version: String,
    single_repo_attempt_id: String,
    single_repo_cwd: String,
    single_repo_file_verified: bool,
    single_repo_checkpoint_repos: Vec<String>,
    multi_repo_attempt_id: String,
    multi_repo_cwd: String,
    multi_repo_files_verified: bool,
    multi_repo_checkpoint_repos: Vec<String>,
    untouched_client_pruned: bool,
    all_locks_released: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    let real_auth = PathBuf::from(env::var("HOME")?).join(".codex/auth.json");
    ensure!(
        real_auth.is_file(),
        "~/.codex/auth.json is required for live Codex Milestone 2.4 verification"
    );

    let codex_version = Command::new("codex")
        .arg("--version")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_else(|e| format!("unavailable: {e}"));

    let temp = tempfile::tempdir()?;
    let codex_home = temp.path().join("codex-home");
    fs::create_dir_all(&codex_home)?;
    fs::write(
        codex_home.join("config.toml"),
        "cli_auth_credentials_store = \"file\"\n",
    )?;
    fs::copy(&real_auth, codex_home.join("auth.json"))?;

    let data_root = temp.path().join("data");
    fs::create_dir_all(&data_root)?;
    let urls = seed_repos(temp.path(), &["api", "client", "shared"])?;

    let host_db = Arc::new(HostDb::open(&data_root)?);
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
    let content = devcroft_next_host::content::ContentManager::new(
        Arc::clone(&registry),
        Arc::clone(&workspaces),
        Arc::clone(&events),
        Arc::clone(&checkout_io_locks),
    );
    let pull_requests =
        std::sync::Arc::new(devcroft_next_host::pull_requests::PullRequestManager::new(
            Arc::clone(&registry),
            Arc::clone(&profiles),
            Arc::clone(&inbox),
            Arc::clone(&events),
        ));
    let mcp = devcroft_next_host::mcp::McpServer::new(
        Arc::clone(&workspaces),
        content,
        devcroft_next_host::wiki::WikiManager::new(data_root.join("wiki"), Arc::clone(&events)),
        pull_requests,
        Arc::new(devcroft_next_host::tasks::TaskManager::new(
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

    let profile = profiles.upsert(UpsertProfileRequest {
        command_id: "cmd-live-prof".to_owned(),
        profile_id: String::new(),
        name: "Live Codex M2.4".to_owned(),
        gh_config_dir: String::new(),
        use_managed_github_config: false,
        git_author_name: "Devcroft Probe".to_owned(),
        git_author_email: "probe@devcroft.local".to_owned(),
        ssh_command: String::new(),
        instructions_md: "Be concise and perform the requested file edits directly without asking for confirmation.".to_owned(),
        skills_dir: String::new(),
        provider_instances: vec![ProviderInstanceInput {
            provider_instance_id: String::new(),
            provider: ProviderKind::Codex as i32,
            display_name: "Codex Live".to_owned(),
            default_model: String::new(),
            default_effort: "low".to_owned(),
            config_json: "{\"approval_policy\":\"never\"}".to_owned(),
            ..Default::default()
        }],
        ..Default::default()
    })?;
    let codex_pi = profile.provider_instances[0].provider_instance_id.clone();
    let managed = data_root
        .join("profiles")
        .join(&profile.directory_name)
        .join(&codex_pi)
        .join("codex/.codex");
    for filename in ["auth.json", "config.toml"] {
        fs::copy(codex_home.join(filename), managed.join(filename))?;
    }

    let ws = workspaces.create(CreateWorkspaceRequest {
        command_id: "cmd-live-ws".to_owned(),
        profile_id: profile.profile_id,
        name: "Live M2.4 WS".to_owned(),
        clone_urls: urls,
        routing_rules_json: String::new(),
    })?;
    let ws_id = ws.summary.context("ws summary")?.workspace_id;

    let task = orchestrator
        .create_session(CreateSessionRequest {
            command_id: "cmd-live-session".into(),
            workspace_id: ws_id.clone(),
            title: "Live Codex single & multi-repo edits".into(),
            initial_prompt: "Reply ready without making changes.".into(),
            provider_instance_id: codex_pi.clone(),
            ..Default::default()
        })
        .await?;
    let session_id = task.summary.context("session summary")?.session_id;
    workspaces.checkout_session_repos(devcroft_next_protocol::v1::CheckoutSessionReposRequest {
        command_id: "cmd-live-checkout".into(),
        workspace_id: ws_id.clone(),
        session_id: session_id.clone(),
        repos: ws
            .repos
            .into_iter()
            .map(|repo| devcroft_next_protocol::v1::CheckoutRepoSpec {
                workspace_repo_id: repo.workspace_repo_id,
                ..Default::default()
            })
            .collect(),
    })?;
    let main_conv = task.main_conversation_id;
    let task_repos_dir = data_root
        .join("workspaces")
        .join(&ws_id)
        .join("sessions")
        .join(&session_id)
        .join("repos");
    let ws_db = registry.open(&ws_id)?;

    // 1. Single-repo direct edit via session_main targeting ONLY `api` (subset-repo lock).
    let single_resp = threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-live-single".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv.clone(),
            provider_instance_id: codex_pi.clone(),
            model: String::new(),
            effort: "low".to_owned(),
            options_json: "{\"approval_policy\":\"never\"}".to_owned(),
            prompt: "Create a file named `SINGLE_EDIT.txt` in the current working directory (`api`) containing the exact single line `SINGLE_CODEX_OK`. Do not modify any other repository. Reply concisely once written.".to_owned(),
            target_repos: vec!["api".to_owned()],
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await?;
    let att_single = single_resp.attempt.context("single attempt admitted")?;
    wait_settled(&threads, &ws_id, &main_conv, &att_single.attempt_id).await?;

    let single_repo_file_verified = fs::read_to_string(task_repos_dir.join("api/SINGLE_EDIT.txt"))
        .is_ok_and(|c| c.trim() == "SINGLE_CODEX_OK");
    let single_cps = ws_db.list_attempt_checkpoints(&att_single.attempt_id)?;
    let single_repo_checkpoint_repos: Vec<String> = single_cps
        .iter()
        .filter(|c| c.after_oid.is_some())
        .map(|c| c.canonical_rel_path.clone())
        .collect();

    // 2. Multi-repo direct edit via session_main unlocked-repo lease (all 3 repos locked at task root):
    //    edit `api/MULTI_API.txt` and `shared/MULTI_SHARED.txt`, leave `client` untouched!
    let multi_resp = threads
        .enqueue_work(EnqueueWorkRequest {
            command_id: "cmd-live-multi".to_owned(),
            workspace_id: ws_id.clone(),
            profile_id: String::new(),
            conversation_id: main_conv.clone(),
            provider_instance_id: codex_pi,
            model: String::new(),
            effort: "low".to_owned(),
            options_json: "{\"approval_policy\":\"never\"}".to_owned(),
            prompt: "From the current task repos root directory, create TWO files:\n\
                     1. `api/MULTI_API.txt` containing `MULTI_API_OK`\n\
                     2. `shared/MULTI_SHARED.txt` containing `MULTI_SHARED_OK`\n\
                     Do NOT touch anything inside `client/`. Reply concisely once both files are written."
                .to_owned(),
            target_repos: Vec::new(),
            anchors_json: "[]".to_owned(),
            expected_revision: 0,
        })
        .await?;
    let att_multi = multi_resp.attempt.context("multi attempt admitted")?;
    wait_settled(&threads, &ws_id, &main_conv, &att_multi.attempt_id).await?;

    let multi_repo_files_verified = fs::read_to_string(task_repos_dir.join("api/MULTI_API.txt"))
        .is_ok_and(|c| c.trim() == "MULTI_API_OK")
        && fs::read_to_string(task_repos_dir.join("shared/MULTI_SHARED.txt"))
            .is_ok_and(|c| c.trim() == "MULTI_SHARED_OK");
    let multi_cps = ws_db.list_attempt_checkpoints(&att_multi.attempt_id)?;
    let multi_repo_checkpoint_repos: Vec<String> = multi_cps
        .iter()
        .filter(|c| c.after_oid.is_some())
        .map(|c| c.canonical_rel_path.clone())
        .collect();
    let untouched_client_pruned = !multi_cps
        .iter()
        .any(|c| c.canonical_rel_path.ends_with("/client"));

    let final_task = workspaces.get_session(&GetSessionRequest {
        workspace_id: ws_id,
        session_id,
    })?;
    let all_locks_released = final_task
        .repos
        .iter()
        .all(|r| r.write_lock_attempt_id.is_empty());

    let report = LiveCodexM24Report {
        codex_version,
        single_repo_attempt_id: att_single.attempt_id,
        single_repo_cwd: att_single.cwd,
        single_repo_file_verified,
        single_repo_checkpoint_repos,
        multi_repo_attempt_id: att_multi.attempt_id,
        multi_repo_cwd: att_multi.cwd,
        multi_repo_files_verified,
        multi_repo_checkpoint_repos,
        untouched_client_pruned,
        all_locks_released,
    };
    println!("{}", serde_json::to_string_pretty(&report)?);

    ensure!(
        report.single_repo_file_verified
            && report.single_repo_checkpoint_repos.len() == 1
            && report.multi_repo_files_verified
            && report.multi_repo_checkpoint_repos.len() == 2
            && report.untouched_client_pruned
            && report.all_locks_released,
        "Live Codex Milestone 2.4 verification failed!"
    );

    Ok(())
}

async fn wait_settled(
    threads: &ThreadManager,
    ws_id: &str,
    conv_id: &str,
    attempt_id: &str,
) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let snap = threads.get_conversation(&GetConversationRequest {
            workspace_id: ws_id.to_owned(),
            profile_id: String::new(),
            conversation_id: conv_id.to_owned(),
            limit: 100,
            before_item_seq: 0,
        })?;
        if let Some(att) = snap.attempts.iter().find(|a| a.attempt_id == attempt_id) {
            let status = AttemptStatus::try_from(att.status).unwrap_or(AttemptStatus::Unspecified);
            match status {
                AttemptStatus::Completed => return Ok(()),
                AttemptStatus::Failed
                | AttemptStatus::Cancelled
                | AttemptStatus::Interrupted
                | AttemptStatus::Uncertain => {
                    anyhow::bail!(
                        "attempt {attempt_id} ended with unexpected status {status:?}: {}",
                        att.error_message
                    );
                }
                _ => {}
            }
        }
        ensure!(
            Instant::now() < deadline,
            "timed out waiting for live Codex attempt {attempt_id}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn seed_repos(base: &Path, names: &[&str]) -> Result<Vec<String>> {
    let mut urls = Vec::new();
    for name in names {
        let repo = base.join("seeds").join(name);
        fs::create_dir_all(&repo)?;
        run_git(&repo, &["init", "-q", "-b", "main"])?;
        fs::write(repo.join("README.md"), format!("# {name}\n"))?;
        run_git(&repo, &["add", "README.md"])?;
        run_git(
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
                "Seed",
            ],
        )?;
        urls.push(repo.to_string_lossy().into_owned());
    }
    Ok(urls)
}

fn run_git(dir: &Path, args: &[&str]) -> Result<()> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output()?;
    ensure!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(())
}
