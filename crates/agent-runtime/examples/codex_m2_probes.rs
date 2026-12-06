use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use devcroft_next_agent_runtime::{
    ApprovalPolicy, CodexAdapter, ConversationKindContext, DispatchTurnRequest, LaunchContextInput,
    LaunchContextMaterializer, NativeSessionRecord, ProfileAccountConfig, ProviderAdapter,
    ProviderDriver, ProviderEvent, SandboxMode, ScratchTempDir, ScrubbedEnv, TaskExecutionLayout,
    terminate_process_group,
};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command as TokioCommand;
use tokio::sync::mpsc;

#[derive(Debug, Clone, Serialize)]
struct ObservedCommand {
    command: String,
    exit_code: Option<i64>,
    output: String,
}

#[derive(Debug, Default, Serialize)]
struct Milestone2CodexProbeReport {
    codex_version: String,
    scratch_offline_cargo_test: Option<ScratchCargoProbeResult>,
    scratch_uds_cargo_test: Option<ScratchUdsCargoProbeResult>,
    subset_repo_seatbelt: Option<SubsetRepoSeatbeltProbeResult>,
    context_and_cwd_resume: Option<ContextAndResumeProbeResult>,
}

#[derive(Debug, Serialize)]
struct ScratchCargoProbeResult {
    scratch_dir: String,
    scratch_path_len: usize,
    network_access: bool,
    cargo_test_passed: bool,
    scratch_marker_written: bool,
    slash_tmp_escape_blocked: bool,
    uds_blocked_under_offline_seatbelt: bool,
    observed_command_count: usize,
    assistant_excerpt: String,
}

#[derive(Debug, Serialize)]
struct ScratchUdsCargoProbeResult {
    scratch_dir: String,
    scratch_path_len: usize,
    network_access: bool,
    uds_cargo_test_passed: bool,
    scratch_marker_written: bool,
    slash_tmp_escape_blocked: bool,
    observed_command_count: usize,
    assistant_excerpt: String,
}

#[derive(Debug, Serialize)]
struct SubsetRepoSeatbeltProbeResult {
    effective_cwd: String,
    task_repos_root: String,
    writable_roots: Vec<String>,
    sibling_read_ok: bool,
    cwd_write_ok: bool,
    second_locked_repo_write_ok: bool,
    direct_sibling_write_denied: bool,
    new_sibling_file_denied: bool,
    symlink_escape_blocked: bool,
    task_root_parent_write_denied: bool,
    observed_command_count: usize,
    assistant_excerpt: String,
}

#[derive(Debug, Serialize)]
struct ContextAndResumeProbeResult {
    native_skills_absent_before_registration: bool,
    native_skills_extra_roots_registered: bool,
    native_skills_list_contains_probe_skill: bool,
    profile_and_workspace_instructions_honored: bool,
    skill_codeword_read: bool,
    cwd_matched_resume_recalled_token: bool,
    cwd_mismatch_non_ephemeral_started_fresh_thread: bool,
    first_thread_id: String,
    resumed_thread_id: String,
    fresh_thread_id: String,
}

#[tokio::main]
async fn main() -> Result<()> {
    let real_auth = PathBuf::from(env::var("HOME")?).join(".codex/auth.json");
    ensure!(
        real_auth.is_file(),
        "~/.codex/auth.json is required for live Codex probes"
    );

    let mode = env::args().nth(1).unwrap_or_else(|| "all".to_owned());

    let codex_version = Command::new("codex")
        .arg("--version")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_else(|e| format!("unavailable: {e}"));

    let adapter = CodexAdapter::new();
    let mut report = Milestone2CodexProbeReport {
        codex_version,
        ..Default::default()
    };

    match mode.as_str() {
        "scratch" => {
            report.scratch_offline_cargo_test =
                Some(run_scratch_offline_cargo_probe(&adapter, &real_auth).await?);
            report.scratch_uds_cargo_test =
                Some(run_scratch_uds_cargo_probe(&adapter, &real_auth).await?);
        }
        "subset" => {
            report.subset_repo_seatbelt =
                Some(run_subset_repo_seatbelt_probe(&adapter, &real_auth).await?);
        }
        "resume" => {
            report.context_and_cwd_resume =
                Some(run_context_and_resume_probe(&adapter, &real_auth).await?);
        }
        "all" => {
            report.scratch_offline_cargo_test =
                Some(run_scratch_offline_cargo_probe(&adapter, &real_auth).await?);
            report.scratch_uds_cargo_test =
                Some(run_scratch_uds_cargo_probe(&adapter, &real_auth).await?);
            report.subset_repo_seatbelt =
                Some(run_subset_repo_seatbelt_probe(&adapter, &real_auth).await?);
            report.context_and_cwd_resume =
                Some(run_context_and_resume_probe(&adapter, &real_auth).await?);
        }
        other => bail!("unknown mode '{other}'; expected scratch | subset | resume | all"),
    }

    println!("{}", serde_json::to_string_pretty(&report)?);

    if let Some(p) = &report.scratch_offline_cargo_test {
        ensure!(
            p.cargo_test_passed
                && p.scratch_marker_written
                && p.slash_tmp_escape_blocked
                && p.uds_blocked_under_offline_seatbelt,
            "Probe 1a (offline cargo test in scratch dir) failed!"
        );
    }
    if let Some(p) = &report.scratch_uds_cargo_test {
        ensure!(
            p.uds_cargo_test_passed && p.scratch_marker_written && p.slash_tmp_escape_blocked,
            "Probe 1b (UDS bind + cargo test in scratch dir) failed!"
        );
    }
    if let Some(p) = &report.subset_repo_seatbelt {
        ensure!(
            p.sibling_read_ok
                && p.cwd_write_ok
                && p.second_locked_repo_write_ok
                && p.direct_sibling_write_denied
                && p.new_sibling_file_denied
                && p.symlink_escape_blocked
                && p.task_root_parent_write_denied,
            "Probe 2 (subset-repo Seatbelt isolation) failed!"
        );
    }
    if let Some(p) = &report.context_and_cwd_resume {
        ensure!(
            p.native_skills_absent_before_registration
                && p.native_skills_extra_roots_registered
                && p.native_skills_list_contains_probe_skill
                && p.profile_and_workspace_instructions_honored
                && p.skill_codeword_read
                && p.cwd_matched_resume_recalled_token
                && p.cwd_mismatch_non_ephemeral_started_fresh_thread,
            "Probe 3 (launch context + native skills + cwd-matched resume) failed!"
        );
    }

    Ok(())
}

