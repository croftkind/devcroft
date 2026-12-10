use devcroft_next_protocol::v1::{WikiEntry, WikiEntrySummary};
use serde_json::{Value, json};

use super::McpAttemptContext;
use crate::{
    error::{HostError, hash_payload},
    wiki::{WikiAgent, WikiManager, WikiWriteError},
};

pub(super) const SEARCH: &str = "search_wiki";
pub(super) const READ: &str = "read_wiki_entry";
pub(super) const UPSERT: &str = "upsert_wiki_entry";
pub(super) const DELETE: &str = "delete_wiki_entry";

pub(super) fn tool_schema(name: &str) -> Value {
    let slug = json!({ "type": "string", "description": "Wiki slug, including optional folder segments, without the .md suffix." });
    let call_id = json!({ "type": "string", "description": "Optional stable idempotency key within the attempt." });
    let (description, properties, required) = match name {
        SEARCH => (
            "Search the global Wiki by title, Markdown body, or tag.",
            json!({
                "query": { "type": "string" },
                "tag": { "type": "string" },
                "limit": { "type": "integer", "minimum": 1, "maximum": 200 }
            }),
            json!([]),
        ),
        READ => (
            "Read a global Wiki entry and its backlinks.",
            json!({ "slug": slug }),
            json!(["slug"]),
        ),
        UPSERT => (
            "Create or replace a global Wiki entry. Supply the full Markdown source, including any YAML frontmatter to preserve. Edits on disk are committed before the agent's change.",
            json!({"slug": slug, "source": {"type":"string"}, "tool_call_id": call_id}),
            json!(["slug", "source"]),
        ),
        DELETE => (
            "Delete a global Wiki entry with a recoverable Git commit.",
            json!({"slug": slug, "tool_call_id": call_id}),
            json!(["slug"]),
        ),
        _ => unreachable!("unknown Wiki tool"),
    };
    json!({
        "name": name,
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false
        },
        "annotations": {
            "readOnlyHint": matches!(name, SEARCH | READ),
            "destructiveHint": matches!(name, UPSERT | DELETE),
            "idempotentHint": true,
            "openWorldHint": false
        }
    })
}

fn summary(entry: WikiEntrySummary) -> Value {
    json!({ "slug": entry.slug, "title": entry.title, "tags": entry.tags })
}

fn entry(value: WikiEntry) -> Value {
    json!({
        "summary": value.summary.map(summary),
        "source": value.source,
        "content_sha256": value.content_sha256,
        "backlinks": value.backlinks.into_iter().map(summary).collect::<Vec<_>>(),
    })
}

fn invalid(field: &str, expected: &str) -> HostError {
    HostError::InvalidArgument(format!("Wiki argument '{field}' must be {expected}."))
}

fn string<'a>(args: &'a Value, field: &str) -> Result<&'a str, HostError> {
    args.get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(field, "a string"))
}

pub(super) fn execute(
    wiki: &WikiManager,
    ctx: &McpAttemptContext,
    name: &str,
    args: &Value,
    command_id: &str,
) -> Result<Value, HostError> {
    if name == SEARCH {
        let optional = |field| {
            if args.get(field).is_some() {
                string(args, field)
            } else {
                Ok("")
            }
        };
        let limit = args.get("limit").map_or(Ok(0), |value| {
            value
                .as_u64()
                .filter(|value| (1..=200).contains(value))
                .map(|value| value as u32)
                .ok_or_else(|| invalid("limit", "an integer from 1 to 200"))
        })?;
        let entries = wiki.search(optional("query")?, optional("tag")?, limit)?;
        return Ok(json!({ "entries": entries.into_iter().map(summary).collect::<Vec<_>>() }));
    }
    let slug = string(args, "slug")?;
    if name == READ {
        return wiki.get(slug).map(entry);
    }
    let source = (name == UPSERT)
        .then(|| string(args, "source").map(str::to_owned))
        .transpose()?;
    let author = WikiAgent {
        provider: ctx.provider.clone(),
        workspace_id: ctx.workspace_id.clone(),
        session_id: ctx.session_id.clone().unwrap_or_default(),
        conversation_id: ctx.conversation_id.clone(),
        attempt_id: ctx.attempt_id.clone(),
    };
    let command_id = format!("mcp:{}", hash_payload(&json!(command_id)));
    let result = wiki
        .agent_write(&command_id, slug, source, &author)
        .map_err(|error| match error {
            WikiWriteError::Host(error) => error,
            WikiWriteError::Conflict(_) => {
                HostError::FailedPrecondition("Wiki entry changed on disk.".into())
            }
        })?;
    Ok(json!({
        "commit_oid": result.commit_oid,
        "deduplicated": result.deduplicated,
        "entry": result.entry.map(entry),
    }))
}
