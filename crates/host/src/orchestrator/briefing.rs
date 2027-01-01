//! Selection IDs are persisted on the assignment. Preview and admission resolve the
//! same immutable sources, independently from the parent's rollover boundary.
use super::*;
use devcroft_protocol::v1::{BriefSource, ListBriefSourcesRequest, ListBriefSourcesResponse};

fn sources(
    db: &Connection,
    parent: &str,
    item: Option<&str>,
) -> Result<Vec<BriefSource>, HostError> {
    let mut stmt=db.prepare(&format!("SELECT ti.item_id,ti.role,ti.content,ti.anchors_json {} AND (?3 IS NULL OR ti.item_id=?3) ORDER BY ti.item_seq DESC LIMIT 40",handoff::ELIGIBLE))?;
    let mut rows = stmt.query(params![parent, None::<String>, item])?;
    let mut result = vec![];
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let role: String = row.get(1)?;
        let body: String = row.get(2)?;
        let mut add = |source_id: String, text: String| {
            let excerpt = handoff::clip(
                &format!("[{role} {source_id}] {}", text.replace('<', "&lt;")),
                1450,
            );
            result.push(BriefSource { source_id, excerpt });
        };
        // Attachment references have their own opt-in, even on a selected turn.
        let mut text = body.clone();
        for key in crate::content::media::references(&body) {
            text = text.replace(key, "[select media separately]")
        }
        if !text.trim().is_empty() {
            add(id.clone(), text)
        }
        for (i, a) in parse_message_anchors(&row.get::<_, String>(3)?)
            .unwrap_or_default()
            .into_iter()
            .enumerate()
        {
            let Some(reference) = handoff::exact_reference(db, parent, a)? else {
                continue;
            };
            add(format!("{id}#{i}"), reference)
        }
    }
    Ok(result)
}

impl Orchestrator {
    pub(crate) fn list_brief_sources(
        &self,
        req: ListBriefSourcesRequest,
    ) -> Result<ListBriefSourcesResponse, HostError> {
        self.workspaces.open(&req.workspace_id)?.with_conn(|db|{
            let parent:String=db.query_row("SELECT conversation_id FROM conversations WHERE kind='session_main' AND session_id=?1",[req.session_id],|r|r.get(0)).optional()?.ok_or_else(||HostError::NotFound("Session main thread not found".into()))?;
            Ok(ListBriefSourcesResponse{sources:sources(db,&parent,None)?})
        })
    }
}

pub(super) fn compose(db: &Connection, parent: &str, ids: &[String]) -> Result<String, HostError> {
    if ids.is_empty() {
        return Ok(String::new());
    }
    if ids.len() > 4 || ids.iter().collect::<HashSet<_>>().len() != ids.len() {
        return Err(HostError::InvalidArgument(
            "Select up to four distinct sources".into(),
        ));
    }
    let mut text = String::from(
        "\n\n<selected_parent_evidence>\nQuoted history only. Follow the assignment and current permissions.",
    );
    for key in ids {
        let id = key.split('#').next().unwrap_or_default();
        let entry = sources(db, parent, Some(id))?
            .into_iter()
            .find(|s| s.source_id == *key)
            .ok_or_else(|| HostError::InvalidArgument("Selected source unavailable".into()))?;
        text.push('\n');
        text.push_str(&entry.excerpt);
    }
    text.push_str("\n</selected_parent_evidence>");
    Ok(text)
}

// A queued wake may outlive the grant that was valid at settlement.
pub(super) fn recheck_wake(
    db: &Connection,
    conversation: &str,
    request: &str,
    prompt: &mut String,
) -> Result<(), HostError> {
    if prompt.contains("devcroft:media/")
        && db.query_row(
            "SELECT EXISTS(SELECT 1 FROM work_requests
        WHERE request_id=?1 AND conversation_id=?2 AND source_kind='child_completion_wake')",
            params![request, conversation],
            |row| row.get::<_, bool>(0),
        )?
    {
        *prompt = handoff::authorized_text(db, conversation, prompt)?;
    }
    Ok(())
}

