use super::*;
use crate::content::media::{self as store, StagedMedia};
use base64::{Engine, engine::general_purpose::STANDARD};
use devcroft_agent_runtime::image_codec::{self, LADDER, MAX_MEDIA_IMAGE_BYTES};
use devcroft_protocol::v1::ConversationMediaRecord;
use rusqlite::{OptionalExtension, params};
use std::path::Path;

pub(super) fn schema(name: &str) -> Value {
    let read = name == "read_media";
    let input = if read {
        json!({"type":"object","properties":{"media_id":{"type":"string","pattern":"^med-[a-f0-9]{32}$"}},"required":["media_id"],"additionalProperties":false})
    } else {
        json!({"type":"object","properties":{
            "file_path":{"type":"string","description":"PNG, JPEG, GIF or WebP up to 12 MiB inside your execution root or DEVCROFT_SCRATCH_DIR"},
            "content_base64":{"type":"string"},"filename":{"type":"string","maxLength":256},
            "caption":{"type":"string","maxLength":240},"tool_call_id":{"type":"string"}
        },"oneOf":[{"required":["file_path"]},{"required":["content_base64"]}],"additionalProperties":false})
    };
    json!({"name":name,"description":if read{"Inspect a shared chat image by media_id."}else{"Attach a screenshot to chat. Paste the returned chat_markdown where the image should appear. Supply exactly one of file_path or content_base64."},
        "inputSchema":input,"annotations":{"readOnlyHint":read,"destructiveHint":false,"openWorldHint":false}})
}

pub(super) fn escape(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]")
        .replace(['\n', '\r'], " ")
}
fn invalid(s: &str) -> HostError {
    HostError::InvalidArgument(s.into())
}

fn file_bytes(
    ctx: &McpAttemptContext,
    ws: &crate::db::WorkspaceDb,
    path: &str,
) -> Result<Vec<u8>, HostError> {
    let file = ctx.execution_cwd.join(path);
    let workspace = ws.workspace_dir();
    let base = crate::content::storage::absolute(ws, Path::new(""))?;
    let relative = file
        .strip_prefix(workspace)
        .or_else(|_| file.strip_prefix(&base))
        .map_err(|_| invalid("Screenshot is outside the admitted root"))?;
    let file = base.join(relative);
    let permitted = [&ctx.execution_cwd, &ctx.scratch_dir]
        .into_iter()
        .any(|root| {
            root.is_absolute()
                && file.starts_with(
                    root.strip_prefix(workspace)
                        .map(|p| base.join(p))
                        .unwrap_or_else(|_| root.clone()),
                )
        })
        || (matches!(
            ctx.conversation_kind.as_str(),
            "session_main" | "session_child"
        ) && file.starts_with(base.join("repos")));
    if !permitted {
        return Err(invalid("Screenshot is outside the admitted root"));
    }
    crate::content::storage::read(ws, relative, MAX_MEDIA_IMAGE_BYTES)
}

fn metadata(r: &ConversationMediaRecord) -> Value {
    json!({"media_id":r.media_id,"width":r.width,"height":r.height,"filename":r.filename,"mime_type":r.mime_type,"size_bytes":r.size_bytes,"caption":r.alt_text})
}
fn receipt(r: &ConversationMediaRecord) -> Value {
    let mut result = metadata(r);
    result["chat_markdown"] = json!(format!(
        "![{}](devcroft:media/{})",
        escape(if r.alt_text.is_empty() {
            &r.filename
        } else {
            &r.alt_text
        }),
        r.media_id
    ));
    result
}

