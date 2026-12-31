use devcroft_agent_runtime::{DEVCROFT_HOST_ENV_VARS, ScrubbedEnv};
use std::{
    collections::HashMap,
    fs::File,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc as std_mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use devcroft_protocol::v1::{
    OpenTerminalRequest, TerminalExit, TerminalInfo, TerminalOutput, TerminalScope,
    TerminalSnapshot, terminal_output::Payload as OutputPayload,
};
use libghostty_vt::{
    Terminal, effect,
    fmt::{Extras, Format, Formatter},
    mode::Mode,
    report::SizeReportSize,
};
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use rusqlite::{OptionalExtension, params};
use tokio::sync::{broadcast, oneshot};
use uuid::Uuid;

use crate::{
    db::WorkspaceRegistry,
    error::HostError,
    profiles::{ProfileManager, profile_terminal_env},
};

const DEFAULT_COLS: u16 = 100;
const DEFAULT_ROWS: u16 = 30;
const SCROLLBACK_MAX_LINES: usize = 10_000;

#[derive(Clone, Debug)]
pub enum TerminalBroadcast {
    Data { offset: u64, bytes: Vec<u8> },
    Exit { exit_code: Option<i32> },
}

type VtSnapshot = (u16, u16, Vec<u8>, u64, Option<TerminalExit>);
type PtyWriter = Arc<Mutex<Option<Box<dyn Write + Send>>>>;

enum VtCommand {
    Feed { end_offset: u64, bytes: Vec<u8> },
    Resize(u16, u16),
    Exited(TerminalExit, Arc<std::sync::OnceLock<VtSnapshot>>),
    Snapshot(oneshot::Sender<Result<VtSnapshot>>),
    Shutdown,
}

pub struct AttachState {
    pub snapshot: TerminalSnapshot,
    pub stream_rx: broadcast::Receiver<TerminalBroadcast>,
    pub exit: Option<TerminalExit>,
}

struct ChildLifecycle {
    child: Option<Box<dyn portable_pty::Child + Send + Sync>>,
    reaped: bool,
    exit_code: Option<i32>,
    terminate_requested: bool,
}

struct ManagedTerminal {
    created_seq: u64,
    info: Mutex<TerminalInfo>,
    alive: Arc<AtomicBool>,
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    writer: PtyWriter,
    final_snapshot: Arc<std::sync::OnceLock<VtSnapshot>>,
    vt_tx: std_mpsc::Sender<VtCommand>,
    broadcast_tx: broadcast::Sender<TerminalBroadcast>,
    child_pid: Option<u32>,
    lifecycle: Mutex<ChildLifecycle>,
    lifecycle_cv: Condvar,
}

impl ManagedTerminal {
    /// Terminates the terminal's PTY process group and reaps the child process before marking
    /// the session dead, so cleanup cannot race with a still-running writer after `close`.
    ///
    /// Coordinates with `spawn_pty_reader` via `lifecycle` + `lifecycle_cv`:
    /// - `spawn_pty_reader` never holds `lifecycle` across a blocking `wait()`, so `terminate()`
    ///   can always interrupt a live process immediately even after PTY EOF.
    /// - Descendants can outlive the leader. Only signal the individual PID before reaping.
    fn terminate(&self) {
        let mut guard = self.lifecycle.lock().expect("child lifecycle lock");
        guard.terminate_requested = true;
        self.lifecycle_cv.notify_all();

        #[cfg(unix)]
        let child_pid = self
            .child_pid
            .and_then(|pid| i32::try_from(pid).ok())
            .filter(|&pid| pid > 1);
        #[cfg(unix)]
        if let Some(pid) = child_pid {
            unsafe {
                let _ = libc::kill(-pid, libc::SIGKILL);
                if !guard.reaped {
                    let _ = libc::kill(pid, libc::SIGKILL);
                }
            }
        }
        if !guard.reaped {
            if let Some(mut child) = guard.child.take() {
                let _ = child.kill();
                let code = child.wait().ok().map(|status| status.exit_code() as i32);
                guard.exit_code = code;
            }
            guard.reaped = true;
            self.lifecycle_cv.notify_all();
        }
        drop(guard);

        #[cfg(unix)]
        if let Some(pid) = child_pid {
            let deadline = Instant::now() + Duration::from_millis(500);
            while unsafe { libc::kill(-pid, 0) } == 0 && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
        }

        let _ = self.master.lock().expect("master lock").take();
        let _ = self.vt_tx.send(VtCommand::Shutdown);
        self.alive.store(false, Ordering::SeqCst);
    }

    /// Waits for the child process to exit after PTY EOF without blocking `terminate()`.
    /// Returns the reaped exit code (whether reaped naturally here or by `terminate()`).
    fn wait_for_exit_interruptible(&self) -> Option<i32> {
        let mut guard = self.lifecycle.lock().expect("child lifecycle lock");
        loop {
            if guard.reaped {
                return guard.exit_code;
            }
            if let Some(child) = guard.child.as_mut() {
                match child.try_wait() {
                    Ok(Some(status)) => {
                        let code = Some(status.exit_code() as i32);
                        guard.child = None;
                        guard.reaped = true;
                        guard.exit_code = code;
                        self.lifecycle_cv.notify_all();
                        return code;
                    }
                    Ok(None) => {}
                    Err(_) => {
                        guard.child = None;
                        guard.reaped = true;
                        self.lifecycle_cv.notify_all();
                        return guard.exit_code;
                    }
                }
            } else {
                guard.reaped = true;
                self.lifecycle_cv.notify_all();
                return guard.exit_code;
            }
            let (next_guard, _) = self
                .lifecycle_cv
                .wait_timeout(guard, Duration::from_millis(10))
                .expect("child lifecycle wait");
            guard = next_guard;
        }
    }
}

impl Drop for ManagedTerminal {
    fn drop(&mut self) {
        self.terminate();
    }
}

pub struct TerminalManager {
    default_cwd: PathBuf,
    workspaces: Arc<WorkspaceRegistry>,
    sessions: Mutex<HashMap<String, Arc<ManagedTerminal>>>,
    session_cleanup_fence: Mutex<()>,
    repo_removal_fence: Mutex<()>,
    next_seq: AtomicU64,
}

impl TerminalManager {
    pub fn new(default_cwd: PathBuf, workspaces: Arc<WorkspaceRegistry>) -> Arc<Self> {
        Arc::new(Self {
            default_cwd,
            workspaces,
            sessions: Mutex::new(HashMap::new()),
            session_cleanup_fence: Mutex::new(()),
            repo_removal_fence: Mutex::new(()),
            next_seq: AtomicU64::new(1),
        })
    }

    /// Serializes session-scoped terminal admission against session archive/delete cleanup transitions
    /// so no new session terminal can slip past cleanup confirmation or deletion.
    pub fn lock_session_cleanup_fence(&self) -> MutexGuard<'_, ()> {
        self.session_cleanup_fence
            .lock()
            .expect("session cleanup fence lock")
    }

    /// Serializes workspace-root terminal admission against `RemoveWorkspaceRepo` so a repository
    /// cannot be deleted underneath a newly opening workspace terminal.
    pub fn lock_repo_removal_fence(&self) -> MutexGuard<'_, ()> {
        self.repo_removal_fence
            .lock()
            .expect("repo removal fence lock")
    }

    pub fn open(&self, req: &OpenTerminalRequest) -> Result<TerminalInfo, HostError> {
        self.open_internal(req, None, None, None)
    }

    pub(crate) fn open_with_profiles(
        &self,
        req: &OpenTerminalRequest,
        profiles: &ProfileManager,
    ) -> Result<TerminalInfo, HostError> {
        self.open_internal(req, None, None, Some(profiles))
    }

    pub(crate) fn open_with_env(
        &self,
        req: &OpenTerminalRequest,
        env: Option<&ScrubbedEnv>,
        login_lock: Option<File>,
    ) -> Result<TerminalInfo, HostError> {
        self.open_internal(req, env, login_lock, None)
    }

    fn open_internal(
        &self,
        req: &OpenTerminalRequest,
        env: Option<&ScrubbedEnv>,
        login_lock: Option<File>,
        profiles: Option<&ProfileManager>,
    ) -> Result<TerminalInfo, HostError> {
        let cols = if req.cols == 0 {
            DEFAULT_COLS
        } else {
            req.cols.min(u16::MAX as u32) as u16
        };
        let rows = if req.rows == 0 {
            DEFAULT_ROWS
        } else {
            req.rows.min(u16::MAX as u32) as u16
        };

        let requested_scope = TerminalScope::try_from(req.scope).map_err(|_| {
            HostError::InvalidArgument(format!("invalid TerminalScope value {}", req.scope))
        })?;
        let (
            effective_scope,
            effective_workspace_id,
            effective_session_id,
            effective_repo_name,
            cwd,
        ) = self.resolve_target(req, requested_scope)?;
        let is_session_terminal =
            effective_scope == TerminalScope::SessionScoped || !effective_session_id.is_empty();
        let is_workspace_root_terminal =
            effective_scope == TerminalScope::WorkspaceRoot && !effective_workspace_id.is_empty();
        let _cleanup_fence = is_session_terminal.then(|| self.lock_session_cleanup_fence());
        let _repo_fence = is_workspace_root_terminal.then(|| self.lock_repo_removal_fence());

        let mut derived_env: Option<ScrubbedEnv> = None;
        if !effective_workspace_id.is_empty() {
            let ws_db = self.workspaces.open(&effective_workspace_id)?;
            if env.is_none()
                && let Some(profiles) = profiles
                && let Some(profile_id) = ws_db.profile_id()?
            {
                let profile = profiles.get(&profile_id)?;
                derived_env = Some(profile_terminal_env(self.workspaces.data_root(), &profile)?);
            }
            if is_session_terminal {
                if effective_session_id.is_empty() {
                    return Err(HostError::InvalidArgument(
                        "workspace_id and session_id are required for session_scoped terminal"
                            .to_owned(),
                    ));
                }
                ws_db.with_conn(|conn| {
                    let phase: Option<String> = conn
                        .query_row(
                            "SELECT cleanup_phase FROM sessions WHERE session_id = ?1",
                            params![effective_session_id],
                            |row| row.get(0),
                        )
                        .optional()?;
                    match phase.as_deref() {
                        Some("active") => Ok(()),
                        Some(other) => Err(HostError::FailedPrecondition(format!(
                            "cannot open terminal for session '{effective_session_id}' while cleanup_phase is '{other}'"
                        ))),
                        None => Err(HostError::NotFound(format!(
                            "session '{effective_session_id}' was not found"
                        ))),
                    }
                })?;
            } else if is_workspace_root_terminal && !effective_repo_name.is_empty() {
                ws_db.with_conn(|conn| {
                    let exists: Option<i64> = conn
                        .query_row(
                            "SELECT 1 FROM workspace_repos
                             WHERE repo_name = ?1 AND removed_at_ms IS NULL",
                            params![effective_repo_name],
                            |row| row.get(0),
                        )
                        .optional()?;
                    if exists.is_none() {
                        return Err(HostError::NotFound(format!(
                            "active workspace repository '{effective_repo_name}' was not found"
                        )));
                    }
                    Ok(())
                })?;
            }
        } else if is_session_terminal {
            return Err(HostError::InvalidArgument(
                "workspace_id and session_id are required for session_scoped terminal".to_owned(),
            ));
        }

        // Verify scope containment and reject symlink escapes before spawning the PTY.
        let cwd = self.validate_and_canonicalize_cwd(
            effective_scope,
            &effective_workspace_id,
            &effective_session_id,
            &cwd,
        )?;

        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: cols * 8,
                pixel_height: rows * 16,
            })
            .context("open pseudo-terminal")?;

        let mut command = if let Some((program, args)) = req.command.split_first() {
            let mut cmd = CommandBuilder::new(program);
            for arg in args {
                cmd.arg(arg);
            }
            cmd
        } else {
            let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_owned());
            let mut cmd = CommandBuilder::new(shell);
            cmd.arg("-l");
            cmd
        };
        command.cwd(&cwd);
        for key in DEVCROFT_HOST_ENV_VARS {
            command.env_remove(key);
        }
        if let Some(env) = env.or(derived_env.as_ref()) {
            for key in &env.unset {
                command.env_remove(key);
            }
            for (key, value) in &env.set {
                command.env(key, value);
            }
        }
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");

        let child = pair
            .slave
            .spawn_command(command)
            .context("spawn terminal process")?;
        let child_pid = child.process_id();
        drop(pair.slave);

        let reader = pair.master.try_clone_reader().context("clone PTY reader")?;
        let writer = pair.master.take_writer().context("take PTY writer")?;

        let terminal_id = format!("term-{}", Uuid::new_v4());
        let label = if req.label.trim().is_empty() {
            cwd.file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("shell")
                .to_owned()
        } else {
            req.label.clone()
        };

        let info = TerminalInfo {
            terminal_id: terminal_id.clone(),
            scope: effective_scope as i32,
            workspace_id: effective_workspace_id,
            session_id: effective_session_id,
            repo_name: effective_repo_name,
            cwd: cwd.to_string_lossy().into_owned(),
            cols: cols as u32,
            rows: rows as u32,
            label,
            alive: true,
        };

        let writer = Arc::new(Mutex::new(Some(writer)));
        let (vt_tx, vt_rx) = std_mpsc::channel::<VtCommand>();
        let vt_writer = Arc::clone(&writer);
        thread::Builder::new()
            .name("devcroft-ghostty-vt".to_owned())
            .spawn(move || run_vt_thread(cols, rows, vt_rx, vt_writer))
            .context("spawn ghostty vt worker")?;

        let (broadcast_tx, _) = broadcast::channel::<TerminalBroadcast>(1024);
        let alive = Arc::new(AtomicBool::new(true));
        let stream_offset = Arc::new(AtomicU64::new(0));

        let created_seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        let managed = Arc::new(ManagedTerminal {
            created_seq,
            info: Mutex::new(info.clone()),
            alive: Arc::clone(&alive),
            master: Mutex::new(Some(pair.master)),
            writer,
            final_snapshot: Default::default(),
            vt_tx: vt_tx.clone(),
            broadcast_tx: broadcast_tx.clone(),
            child_pid,
            lifecycle: Mutex::new(ChildLifecycle {
                child: Some(child),
                reaped: false,
                exit_code: None,
                terminate_requested: false,
            }),
            lifecycle_cv: Condvar::new(),
        });

        self.sessions
            .lock()
            .expect("terminal sessions lock")
            .insert(terminal_id.clone(), Arc::clone(&managed));

        spawn_pty_reader(
            reader,
            Arc::clone(&managed),
            vt_tx,
            broadcast_tx,
            alive,
            stream_offset,
            login_lock,
        );

        Ok(info)
    }

    fn resolve_target(
        &self,
        req: &OpenTerminalRequest,
        requested_scope: TerminalScope,
    ) -> Result<(TerminalScope, String, String, String, PathBuf), HostError> {
        let mut scope = requested_scope;
        let mut workspace_id = req.workspace_id.trim().to_owned();
        let mut session_id = req.session_id.trim().to_owned();
        let mut repo_name = req.repo_name.trim().to_owned();

        if !repo_name.is_empty() {
            validate_single_path_segment(&repo_name, "repo_name")?;
        }
        if !session_id.is_empty() {
            validate_single_path_segment(&session_id, "session_id")?;
        }
        if requested_scope == TerminalScope::WorkspaceRoot && !session_id.is_empty() {
            return Err(HostError::InvalidArgument(
                "session_id must be empty for workspace_root terminal".to_owned(),
            ));
        }

        if !req.cwd.trim().is_empty() {
            let cwd = PathBuf::from(req.cwd.trim());
            if let Some(inferred) = self.infer_target_from_cwd(&cwd) {
                if !workspace_id.is_empty() && workspace_id != inferred.workspace_id {
                    return Err(HostError::InvalidArgument(format!(
                        "terminal cwd belongs to workspace '{}' rather than '{}'",
                        inferred.workspace_id, workspace_id
                    )));
                }
                workspace_id = inferred.workspace_id;

                if let Some(inferred_session) = inferred.session_id {
                    if requested_scope == TerminalScope::WorkspaceRoot {
                        return Err(HostError::InvalidArgument(
                            "workspace_root terminal cwd cannot target a session directory"
                                .to_owned(),
                        ));
                    }
                    if !session_id.is_empty() && session_id != inferred_session {
                        return Err(HostError::InvalidArgument(format!(
                            "terminal cwd belongs to session '{}' rather than '{}'",
                            inferred_session, session_id
                        )));
                    }
                    session_id = inferred_session;
                    scope = TerminalScope::SessionScoped;
                } else {
                    if requested_scope == TerminalScope::SessionScoped {
                        return Err(HostError::InvalidArgument(
                            "session_scoped terminal cwd must stay inside the session directory"
                                .to_owned(),
                        ));
                    }
                    if requested_scope == TerminalScope::WorkspaceRoot
                        && !inferred.in_workspace_repos
                    {
                        return Err(HostError::InvalidArgument(
                            "workspace_root terminal cwd must stay inside <workspace>/repos"
                                .to_owned(),
                        ));
                    }
                    if scope == TerminalScope::Unspecified && inferred.in_workspace_repos {
                        scope = TerminalScope::WorkspaceRoot;
                    }
                }

                if repo_name.is_empty() {
                    if let Some(inferred_repo) = inferred.repo_name {
                        repo_name = inferred_repo;
                    }
                } else if inferred.repo_name.as_deref() != Some(repo_name.as_str()) {
                    return Err(HostError::InvalidArgument(format!(
                        "terminal cwd repository {:?} does not match requested repo_name '{repo_name}'",
                        inferred.repo_name
                    )));
                }
            } else if requested_scope == TerminalScope::SessionScoped {
                return Err(HostError::InvalidArgument(
                    "session_scoped terminal cwd must stay inside the session directory".to_owned(),
                ));
            } else if requested_scope == TerminalScope::WorkspaceRoot {
                return Err(HostError::InvalidArgument(
                    "workspace_root terminal cwd must stay inside <workspace>/repos".to_owned(),
                ));
            }
            return Ok((scope, workspace_id, session_id, repo_name, cwd));
        }

        let cwd = match scope {
            TerminalScope::WorkspaceRoot => {
                if workspace_id.is_empty() {
                    return Err(HostError::InvalidArgument(
                        "workspace_id is required for workspace_root terminal".to_owned(),
                    ));
                }
                let ws_dir = self.workspaces.workspace_dir(&workspace_id)?;
                let repos_dir = ws_dir.join("repos");
                if repo_name.is_empty() {
                    repos_dir
                } else {
                    repos_dir.join(&repo_name)
                }
            }
            TerminalScope::SessionScoped => {
                if workspace_id.is_empty() || session_id.is_empty() {
                    return Err(HostError::InvalidArgument(
                        "workspace_id and session_id are required for session_scoped terminal"
                            .to_owned(),
                    ));
                }
                let ws_dir = self.workspaces.workspace_dir(&workspace_id)?;
                if repo_name.is_empty()
                    && !self
                        .workspaces
                        .open(&workspace_id)?
                        .list_session_repos(&session_id)?
                        .iter()
                        .any(|repo| repo.checkout_phase == "ready")
                {
                    scope = TerminalScope::WorkspaceRoot;
                    ws_dir.join("repos")
                } else {
                    let session_repos_dir = ws_dir.join("sessions").join(&session_id).join("repos");
                    if repo_name.is_empty() {
                        session_repos_dir
                    } else {
                        session_repos_dir.join(&repo_name)
                    }
                }
            }
            TerminalScope::Unspecified => self.default_cwd.clone(),
        };
        Ok((scope, workspace_id, session_id, repo_name, cwd))
    }

    fn validate_and_canonicalize_cwd(
        &self,
        scope: TerminalScope,
        workspace_id: &str,
        session_id: &str,
        cwd: &Path,
    ) -> Result<PathBuf, HostError> {
        let meta = std::fs::symlink_metadata(cwd).map_err(|_| {
            HostError::InvalidArgument(format!(
                "terminal cwd is not an existing directory: {}",
                cwd.display()
            ))
        })?;
        if meta.file_type().is_symlink() {
            return Err(HostError::InvalidArgument(format!(
                "terminal cwd must not be a symlink: {}",
                cwd.display()
            )));
        }
        if !meta.is_dir() {
            return Err(HostError::InvalidArgument(format!(
                "terminal cwd is not an existing directory: {}",
                cwd.display()
            )));
        }
        let canon = std::fs::canonicalize(cwd).map_err(|err| {
            HostError::InvalidArgument(format!(
                "terminal cwd cannot be resolved ({}): {err}",
                cwd.display()
            ))
        })?;
        match scope {
            TerminalScope::WorkspaceRoot if !workspace_id.is_empty() => {
                let ws_dir = self.workspaces.workspace_dir(workspace_id)?;
                let repos_root = std::fs::canonicalize(ws_dir.join("repos")).map_err(|_| {
                    HostError::InvalidArgument(
                        "workspace repos directory does not exist".to_owned(),
                    )
                })?;
                if !canon.starts_with(&repos_root) {
                    return Err(HostError::InvalidArgument(
                        "workspace_root terminal cwd escapes <workspace>/repos".to_owned(),
                    ));
                }
            }
            TerminalScope::SessionScoped if !workspace_id.is_empty() && !session_id.is_empty() => {
                let ws_dir = self.workspaces.workspace_dir(workspace_id)?;
                let session_root = std::fs::canonicalize(ws_dir.join("sessions").join(session_id))
                    .map_err(|_| {
                        HostError::InvalidArgument("session directory does not exist".to_owned())
                    })?;
                if !canon.starts_with(&session_root) {
                    return Err(HostError::InvalidArgument(
                        "session_scoped terminal cwd escapes session directory".to_owned(),
                    ));
                }
            }
            _ => {}
        }
        Ok(canon)
    }

    fn infer_target_from_cwd(&self, cwd: &Path) -> Option<InferredTerminalTarget> {
        let workspaces_root = canonicalize_existing_prefix(&self.workspaces.workspaces_root());
        let cwd_norm = canonicalize_existing_prefix(cwd);
        let rel = cwd_norm.strip_prefix(&workspaces_root).ok()?;
        let parts: Vec<String> = rel
            .components()
            .filter_map(|c| match c {
                Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect();
        let workspace_id = parts.first()?.clone();
        match parts.get(1).map(String::as_str) {
            Some("sessions") => {
                let session_id = parts.get(2).cloned();
                let repo_name = if parts.get(3).map(String::as_str) == Some("repos") {
                    parts.get(4).cloned()
                } else {
                    None
                };
                Some(InferredTerminalTarget {
                    workspace_id,
                    session_id,
                    repo_name,
                    in_workspace_repos: false,
                })
            }
            Some("repos") => Some(InferredTerminalTarget {
                workspace_id,
                session_id: None,
                repo_name: parts.get(2).cloned(),
                in_workspace_repos: true,
            }),
            _ => Some(InferredTerminalTarget {
                workspace_id,
                session_id: None,
                repo_name: None,
                in_workspace_repos: false,
            }),
        }
    }

    pub fn list(&self, workspace_id: &str, session_id: &str) -> Vec<TerminalInfo> {
        let ws_filter = workspace_id.trim();
        let session_filter = session_id.trim();
        let mut items: Vec<(u64, TerminalInfo)> = self
            .sessions
            .lock()
            .expect("terminal sessions lock")
            .values()
            .filter_map(|sess| {
                let mut info = sess.info.lock().expect("info lock").clone();
                info.alive = sess.alive.load(Ordering::SeqCst);
                if !ws_filter.is_empty() && info.workspace_id != ws_filter {
                    return None;
                }
                if !session_filter.is_empty() && info.session_id != session_filter {
                    return None;
                }
                Some((sess.created_seq, info))
            })
            .collect();
        items.sort_by_key(|(seq, _)| *seq);
        items.into_iter().map(|(_, info)| info).collect()
    }

    pub fn has_active_for_repo(&self, workspace_id: &str, repo_name: &str) -> bool {
        self.sessions
            .lock()
            .expect("terminal sessions lock")
            .values()
            .any(|sess| {
                if !sess.alive.load(Ordering::SeqCst) {
                    return false;
                }
                let info = sess.info.lock().expect("info lock");
                info.workspace_id == workspace_id
                    && (info.repo_name == repo_name
                        || info.scope == TerminalScope::WorkspaceRoot as i32
                            && info.repo_name.is_empty())
            })
    }

    pub fn has_active_for_session(&self, workspace_id: &str, session_id: &str) -> bool {
        self.sessions
            .lock()
            .expect("terminal sessions lock")
            .values()
            .any(|sess| {
                if !sess.alive.load(Ordering::SeqCst) {
                    return false;
                }
                let info = sess.info.lock().expect("info lock");
                info.workspace_id == workspace_id && info.session_id == session_id
            })
    }

    pub fn close_for_workspace(&self, workspace_id: &str) -> usize {
        let targets: Vec<(String, Arc<ManagedTerminal>)> = {
            let guard = self.sessions.lock().expect("terminal sessions lock");
            guard
                .iter()
                .filter_map(|(id, sess)| {
                    let info = sess.info.lock().expect("info lock");
                    (info.workspace_id == workspace_id).then(|| (id.clone(), Arc::clone(sess)))
                })
                .collect()
        };
        for (_, session) in &targets {
            session.terminate();
        }
        let mut guard = self.sessions.lock().expect("terminal sessions lock");
        let mut count = 0;
        for (id, _) in targets {
            if guard.remove(&id).is_some() {
                count += 1;
            }
        }
        count
    }

    pub fn close(&self, terminal_id: &str) -> bool {
        let session = {
            let guard = self.sessions.lock().expect("terminal sessions lock");
            guard.get(terminal_id).cloned()
        };
        let Some(session) = session else {
            return false;
        };
        // Confirm child process termination BEFORE removing from `sessions` so cleanup checks
        // never observe the session as idle while a closing shell is still writing.
        session.terminate();
        self.sessions
            .lock()
            .expect("terminal sessions lock")
            .remove(terminal_id)
            .is_some()
    }

    pub fn close_all(&self) {
        let targets: Vec<(String, Arc<ManagedTerminal>)> = {
            let guard = self.sessions.lock().expect("terminal sessions lock");
            guard
                .iter()
                .map(|(id, sess)| (id.clone(), Arc::clone(sess)))
                .collect()
        };
        for (_, session) in &targets {
            session.terminate();
        }
        let mut guard = self.sessions.lock().expect("terminal sessions lock");
        for (id, _) in targets {
            guard.remove(&id);
        }
    }

    pub async fn attach(
        self: &Arc<Self>,
        terminal_id: &str,
        cols: u32,
        rows: u32,
    ) -> Result<AttachState, HostError> {
        let session = self
            .sessions
            .lock()
            .expect("terminal sessions lock")
            .get(terminal_id)
            .cloned()
            .ok_or_else(|| HostError::NotFound(format!("terminal '{terminal_id}' not found")))?;

        if cols > 0 && rows > 0 {
            let manager = Arc::clone(self);
            let tid = terminal_id.to_owned();
            let _ = tokio::task::spawn_blocking(move || manager.resize(&tid, cols, rows)).await;
        }

        // Subscribe BEFORE enqueuing Snapshot so every byte emitted after the VT snapshot point
        // is guaranteed to arrive on `stream_rx` with `offset > applied_offset`.
        let stream_rx = session.broadcast_tx.subscribe();
        let (tx, rx) = oneshot::channel();
        // If exit won the race, the VT thread stores its final frame before
        // dropping the receiver (including any pending snapshot senders).
        let _ = session.vt_tx.send(VtCommand::Snapshot(tx));
        let (snap_cols, snap_rows, vt_bytes, applied_offset, exit) = match rx.await {
            Ok(result) => result.context("render terminal snapshot")?,
            Err(_) => session.final_snapshot.get().cloned().ok_or_else(|| {
                HostError::FailedPrecondition(format!("terminal '{terminal_id}' emulator stopped"))
            })?,
        };

        Ok(AttachState {
            snapshot: TerminalSnapshot {
                cols: snap_cols as u32,
                rows: snap_rows as u32,
                vt_bytes,
                stream_offset: applied_offset,
            },
            stream_rx,
            exit,
        })
    }

    pub fn write_input(&self, terminal_id: &str, data: &[u8]) -> Result<()> {
        let session = self
            .sessions
            .lock()
            .expect("terminal sessions lock")
            .get(terminal_id)
            .cloned()
            .with_context(|| format!("terminal {terminal_id} not found"))?;
        let mut writer = session.writer.lock().expect("writer lock");
        let writer = writer.as_mut().context("terminal has exited")?;
        writer.write_all(data)?;
        writer.flush()?;
        Ok(())
    }

    pub fn resize(&self, terminal_id: &str, cols: u32, rows: u32) -> Result<()> {
        let cols = cols.clamp(2, u16::MAX as u32) as u16;
        let rows = rows.clamp(1, u16::MAX as u32) as u16;
        let session = self
            .sessions
            .lock()
            .expect("terminal sessions lock")
            .get(terminal_id)
            .cloned()
            .with_context(|| format!("terminal {terminal_id} not found"))?;
        {
            let master_guard = session.master.lock().expect("master lock");
            let Some(master) = master_guard.as_ref() else {
                anyhow::bail!("terminal {terminal_id} is closed");
            };
            master.resize(PtySize {
                rows,
                cols,
                pixel_width: cols * 8,
                pixel_height: rows * 16,
            })?;
        }
        let _ = session.vt_tx.send(VtCommand::Resize(cols, rows));
        let mut info = session.info.lock().expect("info lock");
        info.cols = cols as u32;
        info.rows = rows as u32;
        Ok(())
    }
}

struct PtyEffects(PtyWriter);

impl effect::OnPtyWrite for PtyEffects {
    fn on_pty_write(&mut self, _: &Terminal<'_>, data: &[u8]) {
        if let Ok(mut guard) = self.0.lock()
            && let Some(writer) = guard.as_mut()
        {
            let _ = writer.write_all(data);
            let _ = writer.flush();
        }
    }
}

impl effect::OnSize for PtyEffects {
    fn on_size(&mut self, terminal: &Terminal<'_>) -> Option<SizeReportSize> {
        Some(SizeReportSize {
            rows: terminal.rows().ok()?,
            columns: terminal.cols().ok()?,
            cell_width: 8,
            cell_height: 16,
        })
    }
}

fn run_vt_thread(cols: u16, rows: u16, rx: std_mpsc::Receiver<VtCommand>, writer: PtyWriter) {
    let Ok(mut terminal) = Terminal::new(cols, rows) else {
        return;
    };
    let _ = terminal.set_scrollback_max_lines(Some(SCROLLBACK_MAX_LINES));
    let _ = terminal.enable_default_cursor_blink(Some(true));
    if let Err(error) = terminal
        .register_effects(PtyEffects(writer))
        .and_then(|effects| effects.with_on_pty_write()?.with_on_size())
    {
        eprintln!("Could not register Ghostty terminal effects: {error}");
        return;
    }

    let mut applied_offset: u64 = 0;

    while let Ok(cmd) = rx.recv() {
        match cmd {
            VtCommand::Feed { end_offset, bytes } => {
                terminal.vt_write(&bytes);
                applied_offset = end_offset;
            }
            VtCommand::Resize(c, r) => {
                let _ = terminal.resize(c, r, 8, 16);
            }
            VtCommand::Exited(exit, snapshot) => {
                if let Ok((cols, rows, bytes)) = snapshot_vt(&terminal) {
                    let _ = snapshot.set((cols, rows, bytes, applied_offset, Some(exit)));
                }
                break;
            }
            VtCommand::Snapshot(reply) => {
                let res =
                    snapshot_vt(&terminal).map(|(c, r, bytes)| (c, r, bytes, applied_offset, None));
                let _ = reply.send(res);
            }
            VtCommand::Shutdown => break,
        }
    }
}

fn snapshot_vt(terminal: &Terminal<'_>) -> Result<(u16, u16, Vec<u8>)> {
    let cols = terminal.cols()?;
    let rows = terminal.rows()?;
    let mut formatter = Formatter::new(terminal)?;
    formatter
        .set_format(Format::Vt)?
        .set_extras(Extras::MODES | Extras::CURSOR | Extras::STYLE)?;
    let mut bytes = formatter.format_alloc(None)?.to_vec();
    // Ghostty omits mode 12 when it is off, but the desktop starts with it on.
    if !terminal.mode(Mode::CURSOR_BLINKING)? {
        bytes.extend_from_slice(b"\x1b[?12l");
    }
    Ok((cols, rows, bytes))
}

#[cfg(test)]
#[test]
fn snapshot_restores_steady_and_blinking_cursor_modes() -> Result<()> {
    let mut host = Terminal::new(20, 5)?;
    host.enable_default_cursor_blink(Some(true))?;

    for (sequence, blinking) in [(b"\x1b[6 q", false), (b"\x1b[5 q", true)] {
        host.vt_write(sequence);
        let (_, _, snapshot) = snapshot_vt(&host)?;
        let mut desktop = Terminal::new(20, 5)?;
        desktop.enable_default_cursor_blink(Some(true))?;
        desktop.vt_write(&snapshot);
        assert_eq!(desktop.mode(Mode::CURSOR_BLINKING)?, blinking);
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn snapshot_restores_mouse_tracking_for_reattached_terminals() -> Result<()> {
    let mut host = Terminal::new(20, 5)?;
    host.vt_write(b"\x1b[?1002h\x1b[?1006h");
    let (_, _, snapshot) = snapshot_vt(&host)?;
    let mut desktop = Terminal::new(20, 5)?;
    desktop.vt_write(&snapshot);
    assert!(desktop.mode(Mode::BUTTON_MOUSE)?);
    assert!(desktop.mode(Mode::SGR_MOUSE)?);
    Ok(())
}

fn spawn_pty_reader(
    mut reader: Box<dyn Read + Send>,
    session: Arc<ManagedTerminal>,
    vt_tx: std_mpsc::Sender<VtCommand>,
    broadcast_tx: broadcast::Sender<TerminalBroadcast>,
    alive: Arc<AtomicBool>,
    stream_offset: Arc<AtomicU64>,
    login_lock: Option<File>,
) {
    thread::Builder::new()
        .name("devcroft-pty-reader".to_owned())
        .spawn(move || {
            let mut buf = [0u8; 8192];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        let chunk = buf[..n].to_vec();
                        let end_offset =
                            stream_offset.fetch_add(n as u64, Ordering::SeqCst) + n as u64;
                        let _ = vt_tx.send(VtCommand::Feed {
                            end_offset,
                            bytes: chunk.clone(),
                        });
                        let _ = broadcast_tx.send(TerminalBroadcast::Data {
                            offset: end_offset,
                            bytes: chunk,
                        });
                    }
                    Err(_) => break,
                }
            }

            let code = session.wait_for_exit_interruptible();
            drop(login_lock);

            let exit = TerminalExit {
                exit_code: code.unwrap_or_default(),
                has_exit_code: code.is_some(),
            };
            alive.store(false, Ordering::SeqCst);
            session.master.lock().expect("master lock").take();
            session.writer.lock().expect("writer lock").take();
            let _ = vt_tx.send(VtCommand::Exited(exit, session.final_snapshot.clone()));
            let _ = broadcast_tx.send(TerminalBroadcast::Exit { exit_code: code });
        })
        .expect("spawn PTY reader thread");
}

