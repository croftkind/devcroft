use std::{
    collections::HashMap,
    io::{Read, Write},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc as std_mpsc,
    },
    thread,
};

use anyhow::{Context, Result, ensure};
use devcroft_next_protocol::v1::{
    OpenTerminalRequest, TerminalExit, TerminalInfo, TerminalOutput, TerminalScope,
    TerminalSnapshot, terminal_output::Payload as OutputPayload,
};
use libghostty_vt::{
    fmt::{Format, Formatter, FormatterOptions},
    terminal::{SizeReportSize, Terminal},
};
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use tokio::sync::{broadcast, oneshot};
use uuid::Uuid;

use crate::db::WorkspaceRegistry;

const DEFAULT_COLS: u16 = 100;
const DEFAULT_ROWS: u16 = 30;
const SCROLLBACK_MAX_LINES: usize = 10_000;

#[derive(Clone, Debug)]
pub enum TerminalBroadcast {
    Data { offset: u64, bytes: Vec<u8> },
    Exit { exit_code: Option<i32> },
}

enum VtCommand {
    Feed(Vec<u8>),
    Resize(u16, u16),
    Snapshot(oneshot::Sender<Result<(u16, u16, Vec<u8>)>>),
    Shutdown,
}

pub struct AttachState {
    pub snapshot: TerminalSnapshot,
    pub stream_rx: broadcast::Receiver<TerminalBroadcast>,
    pub exit: Option<TerminalExit>,
}

struct ManagedTerminal {
    info: Mutex<TerminalInfo>,
    alive: Arc<AtomicBool>,
    exit_code: Arc<Mutex<Option<TerminalExit>>>,
    stream_offset: Arc<AtomicU64>,
    master: Mutex<Box<dyn MasterPty + Send>>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    vt_tx: std_mpsc::Sender<VtCommand>,
    broadcast_tx: broadcast::Sender<TerminalBroadcast>,
    child: Mutex<Option<Box<dyn portable_pty::Child + Send + Sync>>>,
}

impl Drop for ManagedTerminal {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.lock().expect("child lock").take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = self.vt_tx.send(VtCommand::Shutdown);
    }
}

pub struct TerminalManager {
    default_cwd: PathBuf,
    workspaces: Arc<WorkspaceRegistry>,
    sessions: Mutex<HashMap<String, Arc<ManagedTerminal>>>,
}

impl TerminalManager {
    pub fn new(default_cwd: PathBuf, workspaces: Arc<WorkspaceRegistry>) -> Arc<Self> {
        Arc::new(Self {
            default_cwd,
            workspaces,
            sessions: Mutex::new(HashMap::new()),
        })
    }

    pub fn open(&self, req: &OpenTerminalRequest) -> Result<TerminalInfo> {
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

        let scope = TerminalScope::try_from(req.scope).unwrap_or(TerminalScope::Unspecified);
        let cwd = self.resolve_cwd(req, scope)?;
        ensure!(
            cwd.exists(),
            "terminal cwd does not exist: {}",
            cwd.display()
        );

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
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");

        let child = pair
            .slave
            .spawn_command(command)
            .context("spawn terminal process")?;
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
            scope: scope as i32,
            workspace_id: req.workspace_id.clone(),
            task_id: req.task_id.clone(),
            repo_name: req.repo_name.clone(),
            cwd: cwd.to_string_lossy().into_owned(),
            cols: cols as u32,
            rows: rows as u32,
            label,
            alive: true,
        };

        let writer = Arc::new(Mutex::new(writer));
        let grid_size = Arc::new(Mutex::new((cols, rows)));
        let (vt_tx, vt_rx) = std_mpsc::channel::<VtCommand>();
        let vt_writer = Arc::clone(&writer);
        let vt_grid = Arc::clone(&grid_size);
        thread::Builder::new()
            .name("devcroft-ghostty-vt".to_owned())
            .spawn(move || run_vt_thread(cols, rows, vt_rx, vt_writer, vt_grid))
            .context("spawn ghostty vt worker")?;

        let (broadcast_tx, _) = broadcast::channel::<TerminalBroadcast>(1024);
        let alive = Arc::new(AtomicBool::new(true));
        let exit_code = Arc::new(Mutex::new(None::<TerminalExit>));
        let stream_offset = Arc::new(AtomicU64::new(0));

