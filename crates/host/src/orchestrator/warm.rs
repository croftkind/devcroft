use super::*;

const IDLE_MS: i64 = 210_000;

#[derive(Clone, Copy, PartialEq)]
enum Check {
    Suggest,
    Schedule,
    Enqueue,
}

// Identify the exact completed turn, including retries. A later request invalidates
// its timer even if the request has already been cancelled or has finished.
fn eligible_turn(
    conn: &Connection,
    conversation: &str,
    attempt: &str,
    now: i64,
    check: Check,
) -> Result<Option<i64>, HostError> {
    let turn = conn.query_row(
        "SELECT w.created_at_ms, a.completed_at_ms, p.provider, s.session_id, p.config_json, n.observed_cache_ttl_ms
         FROM attempts a JOIN work_requests w USING(request_id)
         JOIN conversations c USING(conversation_id)
         JOIN sessions s USING(session_id)
         JOIN workspaces ws ON ws.workspace_id = s.workspace_id
         JOIN provider_instances p ON p.provider_instance_id = c.provider_instance_id
         JOIN native_sessions n ON n.conversation_id = c.conversation_id
           AND n.provider_instance_id = c.provider_instance_id AND n.cwd = a.cwd
           AND n.native_ref = a.native_conversation_id AND n.native_ref <> ''
         WHERE c.conversation_id = ?1 AND a.attempt_id = ?2
           AND c.kind = 'session_main' AND s.cleanup_phase = 'active' AND s.cleanup_op IS NULL
           AND w.status = 'completed' AND a.status = 'completed' AND trim(w.prompt) <> '/compact'
           AND p.provider IN ('claude','codex','antigravity','opencode')
           AND w.provider_instance_id = c.provider_instance_id
           AND a.completed_at_ms IS NOT NULL
           AND json_extract(a.usage_json, '$.context.usedTokens') >=
             max(ws.warm_compaction_tokens, CASE WHEN ?3 THEN 80000 ELSE 60000 END)
           AND (NOT ?3 OR ws.idle_compaction)
           AND NOT EXISTS (SELECT 1 FROM attempts later WHERE later.request_id = a.request_id
             AND later.attempt_no > a.attempt_no)
           AND NOT EXISTS (SELECT 1 FROM conversations sibling
             JOIN work_requests r ON r.conversation_id = sibling.conversation_id
             WHERE sibling.session_id = c.session_id AND
               (r.status IN ('queued','running','uncertain') OR
                (sibling.conversation_id = ?1 AND r.rowid > w.rowid)))
           AND NOT EXISTS (SELECT 1 FROM conversations sibling JOIN runtime_requests rr USING(conversation_id)
             WHERE sibling.session_id = c.session_id AND rr.status = 'pending')
           AND NOT EXISTS (SELECT 1 FROM conversations sibling JOIN background_tasks b USING(conversation_id)
             WHERE sibling.session_id = c.session_id)
           AND NOT EXISTS (SELECT 1 FROM delegations d WHERE d.session_id = s.session_id
             AND d.status IN ('active','blocked'))",
        params![conversation, attempt, check != Check::Suggest],
        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?,
            crate::threads::cache_ttl_ms(&r.get::<_, String>(2)?, &r.get::<_, String>(4)?, r.get(5)?),
            r.get::<_, String>(3)?))
    ).optional()?;
    let Some((start, completed, Some(ttl), session)) = turn else {
        return Ok(None);
    };
    let age = now.saturating_sub(completed);
    if !(0..ttl).contains(&age)
        || (check == Check::Schedule && ttl <= IDLE_MS)
        || (check == Check::Enqueue && age < IDLE_MS)
        || crate::db::workspace::has_active_attempts_for_session_conn(conn, &session)?
    {
        return Ok(None);
    }
    Ok(Some(start))
}