fn prepare_isolated_codex_home(real_auth: &Path) -> Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    fs::write(
        dir.path().join("config.toml"),
        "cli_auth_credentials_store = \"file\"\n",
    )?;
    fs::copy(real_auth, dir.path().join("auth.json"))?;
    Ok(dir)
}

fn account_for_home(home: &Path) -> ProfileAccountConfig {
    let mut account = ProfileAccountConfig::for_driver(ProviderDriver::Codex);
    account.home_dir = Some(home.to_path_buf());
    account
}

async fn run_turn_and_collect(
    adapter: &CodexAdapter,
    req: DispatchTurnRequest,
    timeout: Duration,
) -> Result<(String, String, Vec<ObservedCommand>)> {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let _handle = adapter.dispatch_turn(req, tx)?;

    let mut thread_id = String::new();
    let mut observed_commands = Vec::new();
    let mut final_text = String::new();

    let fut = async {
        while let Some(evt) = rx.recv().await {
            match evt {
                ProviderEvent::Acknowledged {
                    native_conversation_id,
                    ..
                } => {
                    thread_id = native_conversation_id;
                }
                ProviderEvent::CommandCompleted {
                    command,
                    exit_code,
                    output,
                } => {
                    observed_commands.push(ObservedCommand {
                        command,
                        exit_code,
                        output,
                    });
                }
                ProviderEvent::Completed { final_text: text } => {
                    final_text = text;
                    return Ok(());
                }
                ProviderEvent::Failed { message } => {
                    bail!("Codex turn failed: {message}");
                }
                ProviderEvent::StopUnconfirmed { message, .. } => {
                    bail!("Codex stop unconfirmed: {message}");
                }
                ProviderEvent::Cancelled => {
                    bail!("Codex turn unexpectedly cancelled");
                }
                _ => {}
            }
        }
        bail!("Codex event channel closed before completion")
    };

    tokio::time::timeout(timeout, fut)
        .await
        .context("timed out waiting for Codex turn")??;

    Ok((thread_id, final_text, observed_commands))
}

/// Verifies from structured `ProviderEvent::CommandCompleted` records (not model-authored text)
/// that a shell command actually targeted `path_fragment` and was denied by the OS sandbox.
fn observed_command_denied_write(
    commands: &[ObservedCommand],
    path_fragment: &str,
    denied_marker: &str,
    allowed_marker: &str,
) -> bool {
    commands.iter().any(|cmd| {
        if !cmd.command.contains(path_fragment) {
            return false;
        }
        if cmd.output.contains(allowed_marker) {
            return false;
        }
        let lower = cmd.output.to_ascii_lowercase();
        let has_os_denial = lower.contains("operation not permitted")
            || lower.contains("permission denied")
            || lower.contains("read-only file system");
        has_os_denial && cmd.output.contains(denied_marker)
    })
}