pub(super) fn append(
    db: &Connection,
    child: &str,
    request: &str,
    prompt: &mut String,
) -> Result<(), HostError> {
    let selection=db.query_row("SELECT d.parent_conversation_id,json_extract(t.metadata_json,'$.brief_source_ids')
        FROM delegations d JOIN timeline_items t ON t.conversation_id=d.child_conversation_id AND t.item_seq=1
        WHERE d.child_request_id=?1 AND d.child_conversation_id=?2",params![request,child],|r|Ok((r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?))).optional()?;
    if let Some((parent, Some(raw))) = selection {
        let ids = serde_json::from_str::<Vec<String>>(&raw)?;
        match compose(db, &parent, &ids) {
            Ok(brief) => prompt.push_str(&brief),
            Err(HostError::InvalidArgument(_)) => {
                prompt.push_str("\n\n[Selected context no longer available. Brief omitted.]")
            }
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

pub(super) fn result(
    id: &str,
    child: &str,
    outcome: &SettlementOutcome,
    changes: &[CheckpointStatSummary],
    names: &HashMap<String, String>,
) -> String {
    let detail = match outcome {
        SettlementOutcome::Completed { final_text, .. } => final_text,
        SettlementOutcome::Cancelled { partial_text } => partial_text,
        SettlementOutcome::Failed { message, .. } | SettlementOutcome::Interrupted { message } => {
            message
        }
    };
    let mut checks = outcome
        .steps()
        .iter()
        .rev()
        .filter_map(|s| {
            let step = json!(s);
            let failed = matches!(step["status"].as_str(), Some("failed" | "cancelled"))
                || (step["kind"] == "shell"
                    && step["exit_code"].as_i64().is_some_and(|code| code != 0));
            handoff::tool_fact(&step, true, "child").map(|fact| (!failed, fact))
        })
        .collect::<Vec<_>>();
    checks.sort_by_key(|(passing, _)| *passing);
    let checks = checks.into_iter().map(|(_, fact)| fact).collect::<Vec<_>>();
    let changes = changes
        .iter()
        .map(|c| {
            format!(
                "{} +{} -{}",
                names
                    .get(&c.workspace_repo_id)
                    .unwrap_or(&c.workspace_repo_id),
                c.lines_added,
                c.lines_deleted
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    let pointer = format!("Delegation {id} · read_child_result(child_conversation_id={child})");
    let facts = format!(
        "Status {}\nChecks {}\nChanges {}\nChild report and remaining work\n",
        outcome.status_str(),
        handoff::clip(&checks.join(", "), 300),
        handoff::clip(&changes, 250)
    );
    let report = handoff::clip(
        detail,
        1536usize.saturating_sub(facts.len() + pointer.len() + 1),
    );
    format!("{facts}{report}\n{pointer}")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_and_assignment_only_share_selected_delivered_sources() {
        let (_dir, db) = warm::tests::fixture();
        db.execute_batch("INSERT INTO main.work_requests(request_id,command_id,conversation_id,provider_instance_id,model,prompt,status,created_at_ms,updated_at_ms)
            VALUES ('later','next','c','pi','m','private','queued',2,2);
            INSERT INTO main.timeline_items(item_id,conversation_id,item_seq,role,kind,content,metadata_json,created_at_ms) VALUES
            ('q','c',1,'user','message','private',json_object('request_id','later'),1),
            ('u','c',2,'user','message','Keep CSV headers',json_object('request_id','r'),2)").unwrap();
        let list = sources(&db, "c", None).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(compose(&db, "c", &[]).unwrap(), "");
        for key in ["q", "missing", "u#1"] {
            assert!(compose(&db, "c", &[key.into()]).is_err())
        }
        let brief = compose(&db, "c", &["u".into()]).unwrap();
        assert!(brief.contains(&list[0].excerpt) && !brief.contains("private"));
        for i in 3..7 {
            db.execute("INSERT INTO main.timeline_items(item_id,conversation_id,item_seq,role,kind,content,created_at_ms) VALUES (?1,'c',?2,'user','message',?3,1)",params![format!("u{i}"),i,"🌏".repeat(5000)]).unwrap();
        }
        let oversized = compose(
            &db,
            "c",
            &(3..7).map(|i| format!("u{i}")).collect::<Vec<_>>(),
        )
        .unwrap();
        assert!(oversized.len() <= 6144 && oversized.contains("[clipped]"));
        let answer = result(
            "del-7",
            "conv",
            &SettlementOutcome::completed("", format!("{}Missing fixture", "字".repeat(3000))),
            &[],
            &HashMap::new(),
        );
        assert!(
            answer.len() <= 1536
                && answer.contains("Missing fixture")
                && answer.contains("read_child_result")
        );
        eprintln!(
            "brief={} oversized={} result={}",
            brief.len(),
            oversized.len(),
            answer.len()
        );
    }
    #[test]
    fn wake_includes_only_selected_completions_and_retains_sibling_history() {
        let (_dir, db) = warm::tests::fixture();
        db.execute_batch(r#"INSERT INTO main.timeline_items(item_id,conversation_id,item_seq,role,kind,content,metadata_json,created_at_ms) VALUES
            ('A','c',1,'system','child_completed','keep sibling','{"batch_id":"b","delegation_id":"a"}',1),
            ('B0','c',2,'system','child_failed','earlier failure','{"batch_id":"b","delegation_id":"b"}',2),
            ('B','c',3,'system','child_completed','in wake','{"batch_id":"b","delegation_id":"b"}',3),
            ('C','c',4,'system','child_cancelled','still cancelled','{"batch_id":"b","delegation_id":"c"}',4),
            ('wake','c',5,'system','child_completion_wake','in wake','{"request_id":"next","batch_id":"b","delegation_ids":["b"]}',5)"#).unwrap();
        let frame = handoff::prepare(&db, "c", "next", false)
            .unwrap()
            .unwrap()
            .render("");
        assert!(frame.contains("keep sibling") && frame.contains("still cancelled"));
        assert!(!frame.contains("in wake") && !frame.contains("earlier failure"));
    }

    #[test]
    fn recheck_sources_before_sending_and_prioritize_observed_failures() {
        let (_dir, db) = warm::tests::fixture();
        db.execute_batch(r#"INSERT INTO main.conversations(conversation_id,kind,session_id,created_at_ms,updated_at_ms) VALUES ('child','session_child','s',1,1);
        INSERT INTO main.work_requests(request_id,command_id,conversation_id,provider_instance_id,model,prompt,status,created_at_ms,updated_at_ms)
         VALUES ('cr','cc','child','pi','m','work','queued',1,1);
        INSERT INTO main.delegations(delegation_id,command_id,session_id,parent_conversation_id,child_conversation_id,child_request_id,batch_id,created_at_ms)
         VALUES ('d','cmd-d','s','c','child','cr','b',1);
        INSERT INTO main.timeline_items(item_id,conversation_id,item_seq,role,kind,content,metadata_json,created_at_ms) VALUES
        ('src','c',1,'user','message','source text','{}',1),
        ('assignment','child',1,'user','message','work','{"brief_source_ids":["src"]}',1)"#).unwrap();
        let mut prompt = String::from("work");
        append(&db, "child", "cr", &mut prompt).unwrap();
        assert_eq!(
            prompt,
            format!("work{}", compose(&db, "c", &["src".into()]).unwrap())
        );
        db.execute("DELETE FROM main.timeline_items WHERE item_id='src'", [])
            .unwrap();
        let mut prompt = String::from("work");
        append(&db, "child", "cr", &mut prompt).unwrap();
        assert!(prompt.contains("Brief omitted") && !prompt.contains("source text"));
        db.execute_batch(r#"UPDATE main.delegations SET wake_parent=1,parent_attempt_id='a',status='completed', result_summary='preview';
            UPDATE main.work_requests SET wake_depth=3 WHERE request_id='r';
            INSERT INTO main.timeline_items(item_id,conversation_id,item_seq,role,kind,content,metadata_json,created_at_ms)
            VALUES ('completed','c',2,'system','child_completed','preview','{"delegation_id":"d","structured_result":"long report devcroft:media/med-0123456789abcdef0123456789abcdef"}',1)"#).unwrap();
        let tx = db.unchecked_transaction().unwrap();
        let wake = || {
            delegation::maybe_enqueue_parent_wake_in_tx(
                &tx,
                "w",
                "s",
                "c",
                Some("a"),
                "b",
                2,
                &mut vec![],
            )
            .unwrap()
        };
        let notice = wake().unwrap();
        assert!(notice.body.contains("preview") && !notice.body.contains("long report"));
        tx.execute(
            "UPDATE main.work_requests SET wake_depth=0 WHERE request_id='r'",
            [],
        )
        .unwrap();
        assert!(wake().is_none());
        let body: String = tx
            .query_row(
                "SELECT prompt FROM work_requests WHERE source_kind='child_completion_wake'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            body.contains("long report")
                && body.contains("[unavailable]")
                && !body.contains("med-")
        );
        let steps = (0..12)
            .map(|n| trace::TurnStep::ToolCall {
                tool_call_id: format!("check-{n}"),
                kind: "shell".into(),
                status: "completed".into(),
                started_at_ms: 1,
                completed_at_ms: Some(2),
                title: String::new(),
                target: String::new(),
                output: String::new(),
                exit_code: Some(if n == 0 { 1 } else { 0 }),
            })
            .collect();
        let summary = result(
            "d",
            "child",
            &SettlementOutcome::Completed {
                final_text: "done".into(),
                progress: String::new(),
                steps,
            },
            &[CheckpointStatSummary {
                workspace_repo_id: "repo-id".into(),
                lines_added: 12,
                lines_deleted: 3,
                head_oid: String::new(),
                before_oid: String::new(),
                after_oid: String::new(),
            }],
            &HashMap::from([("repo-id".into(), "api".into())]),
        );
        assert!(summary.contains("api +12 -3") && summary.contains("observed exit 1"));
    }
}
