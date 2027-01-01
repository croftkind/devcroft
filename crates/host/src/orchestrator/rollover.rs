use super::*;

#[cfg(test)]
use std::io::Write;

pub(super) fn latest_checkpoint(
    conn: &Connection,
    id: &str,
) -> Result<(i64, Option<String>), HostError> {
    Ok(conn
        .query_row(
            "SELECT item_seq, json_extract(metadata_json, '$.handoff') FROM timeline_items
         WHERE conversation_id=?1 AND kind='context_checkpoint' ORDER BY item_seq DESC LIMIT 1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .unwrap_or_default())
}

fn idle_session(conn: &Connection, ws: &str, id: &str) -> Result<(String, i64), HostError> {
    let state = conn.query_row(
        "SELECT c.session_id, c.revision FROM conversations c JOIN sessions s USING(session_id)
         WHERE c.workspace_id=?1 AND c.conversation_id=?2 AND c.kind IN ('session_main','session_child')
         AND s.cleanup_phase='active' AND s.cleanup_op IS NULL",
        params![ws,id], |r| Ok((r.get(0)?,r.get(1)?)),
    ).optional()?.ok_or_else(|| HostError::FailedPrecondition("Select an active session thread.".into()))?;
    let busy: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM work_requests w LEFT JOIN attempts a USING(request_id)
         WHERE w.conversation_id=?1 AND (w.status IN ('queued','running','uncertain')
         OR a.status IN ('dispatching','running','background_running','waiting_for_input','cancelling','uncertain')))",
        [id], |r| r.get(0))?;
    if busy {
        return Err(HostError::FailedPrecondition(
            "Finish or cancel pending work before rolling over context.".into(),
        ));
    }
    Ok(state)
}

fn clipped(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    format!("{}…[truncated]", &text[..text.floor_char_boundary(limit)])
}

pub(super) fn linked_state(conn: &Connection, session: &str) -> Result<String, HostError> {
    let mut out = String::new();
    let mut stmt = conn.prepare(
        "WITH RECURSIVE direct(id) AS (SELECT task_id FROM session_tasks WHERE session_id=?1), linked(id) AS (
            SELECT task_id FROM session_tasks WHERE session_id=?1
            UNION SELECT task_id FROM tasks JOIN linked ON parent_task_id=linked.id
         )
         SELECT 'Task #'||task_number||' ['||status||'] '||title||coalesce(' (subtask of #'||
             (SELECT task_number FROM tasks p WHERE p.task_id=t.parent_task_id)||')','') AS line
         FROM tasks t WHERE task_id IN linked AND task_id NOT IN direct AND parent_task_id NOT IN direct
         UNION ALL SELECT 'Artifact '||a.artifact_id||' '||a.title||' revision '||r.rev
         FROM artifacts a JOIN artifact_revisions r ON a.artifact_id=r.artifact_id AND a.latest_rev=r.rev
         WHERE a.artifact_id NOT IN (SELECT artifact_id FROM task_artifacts WHERE task_id IN direct) AND a.artifact_id IN (SELECT artifact_id FROM session_artifacts WHERE session_id=?1
             UNION SELECT artifact_id FROM task_artifacts WHERE task_id IN linked)
         UNION ALL SELECT 'PR '||repo_name||'#'||pr_number||' ['||state||'] '||title||' '||pull_request_id
         FROM pull_requests WHERE pull_request_id NOT IN (SELECT pull_request_id FROM task_pull_requests WHERE task_id IN direct) AND (session_id=?1 OR pull_request_id IN
           (SELECT pull_request_id FROM task_pull_requests WHERE task_id IN linked))
         ORDER BY line")?;
    for line in stmt.query_map([session], |r| r.get::<_, String>(0))? {
        out.push_str(&line?);
        out.push('\n');
        if out.len() > 4096 {
            break;
        }
    }
    Ok(clipped(&out, 4096))
}