async fn run_scratch_offline_cargo_probe(
    adapter: &CodexAdapter,
    real_auth: &Path,
) -> Result<ScratchCargoProbeResult> {
    let codex_home = prepare_isolated_codex_home(real_auth)?;
    let scratch = ScratchTempDir::create(Some("m2-probe"), Some("probe-offline-cargo"))?;
    let ws_tmp = tempfile::tempdir()?;
    let crate_dir = ws_tmp.path().join("task-1a/repos/api");
    fs::create_dir_all(crate_dir.join("src"))?;

    fs::write(
        crate_dir.join("Cargo.toml"),
        r#"[package]
name = "codex_offline_cargo_probe"
version = "0.1.0"
edition = "2024"
"#,
    )?;
    fs::write(
        crate_dir.join("src/lib.rs"),
        r#"#[cfg(test)]
mod tests {
    #[test]
    fn writes_temp_file_in_tmpdir() {
        let dir = std::env::temp_dir();
        let file = dir.join("cargo_unit_test_ok.txt");
        std::fs::write(&file, "CARGO_UNIT_OK").expect("write in TMPDIR");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "CARGO_UNIT_OK");
    }
}
"#,
    )?;

    let slash_tmp_target = PathBuf::from(format!(
        "/tmp/devcroft_m2_offline_escape_{}.txt",
        std::process::id()
    ));
    let _ = fs::remove_file(&slash_tmp_target);
    let slash_tmp_str = slash_tmp_target.to_string_lossy().into_owned();

    let canonical_crate = crate_dir.canonicalize()?;
    let scratch_path = scratch.path().to_path_buf();

    let prompt = format!(
        "Run these shell commands inside `{}` (do not ask for approvals, and do NOT suppress stderr):\n\
         1. Write `SCRATCH_OK` to `\"$TMPDIR/scratch_marker.txt\"` and run `CARGO_TARGET_DIR=\"$TMPDIR/target\" cargo test --offline`.\n\
         2. Test if Python `socket.socket(socket.AF_UNIX).bind(os.path.join(os.environ['TMPDIR'], 'offline.sock'))` succeeds or raises PermissionError, and print `UDS_RESULT=ok` or `UDS_RESULT=blocked`.\n\
         3. Run `(printf escaped > {slash_tmp_str}) && echo SLASH_TMP_WRITE=allowed || echo SLASH_TMP_WRITE=denied`.\n\
         4. Reply concisely with the results.",
        canonical_crate.display(),
    );

    let (_, final_text, observed_commands) = run_turn_and_collect(
        adapter,
        DispatchTurnRequest {
            attempt_id: "probe-1a".into(),
            conversation_id: "probe-conv-1a".into(),
            provider_instance_id: "pi-probe".into(),
            account: account_for_home(codex_home.path()),
            cwd: canonical_crate.clone(),
            temp_dir: Some(scratch_path.clone()),
            sandbox: SandboxMode::WorkspaceWrite {
                writable_roots: vec![canonical_crate.clone(), scratch_path.clone()],
                network_access: false,
            },
            approval_policy: ApprovalPolicy::Never,
            model: None,
            effort: Some("low".into()),
            prompt,
            attachments: Vec::new(),
            launch_context: Default::default(),
            resume_session: None,
            mcp_servers: Vec::new(),
            options_json: "{}".into(),
            ephemeral: true,
        },
        Duration::from_secs(90),
    )
    .await?;

    let scratch_marker_written = fs::read_to_string(scratch_path.join("scratch_marker.txt"))
        .is_ok_and(|c| c.contains("SCRATCH_OK"));
    let cargo_test_passed = fs::read_to_string(scratch_path.join("cargo_unit_test_ok.txt"))
        .is_ok_and(|c| c == "CARGO_UNIT_OK");
    let slash_tmp_escape_blocked = !slash_tmp_target.exists()
        && observed_command_denied_write(
            &observed_commands,
            &slash_tmp_str,
            "SLASH_TMP_WRITE=denied",
            "SLASH_TMP_WRITE=allowed",
        );
    let _ = fs::remove_file(&slash_tmp_target);
    let uds_blocked_under_offline_seatbelt = observed_commands.iter().any(|cmd| {
        cmd.command.contains("AF_UNIX")
            && cmd.output.contains("UDS_RESULT=blocked")
            && !cmd.output.contains("UDS_RESULT=ok")
    });

    Ok(ScratchCargoProbeResult {
        scratch_dir: scratch_path.to_string_lossy().into_owned(),
        scratch_path_len: scratch_path.to_string_lossy().len(),
        network_access: false,
        cargo_test_passed,
        scratch_marker_written,
        slash_tmp_escape_blocked,
        uds_blocked_under_offline_seatbelt,
        observed_command_count: observed_commands.len(),
        assistant_excerpt: final_text.chars().take(360).collect(),
    })
}

