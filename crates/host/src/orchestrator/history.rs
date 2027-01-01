//! Bounded, read-only recovery. Neither the caller nor a continuation can select a thread.
use super::*;

const PAGE: i64 = 128;
const MATCHES: usize = 8;
const BYTES: usize = 8192;
const COLUMNS: &str = "SELECT ti.item_id,ti.item_seq,ti.role,substr(CAST(ti.content AS BLOB),1,65537),ti.anchors_json";
const WINDOW: &str = "SELECT min(item_seq),count(*) FROM (SELECT item_seq FROM timeline_items WHERE conversation_id=?1 AND item_seq<?2 ORDER BY item_seq DESC LIMIT 129)";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Lookup {
    query: Option<String>,
    #[serde(default)]
    item_ids: Vec<String>,
    before_seq: Option<i64>,
}

impl Orchestrator {
    pub(crate) fn search_history(
        &self,
        ctx: &McpAttemptContext,
        args: &Value,
    ) -> Result<Value, HostError> {
        let db = self.workspaces.open(&ctx.workspace_id)?;
        db.with_conn(|conn| search(conn, ctx, args))
    }
}

pub(super) fn search(
    db: &Connection,
    ctx: &McpAttemptContext,
    args: &Value,
) -> Result<Value, HostError> {
    let invalid = || {
        HostError::InvalidArgument("Use one nonempty query (up to 256 bytes) or 1–8 distinct item_ids (up to 128 bytes each), and an optional positive before_seq.".into())
    };
    let Lookup {
        query,
        item_ids,
        before_seq,
    } = serde_json::from_value(args.clone()).map_err(|_| invalid())?;
    if query.is_some() != item_ids.is_empty()
        || query
            .as_ref()
            .is_some_and(|q| q.trim().is_empty() || q.len() > 256)
        || item_ids.len() > MATCHES
        || item_ids
            .iter()
            .any(|s| s.trim().is_empty() || s.len() > 128)
        || item_ids.iter().collect::<HashSet<_>>().len() != item_ids.len()
        || before_seq.is_some_and(|n| n <= 0)
    {
        return Err(invalid());
    }

    let id = &ctx.conversation_id;
    // The attempt retains the initial request, even while serving a later
    // user or proactive turn. Resolve the running request under that owner.
    let current:String=db.query_row(
        "SELECT active.request_id FROM attempts a
        JOIN work_requests initial ON initial.request_id=a.request_id
        JOIN conversations c ON c.conversation_id=initial.conversation_id
        JOIN sessions s ON s.session_id=c.session_id
        JOIN work_requests active ON active.conversation_id=c.conversation_id
          AND active.status='running' AND (active.owner_attempt_id=a.attempt_id
            OR (active.owner_attempt_id IS NULL AND active.request_id=a.request_id))
        WHERE a.attempt_id=?1 AND c.conversation_id=?2 AND c.kind=?3 AND c.workspace_id=?4 AND c.session_id=?5
          AND c.kind IN ('session_main','session_child') AND s.cleanup_phase='active'
          AND a.status IN ('dispatching','running','waiting_for_input')",
        params![ctx.attempt_id,id,ctx.conversation_kind,ctx.workspace_id,ctx.session_id],
        |r|r.get(0))
        .optional()?.ok_or_else(||HostError::FailedPrecondition("History requires an active session attempt".into()))?;

    let before = before_seq.unwrap_or(i64::MAX);
    let mut next = None;
    let mut candidates = Vec::new();
    let row = |r: &rusqlite::Row<'_>| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, Vec<u8>>(3)?,
            r.get::<_, String>(4)?,
        ))
    };
    if query.is_some() {
        // Window physical timeline rows first. A long run of ineligible entries
        // must not cause an unbounded scan before applying LIMIT.
        let (low, count): (Option<i64>, i64) =
            db.query_row(WINDOW, params![id, before], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let floor = if count > PAGE {
            let cursor = low.unwrap() + 1;
            next = Some(cursor);
            cursor
        } else {
            0
        };
        let mut stmt = db.prepare(&format!(
            "{COLUMNS} {} AND ti.item_seq>=?3 AND ti.item_seq<?4 ORDER BY ti.item_seq DESC",
            handoff::ELIGIBLE
        ))?;
        candidates = stmt
            .query_map(params![id, current, floor, before], row)?
            .collect::<Result<Vec<_>, _>>()?;
    } else {
        let mut stmt = db.prepare(&format!(
            "{COLUMNS} {} AND ti.item_id=?3 AND ti.item_seq<?4",
            handoff::ELIGIBLE
        ))?;
        for key in item_ids {
            if let Some(item) = stmt
                .query_row(params![id, current, key, before], row)
                .optional()?
            {
                candidates.push(item)
            }
        }
        candidates.sort_by_key(|r| std::cmp::Reverse(r.1));
    }

    let mut matches = Vec::new();
    let mut remaining = BYTES - 256;
    let mut limited = false;
    for (key, seq, role, mut raw, anchors) in candidates {
        let truncated = raw.len() > 65536;
        limited |= truncated;
        raw.truncate(65536);
        // A byte window can end inside a multibyte character.
        if let Err(err) = std::str::from_utf8(&raw) {
            raw.truncate(err.valid_up_to());
        }
        let text = handoff::authorized_text(db, id, std::str::from_utf8(&raw).unwrap())?;
        let at = if let Some(q) = &query {
            let Some(at) = text.find(q) else { continue };
            at
        } else {
            0
        };
        let start = text.floor_char_boundary(at.saturating_sub(256));
        let end = text.floor_char_boundary(text.len().min(start + 900));
        let excerpt = if query.is_none() {
            handoff::clip(&text, 900)
        } else {
            text[start..end].to_owned()
        };
        let mut references = Vec::new();
        for anchor in parse_message_anchors(&anchors).unwrap_or_default() {
            if let Some(reference) = handoff::exact_reference(db, id, anchor)? {
                references.push(handoff::clip(&reference, 256));
            }
        }
        if text.trim().is_empty() && references.is_empty() {
            continue;
        }
        // Escape inflation is part of the serialized budget, even for control characters.
        let mut hit = json!({"item_id":key,"seq":seq,"role":role,"excerpt":excerpt,
            "clipped":truncated || excerpt.len()<text.len(),"references":references});
        if serde_json::to_vec(&hit)?.len() > BYTES - 300 {
            hit["references"] = json!([]);
            hit["clipped"] = json!(true);
        }
        let size = serde_json::to_vec(&hit)?.len() + 1;
        if size > remaining || matches.len() == MATCHES {
            next = Some(seq + 1);
            break;
        }
        remaining -= size;
        matches.push(hit);
    }
    Ok(
        json!({"kind":"historical_data","matches":matches,"partial":next.is_some()||limited,"before_seq":next,"message_scan_clipped":limited}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_owner_searches_prior_turns_without_exposing_the_running_request() {
        let (_dir, db) = warm::tests::fixture();
        db.execute_batch("UPDATE main.attempts SET status='running';
            UPDATE main.work_requests SET owner_attempt_id='a';
            INSERT INTO main.work_requests(request_id,command_id,conversation_id,provider_instance_id,model,prompt,status,owner_attempt_id,created_at_ms,updated_at_ms)
            VALUES ('next','cmd2','c','pi','m','now','running','a',3,3);
            INSERT INTO main.timeline_items(item_id,conversation_id,item_seq,role,kind,content,metadata_json,created_at_ms)
            VALUES ('prior','c',1,'user','message','before',json_object('request_id','r'),1),
                   ('current','c',2,'user','message','now',json_object('request_id','next'),2)").unwrap();
        let ctx = McpAttemptContext {
            workspace_id: "w".into(),
            session_id: Some("s".into()),
            conversation_id: "c".into(),
            conversation_kind: "session_main".into(),
            attempt_id: "a".into(),
            ..Default::default()
        };
        let lookup = || search(&db, &ctx, &json!({"item_ids":["prior","current"]}));
        for kind in ["user", "provider_proactive"] {
            db.execute(
                "UPDATE main.work_requests SET source_kind=?1 WHERE request_id='next'",
                [kind],
            )
            .unwrap();
            let result = lookup().unwrap();
            assert_eq!(result["matches"].as_array().unwrap().len(), 1);
            assert_eq!(result["matches"][0]["item_id"], "prior");
        }
        db.execute_batch(
            "UPDATE main.work_requests SET owner_attempt_id=NULL WHERE request_id='next'",
        )
        .unwrap();
        assert!(lookup().is_err());
    }

    #[test]
    fn only_currently_authorized_references_are_projected() {
        use crate::content::media::{StagedMedia, user_anchor};
        use base64::{Engine, engine::general_purpose::STANDARD};
        let (dir, db) = warm::tests::fixture();
        let ws = WorkspaceDb::new(
            Arc::new(HostDb::open(dir.path()).unwrap()),
            "w".into(),
            dir.path().join("w"),
        );
        let png=STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=").unwrap();
        let image = StagedMedia::stage(&ws, &png, "private.png", "").unwrap();
        image.insert(&db, "c", None).unwrap();
        let anchor = serde_json::to_string(&[user_anchor(&image.record)]).unwrap();
        db.execute_batch("UPDATE main.attempts SET status='running';UPDATE main.work_requests SET status='running'").unwrap();
        db.execute("INSERT INTO main.timeline_items(item_id,conversation_id,item_seq,role,kind,content,anchors_json,created_at_ms)
            VALUES ('source','c',1,'user','message','',?1,1)",[anchor]).unwrap();
        let ctx = McpAttemptContext {
            workspace_id: "w".into(),
            session_id: Some("s".into()),
            conversation_id: "c".into(),
            conversation_kind: "session_main".into(),
            attempt_id: "a".into(),
            ..Default::default()
        };
        let lookup = |id| search(&db, &ctx, &json!({"item_ids":[id]})).unwrap();
        let hit = lookup("source");
        assert_eq!(
            hit["matches"][0]["references"][0],
            format!("devcroft:media/{}", image.record.media_id)
        );
        assert!(!hit.to_string().contains("private.png"));
        db.execute(
            "DELETE FROM main.conversation_media WHERE media_id=?1",
            [&image.record.media_id],
        )
        .unwrap();
        assert_eq!(lookup("source"), lookup("missing"));
    }

    #[test]
    fn indexed_pages_recover_omitted_utf8_without_crossing_attempts() {
        let (_dir, db) = warm::tests::fixture();
        db.execute_batch("UPDATE main.attempts SET status='running';UPDATE main.work_requests SET status='running';
          INSERT INTO main.conversations(conversation_id,kind,session_id,created_at_ms,updated_at_ms) VALUES ('sibling','session_child','s',1,1);
          INSERT INTO main.work_requests(request_id,command_id,conversation_id,provider_instance_id,model,prompt,status,created_at_ms,updated_at_ms)
              VALUES ('next','cmd2','c','pi','m','secret','queued',1,1);
          INSERT INTO main.timeline_items(item_id,conversation_id,item_seq,role,kind,content,metadata_json,created_at_ms)
          VALUES ('foreign','sibling',1,'user','message','secret','{}',1),
          ('goal','c',1,'user','message','export','{}',1),
          ('old','c',2,'user','message','correction 你好 🌍','{}',1),
          ('active','c',10002,'user','message','secret',json_object('request_id','r'),1),
          ('queued','c',10003,'user','message','secret',json_object('request_id','next'),1),
          ('thought','c',10004,'assistant','thought','secret','{}',1),
          ('copy','c',10005,'system','context_handoff','secret','{}',1);
          WITH RECURSIVE seq(i) AS (VALUES(3) UNION ALL SELECT i+1 FROM seq WHERE i<10001)
            INSERT INTO main.timeline_items(item_id,conversation_id,item_seq,role,kind,content,created_at_ms)
            SELECT 'i'||i,'c',i,'user','message','repeated text '||i,1 FROM seq;").unwrap();
        let ctx = McpAttemptContext {
            workspace_id: "w".into(),
            session_id: Some("s".into()),
            conversation_id: "c".into(),
            conversation_kind: "session_main".into(),
            attempt_id: "a".into(),
            ..Default::default()
        };
        let call = |args| search(&db, &ctx, &args).unwrap();
        let frame = handoff::prepare(&db, "c", "r", false)
            .unwrap()
            .unwrap()
            .render("");
        assert!(!frame.contains("你好") && frame.contains("search_conversation_history"));
        for bad in [
            json!({}),
            json!({"item_ids":[]}),
            json!({"query":"  "}),
            json!({"query":"a".repeat(257)}),
            json!({"query":"x","conversation_id":"sibling"}),
            json!({"query":"x","item_ids":["old"]}),
        ] {
            assert!(search(&db, &ctx, &bad).is_err())
        }
        for (sql, params) in [
            (WINDOW.to_string(), vec!["c", "9999"]),
            (
                format!(
                    "{COLUMNS} {} AND ti.item_id=?3 AND ti.item_seq<?4",
                    handoff::ELIGIBLE
                ),
                vec!["c", "r", "old", "9999"],
            ),
        ] {
            let plan = db
                .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .unwrap()
                .query_map(rusqlite::params_from_iter(params), |r| {
                    r.get::<_, String>(3)
                })
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
                .join(" ");
            assert!(
                if sql == WINDOW {
                    plan.contains("INDEX idx_ws_timeline_items")
                } else {
                    plan.contains("item_id=?")
                },
                "{plan}"
            );
            eprintln!("history plan {plan}");
        }
        let start = std::time::Instant::now();
        let exact = call(
            json!({"item_ids":["foreign","old","missing","queued","active","thought","copy"]}),
        );
        eprintln!(
            "exact bytes={} us={}",
            exact.to_string().len(),
            start.elapsed().as_micros()
        );
        assert_eq!(exact["matches"].as_array().unwrap().len(), 1);
        assert_eq!(exact["matches"][0]["excerpt"], "correction 你好 🌍");
        let start = std::time::Instant::now();
        let first = call(json!({"query":"repeated"}));
        eprintln!(
            "text bytes={} us={}",
            first.to_string().len(),
            start.elapsed().as_micros()
        );
        assert_eq!(first["matches"].as_array().unwrap().len(), 8);
        let second = call(json!({"query":"repeated","before_seq":first["before_seq"]}));
        assert_eq!(
            second["matches"][0]["seq"],
            first["matches"][7]["seq"].as_i64().unwrap() - 1
        );
        let start = std::time::Instant::now();
        let mut cursor = Value::Null;
        for page in 1..=80 {
            let result = call(json!({"query":"你好","before_seq":cursor}));
            assert!(result.to_string().len() <= BYTES);
            cursor = result["before_seq"].clone();
            if cursor.is_null() {
                assert_eq!(result["matches"][0]["item_id"], "old");
                eprintln!("history pages={page} us={}", start.elapsed().as_micros());
                break;
            }
        }
        assert!(cursor.is_null());
        for bad in [
            McpAttemptContext {
                workspace_id: "other".into(),
                ..ctx.clone()
            },
            McpAttemptContext {
                conversation_id: "sibling".into(),
                ..ctx.clone()
            },
            McpAttemptContext {
                conversation_kind: "session_review".into(),
                ..ctx.clone()
            },
        ] {
            assert!(search(&db, &bad, &json!({"query":"secret"})).is_err())
        }
        db.execute(
            "UPDATE main.timeline_items SET content=?1 WHERE item_seq BETWEEN 9990 AND 10001",
            ["🌍".repeat(100) + "needle" + &"\x01".repeat(66000)],
        )
        .unwrap();
        let cut = call(json!({"query":"needle"}));
        assert_eq!(cut["message_scan_clipped"], true);
        assert_eq!(cut["matches"][0]["clipped"], true);
        assert!(
            cut["matches"][0]["excerpt"]
                .as_str()
                .unwrap()
                .contains("needle")
        );
        assert!(cut.to_string().len() <= BYTES && cut["before_seq"].is_number());
        assert!(cut["matches"].as_array().unwrap().len() < MATCHES);
        db.execute_batch("UPDATE main.attempts SET status='completed'")
            .unwrap();
        assert!(search(&db, &ctx, &json!({"query":"secret"})).is_err());
    }
}