fn settings(db: &Connection) -> Result<(String, String, i64), HostError> {
    Ok(db.query_row("SELECT profile_id,handoff_model,profiles.updated_at_ms FROM workspace_meta JOIN profiles USING(profile_id)",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?)
}

impl Orchestrator {
    pub(crate) async fn rollover_conversation_context(
        self: &Arc<Self>,
        ws: &str,
        id: &str,
    ) -> Result<TimelineItem, HostError> {
        let workspace = ws.to_owned();
        let db = self
            .worker(move |host| host.workspaces.open(&workspace))
            .await?;
        rollover(
            db,
            id,
            self.events.clone(),
            self.checkout_io_locks.clone(),
            11434,
        )
        .await
    }
}

async fn rollover(
    db: Arc<WorkspaceDb>,
    id: &str,
    events: Arc<EventBus>,
    locks: Arc<CheckoutIoLocks>,
    port: u16,
) -> Result<TimelineItem, HostError> {
    let conversation = id.to_owned();
    let (db, state, mut history, config) = tokio::task::spawn_blocking(move || {
        let workspace = db.workspace_id();
        let (state, history, config) = db.with_conn(|conn| {
            let state = idle_session(conn, workspace, &conversation)?;
            let history = handoff::prepare(conn, &conversation, "", false)?
                .filter(|h| !h.transcript().is_empty())
                .ok_or_else(|| {
                    HostError::FailedPrecondition(
                        "Start a conversation before rolling over context.".into(),
                    )
                })?;
            Ok((state, history, settings(conn)?))
        })?;
        Ok::<_, HostError>((db, state, history, config))
    })
    .await
    .map_err(|e| HostError::Internal(e.into()))??;

    // Dropping the operation cancels model I/O before any checkpoint mutation.
    history.interpretation = None;
    history.model = None;
    let mut fallback = None;
    if !config.1.is_empty() {
        match summary::generate(&config.1, &history.evidence, port, Duration::from_secs(25)).await {
            Ok(text) => {
                history.interpretation = Some(text);
                history.model = Some(config.1.clone());
            }
            Err(reason) => fallback = Some(reason),
        }
    }
    let (cancelled, guard) = tokio::sync::oneshot::channel::<()>();

    let conversation = id.to_owned();
    let commit = move || -> Result<TimelineItem, HostError> {
        if cancelled.is_closed() {
            return Err(HostError::FailedPrecondition("Rollover cancelled".into()));
        }
        let ws = db.workspace_id();
        let id = conversation.as_str();
        let git = history.git(&db, &locks, ws, &[])?;
        let captured = now_ms();
        let delivery = history.delivery(&git);
        let handoff = delivery.text;
        if delivery.omitted_model.is_some() {
            fallback = Some(handoff::MODEL_OMITTED);
            history.interpretation = None;
        }
        let model = &delivery.model;
        let (item, _) = db.with_tx_post_commit(
            |tx| {
                if cancelled.is_closed()
                    || idle_session(tx, ws, id)? != state
                    || settings(tx)? != config
                    || handoff::prepare(tx, id, "", false)?.is_none_or(|fresh| {
                        fresh.repos != history.repos
                            || fresh.evidence != history.evidence
                            || fresh.state != history.state
                    })
                    || cancelled.is_closed()
                {
                    return Err(HostError::FailedPrecondition(
                        "Conversation changed during rollover. Try again.".into(),
                    ));
                }
                tx.execute(
                    "DELETE FROM main.native_sessions WHERE conversation_id=?1",
                    [id],
                )?;
                let item = append_system_timeline_item_in_tx(
                    tx,
                    id,
                    "context_checkpoint",
                    "Context rolled over into fresh handoff",
                    None,
                    &json!({
                        "reason": "rollover",
                        "source": if model.is_some() { "ollama" } else { "deterministic" },
                        "model": model, "interpretation": history.interpretation,
                        "requested_model": config.1, "fallback_reason": fallback,
                        "omissions": delivery.omissions, "handoff_state": history.state,
                        "git_captured_at_ms": captured,"bytes": handoff.len(),
                        "handoff": handoff,
                        "chars": handoff.chars().count(),
                    }),
                    now_ms(),
                )?;
                Ok((load_timeline_item_record(tx, &item.item_id)?, item.event))
            },
            |(_, event)| {
                events.publish_workspace(ws, event.clone());
                Ok(())
            },
        )?;
        Ok(item)
    };
    let result = tokio::task::spawn_blocking(commit)
        .await
        .map_err(|e| HostError::Internal(e.into()))?;
    drop(guard);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn rollover_commits_only_current_local_results_and_cancels_cleanly() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for case in [
            "success", "invalid", "edit", "profile", "checkout", "cancel",
        ] {
            let (dir, conn) = warm::tests::fixture();
            let db = Arc::new(WorkspaceDb::new(
                Arc::new(HostDb::open(dir.path()).unwrap()),
                "w".into(),
                dir.path().join("w"),
            ));
            conn.execute_batch("UPDATE profiles SET handoff_model='test-model';
            INSERT INTO main.timeline_items(item_id,conversation_id,item_seq,role,kind,content,created_at_ms)
             VALUES ('i1','c',1,'user','message','Use UTF-8',1);").unwrap();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let operation = tokio::spawn(rollover(
                db,
                "c",
                EventBus::new(),
                CheckoutIoLocks::new(),
                port,
            ));
            let (mut stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
                .await
                .unwrap()
                .unwrap();
            let mut request = vec![0; 4096];
            let mut read = 0;
            while !String::from_utf8_lossy(&request[..read]).contains("Use UTF-8") {
                let n = stream.read(&mut request[read..]).await.unwrap();
                assert!(n > 0);
                read += n;
            }
            match case {
                "edit"=>conn.execute_batch("UPDATE main.conversations SET revision=revision+1").unwrap(),
                "profile"=>conn.execute_batch("UPDATE profiles SET handoff_model=''").unwrap(),
                "checkout"=>conn.execute_batch("INSERT INTO main.workspace_repos(workspace_repo_id,repo_name,clone_url,discovery_rel_path,default_branch,created_at_ms)
                    VALUES ('repo','api','local','repos/api','main',1);
                    INSERT INTO main.session_repos(session_id,workspace_repo_id,strategy,canonical_rel_path,branch_name,base_ref,base_oid,checkout_phase,updated_at_ms)
                    VALUES ('s','repo','clone','sessions/s/repos/api','x','main','oid','pending',2)").unwrap(),
                "cancel"=>operation.abort(),
                _=>{}
            }
            if case == "cancel" {
                assert!(operation.await.unwrap_err().is_cancelled());
            } else {
                let body=json!({"done":case!="invalid","response":json!({"source_ids":["i1"]}).to_string()}).to_string();
                stream
                    .write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
                let result = operation.await.unwrap();
                if matches!(case, "success" | "invalid") {
                    let item = result.unwrap();
                    let meta: Value = serde_json::from_str(&item.metadata_json).unwrap();
                    assert_eq!(
                        meta["source"],
                        if case == "success" {
                            "ollama"
                        } else {
                            "deterministic"
                        }
                    );
                    assert_eq!(meta["fallback_reason"].is_string(), case == "invalid");
                    let delivery = handoff::prepare(&conn, "c", "next", false)
                        .unwrap()
                        .unwrap()
                        .delivery("");
                    assert_eq!(delivery.model.is_some(), case == "success");
                    assert_eq!(delivery.text, meta["handoff"]);
                    conn.execute_batch("UPDATE profiles SET handoff_model='other'")
                        .unwrap();
                    assert!(
                        handoff::prepare(&conn, "c", "next", false)
                            .unwrap()
                            .unwrap()
                            .model
                            .is_none()
                    );
                    continue;
                }
                assert!(
                    matches!(result, Err(HostError::FailedPrecondition(_))),
                    "{case}: {result:?}"
                );
            }
            assert!(latest_checkpoint(&conn, "c").unwrap().1.is_none());
            assert_eq!(
                conn.query_row("SELECT count(*) FROM native_sessions", [], |r| r
                    .get::<_, i64>(0))
                    .unwrap(),
                1
            );
        }
    }

    #[tokio::test]
    async fn rollover_utility_model_accepts_only_completed_summaries() {
        use std::io::{BufRead, BufReader, Read};
        use std::net::TcpListener;
        for done in [true, false] {
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let port = listener.local_addr().unwrap().port();
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(&stream);
                let mut size = 0;
                for line in reader.by_ref().lines() {
                    let line = line.unwrap();
                    if line.is_empty() {
                        break;
                    }
                    if let Some(value) = line.to_lowercase().strip_prefix("content-length: ") {
                        size = value.parse().unwrap();
                    }
                }
                let mut payload = vec![0; size];
                reader.read_exact(&mut payload).unwrap();
                let request: Value = serde_json::from_slice(&payload).unwrap();
                assert_eq!(request["model"], "test-model");
                assert_eq!(request["think"], false);
                assert!(request["prompt"].as_str().unwrap().contains("timeline"));
                let body =
                    json!({"done":done,"context":vec![123456;12000], "response":json!({"source_ids":["i1"]}).to_string()})
                        .to_string();
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            });
            let start = std::time::Instant::now();
            let result = summary::generate(
                "test-model",
                &summary::sample("timeline"),
                port,
                Duration::from_secs(2),
            )
            .await
            .ok();
            eprintln!(
                "fake done={done} elapsed_us={}",
                start.elapsed().as_micros()
            );
            server.join().unwrap();
            assert_eq!(result.as_deref(), done.then_some("[i1] user 1: timeline"));
        }
    }

    #[test]
    fn rollover_includes_nested_task_links_and_latest_artifact_summary() {
        let root = tempfile::tempdir().unwrap();
        let host = Arc::new(HostDb::open(root.path()).unwrap());
        host.with_tx(|tx| {
            tx.execute_batch("
                INSERT INTO profiles(profile_id,name,created_at_ms,updated_at_ms) VALUES ('p','P',1,1);
                INSERT INTO workspaces(workspace_id,profile_id,name,created_at_ms,updated_at_ms) VALUES ('w','p','W',1,1);
            ")?;
            Ok(())
        }).unwrap();
        let db = WorkspaceDb::new(host, "w".into(), root.path().into());
        db.with_tx(|tx| {
            tx.execute_batch("
                INSERT INTO main.sessions(session_id,session_rel_path,created_at_ms,updated_at_ms) VALUES ('s','sessions/s',1,1);
                INSERT INTO main.workspace_repos(workspace_repo_id,repo_name,clone_url,discovery_rel_path,default_branch,created_at_ms)
                    VALUES ('r','api','local','repos/api','main',1);
                INSERT INTO main.tasks(task_id,task_number,parent_task_id,title,status,created_at_ms,updated_at_ms)
                    VALUES ('t',1,NULL,'Ship','in_progress',1,1),('c',2,'t','Tests','done',1,1),('u',3,NULL,'Unrelated','todo',1,1);
                INSERT INTO main.session_tasks(session_id,task_id,created_at_ms) VALUES ('s','t',1);
                INSERT INTO main.artifacts(artifact_id,title,mime_type,latest_rev,created_at_ms,updated_at_ms)
                    VALUES ('art','Plan','text/plain',2,1,1);
                INSERT INTO main.artifact_revisions(artifact_id,rev,storage_rel_path,summary,created_at_ms)
                    VALUES ('art',1,'one','stale',1),('art',2,'two','updated',2);
                INSERT INTO main.task_artifacts(task_id,artifact_id,created_at_ms) VALUES ('c','art',1);
                INSERT INTO main.pull_requests(pull_request_id,workspace_repo_id,pr_number,title,author,state,base_ref,head_ref,base_oid,head_oid,synced_at_ms,repo_name)
                    VALUES ('pr','r',7,'Ship it','me','merged','main','feature','a','b',1,'api');
                INSERT INTO main.task_pull_requests(task_id,pull_request_id,created_at_ms) VALUES ('t','pr',1);
            ")?;
            let summary = linked_state(tx, "s")?;
            for expected in ["Artifact art Plan revision 2"] {
                assert!(summary.contains(expected), "{summary}");
            }
            assert!(!summary.contains("Task #1") && !summary.contains("PR api") && !summary.contains("Unrelated"));
            Ok(())
        }).unwrap();
    }
}

#[cfg(test)]
#[test]
fn handoff_retention_probe() {
    for kb in [1, 2, 4, 12] {
        let (_dir, db) = warm::tests::fixture();
        let mut seq = 0;
        let mut add = |role: &str, body: String| {
            seq += 1;
            db.execute("INSERT INTO main.timeline_items(item_id,conversation_id,item_seq,role,kind,content,metadata_json,created_at_ms)
              VALUES (?1,'c',?2,?3,'message',?4,json_object('request_id','r'),1)",params![format!("i{seq}"),seq,role,body]).unwrap();
        };
        add("user", "GOAL export".into());
        add("user", "CORRECTION use B".into());
        for i in 0..6 {
            add("user", format!("Investigate {i}"));
            add(
                "assistant",
                format!("{}RESULT-{i}", "x".repeat(kb * 1024 - 8)),
            );
        }
        db.execute_batch("UPDATE main.native_sessions SET coverage_item_seq=14")
            .unwrap();
        let report = |mode: &str, s: String, us: u128| {
            let results = (0..6)
                .filter(|i| s.contains(&format!("RESULT-{i}")))
                .count();
            eprintln!(
                "probe {kb} {mode} goal={} correction={} results={results} bytes={} us={us}",
                s.contains("GOAL"),
                s.contains("CORRECTION"),
                s.len()
            );
        };
        for provider in ["other", "pi"] {
            let start = std::time::Instant::now();
            let mut s = String::new();
            for _ in 0..50 {
                let (candidate, history) =
                    load_session_and_handoff(&db, "c", provider, Path::new("/tmp"), "next")
                        .unwrap();
                assert_eq!(candidate.is_some(), provider == "pi");
                s = history.unwrap().render("");
                assert!(s.contains("GOAL") && s.contains("CORRECTION"));
                assert_eq!(
                    (0..6)
                        .filter(|i| s.contains(&format!("RESULT-{i}")))
                        .count(),
                    6
                );
            }
            report(provider, s, start.elapsed().as_micros() / 50);
        }
        let start = std::time::Instant::now();
        let mut prepared = handoff::prepare(&db, "c", "", false).unwrap().unwrap();
        report("rollover", prepared.render(""), start.elapsed().as_micros());
        db.execute("UPDATE profiles SET handoff_model='fake'", [])
            .unwrap();
        prepared = handoff::prepare(&db, "c", "", false).unwrap().unwrap();
        let model_input = serde_json::to_vec(&prepared.evidence).unwrap();
        assert!(model_input.len() <= 32768);
        let start = std::time::Instant::now();
        prepared.interpretation =
            summary::validate(r#"{"source_ids":["i2","i14"]}"#, &prepared.evidence);
        prepared.model = Some("fake".into());
        let rendered = prepared.render("");
        assert!(rendered.contains("Model interpretation only") && rendered.contains("CORRECTION"));
        report("fake-selection", rendered, start.elapsed().as_micros());
        db.execute_batch("INSERT INTO main.work_requests(request_id,command_id,conversation_id,provider_instance_id,model,prompt,status,created_at_ms,updated_at_ms)
            VALUES ('next','cmd2','c','pi','m','continue','running',21,21);
            INSERT INTO main.attempts(attempt_id,request_id,attempt_no,status,cwd,created_at_ms)
            VALUES ('b','next',1,'running','/tmp',21);").unwrap();
        let ctx = McpAttemptContext {
            workspace_id: "w".into(),
            session_id: Some("s".into()),
            conversation_id: "c".into(),
            conversation_kind: "session_main".into(),
            attempt_id: "b".into(),
            ..Default::default()
        };
        let start = std::time::Instant::now();
        let found = history::search(&db, &ctx, &json!({"query":"CORRECTION"})).unwrap();
        assert_eq!(found["matches"][0]["item_id"], "i2");
        report("recovery", found.to_string(), start.elapsed().as_micros());
    }
}
