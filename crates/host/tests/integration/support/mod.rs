use std::{fs, path::Path};

use devcroft_host::db::WorkspaceDb;
use devcroft_protocol::v1::CheckoutRepoSpec;

/// Earlier turns are irrelevant to these recovery, editor, and provider tests.
/// Start with an idle main conversation and use the checkout API for its repos.
pub fn seed_idle_session(
    workspace_dir: &Path,
    workspace_id: &str,
    session_id: &str,
    title: &str,
) -> Vec<CheckoutRepoSpec> {
    let host =
        devcroft_host::db::HostDb::open(workspace_dir.parent().unwrap().parent().unwrap()).unwrap();
    let db = WorkspaceDb::new(
        std::sync::Arc::new(host),
        workspace_id.into(),
        workspace_dir.to_owned(),
    );
    let rel_path = format!("sessions/{session_id}");
    fs::create_dir_all(workspace_dir.join(&rel_path).join("repos")).unwrap();
    db.with_tx(|conn| {
        conn.execute(
            "INSERT INTO main.sessions (session_id, title, session_rel_path, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, 1, 1)",
            (session_id, title, &rel_path),
        )?;
        conn.execute(
            "INSERT INTO main.conversations (conversation_id, kind, session_id, title, created_at_ms, updated_at_ms)
             VALUES (?1, 'session_main', ?2, ?3, 1, 1)",
            (format!("conv-{session_id}"), session_id, title),
        )?;
        let mut statement = conn.prepare(
            "SELECT workspace_repo_id FROM workspace_repos
             WHERE removed_at_ms IS NULL ORDER BY repo_name",
        )?;
        let repos = statement
            .query_map([], |row| {
                Ok(CheckoutRepoSpec {
                    workspace_repo_id: row.get(0)?,
                    ..Default::default()
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(repos)
    })
    .unwrap()
}

/// Exercise the same attachment-only send from an already-created thread of
/// each kind, including threads with pinned review manifests and child locks.
pub async fn assert_screenshot_followup(
    orchestrator: &std::sync::Arc<devcroft_host::orchestrator::Orchestrator>,
    threads: &devcroft_host::threads::ThreadManager,
    workspace: &str,
    conversation: &str,
    provider: &str,
) {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use devcroft_protocol::v1::{EnqueueWorkRequest, GetConversationRequest, WorkRequestStatus};
    use serde_json::{Value, json};
    use std::time::{Duration, Instant};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("followup.png");
    let png = STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=").unwrap();
    fs::write(&path, png).unwrap();
    let response = orchestrator
        .enqueue_work(EnqueueWorkRequest {
            workspace_id: workspace.into(),
            conversation_id: conversation.into(),
            provider_instance_id: provider.into(),
            model: "scripted".into(),
            command_id: format!("shot-{conversation}"),
            options_json: json!({"script_spec":{"chunks":[{"text":"Inspected.","delay_ms":1}]}})
                .to_string(),
            anchors_json: json!([{"kind":"file_attachment","path":path,"name":"followup.png"}])
                .to_string(),
            ..Default::default()
        })
        .await
        .unwrap();
    fs::remove_file(path).unwrap();
    let item = response.user_item.unwrap();
    let work = response.work_request.unwrap();
    assert!(item.content.is_empty() && work.prompt.is_empty());
    assert_eq!(item.anchors_json, work.anchors_json);
    let anchors: Value = serde_json::from_str(&item.anchors_json).unwrap();
    assert_eq!(anchors[0]["kind"], "media");
    assert!(anchors[0]["media_id"].as_str().unwrap().starts_with("med-"));
    let start = Instant::now();
    loop {
        let snap = threads
            .get_conversation(&GetConversationRequest {
                workspace_id: workspace.into(),
                conversation_id: conversation.into(),
                limit: 50,
                ..Default::default()
            })
            .unwrap();
        let status = snap
            .work_requests
            .iter()
            .find(|r| r.request_id == work.request_id)
            .unwrap()
            .status;
        if status == WorkRequestStatus::Completed as i32 {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "screenshot follow-up status {status}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