        let managed = Arc::new(ManagedTerminal {
            info: Mutex::new(info.clone()),
            alive: Arc::clone(&alive),
            exit_code: Arc::clone(&exit_code),
            stream_offset: Arc::clone(&stream_offset),
            master: Mutex::new(pair.master),
            writer,
            vt_tx: vt_tx.clone(),
            broadcast_tx: broadcast_tx.clone(),
            child: Mutex::new(Some(child)),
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
            exit_code,
            stream_offset,
        );

        Ok(info)
    }

    fn resolve_cwd(&self, req: &OpenTerminalRequest, scope: TerminalScope) -> Result<PathBuf> {
        if !req.cwd.trim().is_empty() {
            return Ok(PathBuf::from(req.cwd.trim()));
        }
        match scope {
            TerminalScope::WorkspaceRoot => {
                ensure!(
                    !req.workspace_id.trim().is_empty(),
                    "workspace_id is required for workspace_root terminal"
                );
                let ws_dir = self
                    .workspaces
                    .workspace_dir(req.workspace_id.trim())
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                let repos_dir = ws_dir.join("repos");
                if req.repo_name.trim().is_empty() {
                    Ok(repos_dir)
                } else {
                    Ok(repos_dir.join(req.repo_name.trim()))
                }
            }
            TerminalScope::TaskScoped => {
                ensure!(
                    !req.workspace_id.trim().is_empty() && !req.task_id.trim().is_empty(),
                    "workspace_id and task_id are required for task_scoped terminal"
                );
                let ws_dir = self
                    .workspaces
                    .workspace_dir(req.workspace_id.trim())
                    .map_err(|e| anyhow::anyhow!("{e}"))?;
                let task_repos_dir = ws_dir.join("tasks").join(req.task_id.trim()).join("repos");
                if req.repo_name.trim().is_empty() {
                    Ok(task_repos_dir)
                } else {
                    Ok(task_repos_dir.join(req.repo_name.trim()))
                }
            }
            TerminalScope::Unspecified => Ok(self.default_cwd.clone()),
        }
    }

