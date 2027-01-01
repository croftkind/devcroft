use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use devcroft_agent_runtime::{
    ApprovalPolicy, CodexAdapter, ConversationKindContext, DispatchTurnRequest, LaunchContextInput,
    LaunchContextMaterializer, MaterializedLaunchContext, McpServerSpec, NativeSessionRecord,
    ProfileAccountConfig, ProviderAdapter, ProviderDriver, ProviderEvent, RuntimeRequestKind,
    ScriptChunk, ScriptFileWrite, ScriptRequest, ScriptSpec, ScriptedProvider, ScrubbedEnv,
};
use serde_json::Value;
use tokio::sync::mpsc;

// ---------------------------------------------------------------------------
// 2. Credential Scrubbing & Profile Env Isolation
// ---------------------------------------------------------------------------

#[test]
fn credential_scrubbing_isolates_profile_and_scrubs_ambient_secrets() {
    let mut account = ProfileAccountConfig::for_driver(ProviderDriver::Codex);
    account.home_dir = Some(PathBuf::from("/tmp/profile-work/codex"));
    account.gh_config_dir = Some(PathBuf::from("/tmp/profile-work/gh"));
    account.git_author_name = Some("Work Dev".to_owned());
    account.git_author_email = Some("dev@work.example".to_owned());
    account.ssh_command = Some("ssh -i /tmp/work_key".to_owned());

    let mut extra = BTreeMap::new();
    extra.insert(
        "DEVCROFT_SESSION_ROOT".to_owned(),
        "/tmp/ws/sessions/s1/repos".to_owned(),
    );
    let env = ScrubbedEnv::build(&account, &extra);

    assert!(env.unset.contains("OPENAI_API_KEY"));
    assert!(env.unset.contains("CODEX_API_KEY"));
    assert!(env.unset.contains("CODEX_ACCESS_TOKEN"));
    assert!(env.unset.contains("ANTHROPIC_API_KEY"));
    assert!(env.unset.contains("CLAUDE_CODE_OAUTH_TOKEN"));
    assert!(env.unset.contains("GEMINI_API_KEY"));
    assert!(env.unset.contains("GH_TOKEN"));
    assert!(env.unset.contains("GITHUB_TOKEN"));

    assert!(!env.unset.contains("CODEX_HOME"));
    assert_eq!(
        env.set.get("CODEX_HOME").map(String::as_str),
        Some("/tmp/profile-work/codex")
    );
    assert_eq!(
        env.set.get("GH_CONFIG_DIR").map(String::as_str),
        Some("/tmp/profile-work/gh")
    );
    assert_eq!(
        env.set.get("GIT_AUTHOR_NAME").map(String::as_str),
        Some("Work Dev")
    );
    assert_eq!(
        env.set.get("GIT_COMMITTER_EMAIL").map(String::as_str),
        Some("dev@work.example")
    );
    assert_eq!(
        env.set.get("GIT_SSH_COMMAND").map(String::as_str),
        Some("ssh -i /tmp/work_key")
    );
    assert_eq!(
        env.set.get("GIT_TERMINAL_PROMPT").map(String::as_str),
        Some("0")
    );
    assert_eq!(
        env.set.get("DEVCROFT_SESSION_ROOT").map(String::as_str),
        Some("/tmp/ws/sessions/s1/repos")
    );
    assert!(account.uses_isolated_codex_home());

    // A managed account keeps provider and XDG homes inside its own directory.
    let mut managed = account.clone();
    managed.managed_home = Some("/tmp/profile-work".into());
    let managed_env = ScrubbedEnv::build(&managed, &BTreeMap::new());
    assert_eq!(managed_env.set["HOME"], "/tmp/profile-work");
    assert_eq!(
        managed_env.set["XDG_CONFIG_HOME"],
        "/tmp/profile-work/.config"
    );
    assert_eq!(managed_env.set["CODEX_HOME"], "/tmp/profile-work/codex");

    // Prove real OS subprocess env scrubbing strips ambient secrets even if seeded before apply.
    let mut cmd = Command::new("/usr/bin/env");
    cmd.env("OPENAI_API_KEY", "sk-leak-should-be-scrubbed")
        .env("ANTHROPIC_API_KEY", "sk-ant-leak")
        .env("GH_TOKEN", "ghp-leak");
    env.apply_to_std_command(&mut cmd);
    let out = cmd.output().expect("spawn /usr/bin/env");
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(!stdout.contains("OPENAI_API_KEY="));
    assert!(!stdout.contains("ANTHROPIC_API_KEY="));
    assert!(!stdout.contains("GH_TOKEN="));
    assert!(stdout.contains("CODEX_HOME=/tmp/profile-work/codex"));
    assert!(stdout.contains("GH_CONFIG_DIR=/tmp/profile-work/gh"));
}

// ---------------------------------------------------------------------------
// 3. Launch Context Materializer (Zero Checkout Dirtying)
// ---------------------------------------------------------------------------

#[test]
fn launch_context_materializer_composes_profile_workspace_skills_without_dirtying_git() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let profile_skills = tmp.path().join("profile-skills");
    let ws_dir = tmp.path().join("workspace");
    let ws_skills = ws_dir.join("skills");
    let repo_dir = ws_dir.join("tasks/t1/repos/api");
    fs::create_dir_all(profile_skills.join("shared-skill")).unwrap();
    fs::create_dir_all(profile_skills.join("profile-only")).unwrap();
    fs::create_dir_all(ws_skills.join("shared-skill")).unwrap();
    fs::create_dir_all(ws_skills.join("ws-only")).unwrap();
    fs::create_dir_all(&repo_dir).unwrap();

    // Initialize clean git checkout so we can prove zero checkout mutation.
    git_in(&repo_dir, &["init", "--initial-branch=main"]);
    git_in(&repo_dir, &["config", "user.name", "Test"]);
    git_in(&repo_dir, &["config", "user.email", "test@local"]);
    fs::write(repo_dir.join("README.md"), "# api\n").unwrap();
    git_in(&repo_dir, &["add", "."]);
    git_in(
        &repo_dir,
        &["-c", "commit.gpgsign=false", "commit", "-m", "init"],
    );

    fs::write(
        profile_skills.join("shared-skill/SKILL.md"),
        "---\nname: shared-skill\ndescription: Profile version\n---\nProfile body\n",
    )
    .unwrap();
    fs::write(
        profile_skills.join("profile-only/SKILL.md"),
        "---\nname: profile-only\ndescription: From profile\n---\nBody\n",
    )
    .unwrap();
    fs::write(
        ws_skills.join("shared-skill/SKILL.md"),
        "---\nname: shared-skill\ndescription: Workspace override\n---\nWorkspace body\n",
    )
    .unwrap();
    fs::write(
        ws_skills.join("ws-only/SKILL.md"),
        "---\nname: ws-only\ndescription: \"Workspace specific\"\n---\nBody\n",
    )
    .unwrap();
    fs::write(
        ws_dir.join("AGENTS.md"),
        "Always run cargo test before finishing.",
    )
    .unwrap();

    let materialized = LaunchContextMaterializer::materialize(&LaunchContextInput {
        conversation_kind: Some(ConversationKindContext::SessionChild),
        profile_instructions_md: "Prefer concise diffs.".to_owned(),
        profile_skills_dir: Some(profile_skills.clone()),
        workspace_dir: Some(ws_dir.clone()),
        repo_index_md: "### api\nRust backend".to_owned(),
        workspace_repos_root: Some(ws_dir.join("repos")),
        session_repos_root: Some(ws_dir.join("sessions/s1/repos")),
        checked_out_repos: vec!["api".to_owned()],
        locked_repos: vec!["api".to_owned()],
        read_only_sibling_repos: vec!["web".to_owned()],
        linked_tasks_md: Some("## Linked Tasks\n- #7 Fix auth handler".to_owned()),
        conversation_handoff: Some("User: earlier goal\nAssistant: earlier plan".to_owned()),
        extra_instructions_md: Some("Focus only on auth handler.".to_owned()),
        ..LaunchContextInput::default()
    })
    .expect("materialize launch context");

    assert_eq!(materialized.skill_roots.len(), 2);
    assert_eq!(materialized.skills.len(), 3);
    let shared = materialized
        .skills
        .iter()
        .find(|s| s.name == "shared-skill")
        .expect("shared-skill");
    assert_eq!(shared.scope, "workspace");
    assert_eq!(shared.description, "Workspace override");

    let resumed_inst = materialized
        .instructions_for_session(false)
        .expect("resumed instructions");
    assert!(resumed_inst.contains("Prefer concise diffs."));
    assert!(resumed_inst.contains("Always run cargo test before finishing."));
    assert!(resumed_inst.contains("DEVCROFT_SESSION_ROOT"));
    assert!(resumed_inst.contains("DEVCROFT_WORKSPACE_REPOS"));
    assert!(resumed_inst.contains("#7 Fix auth handler"));
    assert!(resumed_inst.contains("list_artifact_topics"));
    assert_eq!(
        materialized
            .env_vars
            .get("DEVCROFT_SESSION_ROOT")
            .map(String::as_str),
        Some(ws_dir.join("sessions/s1/repos").to_str().unwrap())
    );
    assert!(resumed_inst.contains("`api`"));
    assert!(resumed_inst.contains("`web`"));
    assert!(resumed_inst.contains("Workspace override"));
    assert!(resumed_inst.contains("Focus only on auth handler."));
    assert!(!resumed_inst.contains("Prior Conversation Context"));

    let fresh_inst = materialized
        .instructions_for_session(true)
        .expect("fresh instructions");
    assert_eq!(fresh_inst, resumed_inst);
    assert!(!fresh_inst.contains("earlier plan"));
    assert!(!fresh_inst.contains("delegate_child"));

    let main_materialized = LaunchContextMaterializer::materialize(&LaunchContextInput {
        conversation_kind: Some(ConversationKindContext::SessionMain),
        current_provider_instance_id: Some("pi-claude".to_owned()),
        current_model: Some("claude-opus-4-6".to_owned()),
        current_effort: Some("high".to_owned()),
        profile_providers: vec![
            devcroft_agent_runtime::ProviderRoutingSummary {
                provider_instance_id: "pi-claude".to_owned(),
                provider: "claude".to_owned(),
                display_name: "Claude".to_owned(),
                default_model: "claude-sonnet-4-6".to_owned(),
                default_effort: "medium".to_owned(),
                models: vec!["claude-sonnet-4-6 (low, medium)".into()],
            },
            devcroft_agent_runtime::ProviderRoutingSummary {
                provider_instance_id: "pi-codex".to_owned(),
                provider: "codex".to_owned(),
                display_name: "Codex".to_owned(),
                default_model: "gpt-5.4".to_owned(),
                default_effort: "high".to_owned(),
                models: vec![],
            },
        ],
        ..LaunchContextInput::default()
    })
    .expect("materialize session_main launch context");
    let main_inst = main_materialized
        .instructions_for_session(false)
        .expect("session_main instructions");
    assert!(main_inst.contains("## Available Providers and Models"));
    assert!(main_inst.contains("Claude [current]"));
    assert!(main_inst.contains("claude-sonnet-4-6 (low, medium)"));
    assert!(main_inst.contains("delegate_child"));
    assert!(main_inst.contains("Codex (provider: `codex`"));

    // Prove zero files were touched in the Git checkout.
    let status = Command::new("git")
        .args(["status", "--porcelain"])
        .current_dir(&repo_dir)
        .output()
        .expect("git status");
    assert!(status.status.success());
    assert!(
        String::from_utf8_lossy(&status.stdout).trim().is_empty(),
        "LaunchContextMaterializer must never dirty Git checkouts"
    );
}