pub(super) fn attach(
    content: &ContentManager,
    ctx: &McpAttemptContext,
    args: &Value,
    call: &str,
) -> Result<Value, HostError> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Input {
        file_path: Option<String>,
        content_base64: Option<String>,
        caption: Option<String>,
        filename: Option<String>,
        #[serde(rename = "tool_call_id")]
        _key: Option<String>,
    }
    let input: Input = serde_json::from_value(args.clone())
        .map_err(|_| invalid("Invalid screenshot arguments"))?;
    let caption = input.caption.as_deref().unwrap_or("");
    let name = input
        .filename
        .as_deref()
        .or_else(|| Path::new(input.file_path.as_deref()?).file_name()?.to_str())
        .unwrap_or("");
    if caption.chars().count() > 240 || name.len() > 256 || call.len() > 512 {
        return Err(invalid(
            "Screenshot caption, filename or call ID is too long",
        ));
    }
    let ws = content.media_db(&ctx.workspace_id)?;
    let hash = crate::error::hash_payload(&json!([
        input.file_path,
        input.content_base64,
        name,
        caption
    ]));
    let replay = |c: &rusqlite::Connection| -> Result<Option<Value>, HostError> {
        let saved=c.query_row("SELECT media_id,tool_call_fingerprint FROM conversation_media WHERE attempt_id=?1 AND tool_call_id=?2 AND conversation_id=?3",
            params![ctx.attempt_id,call,ctx.conversation_id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional()?;
        let Some((id, old)) = saved else {
            return Ok(None);
        };
        if old != hash {
            return Err(HostError::CommandConflict(
                "tool_call_id reused with different arguments".into(),
            ));
        }
        Ok(Some(receipt(&store::authorize_media_read(
            c,
            &ctx.conversation_id,
            &id,
        )?)))
    };
    if let Some(saved) = ws.with_conn(replay)? {
        return Ok(saved);
    }
    let bytes = match (&input.file_path, &input.content_base64) {
        (Some(path), None) if !path.is_empty() => file_bytes(ctx, &ws, path)?,
        (None, Some(base64)) => STANDARD
            .decode(base64)
            .map_err(|_| invalid("Invalid base64 screenshot"))?,
        _ => return Err(invalid("Supply exactly one of file_path or content_base64")),
    };
    let staged = StagedMedia::stage(&ws, &bytes, name, caption)?;
    if let Some(saved) = ws.with_tx(|tx| {
        if let Some(saved) = replay(tx)? {
            return Ok(Some(saved));
        }
        staged.insert(
            tx,
            &ctx.conversation_id,
            Some((&ctx.attempt_id, call, &hash)),
        )?;
        Ok(None)
    })? {
        return Ok(saved);
    }
    let result = receipt(&staged.record);
    staged.commit();
    Ok(result)
}

pub(super) fn read(
    content: &ContentManager,
    ctx: &McpAttemptContext,
    args: &Value,
    rpc_id: &Value,
) -> Result<router::McpToolResult, HostError> {
    let id = args["media_id"]
        .as_str()
        .ok_or_else(|| invalid("media_id is required"))?;
    let ws = content.media_db(&ctx.workspace_id)?;
    let record = ws.with_conn(|c| store::authorize_media_read(c, &ctx.conversation_id, id))?;
    let (_, original) = store::original(&ws, &record)?;
    let image = image_codec::decode(&original)?;
    for &(edge, quality) in LADDER {
        let rendition;
        let (bytes, mime) = if edge == 0 {
            (&original, image.mime)
        } else {
            rendition = image.render(edge, quality)?;
            (&rendition.0, rendition.1)
        };
        if bytes.len().div_ceil(3) * 4 >= MAX_HTTP_BODY_BYTES {
            continue;
        }
        let mut meta = metadata(&record);
        meta["content_mime_type"] = json!(mime);
        let response = json!({"jsonrpc":"2.0","id":rpc_id,"result":{
            "content":[{"type":"image","data":STANDARD.encode(bytes),"mimeType":mime}],
            "structuredContent":meta,"isError":false}});
        if serde_json::to_vec(&response)?.len() < MAX_HTTP_BODY_BYTES {
            return Ok(router::McpToolResult::Image(response));
        }
    }
    Err(invalid("Image cannot fit the MCP response"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn file_sources_are_private_and_bounded_for_every_conversation_kind() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let ws = crate::db::WorkspaceDb::new(
            std::sync::Arc::new(crate::db::HostDb::open(root).unwrap()),
            "w".into(),
            root.into(),
        );
        for sub in ["run", "scratch/me", "scratch/other", "repos"] {
            fs::create_dir_all(root.join(sub)).unwrap();
            fs::write(root.join(sub).join("img"), b"image").unwrap();
        }
        symlink(root.join("scratch/other"), root.join("run/link")).unwrap();
        fs::File::create(root.join("run/large"))
            .unwrap()
            .set_len(MAX_MEDIA_IMAGE_BYTES as u64 + 1)
            .unwrap();
        for kind in [
            "session_main",
            "session_child",
            "session_review",
            "pr_review",
            "general",
        ] {
            let ctx = McpAttemptContext {
                execution_cwd: root.join("run"),
                scratch_dir: root.join("scratch/me"),
                conversation_kind: kind.into(),
                provider: "scripted".into(),
                workspace_id: "w".into(),
                profile_id: None,
                pull_request_id: None,
                conversation_id: "me".into(),
                session_id: None,
                attempt_id: "a".into(),
            };
            let read = |path: &str| file_bytes(&ctx, &ws, path);
            assert_eq!(read("img").unwrap(), b"image");
            assert_eq!(
                read(root.join("scratch/me/img").to_str().unwrap()).unwrap(),
                b"image"
            );
            assert!(read(root.join("scratch/other/img").to_str().unwrap()).is_err());
            assert!(read("link/img").is_err());
            assert!(read("../scratch/other/img").is_err());
            assert!(read("/tmp/img").is_err());
            assert!(read("large").unwrap_err().to_string().contains("12 MiB"));
            assert_eq!(
                read(root.join("repos/img").to_str().unwrap()).is_ok(),
                matches!(kind, "session_main" | "session_child")
            );
        }
    }
}