    pub fn list(&self, workspace_id: &str, task_id: &str) -> Vec<TerminalInfo> {
        let ws_filter = workspace_id.trim();
        let task_filter = task_id.trim();
        self.sessions
            .lock()
            .expect("terminal sessions lock")
            .values()
            .filter_map(|sess| {
                let mut info = sess.info.lock().expect("info lock").clone();
                info.alive = sess.alive.load(Ordering::SeqCst);
                if !ws_filter.is_empty() && info.workspace_id != ws_filter {
                    return None;
                }
                if !task_filter.is_empty() && info.task_id != task_filter {
                    return None;
                }
                Some(info)
            })
            .collect()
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

    pub fn close_for_workspace(&self, workspace_id: &str) -> usize {
        let mut guard = self.sessions.lock().expect("terminal sessions lock");
        let ids: Vec<String> = guard
            .iter()
            .filter_map(|(id, sess)| {
                let info = sess.info.lock().expect("info lock");
                (info.workspace_id == workspace_id).then(|| id.clone())
            })
            .collect();
        let count = ids.len();
        for id in ids {
            guard.remove(&id);
        }
        count
    }

    pub fn close(&self, terminal_id: &str) -> bool {
        self.sessions
            .lock()
            .expect("terminal sessions lock")
            .remove(terminal_id)
            .is_some()
    }

    pub fn close_all(&self) {
        self.sessions
            .lock()
            .expect("terminal sessions lock")
            .clear();
    }

    pub async fn attach(&self, terminal_id: &str, cols: u32, rows: u32) -> Result<AttachState> {
        let session = self
            .sessions
            .lock()
            .expect("terminal sessions lock")
            .get(terminal_id)
            .cloned()
            .with_context(|| format!("terminal {terminal_id} not found"))?;

        if cols > 0 && rows > 0 {
            let _ = self.resize(terminal_id, cols, rows);
        }

        let stream_rx = session.broadcast_tx.subscribe();
        let (tx, rx) = oneshot::channel();
        session
            .vt_tx
            .send(VtCommand::Snapshot(tx))
            .map_err(|_| anyhow::anyhow!("terminal emulator worker stopped"))?;
        let (snap_cols, snap_rows, vt_bytes) = rx
            .await
            .context("wait for terminal snapshot")?
            .context("render terminal snapshot")?;
        let offset = session.stream_offset.load(Ordering::SeqCst);
        let exit = session.exit_code.lock().expect("exit lock").clone();

        Ok(AttachState {
            snapshot: TerminalSnapshot {
                cols: snap_cols as u32,
                rows: snap_rows as u32,
                vt_bytes,
                stream_offset: offset,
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
        session
            .master
            .lock()
            .expect("master lock")
            .resize(PtySize {
                rows,
                cols,
                pixel_width: cols * 8,
                pixel_height: rows * 16,
            })?;
        let _ = session.vt_tx.send(VtCommand::Resize(cols, rows));
        let mut info = session.info.lock().expect("info lock");
        info.cols = cols as u32;
        info.rows = rows as u32;
        Ok(())
    }
}

fn run_vt_thread(
    cols: u16,
    rows: u16,
    rx: std_mpsc::Receiver<VtCommand>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    grid_size: Arc<Mutex<(u16, u16)>>,
) {
    let Ok(mut terminal) = Terminal::new(cols, rows) else {
        return;
    };
    let _ = terminal.set_scrollback_max_lines(Some(SCROLLBACK_MAX_LINES));
    let _ = terminal.on_pty_write({
        let writer = Arc::clone(&writer);
        move |_, data| {
            if let Ok(mut guard) = writer.lock() {
                let _ = guard.write_all(data);
                let _ = guard.flush();
            }
        }
    });
    let _ = terminal.on_size({
        let grid_size = Arc::clone(&grid_size);
        move |_| {
            let (c, r) = *grid_size.lock().expect("grid size lock");
            Some(SizeReportSize {
                rows: r,
                columns: c,
                cell_width: 8,
                cell_height: 16,
            })
        }
    });

    while let Ok(cmd) = rx.recv() {
        match cmd {
            VtCommand::Feed(bytes) => {
                terminal.vt_write(&bytes);
            }
            VtCommand::Resize(c, r) => {
                *grid_size.lock().expect("grid size lock") = (c, r);
                let _ = terminal.resize(c, r, 8, 16);
            }
            VtCommand::Snapshot(reply) => {
                let res = snapshot_vt(&terminal);
                let _ = reply.send(res);
            }
            VtCommand::Shutdown => break,
        }
    }
}

fn snapshot_vt(terminal: &Terminal<'_, '_>) -> Result<(u16, u16, Vec<u8>)> {
    let cols = terminal.cols()?;
    let rows = terminal.rows()?;
    let opts = FormatterOptions::new()
        .with_format(Format::Vt)
        .with_trim(true)
        .with_modes(true)
        .with_cursor(true)
        .with_style(true);
    let mut formatter = Formatter::new(terminal, opts)?;
    let bytes = formatter.format_alloc(None)?;
    Ok((cols, rows, bytes.to_vec()))
}

fn spawn_pty_reader(
    mut reader: Box<dyn Read + Send>,
    session: Arc<ManagedTerminal>,
    vt_tx: std_mpsc::Sender<VtCommand>,
    broadcast_tx: broadcast::Sender<TerminalBroadcast>,
    alive: Arc<AtomicBool>,
    exit_code: Arc<Mutex<Option<TerminalExit>>>,
    stream_offset: Arc<AtomicU64>,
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
                        let _ = vt_tx.send(VtCommand::Feed(chunk.clone()));
                        let _ = broadcast_tx.send(TerminalBroadcast::Data {
                            offset: end_offset,
                            bytes: chunk,
                        });
                    }
                    Err(_) => break,
                }
            }

            let code = session
                .child
                .lock()
                .expect("child lock")
                .as_mut()
                .and_then(|child| child.wait().ok())
                .map(|status| status.exit_code() as i32);

            let exit = TerminalExit {
                exit_code: code.unwrap_or_default(),
                has_exit_code: code.is_some(),
            };
            *exit_code.lock().expect("exit lock") = Some(exit);
            alive.store(false, Ordering::SeqCst);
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