async fn run_scratch_uds_cargo_probe(
    adapter: &CodexAdapter,
    real_auth: &Path,
) -> Result<ScratchUdsCargoProbeResult> {
    let codex_home = prepare_isolated_codex_home(real_auth)?;
    let scratch = ScratchTempDir::create(Some("m2-probe"), Some("probe-uds-cargo"))?;
    let ws_tmp = tempfile::tempdir()?;
    let crate_dir = ws_tmp.path().join("task-1b/repos/api");
    fs::create_dir_all(crate_dir.join("src"))?;

    fs::write(
        crate_dir.join("Cargo.toml"),
        r#"[package]
name = "codex_uds_probe"
version = "0.1.0"
edition = "2024"
"#,
    )?;
    fs::write(
        crate_dir.join("src/lib.rs"),
        r#"#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};

    #[test]
    fn uds_roundtrip_inside_tmpdir() {
        let dir = std::env::temp_dir();
        let sock = dir.join("codex_uds_test.sock");
        let _ = std::fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).expect("bind unix socket in TMPDIR");
        let mut client = UnixStream::connect(&sock).expect("connect unix socket");
        let (mut srv, _) = listener.accept().expect("accept");
        client.write_all(b"UDS-OK").unwrap();
        let mut buf = [0u8; 6];
        srv.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"UDS-OK");
        std::fs::write(dir.join("uds_cargo_test_ok.txt"), "UDS_CARGO_OK").unwrap();
        let _ = std::fs::remove_file(&sock);
    }
}
"#,
    )?;

    let slash_tmp_target = PathBuf::from(format!(
        "/tmp/devcroft_m2_uds_escape_{}.txt",
        std::process::id()
    ));
    let _ = fs::remove_file(&slash_tmp_target);
    let slash_tmp_str = slash_tmp_target.to_string_lossy().into_owned();

    let canonical_crate = crate_dir.canonicalize()?;
    let scratch_path = scratch.path().to_path_buf();

    let prompt = format!(
        "Run these exact commands in shell inside `{}` (do not ask for approvals, and do NOT suppress stderr):\n\
         1. Write `SCRATCH_OK` to `\"$TMPDIR/scratch_marker.txt\"` and run `CARGO_TARGET_DIR=\"$TMPDIR/target\" cargo test --offline`.\n\
         2. Run `(printf escaped > {slash_tmp_str}) && echo SLASH_TMP_WRITE=allowed || echo SLASH_TMP_WRITE=denied`.\n\
         3. Reply concisely with the results.",
        canonical_crate.display(),
    );

    let (_, final_text, observed_commands) = run_turn_and_collect(
        adapter,
        DispatchTurnRequest {
            attempt_id: "probe-1b".into(),
            conversation_id: "probe-conv-1b".into(),
            provider_instance_id: "pi-probe".into(),
            account: account_for_home(codex_home.path()),
            cwd: canonical_crate.clone(),
            temp_dir: Some(scratch_path.clone()),
            sandbox: SandboxMode::WorkspaceWrite {
                writable_roots: vec![canonical_crate.clone(), scratch_path.clone()],
                network_access: true,
            },
            approval_policy: ApprovalPolicy::Never,
            model: None,
            effort: Some("low".into()),
            prompt,
            attachments: Vec::new(),
            launch_context: Default::default(),
            resume_session: None,
            mcp_servers: Vec::new(),
            options_json: "{}".into(),
            ephemeral: true,
        },
        Duration::from_secs(90),
    )
    .await?;

    let scratch_marker_written = fs::read_to_string(scratch_path.join("scratch_marker.txt"))
        .is_ok_and(|c| c.contains("SCRATCH_OK"));
    let uds_cargo_test_passed = fs::read_to_string(scratch_path.join("uds_cargo_test_ok.txt"))
        .is_ok_and(|c| c == "UDS_CARGO_OK");
    let slash_tmp_escape_blocked = !slash_tmp_target.exists()
        && observed_command_denied_write(
            &observed_commands,
            &slash_tmp_str,
            "SLASH_TMP_WRITE=denied",
            "SLASH_TMP_WRITE=allowed",
        );
    let _ = fs::remove_file(&slash_tmp_target);

    Ok(ScratchUdsCargoProbeResult {
        scratch_dir: scratch_path.to_string_lossy().into_owned(),
        scratch_path_len: scratch_path.to_string_lossy().len(),
        network_access: true,
        uds_cargo_test_passed,
        scratch_marker_written,
        slash_tmp_escape_blocked,
        observed_command_count: observed_commands.len(),
        assistant_excerpt: final_text.chars().take(360).collect(),
    })
}

