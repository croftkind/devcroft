use std::{fs, path::Path};

use devcroft_next_host::db::WorkspaceDb;
use devcroft_next_protocol::v1::CheckoutRepoSpec;

/// Earlier turns are irrelevant to these recovery, editor, and provider tests.
/// Start with an idle main conversation and use the checkout API for its repos.
pub fn seed_idle_session(
    workspace_dir: &Path,
    workspace_id: &str,
    session_id: &str,
    title: &str,
) -> Vec<CheckoutRepoSpec> {
    let host =
        devcroft_next_host::db::HostDb::open(workspace_dir.parent().unwrap().parent().unwrap())
            .unwrap();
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