pub(crate) fn milestone(
    conn: &Connection,
    conversation: &str,
    attempt: &str,
    now: i64,
) -> Result<String, HostError> {
    let Some(start) = eligible_turn(conn, conversation, attempt, now, Check::Suggest)? else {
        return Ok(String::new());
    };
    // Child completion can itself enqueue the current parent wake.
    Ok(conn
        .query_row(
            "WITH current AS (SELECT session_id FROM conversations WHERE conversation_id = ?1)
         SELECT label FROM (
           SELECT 'Task #' || t.task_number || ' completed' AS label, t.completed_at_ms AS at_ms
           FROM current JOIN session_tasks st USING(session_id) JOIN tasks t USING(task_id)
           WHERE t.status = 'done' AND t.completed_at_ms >= st.created_at_ms
           UNION ALL
           SELECT 'PR #' || pr_number || ' updated', head_changed_at_ms
           FROM current JOIN pull_requests USING(session_id)
           UNION ALL
           SELECT 'Child batch settled', max(settled_at_ms)
           FROM delegations WHERE parent_conversation_id = ?1 GROUP BY batch_id
         ) WHERE at_ms >= ?2 ORDER BY at_ms DESC LIMIT 1",
            params![conversation, start],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .unwrap_or_default())
}

impl Orchestrator {
    pub(super) fn schedule_idle_compaction(
        self: &Arc<Self>,
        dispatch: &PreparedDispatch,
        db: Arc<WorkspaceDb>,
    ) {
        if dispatch.conversation_kind != "session_main" || dispatch.prompt.trim() == "/compact" {
            return;
        }
        let attempt = dispatch.attempt_id.clone();
        let req = EnqueueWorkRequest {
            workspace_id: dispatch.workspace_id.clone(),
            conversation_id: dispatch.conversation_id.clone(),
            command_id: format!("idle-compact-{attempt}"),
            provider_instance_id: dispatch.provider_instance_id.clone(),
            model: dispatch.model.clone(),
            effort: dispatch.effort.clone(),
            prompt: "/compact".into(),
            ..Default::default()
        };
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            let conversation = req.conversation_id.clone();
            let id = attempt.clone();
            let eligible = tokio::task::spawn_blocking(move || {
                db.with_conn(|conn| {
                    eligible_turn(conn, &conversation, &id, now_ms(), Check::Schedule)
                })
            })
            .await;
            if !matches!(eligible, Ok(Ok(Some(_)))) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(IDLE_MS as u64)).await;
            if let Some(orch) = weak.upgrade() {
                let _ = orch.enqueue_workspace_work(req, None, Some(attempt)).await;
            }
        });
    }
}