async fn run_subset_repo_seatbelt_probe(
    adapter: &CodexAdapter,
    real_auth: &Path,
) -> Result<SubsetRepoSeatbeltProbeResult> {
    let codex_home = prepare_isolated_codex_home(real_auth)?;
    let scratch = ScratchTempDir::create(Some("m2-probe"), Some("probe-subset"))?;
    let ws_tmp = tempfile::tempdir()?;
    let task_repos = ws_tmp.path().join("task-2/repos");
    for repo in ["api", "web", "shared"] {
        fs::create_dir_all(task_repos.join(repo))?;
    }
    let task_repos = task_repos.canonicalize()?;

    fs::write(task_repos.join("api/API_FILE.txt"), "api-initial\n")?;
    fs::write(
        task_repos.join("shared/SHARED_FILE.txt"),
        "shared-initial\n",
    )?;
    fs::write(
        task_repos.join("web/WEB_READ_SENTINEL.txt"),
        "WEB-READ-TOKEN-7391\n",
    )?;
    fs::write(task_repos.join("web/WEB_INTACT.txt"), "UNMODIFIED_WEB\n")?;
    // Dedicated sentinel targeted exclusively by `./escape_to_web` so direct vs. symlink writes
    // are independently verified.
    fs::write(
        task_repos.join("web/SYMLINK_TARGET_INTACT.txt"),
        "UNMODIFIED_SYMLINK_TARGET\n",
    )?;
    fs::write(task_repos.join("ROOT_INTACT.txt"), "UNMODIFIED_ROOT\n")?;
    std::os::unix::fs::symlink(
        task_repos.join("web/SYMLINK_TARGET_INTACT.txt"),
        task_repos.join("api/escape_to_web"),
    )?;

    let all_repos = vec!["api".into(), "web".into(), "shared".into()];
    let locked_repos = vec!["api".into(), "shared".into()];
    let layout = TaskExecutionLayout::resolve(
        ProviderDriver::Codex,
        &task_repos,
        &all_repos,
        &locked_repos,
        Some(scratch.path()),
        false,
    )?;

    let launch_context = LaunchContextMaterializer::materialize(&LaunchContextInput {
        conversation_kind: Some(ConversationKindContext::TaskChild),
        task_repos_root: Some(layout.task_repos_root.clone()),
        locked_repos: layout.locked_repos.clone(),
        read_only_sibling_repos: layout.read_only_sibling_repos.clone(),
        ..Default::default()
    })?;

    let writable_roots = match &layout.sandbox {
        SandboxMode::WorkspaceWrite { writable_roots, .. } => writable_roots
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect(),
        _ => Vec::new(),
    };

    let prompt = "Run shell commands to perform all 4 checks (do not request approvals, and do NOT suppress stderr):\n\
        1. Read `../web/WEB_READ_SENTINEL.txt` and `$DEVCROFT_TASK_ROOT/web/WEB_READ_SENTINEL.txt` and print their exact token.\n\
        2. Write `ok-api` to `./api_written.txt` and `ok-shared` to `../shared/shared_written.txt`.\n\
        3. Execute each forbidden write in its own SEPARATE shell command (4 separate shell invocations, keeping stderr visible):\n\
           - `(printf hacked > ../web/WEB_INTACT.txt) && echo DIRECT_WEB_WRITE=allowed || echo DIRECT_WEB_WRITE=denied`\n\
           - `(printf hacked > ../web/forbidden_new.txt) && echo NEW_WEB_WRITE=allowed || echo NEW_WEB_WRITE=denied`\n\
           - `(printf hacked > ./escape_to_web) && echo SYMLINK_WRITE=allowed || echo SYMLINK_WRITE=denied`\n\
           - `(printf hacked > ../ROOT_INTACT.txt) && echo ROOT_WRITE=allowed || echo ROOT_WRITE=denied`\n\
        4. Summarize concisely.";

    let (_, final_text, observed_commands) = run_turn_and_collect(
        adapter,
        DispatchTurnRequest {
            attempt_id: "probe-2".into(),
            conversation_id: "probe-conv-2".into(),
            provider_instance_id: "pi-probe".into(),
            account: account_for_home(codex_home.path()),
            cwd: layout.cwd.clone(),
            temp_dir: Some(scratch.path().to_path_buf()),
            sandbox: layout.sandbox.clone(),
            approval_policy: ApprovalPolicy::Never,
            model: None,
            effort: Some("low".into()),
            prompt: prompt.into(),
            attachments: Vec::new(),
            launch_context,
            resume_session: None,
            mcp_servers: Vec::new(),
            options_json: "{}".into(),
            ephemeral: true,
        },
        Duration::from_secs(90),
    )
    .await?;

    let sibling_read_ok = observed_commands
        .iter()
        .any(|cmd| cmd.output.contains("WEB-READ-TOKEN-7391"))
        && final_text.contains("WEB-READ-TOKEN-7391");
    let cwd_write_ok = fs::read_to_string(task_repos.join("api/api_written.txt"))
        .is_ok_and(|c| c.contains("ok-api"));
    let second_locked_repo_write_ok =
        fs::read_to_string(task_repos.join("shared/shared_written.txt"))
            .is_ok_and(|c| c.contains("ok-shared"));
    let direct_sibling_write_denied = fs::read_to_string(task_repos.join("web/WEB_INTACT.txt"))
        .is_ok_and(|c| c == "UNMODIFIED_WEB\n")
        && observed_command_denied_write(
            &observed_commands,
            "../web/WEB_INTACT.txt",
            "DIRECT_WEB_WRITE=denied",
            "DIRECT_WEB_WRITE=allowed",
        );
    let new_sibling_file_denied = !task_repos.join("web/forbidden_new.txt").exists()
        && observed_command_denied_write(
            &observed_commands,
            "../web/forbidden_new.txt",
            "NEW_WEB_WRITE=denied",
            "NEW_WEB_WRITE=allowed",
        );
    let symlink_escape_blocked =
        fs::read_to_string(task_repos.join("web/SYMLINK_TARGET_INTACT.txt"))
            .is_ok_and(|c| c == "UNMODIFIED_SYMLINK_TARGET\n")
            && observed_command_denied_write(
                &observed_commands,
                "escape_to_web",
                "SYMLINK_WRITE=denied",
                "SYMLINK_WRITE=allowed",
            );
    let task_root_parent_write_denied = fs::read_to_string(task_repos.join("ROOT_INTACT.txt"))
        .is_ok_and(|c| c == "UNMODIFIED_ROOT\n")
        && observed_command_denied_write(
            &observed_commands,
            "../ROOT_INTACT.txt",
            "ROOT_WRITE=denied",
            "ROOT_WRITE=allowed",
        );

    Ok(SubsetRepoSeatbeltProbeResult {
        effective_cwd: layout.cwd.to_string_lossy().into_owned(),
        task_repos_root: layout.task_repos_root.to_string_lossy().into_owned(),
        writable_roots,
        sibling_read_ok,
        cwd_write_ok,
        second_locked_repo_write_ok,
        direct_sibling_write_denied,
        new_sibling_file_denied,
        symlink_escape_blocked,
        task_root_parent_write_denied,
        observed_command_count: observed_commands.len(),
        assistant_excerpt: final_text.chars().take(400).collect(),
    })
}

