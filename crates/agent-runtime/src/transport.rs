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
    if guard.len() == MAX_STDERR_BYTES {
        return "[oversized diagnostic omitted]".into();
    }
    crate::redaction::text(String::from_utf8_lossy(&guard).into_owned())
}

pub(crate) fn truncate_chars(text: &str, max_chars: usize) -> String {
    let single_line = crate::redaction::text(text.to_owned()).replace(['\r', '\n'], " ");
    let mut out: String = single_line.chars().take(max_chars).collect();
    if single_line.chars().count() > max_chars {
        out.push('…');
    }
    out
}

pub(crate) fn append_stderr_context(message: String, stderr_tail: &str) -> String {
    let message = crate::redaction::text(message);
    let trimmed = stderr_tail.trim();
    if trimmed.is_empty() {
        message
    } else {
        format!("{message} (stderr: {})", truncate_chars(trimmed, 400))
    }
}

/// Budget the final envelope, including persistent-turn UUIDs and escaped scope text.
/// Only one decoded raster is live at once, even with eight large attachments.
pub(crate) async fn image_frame(
    frame: Value,
    prompt: &str,
    attachments: &[crate::PromptAttachment],
) -> Result<Value> {
    static JOBS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let permit = JOBS.acquire().await?;
    let attachments = attachments.to_vec();
    let prompt = prompt.to_owned();
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        build_image_frame(frame, &prompt, &attachments)
    })
    .await?
}

fn build_image_frame(
    mut frame: Value,
    prompt: &str,
    attachments: &[crate::PromptAttachment],
) -> Result<Value> {
    use crate::image_codec::{LADDER, decode};
    use base64::{Engine, engine::general_purpose::STANDARD};
    use serde_json::json;

    let claude = frame["type"] == "user";
    let text = crate::format_non_image_attachments_for_prompt(prompt, attachments);
    let slot = if claude {
        "/message/content"
    } else {
        "/params/prompt"
    };
    let images: Vec<_> = attachments.iter().filter(|a| a.is_image()).collect();
    let target = frame.pointer_mut(slot).context("Missing prompt slot")?;
    *target = if images.is_empty() && claude {
        json!(text)
    } else {
        json!([{"type": "text", "text": text}])
    };
    let overhead = serde_json::to_vec(&frame)?.len();
    ensure!(
        overhead < MAX_FRAME,
        "Prompt exceeds the provider's 4 MiB frame limit"
    );
    if images.is_empty() {
        return Ok(frame);
    }

    // Keep only one decoded raster resident. Retry the whole set at each
    // quality level so ordering never determines which screenshots get resized.
    'step: for &(edge, quality) in LADDER {
        let mut remaining = MAX_FRAME - 1 - overhead;
        let blocks = frame.pointer_mut(slot).unwrap().as_array_mut().unwrap();
        blocks.truncate(1);
        for attachment in &images {
            let bytes = attachment.bytes();
            let image = decode(bytes).context("Cannot decode attached image")?;
            let rendition;
            let (data, mime) = if edge == 0 {
                (bytes, image.mime)
            } else {
                rendition = image.render(edge, quality)?;
                (rendition.0.as_slice(), rendition.1)
            };
            if data.len().div_ceil(3) * 4 > remaining {
                continue 'step;
            }
            let data = STANDARD.encode(data);
            let block = if claude {
                json!({"type": "image", "source": {"type": "base64", "media_type": mime, "data": data}})
            } else {
                json!({"type": "image", "mimeType": mime, "data": data})
            };
            let Some(left) = remaining.checked_sub(serde_json::to_vec(&block)?.len() + 1) else {
                continue 'step;
            };
            remaining = left;
            blocks.push(block);
        }
        if serde_json::to_vec(&frame)?.len() < MAX_FRAME {
            return Ok(frame);
        }
    }
    anyhow::bail!(
        "Images and prompt exceed the provider's 4 MiB frame limit. Attach fewer images or shorten the prompt."
    )
}

#[cfg(test)]
mod image_tests {
    use super::*;
    use crate::PromptAttachment;
    use serde_json::json;
    use std::io::Cursor;

    #[test]
    fn diagnostic_redaction_precedes_truncation() {
        let payload = json!({"data":"SECRET".repeat(100),"mimeType":"image/png"}).to_string();
        let diagnostic = append_stderr_context(format!("failure: {payload}"), &payload);
        assert!(!diagnostic.contains("SECRET"));
        assert!(
            append_stderr_context("error".into(), "missing content_base64")
                .contains("missing content_base64")
        );
    }

    #[tokio::test]
    async fn aggregate_frames_keep_all_images_or_fail_explicitly() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shot.png");
        let mut png = Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(800, 400)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        // Each original fits independently. Together even two cannot fit.
        let mut bytes = png.into_inner();
        bytes.resize(2 * 1024 * 1024, 0);
        std::fs::write(&path, &bytes).unwrap();
        let attachment = PromptAttachment {
            bytes: bytes.clone().into(),
            path: path.clone(),
            name: "shot.png".into(),
            mime_type: "image/png".into(),
        };
        let files = vec![attachment; 3];
        for (session, slot) in [
            ("claude", "/message/content"),
            ("antigravity", "/params/prompt"),
            ("opencode", "/params/prompt"),
        ] {
            let frame = if session == "claude" {
                json!({"type":"user","uuid":"u","message":{"role":"user","content":null}})
            } else {
                json!({"jsonrpc":"2.0","id":u64::MAX,"method":"session/prompt","params":{"sessionId":session,"prompt":[]}})
            };
            let result = image_frame(frame.clone(), &"\n".repeat(65536), &files)
                .await
                .unwrap();
            assert!(serde_json::to_vec(&result).unwrap().len() < MAX_FRAME);
            let blocks = result.pointer(slot).unwrap().as_array().unwrap();
            assert_eq!(blocks.len(), 4);
            for block in &blocks[1..] {
                assert_eq!(block["type"], "image");
                let data = if session == "claude" {
                    &block["source"]["data"]
                } else {
                    &block["data"]
                };
                assert!(data.as_str().unwrap().starts_with("iVBOR"));
            }
            assert!(
                image_frame(frame.clone(), &"\n".repeat(MAX_FRAME / 2), &files)
                    .await
                    .is_err()
            );
            // The prompt fits alone, but even the final JPEG cannot fit.
            let exhausted = image_frame(frame.clone(), &"x".repeat(MAX_FRAME - 512), &files)
                .await
                .unwrap_err();
            assert!(exhausted.to_string().contains("Attach fewer images"));
            std::fs::remove_file(&path).unwrap();
            assert!(image_frame(frame, "missing", &files).await.is_ok());
            std::fs::write(&path, &bytes).unwrap();
        }
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }
}
