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
        "SELECT w.created_at_ms, a.completed_at_ms, p.provider, s.session_id
         FROM attempts a JOIN work_requests w USING(request_id)
         JOIN conversations c USING(conversation_id)
         JOIN sessions s USING(session_id)
         JOIN workspaces ws ON ws.workspace_id = s.workspace_id
         JOIN provider_instances p ON p.provider_instance_id = c.provider_instance_id
         WHERE c.conversation_id = ?1 AND a.attempt_id = ?2
           AND c.kind = 'session_main' AND s.cleanup_phase = 'active' AND s.cleanup_op IS NULL
           AND w.status = 'completed' AND a.status = 'completed' AND trim(w.prompt) <> '/compact'
           AND p.provider IN ('claude','codex','antigravity','opencode')
           AND w.provider_instance_id = c.provider_instance_id
           AND EXISTS (SELECT 1 FROM native_sessions n WHERE n.conversation_id = ?1
             AND n.provider_instance_id = c.provider_instance_id AND n.cwd = a.cwd
             AND n.native_ref = a.native_conversation_id AND n.native_ref <> '')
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
        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?))
    ).optional()?;
    let Some((start, completed, provider, session)) = turn else {
        return Ok(None);
    };
    let age = now.saturating_sub(completed);
    if !(0..crate::threads::cache_ttl_ms(&provider)).contains(&age)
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
                let _ = orch
                    .enqueue_workspace_work(req, None, None, Some(&attempt))
                    .await;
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
mod tests {
    use super::*;

    fn fixture() -> (tempfile::TempDir, Connection) {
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
        assert!(handoff.unwrap().contains("child summary"));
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