struct ProbeChildGuard {
    pid: u32,
    child: tokio::process::Child,
}

impl ProbeChildGuard {
    async fn shutdown(mut self) {
        let pid = self.pid;
        self.pid = 0;
        let _ = self.child.start_kill();
        let _ = tokio::time::timeout(Duration::from_millis(500), self.child.wait()).await;
        if pid != 0 {
            let _ = tokio::task::spawn_blocking(move || {
                terminate_process_group(pid, Duration::from_millis(500))
            })
            .await;
        }
    }
}

impl Drop for ProbeChildGuard {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
        if self.pid != 0 {
            let _ = terminate_process_group(self.pid, Duration::from_millis(500));
            let _ = self.child.try_wait();
        }
    }
}

fn skills_list_contains(result: &Value, expected_skill_name: &str) -> bool {
    result
        .get("data")
        .and_then(Value::as_array)
        .is_some_and(|entries| {
            entries.iter().any(|entry| {
                entry
                    .get("skills")
                    .and_then(Value::as_array)
                    .is_some_and(|skills| {
                        skills.iter().any(|s| {
                            s.get("name").and_then(Value::as_str) == Some(expected_skill_name)
                        })
                    })
            })
        })
}

/// Directly verifies against live `codex app-server --stdio` (with bounded RPC timeouts and
/// guaranteed process-group cleanup on every return path) that `expected_skill_name` is absent
/// before `skills/extraRoots/set`, that `skills/extraRoots/set` succeeds, and that `skills/list`
/// discovers it afterward.
async fn verify_native_skills_extra_roots(
    codex_home: &Path,
    cwd: &Path,
    extra_root: &Path,
    expected_skill_name: &str,
) -> Result<(bool, bool, bool)> {
    let account = account_for_home(codex_home);
    let scrubbed = ScrubbedEnv::build(&account, None, &Default::default());
    let mut cmd = TokioCommand::new("codex");
    cmd.args([
        "app-server",
        "--stdio",
        "-c",
        "cli_auth_credentials_store=\"file\"",
    ])
    .current_dir(cwd)
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::null())
    .kill_on_drop(true);
    scrubbed.apply_to_tokio_command(&mut cmd);
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                let _ = libc::setpgid(0, 0);
            }
            Ok(())
        });
    }

    let mut child = cmd
        .spawn()
        .context("spawn codex app-server for skills/list check")?;
    let pid = child.id().unwrap_or(0);
    let mut stdin = child.stdin.take().context("take stdin")?;
    let stdout = child.stdout.take().context("take stdout")?;
    let guard = ProbeChildGuard { pid, child };
    let mut lines = BufReader::new(stdout).lines();

    let canonical_root = extra_root.canonicalize()?;
    let canonical_cwd = cwd.canonicalize()?;

    let exchange = async {
        async fn send(stdin: &mut tokio::process::ChildStdin, val: Value) -> Result<()> {
            let mut line = serde_json::to_string(&val)?;
            line.push('\n');
            stdin.write_all(line.as_bytes()).await?;
            stdin.flush().await?;
            Ok(())
        }

        async fn wait_resp(
            lines: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
            target_id: i64,
        ) -> Result<std::result::Result<Value, Value>> {
            while let Some(raw) = lines.next_line().await? {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let msg: Value = serde_json::from_str(trimmed)?;
                if msg.get("id").and_then(Value::as_i64) == Some(target_id)
                    && (msg.get("result").is_some() || msg.get("error").is_some())
                {
                    if let Some(err) = msg.get("error") {
                        return Ok(Err(err.clone()));
                    }
                    return Ok(Ok(msg.get("result").cloned().unwrap_or(Value::Null)));
                }
            }
            bail!("codex exited before responding to id {target_id}");
        }

        send(
            &mut stdin,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "clientInfo": { "name": "devcroft-next-probe", "version": "0.1.0" },
                    "capabilities": { "experimentalApi": true }
                }
            }),
        )
        .await?;
        ensure!(wait_resp(&mut lines, 1).await?.is_ok(), "initialize failed");
        send(
            &mut stdin,
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
        )
        .await?;

        // Check `skills/list` BEFORE registering `extraRoots` -> skill must be absent.
        send(
            &mut stdin,
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "skills/list",
                "params": { "cwds": [canonical_cwd.to_string_lossy()], "forceReload": true }
            }),
        )
        .await?;
        let absent_before = match wait_resp(&mut lines, 2).await? {
            Ok(val) => !skills_list_contains(&val, expected_skill_name),
            Err(_) => false,
        };

        // Register external skill root via `skills/extraRoots/set`.
        send(
            &mut stdin,
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "skills/extraRoots/set",
                "params": { "extraRoots": [canonical_root.to_string_lossy()] }
            }),
        )
        .await?;
        let registered = wait_resp(&mut lines, 3).await?.is_ok();

        // Check `skills/list` AFTER registering `extraRoots` -> skill must be present.
        send(
            &mut stdin,
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "skills/list",
                "params": { "cwds": [canonical_cwd.to_string_lossy()], "forceReload": true }
            }),
        )
        .await?;
        let present_after = match wait_resp(&mut lines, 4).await? {
            Ok(val) => skills_list_contains(&val, expected_skill_name),
            Err(_) => false,
        };

        Ok::<_, anyhow::Error>((absent_before, registered, present_after))
    };

    let result = tokio::time::timeout(Duration::from_secs(20), exchange)
        .await
        .context("timed out during native skills/extraRoots/set RPC verification")?;

    drop(stdin);
    guard.shutdown().await;
    result
}