pub fn broadcast_to_output(evt: TerminalBroadcast, min_offset: u64) -> Option<TerminalOutput> {
    match evt {
        TerminalBroadcast::Data { offset, bytes } => {
            if offset <= min_offset {
                return None;
            }
            Some(TerminalOutput {
                payload: Some(OutputPayload::Data(bytes)),
            })
        }
        TerminalBroadcast::Exit { exit_code } => Some(TerminalOutput {
            payload: Some(OutputPayload::Exit(TerminalExit {
                exit_code: exit_code.unwrap_or_default(),
                has_exit_code: exit_code.is_some(),
            })),
        }),
    }
}

struct InferredTerminalTarget {
    workspace_id: String,
    session_id: Option<String>,
    repo_name: Option<String>,
    in_workspace_repos: bool,
}

fn canonicalize_existing_prefix(path: &Path) -> PathBuf {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return canon;
    }
    let mut suffix = Vec::new();
    let mut cur = path;
    while let Some(name) = cur.file_name() {
        suffix.push(name.to_os_string());
        let Some(parent) = cur.parent() else {
            break;
        };
        cur = parent;
        if let Ok(mut canon) = std::fs::canonicalize(cur) {
            for part in suffix.into_iter().rev() {
                canon.push(part);
            }
            return normalize_lexical(&canon);
        }
    }
    normalize_lexical(path)
}

fn validate_single_path_segment(value: &str, field: &str) -> Result<(), HostError> {
    if value.contains('\0') {
        return Err(HostError::InvalidArgument(format!(
            "{field} must not contain NUL bytes"
        )));
    }
    let mut comps = Path::new(value).components();
    match (comps.next(), comps.next()) {
        (Some(Component::Normal(_)), None) => Ok(()),
        _ => Err(HostError::InvalidArgument(format!(
            "{field} '{value}' must be a single path segment"
        ))),
    }
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}