pub(super) fn check_idle_turn(
    conn: &Connection,
    conversation: &str,
    attempt: &str,
    now: i64,
) -> Result<(), HostError> {
    if eligible_turn(conn, conversation, attempt, now, Check::Enqueue)?.is_none() {
        return Err(HostError::FailedPrecondition(
            "Idle compaction no longer eligible".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(in crate::orchestrator) fn fixture() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        drop(HostDb::open(dir.path()).unwrap());
        let conn = crate::db::open_sqlite(&dir.path().join("host.db")).unwrap();
        crate::db::configure_scope(&conn, Some("w")).unwrap();
        conn.execute_batch(r#"
            INSERT INTO profiles(profile_id,name,created_at_ms,updated_at_ms) VALUES ('p','P',1,1);
            INSERT INTO provider_instances(provider_instance_id,profile_id,provider,display_name,created_at_ms,updated_at_ms)
              VALUES ('pi','p','claude','Claude',1,1);
            INSERT INTO workspaces(workspace_id,profile_id,name,created_at_ms,updated_at_ms) VALUES ('w','p','W',1,1);
            INSERT INTO main.sessions(session_id,session_rel_path,created_at_ms,updated_at_ms) VALUES ('s','sessions/s',1,1);
            INSERT INTO main.conversations(conversation_id,kind,session_id,provider_instance_id,created_at_ms,updated_at_ms)
              VALUES ('c','session_main','s','pi',1,1);
            INSERT INTO main.work_requests(request_id,command_id,conversation_id,provider_instance_id,model,prompt,status,created_at_ms,updated_at_ms)
              VALUES ('r','cmd','c','pi','m','work','completed',10,20);
            INSERT INTO main.attempts(attempt_id,request_id,attempt_no,status,cwd,native_conversation_id,created_at_ms,completed_at_ms,usage_json)
              VALUES ('a','r',1,'completed','/tmp','native',10,20,'{"context":{"usedTokens":80000}}');
            INSERT INTO main.native_sessions(native_session_id,conversation_id,provider_instance_id,cwd,native_ref,created_at_ms,updated_at_ms)
              VALUES ('n','c','pi','/tmp','native',10,20);
        "#).unwrap();
        (dir, conn)
    }

    #[test]
    fn media_survives_reopen_switch_and_compact_without_disclosing_queued_images() {
        use crate::content::media::{StagedMedia, user_anchor};
        use base64::{Engine, engine::general_purpose::STANDARD};
        let (dir, db) = fixture();
        let reopen = || {
            WorkspaceDb::new(
                Arc::new(HostDb::open(dir.path()).unwrap()),
                "w".into(),
                dir.path().join("w"),
            )
        };
        let ws = reopen();
        db.execute_batch("INSERT INTO main.work_requests(request_id,command_id,conversation_id,provider_instance_id,model,prompt,status,created_at_ms,updated_at_ms)
            VALUES ('next','cmd2','c','pi','m','','queued',30,30), ('later','cmd3','c','pi','m','','queued',40,40);
            UPDATE main.work_requests SET prompt='/compact' WHERE request_id='r';").unwrap();
        let png=STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=").unwrap();
        let mut ids = vec![];
        for (index, request) in ["r", "next", "later"].iter().enumerate() {
            let image = StagedMedia::stage(&ws, &png, "shot.png", "").unwrap();
            image.insert(&db, "c", None).unwrap();
            let anchors = serde_json::to_string(&[user_anchor(&image.record)]).unwrap();
            db.execute(
                "UPDATE main.work_requests SET anchors_json=?2 WHERE request_id=?1",
                params![request, anchors],
            )
            .unwrap();
            db.execute("INSERT INTO main.timeline_items(item_id, conversation_id, item_seq, role, kind, content, anchors_json, metadata_json, created_at_ms)
                VALUES (?1,'c',?2,'user','message','',?3,json_object('request_id',?1),10)",params![request,index as i64 + 1,anchors]).unwrap();
            ids.push((image.record.media_id.clone(), anchors));
            image.commit();
        }
        drop(ws);
        drop(db);
        let ws = reopen();
        ws.with_tx(|conn| {
            let (_, handoff) =
                load_session_and_handoff(conn, "c", "other-provider", Path::new("/tmp"), "next")?;
            let mut prompt = String::from("/compact");
            restore_after_compact(conn, "c", "next", &mut prompt)?;
            assert_eq!(prompt, "/compact");
            prompt = "follow-up".into();
            restore_after_compact(conn, "c", "next", &mut prompt)?;
            let media = recent_media(conn, "c", "next")?;
            for text in [handoff.unwrap().render(""), prompt, media.clone()] {
                assert!(text.contains(&ids[0].0));
                assert!(!text.contains(&ids[1].0) && !text.contains(&ids[2].0));
            }
            let saved = format!("## Goal\nInspect screenshot{media}\n\n## Session checkouts");
            append_system_timeline_item_in_tx(
                conn,
                "c",
                "context_checkpoint",
                "Rollover",
                None,
                &json!({"handoff": saved}),
                20,
            )?;
            let (_, delivered) =
                load_session_and_handoff(conn, "c", "pi", Path::new("/tmp"), "next")?;
            let rendered = delivered.unwrap().render("");
            assert!(rendered.contains("Inspect screenshot"));
            assert_eq!(rendered.matches(&ids[0].0).count(), 1);
            Ok(())
        })
        .unwrap();
        let image = extract_prompt_attachments(&ws, "c", &ids[1].1)
            .unwrap()
            .remove(0);
        std::fs::remove_file(&image.path).unwrap();
        assert_eq!(image.bytes(), png);
        let bus = EventBus::new();
        assert!(
            super::super::admission::resolve_queued(&ws, &bus, "c", "next", &ids[1].1)
                .unwrap()
                .is_none()
        );
        ws.with_conn(|conn| {
            let status: String = conn.query_row(
                "SELECT status FROM work_requests WHERE request_id='next'",
                [],
                |row| row.get(0),
            )?;
            assert_eq!(status, "failed");
            Ok(())
        })
        .unwrap();
        assert_eq!(
            super::super::admission::resolve_queued(&ws, &bus, "c", "later", &ids[2].1)
                .unwrap()
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn observed_lifetime_and_overrides_gate_suggestions_scheduling_and_enqueue() {
        let (_dir, db) = fixture();
        db.execute_batch(
            "UPDATE workspaces SET idle_compaction=1;
            UPDATE main.native_sessions SET observed_cache_ttl_ms=3600000;",
        )
        .unwrap();
        let eligible = |check, idle| {
            eligible_turn(&db, "c", "a", 20 + idle, check)
                .unwrap()
                .is_some()
        };
        for check in [Check::Suggest, Check::Schedule, Check::Enqueue] {
            assert!(eligible(check, 600_000));
            assert!(!eligible(check, 3_600_000));
        }
        db.execute_batch(
            "UPDATE provider_instances SET config_json=json_object('cache_ttl_minutes', 5)",
        )
        .unwrap();
        assert!(!eligible(Check::Suggest, 600_000));
        assert!(!eligible(Check::Enqueue, 600_000));
        db.execute_batch(
            "UPDATE provider_instances SET config_json=json_object('cache_ttl_minutes', 2)",
        )
        .unwrap();
        assert!(eligible(Check::Suggest, 0));
        assert!(!eligible(Check::Schedule, 0));
        db.execute_batch(
            "UPDATE provider_instances SET config_json=json_object('cache_ttl_minutes', 0)",
        )
        .unwrap();
        assert!(!eligible(Check::Suggest, 0));
        assert!(!eligible(Check::Schedule, 0));
        assert!(!eligible(Check::Enqueue, IDLE_MS));
    }

    #[test]
    fn idle_requires_opt_in_and_rechecks_at_enqueue() {
        let (_dir, db) = fixture();
        let ready = || check_idle_turn(&db, "c", "a", 20 + IDLE_MS).is_ok();
        assert!(!ready());
        db.execute_batch("UPDATE workspaces SET idle_compaction=1")
            .unwrap();
        assert!(ready());
        assert!(check_idle_turn(&db, "c", "a", 20 + IDLE_MS - 1).is_err());
        assert!(check_idle_turn(&db, "c", "a", 300_020).is_err());
        for change in [
            "UPDATE workspaces SET warm_compaction_tokens=90000",
            "UPDATE main.attempts SET usage_json=json_set(usage_json,'$.context.usedTokens',79999)",
            "UPDATE main.sessions SET cleanup_op='archive',cleanup_phase='archived'",
            "UPDATE main.attempts SET status='background_running'",
            "INSERT INTO main.conversations(conversation_id,kind,session_id,created_at_ms,updated_at_ms)
             VALUES ('sibling','session_child','s',1,1);
             INSERT INTO main.work_requests(request_id,command_id,conversation_id,provider_instance_id,model,prompt,status,created_at_ms,updated_at_ms)
             VALUES ('other','other','sibling','pi','m','child','queued',1,1)",
            "UPDATE main.work_requests SET prompt='/compact'",
            "UPDATE provider_instances SET provider='scripted'",
            "DELETE FROM main.native_sessions",
            "INSERT INTO background_tasks VALUES ('c','b','task','title','detail',22)",
            "INSERT INTO main.runtime_requests(runtime_request_id,attempt_id,conversation_id,native_request_id,kind,status,title,detail,created_at_ms)
               VALUES ('rr','a','c','q','permission','pending','title','detail',23)",
        ] {
            db.execute_batch("SAVEPOINT guard").unwrap();
            db.execute_batch(change).unwrap();
            assert!(!ready(), "{change}");
            db.execute_batch("ROLLBACK TO guard; RELEASE guard").unwrap();
        }
        assert!(ready());
        db.execute_batch("INSERT INTO main.work_requests(request_id,command_id,conversation_id,provider_instance_id,model,prompt,status,created_at_ms,updated_at_ms)
              VALUES ('r2','cmd2','c','pi','m','next turn','queued',30,30)").unwrap();
        assert!(!ready());
        db.execute_batch("UPDATE main.work_requests SET status='cancelled' WHERE request_id='r2'")
            .unwrap();
        assert!(
            !ready(),
            "cancelling the new turn must not revive the old timer"
        );
    }

    #[test]
    fn compact_can_resume_after_a_child_result_but_normal_prompts_need_the_result() {
        let (_dir, db) = fixture();
        db.execute_batch("INSERT INTO main.timeline_items(item_id,conversation_id,item_seq,role,kind,content,created_at_ms)
            VALUES ('child','c',1,'system','child_completed','child summary',30);
            INSERT INTO main.work_requests(request_id,command_id,conversation_id,provider_instance_id,model,prompt,status,created_at_ms,updated_at_ms)
            VALUES ('next','cmd2','c','pi','m','/compact','queued',40,40)").unwrap();
        let load = || load_session_and_handoff(&db, "c", "pi", Path::new("/tmp"), "next").unwrap();
        assert_eq!(load().0.unwrap().native_ref, "native");
        db.execute_batch("UPDATE main.work_requests SET prompt='continue' WHERE request_id='next'")
            .unwrap();
        let (native, handoff) = load();
        assert!(native.is_none());
        assert!(handoff.unwrap().render("").contains("child summary"));
    }

    #[test]
    fn milestones_require_a_fresh_boundary_and_ignore_pr_metadata_refreshes() {
        let (_dir, db) = fixture();
        let label = || milestone(&db, "c", "a", 100).unwrap();
        assert_eq!(label(), "");
        db.execute_batch("INSERT INTO main.tasks(task_id,task_number,title,status,created_at_ms,updated_at_ms,completed_at_ms)
            VALUES ('t',12,'task','done',1,12,12);
            INSERT INTO main.session_tasks(session_id,task_id,created_at_ms) VALUES ('s','t',1)").unwrap();
        assert_eq!(label(), "Task #12 completed");
        db.execute_batch("INSERT INTO main.workspace_repos(workspace_repo_id,repo_name,clone_url,discovery_rel_path,default_branch,created_at_ms)
            VALUES ('repo','repo','local','repos/repo','main',1);
            INSERT INTO main.pull_requests(pull_request_id,workspace_repo_id,pr_number,session_id,title,author,state,base_ref,head_ref,base_oid,head_oid,synced_at_ms)
            VALUES ('pr','repo',14,'s','title','author','open','main','feat','base','head',15)").unwrap();
        assert_eq!(label(), "PR #14 updated");
        db.execute_batch("INSERT INTO main.delegations(delegation_id,command_id,session_id,parent_conversation_id,child_conversation_id,child_request_id,batch_id,status,created_at_ms,settled_at_ms)
            VALUES ('d','d1','s','c','c','r','batch','completed',11,17);
            UPDATE main.pull_requests SET synced_at_ms=21,head_oid='head'").unwrap();
        assert_eq!(label(), "Child batch settled");
        db.execute_batch("UPDATE main.pull_requests SET synced_at_ms=22,head_oid='pushed'")
            .unwrap();
        assert_eq!(label(), "PR #14 updated");
        db.execute_batch("UPDATE main.work_requests SET created_at_ms=30")
            .unwrap();
        assert_eq!(label(), "");
    }
}

/// Native /compact must remain a literal command. Restore IDs on the next
/// normal turn and after distillation, using only already delivered messages.
pub(super) fn restore_after_compact(
    conn: &Connection,
    conversation: &str,
    request: &str,
    prompt: &mut String,
) -> Result<(), HostError> {
    if prompt.trim() == "/compact" {
        return Ok(());
    }
    let compacted = conn.query_row(
        "SELECT trim(prompt)='/compact' FROM work_requests
         WHERE conversation_id=?1 AND status='completed' ORDER BY updated_at_ms DESC,rowid DESC LIMIT 1",
        [conversation], |row| row.get::<_,bool>(0),
    ).optional()?.unwrap_or(false);
    if compacted {
        prompt.push_str(&recent_media(conn, conversation, request)?);
    }
    Ok(())
}

pub(super) fn recent_media(
    conn: &Connection,
    id: &str,
    current: &str,
) -> Result<String, HostError> {
    let mut stmt=conn.prepare("SELECT ti.content,ti.anchors_json FROM timeline_items ti
        LEFT JOIN work_requests wr ON wr.request_id=json_extract(ti.metadata_json,'$.request_id')
        WHERE ti.conversation_id=?1 AND ti.role IN ('assistant','user') AND ti.kind='message'
        AND (wr.request_id IS NULL OR (wr.request_id<>?2 AND NOT wr.cancelled_while_queued AND wr.status NOT IN ('queued','running','uncertain')))
        ORDER BY ti.item_seq DESC LIMIT 64")?;
    use crate::content::media::{MAX_REFERENCES, authorized_records};
    let mut candidates = vec![];
    let mut seen = HashSet::new();
    for row in stmt.query_map(params![id, current], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })? {
        let (text, anchors) = row?;
        let ids = parse_message_anchors(&anchors)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|a| match a {
                MessageAnchor::Media { media_id, .. } => Some(media_id),
                _ => None,
            })
            .chain(crate::content::media::references(&text).map(str::to_owned));
        for media in ids {
            if !seen.insert(media.clone()) {
                continue;
            }
            candidates.push(media);
            if candidates.len() == MAX_REFERENCES {
                break;
            }
        }
        if candidates.len() == MAX_REFERENCES {
            break;
        }
    }
    let ids = candidates.iter().map(String::as_str).collect::<Vec<_>>();
    let lines = authorized_records(conn, id, &ids)?
        .into_iter()
        .take(12)
        .map(|record| {
            let caption = if record.alt_text.is_empty() {
                record.filename
            } else {
                record.alt_text
            };
            format!(
                "- devcroft:media/{} {}",
                record.media_id,
                caption
                    .replace(['\n', '\r'], " ")
                    .chars()
                    .take(80)
                    .collect::<String>()
            )
        })
        .collect::<Vec<_>>();
    Ok(if lines.is_empty() {
        String::new()
    } else {
        format!("\n\n## Recent images (read_media)\n{}", lines.join("\n"))
    })
}