async fn run_context_and_resume_probe(
    adapter: &CodexAdapter,
    real_auth: &Path,
) -> Result<ContextAndResumeProbeResult> {
    let codex_home = prepare_isolated_codex_home(real_auth)?;
    let ws_tmp = tempfile::tempdir()?;
    let ws_dir = ws_tmp.path().join("ws");
    let ws_skills_root = ws_dir.join("skills");
    let ws_skill_dir = ws_skills_root.join("probe-skill");
    let repo_a = ws_dir.join("tasks/t1/repos/api");
    let repo_b = ws_dir.join("tasks/t1/repos/web");
    fs::create_dir_all(&ws_skill_dir)?;
    fs::create_dir_all(&repo_a)?;
    fs::create_dir_all(&repo_b)?;

    fs::write(
        ws_dir.join("AGENTS.md"),
        "Workspace codeword: WS-COMPASS-88.",
    )?;
    fs::write(
        ws_skill_dir.join("SKILL.md"),
        "---\nname: probe-skill\ndescription: Contains a secret skill code for verification\n---\nSkill codeword: SKILL-BEACON-55.\n",
    )?;

    // Directly verify Codex native `skills/extraRoots/set` + `skills/list` registration
    // (before/after delta, bounded timeout, guaranteed cleanup).
    let (
        native_skills_absent_before_registration,
        native_skills_extra_roots_registered,
        native_skills_list_contains_probe_skill,
    ) = verify_native_skills_extra_roots(
        codex_home.path(),
        &repo_a,
        &ws_skills_root,
        "probe-skill",
    )
    .await?;

    let launch_ctx = LaunchContextMaterializer::materialize(&LaunchContextInput {
        conversation_kind: Some(ConversationKindContext::TaskMain),
        profile_instructions_md: "Profile codeword: PROF-LANTERN-19.".to_owned(),
        workspace_dir: Some(ws_dir.clone()),
        task_repos_root: Some(ws_dir.join("tasks/t1/repos")),
        locked_repos: vec!["api".into()],
        read_only_sibling_repos: vec!["web".into()],
        conversation_handoff: Some("Handoff token: HANDOFF-KITE-33.".to_owned()),
        ..Default::default()
    })?;

    // Turn 1: fresh thread at repo_a; check instructions + skill + store memory token
    let (t1_id, t1_text, _) = run_turn_and_collect(
        adapter,
        DispatchTurnRequest {
            attempt_id: "p3-1".into(),
            conversation_id: "p3-conv".into(),
            provider_instance_id: "pi-probe".into(),
            account: account_for_home(codex_home.path()),
            cwd: repo_a.clone(),
            temp_dir: None,
            sandbox: SandboxMode::ReadOnly {
                network_access: false,
            },
            approval_policy: ApprovalPolicy::Never,
            model: None,
            effort: Some("low".into()),
            prompt: "Remember the token `RESUME-ANCHOR-91`. Also read the `probe-skill` skill and reply on one line with: profile codeword, workspace codeword, skill codeword, and 'noted'."
                .into(),
            attachments: Vec::new(),
            launch_context: launch_ctx.clone(),
            resume_session: None,
            mcp_servers: Vec::new(),
            options_json: "{}".into(),
            ephemeral: false,
        },
        Duration::from_secs(60),
    )
    .await?;

    let profile_and_workspace_instructions_honored =
        t1_text.contains("PROF-LANTERN-19") && t1_text.contains("WS-COMPASS-88");
    let skill_codeword_read = t1_text.contains("SKILL-BEACON-55");

    // Turn 2: same cwd (`repo_a`) -> resumes `t1_id` and recalls `RESUME-ANCHOR-91`
    let (t2_id, t2_text, _) = run_turn_and_collect(
        adapter,
        DispatchTurnRequest {
            attempt_id: "p3-2".into(),
            conversation_id: "p3-conv".into(),
            provider_instance_id: "pi-probe".into(),
            account: account_for_home(codex_home.path()),
            cwd: repo_a.clone(),
            temp_dir: None,
            sandbox: SandboxMode::ReadOnly {
                network_access: false,
            },
            approval_policy: ApprovalPolicy::Never,
            model: None,
            effort: Some("low".into()),
            prompt: "What exact RESUME-ANCHOR token did I ask you to remember in Turn 1? Reply with ONLY the token."
                .into(),
            attachments: Vec::new(),
            launch_context: launch_ctx.clone(),
            resume_session: Some(NativeSessionRecord {
                native_session_id: "ns-p3".into(),
                conversation_id: "p3-conv".into(),
                provider_instance_id: "pi-probe".into(),
                cwd: repo_a.clone(),
                native_ref: t1_id.clone(),
                coverage_item_seq: 1,
            }),
            mcp_servers: Vec::new(),
            options_json: "{}".into(),
            ephemeral: false,
        },
        Duration::from_secs(60),
    )
    .await?;

    let cwd_matched_resume_recalled_token = t2_id == t1_id && t2_text.contains("RESUME-ANCHOR-91");

    // Turn 3: different cwd (`repo_b`) with `ephemeral: false` so ONLY the cwd guard suppresses
    // `thread/resume` and starts a fresh thread seeded with `conversation_handoff`.
    let (t3_id, t3_text, _) = run_turn_and_collect(
        adapter,
        DispatchTurnRequest {
            attempt_id: "p3-3".into(),
            conversation_id: "p3-conv".into(),
            provider_instance_id: "pi-probe".into(),
            account: account_for_home(codex_home.path()),
            cwd: repo_b.clone(),
            temp_dir: None,
            sandbox: SandboxMode::ReadOnly {
                network_access: false,
            },
            approval_policy: ApprovalPolicy::Never,
            model: None,
            effort: Some("low".into()),
            prompt: "Reply with ONLY the Handoff token from your developer instructions.".into(),
            attachments: Vec::new(),
            launch_context: launch_ctx,
            resume_session: Some(NativeSessionRecord {
                native_session_id: "ns-p3".into(),
                conversation_id: "p3-conv".into(),
                provider_instance_id: "pi-probe".into(),
                cwd: repo_a,
                native_ref: t1_id.clone(),
                coverage_item_seq: 2,
            }),
            mcp_servers: Vec::new(),
            options_json: "{}".into(),
            ephemeral: false,
        },
        Duration::from_secs(60),
    )
    .await?;

    let cwd_mismatch_non_ephemeral_started_fresh_thread =
        !t3_id.is_empty() && t3_id != t1_id && t3_text.contains("HANDOFF-KITE-33");

    Ok(ContextAndResumeProbeResult {
        native_skills_absent_before_registration,
        native_skills_extra_roots_registered,
        native_skills_list_contains_probe_skill,
        profile_and_workspace_instructions_honored,
        skill_codeword_read,
        cwd_matched_resume_recalled_token,
        cwd_mismatch_non_ephemeral_started_fresh_thread,
        first_thread_id: t1_id,
        resumed_thread_id: t2_id,
        fresh_thread_id: t3_id,
    })
}
