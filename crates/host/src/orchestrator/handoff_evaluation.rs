//! Synthetic, offline measurements only. Never print input text or generated excerpts.
use super::*;
use std::time::Instant;

#[test]
fn compare_handoff_paths() {
    for (case, rounds, corrections, tool_bytes) in [
        ("cold-wake", 1, 1, 0),
        ("quick-switch", 1, 1, 0),
        ("no-return", 1, 1, 0),
        ("corrections", 1, 8, 0),
        ("tool-output", 1, 1, 256 * 1024),
        ("rollovers", 5, 1, 0),
    ] {
        let (_dir, db) = warm::tests::fixture();
        let mut seq = 0;
        for round in 1..=rounds {
            for index in 0..44 {
                seq += 1;
                let (role, content) = if seq == 1 {
                    ("user", "GOAL".into())
                } else if (1..=corrections).contains(&index) {
                    ("user", format!("CORRECTION-{seq}"))
                } else {
                    ("assistant", "a".repeat(280))
                };
                let meta = if index == 43 && tool_bytes > 0 {
                    json!({"steps":[{"type":"tool_call","kind":"shell","status":"completed",
                        "output":format!("PRIVATE_OUTPUT{}", "z".repeat(tool_bytes))}]})
                } else {
                    json!({})
                };
                db.execute("INSERT INTO main.timeline_items(item_id,conversation_id,item_seq,role,kind,content,metadata_json,created_at_ms)
                    VALUES (?1,'c',?2,?3,'message',?4,?5,1)",params![format!("i{seq}"),seq,role,content,meta.to_string()]).unwrap();
            }
            if round < rounds {
                let prior = handoff::prepare(&db, "c", "", false).unwrap().unwrap();
                seq += 1;
                db.execute("INSERT INTO main.timeline_items(item_id,conversation_id,item_seq,role,kind,content,metadata_json,created_at_ms)
                    VALUES (?1,'c',?2,'system','context_checkpoint','',?3,1)",
                    params![format!("cp{round}"),seq,json!({"handoff_state":prior.state,"handoff":prior.render("")}).to_string()]).unwrap();
            }
        }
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
        let latest = format!("i{}", seq - 43 + corrections);
        for mode in ["fresh", "fake", "lookup"] {
            db.execute(
                "UPDATE profiles SET handoff_model=?1",
                [if mode == "fake" { "fake" } else { "" }],
            )
            .unwrap();
            let mut timings = vec![];
            let mut bytes = 0;
            for _ in 0..20 {
                let start = Instant::now();
                let output = match mode {
                    "lookup" => history::search(&db, &ctx, &json!({"item_ids":[latest]}))
                        .unwrap()
                        .to_string(),
                    "fake" => {
                        let mut prepared = handoff::prepare(&db, "c", "", false).unwrap().unwrap();
                        let raw = json!({"source_ids":[latest]}).to_string();
                        prepared.interpretation = summary::validate(&raw, &prepared.evidence);
                        assert!(prepared.interpretation.is_some());
                        prepared.model = Some("fake".into());
                        prepared.render("")
                    }
                    _ => handoff::prepare(&db, "c", "next", false)
                        .unwrap()
                        .unwrap()
                        .render(""),
                };
                timings.push(start.elapsed().as_micros());
                bytes = output.len();
                assert!(output.contains(&format!("CORRECTION-{}", seq - 43 + corrections)));
                assert!(!output.contains("PRIVATE_OUTPUT"));
                if mode != "lookup" {
                    assert!(output.contains("GOAL"));
                    assert!(bytes <= 24 * 1024);
                }
            }
            timings.sort_unstable();
            eprintln!(
                "case={case} mode={mode} bytes={bytes} p50_us={} p95_us={}",
                timings[9], timings[18]
            );
        }
    }
}
