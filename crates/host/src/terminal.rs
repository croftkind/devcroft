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
    OpenTerminalRequest, TerminalExit, TerminalInfo, TerminalOutput, TerminalSnapshot,
    terminal_output::Payload as OutputPayload,
};
use libghostty_vt::{
    fmt::{Format, Formatter, FormatterOptions},
    terminal::{SizeReportSize, Terminal},
};
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use tokio::sync::{broadcast, oneshot};
use uuid::Uuid;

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
    sessions: Mutex<HashMap<String, Arc<ManagedTerminal>>>,
}

impl TerminalManager {
    pub fn new(default_cwd: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            default_cwd,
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
        let cwd = if req.cwd.trim().is_empty() {
            self.default_cwd.clone()
        } else {
            PathBuf::from(&req.cwd)
        };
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
        command.env("TERM_PROGRAM", "devcroft-next");
        command.env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"));

        let child = pair
            .slave
            .spawn_command(command)
            .context("spawn terminal process")?;
        drop(pair.slave);

        let mut reader = pair.master.try_clone_reader().context("clone PTY reader")?;
        let writer = Arc::new(Mutex::new(
            pair.master.take_writer().context("open PTY writer")?,
        ));

        let terminal_id = format!("term-{}", Uuid::new_v4());
        let label = if req.label.trim().is_empty() {
            terminal_id.clone()
        } else {
            req.label.clone()
        };

        let alive = Arc::new(AtomicBool::new(true));
        let exit_code = Arc::new(Mutex::new(None));
        let stream_offset = Arc::new(AtomicU64::new(0));
        let (broadcast_tx, _) = broadcast::channel(512);
        let (vt_tx, vt_rx) = std_mpsc::channel::<VtCommand>();

        let vt_writer = Arc::clone(&writer);
        let grid_size = Arc::new(Mutex::new((cols, rows)));
        let vt_grid_size = Arc::clone(&grid_size);

        thread::Builder::new()
            .name(format!("vt-{}", &terminal_id[..12.min(terminal_id.len())]))
            .spawn(move || {
                run_vt_thread(cols, rows, vt_rx, vt_writer, vt_grid_size);
            })
            .context("spawn host libghostty-vt thread")?;

        let reader_vt_tx = vt_tx.clone();
        let reader_broadcast_tx = broadcast_tx.clone();
        let reader_offset = Arc::clone(&stream_offset);
        let reader_alive = Arc::clone(&alive);
        let reader_exit = Arc::clone(&exit_code);
        thread::Builder::new()
            .name(format!(
                "pty-read-{}",
                &terminal_id[..12.min(terminal_id.len())]
            ))
            .spawn(move || {
                let mut buffer = [0_u8; 16 * 1024];
                loop {
                    match reader.read(&mut buffer) {
                        Ok(0) | Err(_) => break,
                        Ok(len) => {
                            let bytes = buffer[..len].to_vec();
                            let _ = reader_vt_tx.send(VtCommand::Feed(bytes.clone()));
                            let offset = reader_offset.fetch_add(1, Ordering::AcqRel) + 1;
                            let _ =
                                reader_broadcast_tx.send(TerminalBroadcast::Data { offset, bytes });
                        }
                    }
                }
                reader_alive.store(false, Ordering::Release);
                let exit = TerminalExit {
                    exit_code: 0,
                    has_exit_code: false,
                };
                *reader_exit.lock().expect("exit lock") = Some(exit);
                let _ = reader_broadcast_tx.send(TerminalBroadcast::Exit { exit_code: None });
            })
            .context("spawn PTY reader thread")?;

        let info = TerminalInfo {
            terminal_id: terminal_id.clone(),
            cwd: cwd.to_string_lossy().into_owned(),
            cols: cols as u32,
            rows: rows as u32,
            label,
            alive: true,
        };
        let session = Arc::new(ManagedTerminal {
            info: Mutex::new(info.clone()),
            alive,
            exit_code,
            stream_offset,
            master: Mutex::new(pair.master),
            writer,
            vt_tx,
            broadcast_tx,
            child: Mutex::new(Some(child)),
        });

        self.sessions
            .lock()
            .expect("sessions lock")
            .insert(terminal_id, session);
        Ok(info)
    }

    pub fn list(&self) -> Vec<TerminalInfo> {
        let guard = self.sessions.lock().expect("sessions lock");
        guard
            .values()
            .map(|session| {
                let mut info = session.info.lock().expect("info lock").clone();
                info.alive = session.alive.load(Ordering::Acquire);
                info
            })
            .collect()
    }

    pub fn close(&self, terminal_id: &str) -> bool {
        let removed = self
            .sessions
            .lock()
            .expect("sessions lock")
            .remove(terminal_id);
        removed.is_some()
    }

    pub fn close_all(&self) {
        self.sessions.lock().expect("sessions lock").clear();
    }

    pub async fn attach(
        &self,
        terminal_id: &str,
        initial_cols: u32,
        initial_rows: u32,
    ) -> Result<AttachState> {
        let session = self
            .sessions
            .lock()
            .expect("sessions lock")
            .get(terminal_id)
            .cloned()
            .with_context(|| format!("terminal {terminal_id} not found"))?;

        if initial_cols > 0 && initial_rows > 0 {
            let _ = self.resize(terminal_id, initial_cols, initial_rows);
        }

        // Subscribe before capturing the VT snapshot so no byte between snapshot and live stream is lost.
        let stream_rx = session.broadcast_tx.subscribe();
        let stream_offset = session.stream_offset.load(Ordering::Acquire);
        let (tx, rx) = oneshot::channel();
        session
            .vt_tx
            .send(VtCommand::Snapshot(tx))
            .context("send VT snapshot request")?;
        let (cols, rows, vt_bytes) = rx.await.context("await VT snapshot")??;
        let exit = if !session.alive.load(Ordering::Acquire) {
            *session.exit_code.lock().expect("exit lock")
        } else {
            None
        };

        Ok(AttachState {
            snapshot: TerminalSnapshot {
                cols: cols as u32,
                rows: rows as u32,
                vt_bytes,
                stream_offset,
            },
            stream_rx,
            exit,
        })
    }

    pub fn write_input(&self, terminal_id: &str, data: &[u8]) -> Result<()> {
        let session = self
            .sessions
            .lock()
            .expect("sessions lock")
            .get(terminal_id)
            .cloned()
            .with_context(|| format!("terminal {terminal_id} not found"))?;
        let mut writer = session.writer.lock().expect("pty writer lock");
        writer.write_all(data)?;
        writer.flush()?;
        Ok(())
    }

    pub fn resize(&self, terminal_id: &str, cols: u32, rows: u32) -> Result<()> {
        let cols = cols.clamp(1, u16::MAX as u32) as u16;
        let rows = rows.clamp(1, u16::MAX as u32) as u16;
        let session = self
            .sessions
            .lock()
            .expect("sessions lock")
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

pub fn broadcast_to_output(evt: TerminalBroadcast, min_offset: u64) -> Option<TerminalOutput> {
    match evt {
        TerminalBroadcast::Data { offset, bytes } if offset > min_offset => Some(TerminalOutput {
            payload: Some(OutputPayload::Data(bytes)),
        }),
        TerminalBroadcast::Data { .. } => None,
        TerminalBroadcast::Exit { exit_code } => Some(TerminalOutput {
            payload: Some(OutputPayload::Exit(TerminalExit {
                exit_code: exit_code.unwrap_or(0),
                has_exit_code: exit_code.is_some(),
            })),
        }),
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