// ---------------------------------------------------------------------------
// 5. CodexAdapter Wire Contract Tests (Deterministic Mock `codex app-server`)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn codex_adapter_enforces_sandbox_scrubbing_resume_approvals_and_cancel() {
    let tmp = tempfile::tempdir().unwrap();
    let mock_bin = write_mock_codex_binary(tmp.path());
    let adapter = CodexAdapter::with_binary(&mock_bin)
        .with_timeouts(Duration::from_secs(5), Duration::from_millis(400));

    let repo_api = tmp.path().join("repos/api");
    let repo_shared = tmp.path().join("repos/shared");
    let codex_home = tmp.path().join("codex-home");
    let skills_dir = tmp.path().join("skills");
    fs::create_dir_all(&repo_api).unwrap();
    fs::create_dir_all(&repo_shared).unwrap();
    fs::create_dir_all(&codex_home).unwrap();
    fs::create_dir_all(&skills_dir).unwrap();

    let mut account = ProfileAccountConfig::for_driver(ProviderDriver::Codex);
    account.home_dir = Some(codex_home.clone());

    let record_file_1 = tmp.path().join("rec1.json");
    let mut launch_ctx = MaterializedLaunchContext {
        developer_instructions: "Be precise.".to_owned(),
        conversation_handoff: Some("Earlier user context.".to_owned()),
        turn_scope_refresh_md: Some("tasks delta".into()),
        session_fallback_scope: Some("full scope and tasks".into()),
        skill_roots: vec![fs::canonicalize(&skills_dir).unwrap()],
        ..Default::default()
    };
    launch_ctx.env_vars.insert(
        "MOCK_RECORD_PATH".into(),
        record_file_1.to_string_lossy().into_owned(),
    );
    launch_ctx
        .env_vars
        .insert("MOCK_SCENARIO".into(), "approvals_and_question".into());
    launch_ctx.env_vars.insert(
        "DEVCROFT_SESSION_ROOT".into(),
        tmp.path().join("repos").to_string_lossy().into_owned(),
    );

    // Turn 1: fresh thread/start + approvals + question + skills/extraRoots/set + MCP config
    let (tx, mut rx) = mpsc::unbounded_channel();
    let handle = adapter
        .dispatch_turn(
            DispatchTurnRequest {
                attempt_id: "att-1".into(),
                conversation_id: "conv-1".into(),
                provider_instance_id: "pi-1".into(),
                account: account.clone(),
                cwd: repo_api.clone(),
                approval_policy: ApprovalPolicy::OnRequest,
                model: Some("gpt-6.2-sol".into()),
                effort: Some("high".into()),
                prompt: "Run checks".into(),
                attachments: Vec::new(),
                launch_context: launch_ctx.clone(),
                resume_session: None,
                mcp_servers: vec![McpServerSpec::http("devcroft", "http://127.0.0.1:9999/mcp")],
                options_json: "{}".into(),
                ephemeral: false,
            },
            tx,
        )
        .expect("dispatch turn 1");

    let mut stream = String::new();
    let mut saw_pid = false;
    let mut ack_thread = String::new();
    let mut final_text = String::new();
    let mut saw_permission = false;
    let mut saw_question = false;
    let mut titles = Vec::new();
    let mut saw_command_completed = false;

    while let Some(evt) = rx.recv().await {
        match evt {
            ProviderEvent::ProcessStarted { process_pid, .. } => {
                assert!(process_pid > 0);
                saw_pid = true;
            }
            ProviderEvent::Acknowledged {
                native_conversation_id,
                ..
            } => {
                ack_thread = native_conversation_id;
            }
            ProviderEvent::ToolCallFinished {
                exit_code, output, ..
            } => {
                assert_eq!(exit_code, Some(0));
                assert!(output.contains("1 passed"));
                saw_command_completed = true;
            }
            ProviderEvent::RuntimeRequest {
                native_request_id,
                kind,
                ..
            } => match kind {
                RuntimeRequestKind::Permission => {
                    saw_permission = true;
                    handle
                        .answer_request(&native_request_id, "approve", "{}")
                        .unwrap();
                }
                RuntimeRequestKind::Question => {
                    saw_question = true;
                    handle
                        .answer_request(&native_request_id, "option-b", "{}")
                        .unwrap();
                }
            },
            ProviderEvent::TitleUpdated(title) => titles.push(title),
            ProviderEvent::TextDelta { text } => stream.push_str(&text),
            ProviderEvent::Completed { final_text: txt } => {
                final_text = txt;
                break;
            }
            ProviderEvent::Failed { message } => panic!("unexpected failure: {message}"),
            ProviderEvent::Cancelled => panic!("unexpected cancel"),
            _ => {}
        }
    }

    assert!(saw_pid);
    let native_ref: Value = serde_json::from_str(&ack_thread).unwrap();
    assert_eq!(native_ref["id"], "mock-thread-1");
    assert!(saw_permission);
    assert!(saw_question);
    assert!(saw_command_completed);
    assert_eq!(titles, ["Run tests"]);
    assert_eq!(
        stream,
        "Checking files.\n\nRunning tests.\n\nMock turn completed cleanly."
    );
    assert_eq!(final_text, "Mock turn completed cleanly.");

    let rec1: Value = serde_json::from_str(&fs::read_to_string(&record_file_1).unwrap()).unwrap();
    let argv: Vec<String> = serde_json::from_value(rec1["argv"].clone()).unwrap();
    assert!(argv.contains(&"app-server".to_owned()));
    assert!(argv.contains(&"--stdio".to_owned()));
    assert!(argv.contains(&"cli_auth_credentials_store=\"file\"".to_owned()));
    assert_eq!(rec1["env"]["OPENAI_API_KEY"], Value::Null);
    assert_eq!(
        rec1["env"]["CODEX_HOME"].as_str(),
        Some(codex_home.to_string_lossy().as_ref())
    );

    let methods: Vec<&str> = rec1["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|m| m["method"].as_str())
        .collect();
    assert!(methods.contains(&"initialize"));
    assert!(methods.contains(&"skills/extraRoots/set"));
    assert!(methods.contains(&"thread/start"));
    assert!(!methods.contains(&"thread/resume"));
    assert!(methods.contains(&"turn/start"));

    let thread_start = rec1["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["method"] == "thread/start")
        .unwrap();
    assert!(
        !thread_start["params"]["developerInstructions"]
            .as_str()
            .unwrap()
            .contains("Prior Conversation Context")
    );
    assert_eq!(
        thread_start["params"]["config"]["mcp_servers"]["devcroft"]["url"],
        "http://127.0.0.1:9999/mcp"
    );

    let turn_start = rec1["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["method"] == "turn/start")
        .unwrap();
    let text = turn_start["params"]["input"][0]["text"].as_str().unwrap();
    assert!(
        text.starts_with("<prior_conversation_handoff>") && text.contains("Earlier user context.")
    );
    assert_eq!(text.matches("full scope and tasks").count(), 1);
    assert!(!text.contains("tasks delta"));
    // Devcroft does not enforce OS sandboxing; approval policy alone gates interactive prompts.
    assert_eq!(
        turn_start["params"]["sandboxPolicy"]["type"],
        "dangerFullAccess"
    );
    assert_eq!(turn_start["params"]["approvalPolicy"], "on-request");
    assert_eq!(turn_start["params"]["model"], "gpt-6.2-sol");
    assert_eq!(turn_start["params"]["effort"], "high");

    // Verify approval & question response wire formats
    let responses: Vec<&Value> = rec1["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m.get("result").is_some())
        .collect();
    assert!(
        responses
            .iter()
            .any(|r| r["result"]["decision"] == "accept")
    );
    assert!(
        responses
            .iter()
            .any(|r| r["result"]["answers"]["q1"]["answers"][0] == "option-b")
    );

    // Turn 2: matching cwd -> uses `thread/resume` with `excludeTurns: true` & NO handoff
    for (scenario, prompt) in [
        ("simple", "Follow up"),
        ("compact_early", "/compact"),
        ("compact_late", "/compact"),
    ] {
        let record_file_2 = tmp.path().join(format!("{scenario}.json"));
        let mut ctx2 = launch_ctx.clone();
        ctx2.env_vars.insert(
            "MOCK_RECORD_PATH".into(),
            record_file_2.to_string_lossy().into_owned(),
        );
        ctx2.env_vars
            .insert("MOCK_SCENARIO".into(), scenario.into());
        let (tx2, mut rx2) = mpsc::unbounded_channel();
        let _h2 = adapter
            .dispatch_turn(
                DispatchTurnRequest {
                    attempt_id: "att-2".into(),
                    conversation_id: "conv-1".into(),
                    provider_instance_id: "pi-1".into(),
                    account: account.clone(),
                    cwd: repo_api.clone(),
                    approval_policy: ApprovalPolicy::OnRequest,
                    model: None,
                    effort: None,
                    prompt: prompt.into(),
                    attachments: Vec::new(),
                    launch_context: ctx2,
                    resume_session: Some(NativeSessionRecord {
                        native_session_id: "ns-1".into(),
                        conversation_id: "conv-1".into(),
                        provider_instance_id: "pi-1".into(),
                        cwd: repo_api.clone(),
                        native_ref: ack_thread.clone(),
                        coverage_item_seq: 2,
                    }),
                    mcp_servers: Vec::new(),
                    options_json: "{}".into(),
                    ephemeral: false,
                },
                tx2,
            )
            .unwrap();
        let mut completed_2 = false;
        while let Some(evt) = rx2.recv().await {
            if let ProviderEvent::Completed { .. } = evt {
                completed_2 = true;
                break;
            }
        }
        assert!(completed_2);
        let rec2: Value =
            serde_json::from_str(&fs::read_to_string(&record_file_2).unwrap()).unwrap();
        let resume_msg = rec2["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["method"] == "thread/resume")
            .expect("expected thread/resume on matching cwd");
        assert_eq!(resume_msg["params"]["threadId"], "mock-thread-1");
        assert_eq!(resume_msg["params"]["excludeTurns"], true);
        assert!(
            !resume_msg["params"]["developerInstructions"]
                .as_str()
                .unwrap()
                .contains("Prior Conversation Context")
        );

        let messages = rec2["messages"].as_array().unwrap();
        if prompt != "/compact" {
            let turn = messages
                .iter()
                .find(|m| m["method"] == "turn/start")
                .unwrap();
            assert_eq!(
                turn["params"]["input"][0]["text"],
                format!("tasks delta\n\n{prompt}")
            );
        }
        assert_eq!(
            messages
                .iter()
                .any(|m| m["method"] == "thread/compact/start"
                    && m["params"]["threadId"] == "mock-thread-1"),
            prompt == "/compact"
        );
        assert_eq!(
            messages.iter().any(|m| m["method"] == "turn/start"),
            prompt != "/compact"
        );
    }
    // Turn 3: incompatible cwd, account, or policy starts fresh with the handoff.
    let mut other_account = account.clone();
    let other_home = tmp.path().join("other-codex-home");
    fs::create_dir(&other_home).unwrap();
    other_account.home_dir = Some(other_home);
    let mut signed_in_again = account.clone();
    signed_in_again.login_generation = Some("new-login".into());
    for (scope, cwd, account, approval_policy) in [
        ("cwd", &repo_shared, &account, ApprovalPolicy::OnRequest),
        (
            "account",
            &repo_api,
            &other_account,
            ApprovalPolicy::OnRequest,
        ),
        (
            "re-login",
            &repo_api,
            &signed_in_again,
            ApprovalPolicy::OnRequest,
        ),
        ("policy", &repo_api, &account, ApprovalPolicy::Never),
    ] {
        let record_file = tmp.path().join(format!("rec3-{scope}.json"));
        let mut ctx = launch_ctx.clone();
        ctx.env_vars.insert(
            "MOCK_RECORD_PATH".into(),
            record_file.to_string_lossy().into_owned(),
        );
        ctx.env_vars.insert("MOCK_SCENARIO".into(), "simple".into());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let _handle = adapter
            .dispatch_turn(
                DispatchTurnRequest {
                    attempt_id: format!("att-3-{scope}"),
                    conversation_id: "conv-1".into(),
                    provider_instance_id: "pi-1".into(),
                    account: account.clone(),
                    cwd: cwd.clone(),
                    approval_policy,
                    model: None,
                    effort: None,
                    prompt: "Incompatible session scope".into(),
                    attachments: Vec::new(),
                    launch_context: ctx,
                    resume_session: Some(NativeSessionRecord {
                        native_session_id: "ns-1".into(),
                        conversation_id: "conv-1".into(),
                        provider_instance_id: "pi-1".into(),
                        cwd: repo_api.clone(),
                        native_ref: ack_thread.clone(),
                        coverage_item_seq: 2,
                    }),
                    mcp_servers: Vec::new(),
                    options_json: "{}".into(),
                    ephemeral: false,
                },
                tx,
            )
            .unwrap();
        while let Some(evt) = rx.recv().await {
            if matches!(evt, ProviderEvent::Completed { .. }) {
                break;
            }
        }
        let record: Value =
            serde_json::from_str(&fs::read_to_string(record_file).unwrap()).unwrap();
        let messages = record["messages"].as_array().unwrap();
        assert!(
            !messages.iter().any(|m| m["method"] == "thread/resume"),
            "mismatched {scope} must not call thread/resume"
        );
        let fresh = messages
            .iter()
            .find(|m| m["method"] == "thread/start")
            .unwrap();
        assert!(
            !fresh["params"]["developerInstructions"]
                .as_str()
                .unwrap()
                .contains("Earlier user context.")
        );
    }

    // Turn 4: resume error falls back cleanly to `thread/start`
    let record_file_4 = tmp.path().join("rec4.json");
    let mut ctx4 = launch_ctx.clone();
    ctx4.env_vars.insert(
        "MOCK_RECORD_PATH".into(),
        record_file_4.to_string_lossy().into_owned(),
    );
    ctx4.env_vars
        .insert("MOCK_SCENARIO".into(), "resume_error".into());
    let (tx4, mut rx4) = mpsc::unbounded_channel();
    let _h4 = adapter
        .dispatch_turn(
            DispatchTurnRequest {
                attempt_id: "att-4".into(),
                conversation_id: "conv-1".into(),
                provider_instance_id: "pi-1".into(),
                account: account.clone(),
                cwd: repo_api.clone(),
                approval_policy: ApprovalPolicy::OnRequest,
                model: None,
                effort: None,
                prompt: "Fallback after missing rollout".into(),
                attachments: Vec::new(),
                launch_context: ctx4,
                resume_session: Some(NativeSessionRecord {
                    native_session_id: "ns-gone".into(),
                    conversation_id: "conv-1".into(),
                    provider_instance_id: "pi-1".into(),
                    cwd: repo_api.clone(),
                    native_ref: ack_thread.clone(),
                    coverage_item_seq: 1,
                }),
                mcp_servers: Vec::new(),
                options_json: "{}".into(),
                ephemeral: false,
            },
            tx4,
        )
        .unwrap();
    let mut fallback_ok = false;
    while let Some(evt) = rx4.recv().await {
        if matches!(evt, ProviderEvent::Completed { .. }) {
            fallback_ok = true;
            break;
        }
    }
    assert!(fallback_ok);
    let rec4: Value = serde_json::from_str(&fs::read_to_string(&record_file_4).unwrap()).unwrap();
    let m4: Vec<&str> = rec4["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|m| m["method"].as_str())
        .collect();
    assert!(m4.contains(&"thread/resume"));
    assert!(m4.contains(&"thread/start"));
    let wire = rec4["messages"].to_string();
    assert_eq!(wire.matches("full scope and tasks").count(), 1);
    assert!(!wire.contains("tasks delta"));
    assert!(
        rec4["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|message| message["method"] == "turn/start")
            .unwrap()["params"]["input"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Earlier user context.")
    );

    // Turn 5: cancel sends `turn/interrupt` and emits `Cancelled`
    let record_file_5 = tmp.path().join("rec5.json");
    let mut ctx5 = launch_ctx.clone();
    ctx5.env_vars.insert(
        "MOCK_RECORD_PATH".into(),
        record_file_5.to_string_lossy().into_owned(),
    );
    ctx5.env_vars
        .insert("MOCK_SCENARIO".into(), "wait_interrupt".into());
    let (tx5, mut rx5) = mpsc::unbounded_channel();
    let h5 = adapter
        .dispatch_turn(
            DispatchTurnRequest {
                attempt_id: "att-5".into(),
                conversation_id: "conv-1".into(),
                provider_instance_id: "pi-1".into(),
                account: account.clone(),
                cwd: repo_api.clone(),
                approval_policy: ApprovalPolicy::Never,
                model: None,
                effort: None,
                prompt: "Long turn".into(),
                attachments: Vec::new(),
                launch_context: ctx5,
                resume_session: None,
                mcp_servers: Vec::new(),
                options_json: "{}".into(),
                ephemeral: true,
            },
            tx5,
        )
        .unwrap();
    let mut cancelled = false;
    while let Some(evt) = rx5.recv().await {
        match evt {
            ProviderEvent::Acknowledged { .. } => {
                h5.cancel().unwrap();
            }
            ProviderEvent::Cancelled => {
                cancelled = true;
                break;
            }
            ProviderEvent::Completed { .. } | ProviderEvent::Failed { .. } => {
                panic!("expected Cancelled, got {evt:?}");
            }
            _ => {}
        }
    }
    assert!(cancelled);
    let rec5: Value = serde_json::from_str(&fs::read_to_string(&record_file_5).unwrap()).unwrap();
    assert!(
        rec5["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["method"] == "turn/interrupt")
    );

    // Turn 6: unresponsive cancel hits grace timeout and force-kills the process group cleanly
    let mut ctx6 = launch_ctx;
    ctx6.env_vars
        .insert("MOCK_SCENARIO".into(), "ignore_interrupt".into());
    ctx6.env_vars.remove("MOCK_RECORD_PATH");
    let (tx6, mut rx6) = mpsc::unbounded_channel();
    let h6 = adapter
        .dispatch_turn(
            DispatchTurnRequest {
                attempt_id: "att-6".into(),
                conversation_id: "conv-1".into(),
                provider_instance_id: "pi-1".into(),
                account,
                cwd: repo_api,
                approval_policy: ApprovalPolicy::Never,
                model: None,
                effort: None,
                prompt: "Stuck turn".into(),
                attachments: Vec::new(),
                launch_context: ctx6,
                resume_session: None,
                mcp_servers: Vec::new(),
                options_json: "{}".into(),
                ephemeral: true,
            },
            tx6,
        )
        .unwrap();
    let mut force_cancelled = false;
    let mut stuck_pid = 0u32;
    while let Some(evt) = rx6.recv().await {
        match evt {
            ProviderEvent::ProcessStarted { process_pid, .. } => {
                stuck_pid = process_pid;
            }
            ProviderEvent::Acknowledged { .. } => {
                h6.cancel().unwrap();
            }
            ProviderEvent::Cancelled => {
                force_cancelled = true;
                break;
            }
            ProviderEvent::Completed { .. } | ProviderEvent::Failed { .. } => {
                panic!("expected Cancelled via grace timeout, got {evt:?}");
            }
            _ => {}
        }
    }
    assert!(force_cancelled);
    assert!(stuck_pid > 0);
    assert!(
        !devcroft_agent_runtime::is_process_alive(stuck_pid, None),
        "force-killed codex subprocess must be reaped"
    );
}

#[tokio::test]
async fn codex_adapter_reaps_surviving_descendant_holding_stderr_before_settling() {
    let tmp = tempfile::tempdir().unwrap();
    let mock_bin = write_mock_codex_binary(tmp.path());
    let adapter = CodexAdapter::with_binary(&mock_bin)
        .with_timeouts(Duration::from_secs(5), Duration::from_secs(2));

    let repo_api = tmp.path().join("api");
    let codex_home = tmp.path().join("codex-home");
    let child_pid_file = tmp.path().join("descendant.pid");
    fs::create_dir_all(&repo_api).unwrap();
    fs::create_dir_all(&codex_home).unwrap();

    let mut account = ProfileAccountConfig::for_driver(ProviderDriver::Codex);
    account.home_dir = Some(codex_home);

    let mut launch_ctx = MaterializedLaunchContext::default();
    launch_ctx
        .env_vars
        .insert("MOCK_SCENARIO".into(), "surviving_descendant".into());
    launch_ctx.env_vars.insert(
        "MOCK_CHILD_PID_PATH".into(),
        child_pid_file.to_string_lossy().into_owned(),
    );

    let (tx, mut rx) = mpsc::unbounded_channel();
    let handle = adapter
        .dispatch_turn(
            DispatchTurnRequest {
                attempt_id: "att-desc".into(),
                conversation_id: "conv-desc".into(),
                provider_instance_id: "pi-1".into(),
                account,
                cwd: repo_api,
                approval_policy: ApprovalPolicy::Never,
                model: None,
                effort: None,
                prompt: "Spawn stubborn child".into(),
                attachments: Vec::new(),
                launch_context: launch_ctx,
                resume_session: None,
                mcp_servers: Vec::new(),
                options_json: "{}".into(),
                ephemeral: true,
            },
            tx,
        )
        .expect("dispatch surviving-descendant turn");

    let mut leader_pid = 0u32;
    let settled = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(evt) = rx.recv().await {
            match evt {
                ProviderEvent::ProcessStarted { process_pid, .. } => {
                    leader_pid = process_pid;
                }
                ProviderEvent::Completed { final_text } => {
                    assert_eq!(final_text, "done with child");
                    return true;
                }
                ProviderEvent::Failed { message } => panic!("unexpected failure: {message}"),
                ProviderEvent::StopUnconfirmed { message, .. } => {
                    panic!("expected group kill confirmation, got StopUnconfirmed: {message}")
                }
                _ => {}
            }
        }
        false
    })
    .await
    .expect("turn must settle promptly without hanging on inherited stderr");
    assert!(settled);

    let descendant_pid: u32 = fs::read_to_string(&child_pid_file)
        .expect("descendant pid file written")
        .trim()
        .parse()
        .expect("parse descendant pid");
    assert!(descendant_pid > 0);
    assert!(
        !devcroft_agent_runtime::is_process_alive(descendant_pid, None),
        "surviving descendant in provider process group must be terminated before Completed"
    );
    assert!(
        !devcroft_agent_runtime::is_process_group_alive(leader_pid),
        "provider process group must be empty before Completed"
    );
    assert_eq!(handle.process_pid(), None);
}

// ---------------------------------------------------------------------------
// 6. ScriptedProvider Tests (Streaming, Requests, Guarded Writes, Cancel)
// ---------------------------------------------------------------------------

#[tokio::test]
async fn scripted_provider_supports_streaming_requests_and_workspace_writes() {
    let tmp = tempfile::tempdir().unwrap();
    let repo_dir = tmp.path().join("api");
    let outside_dir = tmp.path().join("web");
    fs::create_dir_all(&repo_dir).unwrap();
    fs::create_dir_all(&outside_dir).unwrap();

    let adapter = ScriptedProvider;
    let spec = ScriptSpec {
        ack_delay_ms: 5,
        chunks: vec![ScriptChunk {
            text: "Working...".into(),
            delay_ms: 5,
        }],
        requests: vec![ScriptRequest {
            native_request_id: "req-1".into(),
            kind: "permission".into(),
            title: "Write file?".into(),
            detail: "hello.txt".into(),
            options: vec!["approve".into(), "deny".into()],
            duplicate_once: false,
            delay_ms: 5,
        }],
        write_files: vec![
            ScriptFileWrite {
                rel_path: "hello.txt".into(),
                content: "from scripted\n".into(),
            },
            ScriptFileWrite {
                rel_path: "../web/shared.txt".into(),
                content: "from scripted\n".into(),
            },
        ],
        post_request_chunks: vec![ScriptChunk {
            text: "Done.".into(),
            delay_ms: 5,
        }],
        ..ScriptSpec::default()
    };

    let (tx, mut rx) = mpsc::unbounded_channel();
    let handle = adapter
        .dispatch_turn(
            DispatchTurnRequest {
                attempt_id: "att-s1".into(),
                conversation_id: "conv-s1".into(),
                provider_instance_id: "pi-scripted".into(),
                account: ProfileAccountConfig::for_driver(ProviderDriver::Scripted),
                cwd: repo_dir.clone(),
                approval_policy: ApprovalPolicy::OnRequest,
                model: None,
                effort: None,
                prompt: "Write hello".into(),
                attachments: Vec::new(),
                launch_context: MaterializedLaunchContext::default(),
                resume_session: None,
                mcp_servers: Vec::new(),
                options_json: serde_json::to_string(&spec).unwrap(),
                ephemeral: true,
            },
            tx,
        )
        .unwrap();

    let mut completed = false;
    while let Some(evt) = rx.recv().await {
        match evt {
            ProviderEvent::RuntimeRequest {
                native_request_id, ..
            } => {
                handle
                    .answer_request(&native_request_id, "approve", "{}")
                    .unwrap();
            }
            ProviderEvent::Completed { .. } => {
                completed = true;
                break;
            }
            ProviderEvent::Failed { message } => panic!("unexpected failure: {message}"),
            _ => {}
        }
    }
    assert!(completed);
    assert_eq!(
        fs::read_to_string(repo_dir.join("hello.txt")).unwrap(),
        "from scripted\n"
    );

    assert_eq!(
        fs::read_to_string(outside_dir.join("shared.txt")).unwrap(),
        "from scripted\n"
    );
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn git_in(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

fn write_mock_codex_binary(dir: &Path) -> PathBuf {
    let script_path = dir.join("mock-codex");
    let script = r#"#!/usr/bin/env python3
import json, os, sys

record_path = os.environ.get("MOCK_RECORD_PATH")
scenario = os.environ.get("MOCK_SCENARIO", "simple")
recorded = {
    "argv": sys.argv[1:],
    "cwd": os.getcwd(),
    "env": {
        "OPENAI_API_KEY": os.environ.get("OPENAI_API_KEY"),
        "CODEX_HOME": os.environ.get("CODEX_HOME"),
        "TMPDIR": os.environ.get("TMPDIR"),
        "DEVCROFT_SESSION_ROOT": os.environ.get("DEVCROFT_SESSION_ROOT"),
    },
    "messages": [],
}

def save():
    if record_path:
        with open(record_path, "w") as f:
            json.dump(recorded, f)

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

active_thread = "mock-thread-1"
active_turn = "mock-turn-1"
awaiting_approval = False
awaiting_question = False

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    recorded["messages"].append(msg)
    save()

    method = msg.get("method")
    msg_id = msg.get("id")

    if method == "initialize":
        send({"jsonrpc": "2.0", "id": msg_id, "result": {"platformFamily": "unix"}})
    elif method == "initialized":
        pass
    elif method == "skills/extraRoots/set":
        send({"jsonrpc": "2.0", "id": msg_id, "result": {}})
    elif method == "thread/resume":
        if scenario == "resume_error":
            send({"jsonrpc": "2.0", "id": msg_id, "error": {"code": -32000, "message": "thread not found"}})
        else:
            active_thread = msg["params"]["threadId"]
            send({"jsonrpc": "2.0", "id": msg_id, "result": {"thread": {"id": active_thread}}})
    elif method == "thread/start":
        active_thread = "mock-thread-1"
        send({"jsonrpc": "2.0", "id": msg_id, "result": {"thread": {"id": active_thread}}})
    elif method == "thread/compact/start":
        turn = {"id": "compact-1", "status": "inProgress"}
        started = {"method": "turn/started", "params": {"threadId": active_thread, "turn": turn}}
        if scenario == "compact_early":
            send(started)
        send({"jsonrpc": "2.0", "id": msg_id, "result": {}})
        if scenario == "compact_late":
            send(started)
        turn["status"] = "completed"
        send({"method": "turn/completed", "params": {"threadId": active_thread, "turn": turn}})
    elif method == "turn/start":
        active_turn = "mock-turn-1"
        send({"jsonrpc": "2.0", "id": msg_id, "result": {"turn": {"id": active_turn, "status": "inProgress"}}})
        if scenario == "approvals_and_question":
            for thread, title in [("other", "Ignore"), (active_thread, "Run tests")]:
                send({"jsonrpc": "2.0", "method": "thread/name/updated",
                      "params": {"threadId": thread, "threadName": title}})
            awaiting_approval = True
            send({
                "jsonrpc": "2.0",
                "id": 100,
                "method": "item/commandExecution/requestApproval",
                "params": {
                    "threadId": active_thread,
                    "turnId": active_turn,
                    "itemId": "exec-1",
                    "command": "cargo test",
                    "cwd": os.getcwd(),
                    "reason": "Run test suite"
                }
            })
        elif scenario == "surviving_descendant":
            import subprocess
            child_pid_path = os.environ.get("MOCK_CHILD_PID_PATH")
            # Spawn a descendant in the same process group that ignores SIGTERM and holds stderr open.
            child = subprocess.Popen(
                [sys.executable, "-c", "import signal, time; signal.signal(signal.SIGTERM, signal.SIG_IGN); time.sleep(30)"],
                stdin=subprocess.DEVNULL,
                stdout=subprocess.DEVNULL,
                stderr=sys.stderr,
                close_fds=False,
            )
            if child_pid_path:
                with open(child_pid_path, "w") as f:
                    f.write(str(child.pid))
            send({
                "jsonrpc": "2.0",
                "method": "turn/completed",
                "params": {
                    "threadId": active_thread,
                    "turn": {
                        "id": active_turn,
                        "status": "completed",
                        "items": [{"type": "agentMessage", "phase": "final_answer", "text": "done with child"}]
                    }
                }
            })
        elif scenario in ("wait_interrupt", "ignore_interrupt"):
            send({
                "jsonrpc": "2.0",
                "method": "item/agentMessage/delta",
                "params": {"delta": "starting...", "threadId": active_thread, "turnId": active_turn}
            })
        else:
            send({
                "jsonrpc": "2.0",
                "method": "item/agentMessage/delta",
                "params": {"delta": "ok", "threadId": active_thread, "turnId": active_turn}
            })
            send({
                "jsonrpc": "2.0",
                "method": "turn/completed",
                "params": {"threadId": active_thread, "turn": {"id": active_turn, "status": "completed", "items": [{"type": "agentMessage", "phase": "final_answer", "text": "ok"}]}}
            })
    elif method == "turn/interrupt":
        send({"jsonrpc": "2.0", "id": msg_id, "result": {}})
        if scenario != "ignore_interrupt":
            send({
                "jsonrpc": "2.0",
                "method": "turn/completed",
                "params": {"threadId": active_thread, "turn": {"id": active_turn, "status": "interrupted"}}
            })
    elif "result" in msg:
        if awaiting_approval and msg.get("id") == 100:
            awaiting_approval = False
            send({
                "jsonrpc": "2.0",
                "method": "item/completed",
                "params": {
                    "threadId": active_thread,
                    "turnId": active_turn,
                    "item": {
                        "id": "exec-1",
                        "type": "commandExecution",
                        "command": "cargo test",
                        "exitCode": 0,
                        "aggregatedOutput": "test result: ok. 1 passed\n",
                        "status": "completed"
                    }
                }
            })
            awaiting_question = True
            send({
                "jsonrpc": "2.0",
                "id": 101,
                "method": "item/tool/requestUserInput",
                "params": {
                    "threadId": active_thread,
                    "turnId": active_turn,
                    "itemId": "q-item",
                    "isBlocking": True,
                    "questions": [{
                        "id": "q1",
                        "header": "Pick option",
                        "question": "Which option?",
                        "options": [
                            {"label": "option-a", "description": "A"},
                            {"label": "option-b", "description": "B"}
                        ]
                    }]
                }
            })
        elif awaiting_question and msg.get("id") == 101:
            awaiting_question = False
            for parts in [["Checking ", "files."], ["Running tests."]]:
                for part in parts:
                    send({"jsonrpc": "2.0", "method": "item/agentMessage/delta",
                          "params": {"delta": part, "threadId": active_thread, "turnId": active_turn}})
                send({"jsonrpc": "2.0", "method": "item/completed",
                      "params": {"threadId": active_thread, "turnId": active_turn,
                                 "item": {"type": "agentMessage", "phase": "commentary", "text": "".join(parts)}}})
            send({
                "jsonrpc": "2.0",
                "method": "item/agentMessage/delta",
                "params": {"delta": "Mock turn completed cleanly.", "threadId": active_thread, "turnId": active_turn}
            })
            send({
                "jsonrpc": "2.0",
                "method": "turn/completed",
                "params": {
                    "threadId": active_thread,
                    "turn": {
                        "id": active_turn,
                        "status": "completed",
                        "items": [{"type": "agentMessage", "phase": "final_answer", "text": "Mock turn completed cleanly."}]
                    }
                }
            })

save()
"#;
    fs::write(&script_path, script).expect("write mock codex script");
    fs::set_permissions(&script_path, fs::Permissions::from_mode(0o755))
        .expect("chmod mock codex script");
    script_path
}

fn write_mock_claude_script(dir: &Path, log_path: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let script_path = dir.join("mock_claude.py");
    let script = format!(
        r#"#!/usr/bin/env python3
import json, os, sys, time

LOG = {log_path:?}
record = {{
    "argv": sys.argv[1:],
    "claude_config_dir": os.environ.get("CLAUDE_CONFIG_DIR"),
    "anthropic_config_dir": os.environ.get("ANTHROPIC_CONFIG_DIR"),
    "anthropic_api_key": os.environ.get("ANTHROPIC_API_KEY"),
    "events": [],
}}

def save():
    with open(LOG, "w") as f:
        json.dump(record, f)

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

save()

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    record["events"].append(msg)
    save()
    t = msg.get("type")
    if t == "control_request":
        req = msg.get("request", {{}})
        st = req.get("subtype")
        req_id = msg.get("request_id")
        if st == "initialize":
            send({{
                "type": "control_response",
                "response": {{
                    "subtype": "success",
                    "request_id": req_id,
                    "response": {{
                        "account": {{"apiProvider": "firstParty", "email": "test@example.com"}},
                        "models": [
                            {{
                                "value": "default",
                                "displayName": "Default (recommended)",
                                "description": "Opus 5.5",
                                "supportedEffortLevels": ["low", "medium", "high"]
                            }},
                            {{
                                "value": "sonnet",
                                "displayName": "Sonnet 5.5",
                                "description": "Efficient",
                                "supportedEffortLevels": ["low", "high"]
                            }}
                        ]
                    }}
                }}
            }})
        elif st == "interrupt":
            send({{
                "type": "control_response",
                "response": {{
                    "subtype": "success",
                    "request_id": req_id,
                    "response": {{"still_queued": []}}
                }}
            }})
            send({{
                "type": "result",
                "subtype": "error_during_execution",
                "is_error": True,
                "session_id": "claude-sess-1",
                "errors": ["interrupted"]
            }})
            break
    elif t == "user":
        content = msg.get("message", {{}}).get("content", "")
        send({{
            "type": "system",
            "subtype": "init",
            "session_id": "claude-sess-1",
            "model": "sonnet"
        }})
        if "HOLD_FOR_CANCEL" in content:
            send({{
                "type": "assistant",
                "message": {{"content": [{{"type": "text", "text": "Waiting..."}}]}}
            }})
            continue
        if "FULL_FLOW" in content:
            # 1. Ask for permission to write to a sibling file
            send({{
                "type": "control_request",
                "request_id": "req-escape-direct",
                "request": {{
                    "subtype": "can_use_tool",
                    "tool_name": "Write",
                    "display_name": "Write",
                    "input": {{"file_path": "../web/secret.txt", "content": "bad"}}
                }}
            }})
            # 2. Ask for permission through a symlink
            send({{
                "type": "control_request",
                "request_id": "req-escape-symlink",
                "request": {{
                    "subtype": "can_use_tool",
                    "tool_name": "Write",
                    "display_name": "Write",
                    "input": {{"file_path": "escape_link/secret.txt", "content": "bad"}}
                }}
            }})
            # 3. Ask for a valid local write permission
            send({{
                "type": "control_request",
                "request_id": "req-write-ok",
                "request": {{
                    "subtype": "can_use_tool",
                    "tool_name": "Write",
                    "display_name": "Write",
                    "description": "Write local file",
                    "input": {{"file_path": "ok.txt", "content": "hello"}}
                }}
            }})
            # 4. Ask an interactive question
            send({{
                "type": "control_request",
                "request_id": "req-question",
                "request": {{
                    "subtype": "can_use_tool",
                    "tool_name": "AskUserQuestion",
                    "input": {{
                        "questions": [{{
                            "question": "Pick a color",
                            "header": "Color",
                            "options": [
                                {{"label": "Indigo", "description": "Blue"}},
                                {{"label": "Amber", "description": "Gold"}}
                            ]
                        }}]
                    }}
                }}
            }})
            continue
        send({{
            "type": "assistant",
            "message": {{"content": [{{"type": "text", "text": "Simple reply: " + content}}]}}
        }})
        send({{
            "type": "result",
            "subtype": "success",
            "is_error": False,
            "session_id": "claude-sess-1",
            "result": "Simple reply: " + content
        }})
        break
    elif t == "control_response":
        resp = msg.get("response", {{}})
        if resp.get("request_id") == "req-question":
            ans = resp.get("response", {{}}).get("updatedInput", {{}}).get("answers", {{}}).get("Pick a color", "")
            send({{
                "type": "assistant",
                "message": {{
                    "content": [
                        {{"type": "tool_use", "id": "tu-1", "name": "Bash", "input": {{"command": "echo hi"}}}},
                        {{"type": "text", "text": "Picked " + ans}}
                    ]
                }}
            }})
            send({{
                "type": "user",
                "message": {{
                    "content": [
                        {{"type": "tool_result", "tool_use_id": "tu-1", "content": "hi", "is_error": False}}
                    ]
                }}
            }})
            send({{
                "type": "result",
                "subtype": "success",
                "is_error": False,
                "session_id": "claude-sess-1",
                "result": "Picked " + ans
            }})
            break

save()
"#
    );
    fs::write(&script_path, script).expect("write mock claude script");
    fs::set_permissions(&script_path, fs::Permissions::from_mode(0o755))
        .expect("chmod mock claude script");
    script_path
}

#[tokio::test]
async fn claude_adapter_supports_models_approvals_questions_resume_and_cancel() {
    let tmp = tempfile::tempdir().unwrap();
    let api_dir = tmp.path().join("api");
    let web_dir = tmp.path().join("web");
    let claude_home = tmp.path().join("claude-home");
    fs::create_dir_all(&api_dir).unwrap();
    fs::create_dir_all(&web_dir).unwrap();
    fs::create_dir_all(&claude_home).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&web_dir, api_dir.join("escape_link")).unwrap();

    let log_path = tmp.path().join("claude-log.json");
    let mock_bin = write_mock_claude_script(tmp.path(), &log_path);
    let adapter = devcroft_agent_runtime::ClaudeAdapter::with_binary(&mock_bin);

    let mut account = ProfileAccountConfig::for_driver(ProviderDriver::Claude);
    account.home_dir = Some(claude_home.clone());

    // 1. Live model discovery
    let (state, models) = adapter
        .discover_models(&account)
        .await
        .expect("discover models");
    assert_eq!(
        state,
        devcroft_agent_runtime::ProviderAvailabilityState::Authenticated
    );
    assert_eq!(models.len(), 2);
    assert_eq!(models[0].slug, "default");
    assert!(models[0].is_default);
    assert_eq!(models[1].slug, "sonnet");

    // 2. Full flow: containment auto-deny, permission approval, question round-trip, duplicate answer
    let (tx, mut rx) = mpsc::unbounded_channel();
    let handle = adapter
        .dispatch_turn(
            DispatchTurnRequest {
                attempt_id: "att-c1".into(),
                conversation_id: "conv-c1".into(),
                provider_instance_id: "pi-claude".into(),
                account: account.clone(),
                cwd: api_dir.clone(),
                approval_policy: ApprovalPolicy::OnRequest,
                model: Some("sonnet".into()),
                effort: Some("high".into()),
                prompt: "FULL_FLOW".into(),
                attachments: Vec::new(),
                launch_context: MaterializedLaunchContext::default(),
                resume_session: None,
                mcp_servers: Vec::new(),
                options_json: "{}".into(),
                ephemeral: false,
            },
            tx,
        )
        .expect("dispatch_turn");

    let mut ack_ref = None;
    let mut final_text = None;
    let mut prompted_ids = Vec::new();
    let mut saw_command = false;

    while let Some(evt) = rx.recv().await {
        match evt {
            ProviderEvent::Acknowledged {
                native_conversation_id,
                ..
            } => {
                ack_ref = Some(native_conversation_id);
            }
            ProviderEvent::RuntimeRequest {
                native_request_id,
                kind,
                ..
            } => {
                prompted_ids.push(native_request_id.clone());
                match kind {
                    RuntimeRequestKind::Permission => {
                        handle
                            .answer_request(&native_request_id, "allow", "{}")
                            .unwrap();
                        // Duplicate answer must be ignored cleanly
                        let _ = handle.answer_request(&native_request_id, "deny", "{}");
                    }
                    RuntimeRequestKind::Question => {
                        handle
                            .answer_request(&native_request_id, "answer", r#""Indigo""#)
                            .unwrap();
                    }
                }
            }
            ProviderEvent::ToolCallStarted { target, .. } => {
                if target == "echo hi" {
                    saw_command = true;
                }
            }
            ProviderEvent::Completed { final_text: text } => {
                final_text = Some(text);
                break;
            }
            ProviderEvent::Failed { message } => panic!("unexpected failure: {message}"),
            _ => {}
        }
    }

    assert_eq!(
        prompted_ids,
        vec![
            "req-escape-direct",
            "req-escape-symlink",
            "req-write-ok",
            "req-question"
        ]
    );
    assert!(saw_command);
    assert_eq!(final_text.as_deref(), Some("Picked Indigo"));
    let native_ref = ack_ref.expect("acknowledged native_ref");

    let log: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&log_path).unwrap()).unwrap();
    assert_eq!(
        log["claude_config_dir"].as_str(),
        Some(claude_home.to_string_lossy().as_ref())
    );
    assert!(log["anthropic_api_key"].is_null());
    let events = log["events"].as_array().unwrap();
    for approved_id in ["req-escape-direct", "req-escape-symlink"] {
        let resp = events
            .iter()
            .find(|e| e["type"] == "control_response" && e["response"]["request_id"] == approved_id)
            .expect("allow control_response");
        assert_eq!(resp["response"]["response"]["behavior"], "allow");
    }

    // 3. Compatible resume passes `--resume claude-sess-1`
    let (tx2, mut rx2) = mpsc::unbounded_channel();
    let _h2 = adapter
        .dispatch_turn(
            DispatchTurnRequest {
                attempt_id: "att-c2".into(),
                conversation_id: "conv-c1".into(),
                provider_instance_id: "pi-claude".into(),
                account: account.clone(),
                cwd: api_dir.clone(),
                approval_policy: ApprovalPolicy::OnRequest,
                model: Some("sonnet".into()),
                effort: Some("high".into()),
                prompt: "Follow up".into(),
                attachments: Vec::new(),
                launch_context: MaterializedLaunchContext::default(),
                resume_session: Some(NativeSessionRecord {
                    native_session_id: "ns-1".into(),
                    conversation_id: "conv-c1".into(),
                    provider_instance_id: "pi-claude".into(),
                    cwd: api_dir.clone(),
                    native_ref: native_ref.clone(),
                    coverage_item_seq: 1,
                }),
                mcp_servers: Vec::new(),
                options_json: "{}".into(),
                ephemeral: false,
            },
            tx2,
        )
        .expect("dispatch resume turn");
    while let Some(evt) = rx2.recv().await {
        if matches!(evt, ProviderEvent::Completed { .. }) {
            break;
        }
    }
    let log2: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&log_path).unwrap()).unwrap();
    let argv2: Vec<String> = log2["argv"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    assert!(
        argv2.windows(2).any(|w| w == ["--resume", "claude-sess-1"]),
        "expected --resume claude-sess-1 in {argv2:?}"
    );

    // 4. Cancellation sends interrupt and settles Cancelled cleanly
    let (tx3, mut rx3) = mpsc::unbounded_channel();
    let h3 = adapter
        .dispatch_turn(
            DispatchTurnRequest {
                attempt_id: "att-c3".into(),
                conversation_id: "conv-c1".into(),
                provider_instance_id: "pi-claude".into(),
                account,
                cwd: api_dir.clone(),
                approval_policy: ApprovalPolicy::OnRequest,
                model: None,
                effort: None,
                prompt: "HOLD_FOR_CANCEL".into(),
                attachments: Vec::new(),
                launch_context: MaterializedLaunchContext::default(),
                resume_session: None,
                mcp_servers: Vec::new(),
                options_json: "{}".into(),
                ephemeral: false,
            },
            tx3,
        )
        .expect("dispatch cancel turn");

    let mut cancelled = false;
    while let Some(evt) = rx3.recv().await {
        match evt {
            ProviderEvent::TextDelta { .. } => {
                h3.cancel().unwrap();
            }
            ProviderEvent::Cancelled => {
                cancelled = true;
                break;
            }
            ProviderEvent::Failed { message } => panic!("unexpected failure: {message}"),
            _ => {}
        }
    }
    assert!(cancelled);
}

fn write_wedged_grandchild_script(dir: &Path, name: &str) -> PathBuf {
    let script_path = dir.join(name);
    let script = r#"#!/usr/bin/env python3
import os, signal, subprocess, time

signal.signal(signal.SIGTERM, signal.SIG_IGN)
pids_path = os.environ["MOCK_PIDS_PATH"]
grandchild = subprocess.Popen(
    ["sleep", "30"],
    stdin=subprocess.DEVNULL,
    stdout=subprocess.DEVNULL,
    stderr=subprocess.DEVNULL,
)
tmp_path = pids_path + ".tmp"
with open(tmp_path, "w") as f:
    f.write(f"{os.getpid()} {grandchild.pid}\n")
os.replace(tmp_path, pids_path)

while True:
    time.sleep(30)
"#;
    fs::write(&script_path, script).expect("write wedged grandchild script");
    fs::set_permissions(&script_path, fs::Permissions::from_mode(0o755))
        .expect("chmod wedged grandchild script");
    script_path
}

async fn wait_for_pid_pair(path: &Path) -> (u32, u32) {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(raw) = fs::read_to_string(path) {
                let mut parts = raw.split_whitespace();
                if let (Some(parent), Some(grandchild)) = (parts.next(), parts.next())
                    && let (Ok(parent), Ok(grandchild)) = (parent.parse(), grandchild.parse())
                {
                    return (parent, grandchild);
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("fake CLI must write parent and grandchild PIDs")
}

async fn assert_process_group_dead_within_1s(parent_pid: u32, grandchild_pid: u32) {
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if !devcroft_agent_runtime::is_process_group_alive(parent_pid)
                && !devcroft_agent_runtime::is_process_alive(parent_pid, None)
                && !devcroft_agent_runtime::is_process_alive(grandchild_pid, None)
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("parent and grandchild process group must die within 1s of force_kill");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claude_force_kill_terminates_child_and_grandchild_process_group() {
    let tmp = tempfile::tempdir().unwrap();
    let repo_dir = tmp.path().join("repo");
    let claude_home = tmp.path().join("claude-home");
    let pids_path = tmp.path().join("claude.pids");
    fs::create_dir_all(&repo_dir).unwrap();
    fs::create_dir_all(&claude_home).unwrap();

    let mock_bin = write_wedged_grandchild_script(tmp.path(), "mock-wedged-claude");
    let adapter = devcroft_agent_runtime::ClaudeAdapter::with_binary(&mock_bin);

    let mut account = ProfileAccountConfig::for_driver(ProviderDriver::Claude);
    account.home_dir = Some(claude_home);

    let mut launch_ctx = MaterializedLaunchContext::default();
    launch_ctx.env_vars.insert(
        "MOCK_PIDS_PATH".into(),
        pids_path.to_string_lossy().into_owned(),
    );

    let (tx, mut rx) = mpsc::unbounded_channel();
    let handle = adapter
        .dispatch_turn(
            DispatchTurnRequest {
                attempt_id: "att-claude-kill".into(),
                conversation_id: "conv-claude-kill".into(),
                provider_instance_id: "pi-claude".into(),
                account,
                cwd: repo_dir,
                approval_policy: ApprovalPolicy::Never,
                model: None,
                effort: None,
                prompt: "Hang forever".into(),
                attachments: Vec::new(),
                launch_context: launch_ctx,
                resume_session: None,
                mcp_servers: Vec::new(),
                options_json: "{}".into(),
                ephemeral: true,
            },
            tx,
        )
        .expect("dispatch Claude turn");

    let started_pid = match tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("ProcessStarted timeout")
        .expect("ProcessStarted event")
    {
        ProviderEvent::ProcessStarted { process_pid, .. } => process_pid,
        other => panic!("expected ProcessStarted, got {other:?}"),
    };

    let (parent_pid, grandchild_pid) = wait_for_pid_pair(&pids_path).await;
    assert_eq!(parent_pid, started_pid);
    assert!(devcroft_agent_runtime::is_process_group_alive(parent_pid));
    assert!(devcroft_agent_runtime::is_process_alive(
        grandchild_pid,
        None
    ));

    handle.force_kill().expect("force_kill Claude turn");

    assert_process_group_dead_within_1s(parent_pid, grandchild_pid).await;

    let terminal = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("terminal event timeout")
        .expect("terminal event");
    assert!(
        matches!(terminal, ProviderEvent::Cancelled),
        "expected Cancelled after force_kill, got {terminal:?}"
    );
    assert_eq!(handle.process_pid(), None);
}

#[tokio::test]
async fn antigravity_quota_uses_managed_home_and_official_command() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let home = root.join("profiles/personal/pi-test/antigravity");
    fs::create_dir_all(home.join(".gemini/antigravity-cli")).unwrap();
    let binary = root.join("agy");
    fs::write(
        &binary,
        r#"#!/bin/sh
[ "$#" = 2 ] && [ "$1" = usage ] && [ "$2" = --json ] || exit 1
cat "$HOME/quota.json"
"#,
    )
    .unwrap();
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();
    let adapter = devcroft_agent_runtime::AntigravityAdapter::with_binary(root, binary);
    let mut account = ProfileAccountConfig::for_driver(ProviderDriver::Antigravity);
    account.home_dir = Some(home.clone());
    account.managed_home = Some(home.clone());
    assert!(adapter.quota(&account).await.is_err());
    fs::write(
        home.join("quota.json"),
        r#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[
        {"name":"Gemini Models","buckets":[{"window":"5h","remaining_fraction":0.25}]}
    ]}}}"#,
    )
    .unwrap();
    let windows = adapter.quota(&account).await.unwrap();
    assert_eq!(windows[0].used_percent, Some(75.0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn antigravity_force_kill_terminates_child_and_grandchild_process_group() {
    let tmp = tempfile::tempdir().unwrap();
    let data_root = tmp.path().join("data-root");
    let repo_dir = tmp.path().join("repo");
    let agy_home = tmp.path().join("agy-home");
    let pids_path = tmp.path().join("agy.pids");
    fs::create_dir_all(&data_root).unwrap();
    fs::create_dir_all(&repo_dir).unwrap();
    fs::create_dir_all(agy_home.join(".gemini/antigravity-cli")).unwrap();

    let mock_bin = write_wedged_grandchild_script(tmp.path(), "mock-wedged-agy");
    let adapter = devcroft_agent_runtime::AntigravityAdapter::with_binary(data_root, &mock_bin);

    let mut account = ProfileAccountConfig::for_driver(ProviderDriver::Antigravity);
    account.home_dir = Some(agy_home);

    let mut launch_ctx = MaterializedLaunchContext::default();
    launch_ctx.env_vars.insert(
        "MOCK_PIDS_PATH".into(),
        pids_path.to_string_lossy().into_owned(),
    );

    let (tx, mut rx) = mpsc::unbounded_channel();
    let handle = adapter
        .dispatch_turn(
            DispatchTurnRequest {
                attempt_id: "att-agy-kill".into(),
                conversation_id: "conv-agy-kill".into(),
                provider_instance_id: "pi-agy".into(),
                account,
                cwd: repo_dir,
                approval_policy: ApprovalPolicy::Never,
                model: None,
                effort: None,
                prompt: "Hang forever".into(),
                attachments: Vec::new(),
                launch_context: launch_ctx,
                resume_session: None,
                mcp_servers: Vec::new(),
                options_json: "{}".into(),
                ephemeral: true,
            },
            tx,
        )
        .expect("dispatch Antigravity turn");

    let started_pid = match tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("ProcessStarted timeout")
        .expect("ProcessStarted event")
    {
        ProviderEvent::ProcessStarted { process_pid, .. } => process_pid,
        other => panic!("expected ProcessStarted, got {other:?}"),
    };

    let (parent_pid, grandchild_pid) = wait_for_pid_pair(&pids_path).await;
    assert_eq!(parent_pid, started_pid);
    assert!(devcroft_agent_runtime::is_process_group_alive(parent_pid));
    assert!(devcroft_agent_runtime::is_process_alive(
        grandchild_pid,
        None
    ));

    handle.force_kill().expect("force_kill Antigravity turn");

    assert_process_group_dead_within_1s(parent_pid, grandchild_pid).await;

    let terminal = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("terminal event timeout")
        .expect("terminal event");
    assert!(
        matches!(terminal, ProviderEvent::Cancelled),
        "expected Cancelled after force_kill, got {terminal:?}"
    );
    assert_eq!(handle.process_pid(), None);
}

#[test]
fn developer_instructions_prefix_stays_stable_across_repo_commits_and_effort_changes() {
    let base_providers = vec![devcroft_agent_runtime::ProviderRoutingSummary {
        provider_instance_id: "pi-antigravity".to_owned(),
        provider: "antigravity".to_owned(),
        display_name: "Antigravity".to_owned(),
        default_model: "gemini-4-neon".to_owned(),
        default_effort: "medium".to_owned(),
        models: vec!["gemini-4-neon (low, medium, high)".into()],
    }];

    let input_turn_1 = LaunchContextInput {
        conversation_kind: Some(ConversationKindContext::SessionMain),
        profile_instructions_md: "Be concise.".to_owned(),
        repo_index_md: "# Workspace Repository Index\n\n## devcroft (`main` @ `fd16f552bd02`)\n- Summary: Devcroft\n".to_owned(),
        session_repos_root: Some(PathBuf::from("/tmp/session")),
        locked_repos: vec!["devcroft".to_owned()],
        linked_tasks_md: Some("## Linked Tasks\n\n### #78 Cache fixes".to_owned()),
        current_provider_instance_id: Some("pi-antigravity".to_owned()),
        current_model: Some("gemini-4-neon".to_owned()),
        current_effort: Some("high".to_owned()),
        profile_providers: base_providers.clone(),
        ..LaunchContextInput::default()
    };

    let input_turn_2 = LaunchContextInput {
        repo_index_md: "# Workspace Repository Index\n\n## devcroft (`main` @ `9999aaaa0000`)\n- Summary: Devcroft\n".to_owned(),
        current_model: Some("gemini-4-carbon".to_owned()),
        current_effort: Some("low".to_owned()),
        ..input_turn_1.clone()
    };

    let (mut ctx_1, scope_1, tasks_1) =
        LaunchContextMaterializer::materialize_session_parts(&input_turn_1).unwrap();
    let (ctx_2, _scope_2, _tasks_2) =
        LaunchContextMaterializer::materialize_session_parts(&input_turn_2).unwrap();

    assert_eq!(
        ctx_1.developer_instructions, ctx_2.developer_instructions,
        "system prompt prefix must stay byte-identical when repo HEAD SHAs or effort/model change"
    );
    assert!(
        ctx_1
            .developer_instructions
            .contains("## devcroft (`main`)")
    );
    assert!(!ctx_1.developer_instructions.contains("fd16f552bd02"));
    assert!(!ctx_1.developer_instructions.contains("9999aaaa0000"));
    assert!(scope_1.contains("devcroft"));
    assert_eq!(
        tasks_1.as_deref(),
        Some("## Linked Tasks\n\n### #78 Cache fixes")
    );

    ctx_1.session_fallback_scope = Some("FALLBACK SCOPE".to_owned());
    assert!(
        !ctx_1
            .instructions_for_session(false)
            .unwrap()
            .contains("FALLBACK SCOPE")
    );
    assert!(ctx_1.compose_turn(true, "live").contains("FALLBACK SCOPE"));
}
