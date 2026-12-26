use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout},
};
pub(crate) const MAX_FRAME: usize = 4 * 1024 * 1024;
const STDERR_DRAIN_TIMEOUT: Duration = Duration::from_millis(250);
const MAX_STDERR_BYTES: usize = 8 * 1024;
pub(crate) async fn write_frame(stdin: &mut ChildStdin, value: &Value) -> Result<()> {
    let mut frame = serde_json::to_vec(value)?;
    ensure!(
        frame.len() < MAX_FRAME,
        "Provider request exceeded the frame limit"
    );
    frame.push(b'\n');
    tokio::time::timeout(Duration::from_secs(5), async {
        stdin.write_all(&frame).await?;
        stdin.flush().await
    })
    .await
    .context("provider write timed out")??;
    Ok(())
}
pub(crate) async fn read_bounded_line(
    reader: &mut BufReader<ChildStdout>,
    out: &mut Vec<u8>,
    limit: usize,
) -> Result<usize> {
    let mut total = out.len();
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            return Ok(total);
        }
        let newline = available.iter().position(|&b| b == b'\n');
        let take = newline.map_or(available.len(), |idx| idx + 1);
        ensure!(
            total + take <= limit,
            "Provider exceeded the frame limit of {} bytes",
            limit
        );
        out.extend_from_slice(&available[..take]);
        reader.consume(take);
        total += take;
        if newline.is_some() {
            return Ok(total);
        }
    }
}

pub(crate) async fn collect_stderr(
    mut stderr: tokio::process::ChildStderr,
    buf: Arc<Mutex<Vec<u8>>>,
) {
    let mut chunk = [0u8; 1024];
    while let Ok(n) = stderr.read(&mut chunk).await {
        if n == 0 {
            break;
        }
        let mut guard = buf.lock().expect("provider stderr buffer lock");
        guard.extend_from_slice(&chunk[..n]);
        if guard.len() > MAX_STDERR_BYTES {
            let drain = guard.len() - MAX_STDERR_BYTES;
            guard.drain(..drain);
        }
    }
}

pub(crate) async fn drain_stderr_bounded(
    mut handle: tokio::task::JoinHandle<()>,
    buf: &Arc<Mutex<Vec<u8>>>,
) -> String {
    if tokio::time::timeout(STDERR_DRAIN_TIMEOUT, &mut handle)
        .await
        .is_err()
    {
        handle.abort();
    }
    let guard = buf.lock().expect("provider stderr buffer lock");
    String::from_utf8_lossy(&guard).into_owned()
}

pub(crate) fn truncate_chars(text: &str, max_chars: usize) -> String {
    let single_line = text.replace(['\r', '\n'], " ");
    let mut out: String = single_line.chars().take(max_chars).collect();
    if single_line.chars().count() > max_chars {
        out.push('…');
    }
    out
}

pub(crate) fn append_stderr_context(message: String, stderr_tail: &str) -> String {
    let trimmed = stderr_tail.trim();
    if trimmed.is_empty() {
        message
    } else {
        format!("{message} (stderr: {})", truncate_chars(trimmed, 400))
    }
}
