use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Mutex,
};

use anyhow::Result;
use devcroft_next_protocol::v1::EventEnvelope;
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::{
    db::{
        apply_migration, lookup_receipt, open_sqlite, query_high_water_seq, replay_stream_events,
    },
    error::HostError,
};

const HOST_SCHEMA_V2: &str = include_str!("../../migrations/host_0002.sql");
const HOST_SCHEMA_V1: &str = include_str!("../../migrations/host_0001.sql");
const HOST_SCHEMA_V3: &str = include_str!("../../migrations/host_0003.sql");
const HOST_SCHEMA_V4: &str = include_str!("../../migrations/host_0004.sql");
const HOST_SCHEMA_V5: &str = include_str!("../../migrations/host_0005.sql");
const HOST_SCHEMA_V6: &str = include_str!("../../migrations/host_0006.sql");
const HOST_SCHEMA_V7: &str = include_str!("../../migrations/host_0007.sql");
const HOST_SCHEMA_V8: &str = include_str!("../../migrations/host_0008.sql");
const HOST_SCHEMA_V9: &str = include_str!("../../migrations/host_0009.sql");
const HOST_SCHEMA_V10: &str = include_str!("../../migrations/host_0010.sql");
const HOST_SCHEMA_V11: &str = include_str!("../../migrations/host_0011.sql");
const HOST_SCHEMA_V12: &str = include_str!("../../migrations/host_0012.sql");

#[derive(Debug, Clone)]
pub struct PendingWorkspaceDeletion {
    pub workspace_id: String,
    pub command_id: String,
    pub payload_hash: String,
}

pub struct HostDb {
    path: PathBuf,
    conn: Mutex<Connection>,
}

impl HostDb {
    pub fn open(data_root: &Path) -> Result<Self> {
        let path = data_root.join("host.db");
        let mut conn = open_sqlite(&path)?;
        apply_migration(&conn, 1, HOST_SCHEMA_V1)?;
        apply_migration(&conn, 2, HOST_SCHEMA_V2)?;
        let profile_directories_migrated = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM schema_migrations WHERE version = 3)",
            [],
            |row| row.get::<_, bool>(0),
        )?;
        if !profile_directories_migrated {
            conn.execute_batch(HOST_SCHEMA_V3)?;
            crate::profiles::migrate_profile_directories(&mut conn, data_root)?;
            apply_migration(&conn, 3, "")?;
        }
        conn.pragma_update(None, "foreign_keys", false)?;
        let tx = conn.transaction()?;
        apply_migration(&tx, 4, HOST_SCHEMA_V4)?;
        apply_migration(&tx, 5, HOST_SCHEMA_V5)?;
        apply_migration(&tx, 6, HOST_SCHEMA_V6)?;
        apply_migration(&tx, 7, HOST_SCHEMA_V7)?;
        apply_migration(&tx, 8, HOST_SCHEMA_V8)?;
        apply_migration(&tx, 9, HOST_SCHEMA_V9)?;
        apply_migration(&tx, 10, HOST_SCHEMA_V10)?;
        apply_migration(&tx, 11, HOST_SCHEMA_V11)?;
        apply_migration(&tx, 12, HOST_SCHEMA_V12)?;
        apply_migration(&tx, 13, include_str!("../../migrations/host_0013.sql"))?;
        apply_migration(&tx, 14, include_str!("../../migrations/host_0014.sql"))?;
        tx.commit()?;
        conn.pragma_update(None, "foreign_keys", true)?;
        crate::db::init_background_tasks(&conn)?;
        Ok(Self {
            path,
            conn: Mutex::new(conn),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn with_conn<F, T>(&self, f: F) -> Result<T, HostError>
    where
        F: FnOnce(&Connection) -> Result<T, HostError>,
    {
        let guard = self.conn.lock().expect("host.db lock");
        f(&guard)
    }

    pub fn with_tx<F, T>(&self, f: F) -> Result<T, HostError>
    where
        F: FnOnce(&Transaction<'_>) -> Result<T, HostError>,
    {
        let mut guard = self.conn.lock().expect("host.db lock");
        let tx = guard.transaction()?;
        let value = f(&tx)?;
        tx.commit()?;
        Ok(value)
    }

    /// Commits `f` and runs `post_commit` while still holding the `host.db` lock so live
    /// event broadcasts and publication handoffs serialize strictly in commit order.
    pub fn with_tx_post_commit<F, P, T>(&self, f: F, post_commit: P) -> Result<T, HostError>
    where
        F: FnOnce(&Transaction<'_>) -> Result<T, HostError>,
        P: FnOnce(&T) -> Result<(), HostError>,
    {
        let mut guard = self.conn.lock().expect("host.db lock");
        let tx = guard.transaction()?;
        let value = f(&tx)?;
        tx.commit()?;
        post_commit(&value)?;
        Ok(value)
    }

    pub fn lookup_receipt(
        &self,
        command_id: &str,
        command_kind: &str,
        payload_hash: &str,
    ) -> Result<Option<String>, HostError> {
        self.with_conn(|conn| lookup_receipt(conn, command_id, command_kind, payload_hash))
    }

    pub fn pending_workspace_deletion_ids(&self) -> Result<HashSet<String>, HostError> {
        self.with_conn(query_pending_workspace_deletion_ids)
    }

    pub fn committed_creation_workspace_ids(&self) -> Result<HashSet<String>, HostError> {
        self.with_conn(query_committed_creation_workspace_ids)
    }

    pub fn list_pending_workspace_deletions(
        &self,
    ) -> Result<Vec<PendingWorkspaceDeletion>, HostError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT workspace_id, command_id, payload_hash
                 FROM workspace_deletions
                 ORDER BY created_at_ms ASC",
            )?;
            let rows = stmt
                .query_map([], |row| {
                    Ok(PendingWorkspaceDeletion {
                        workspace_id: row.get(0)?,
                        command_id: row.get(1)?,
                        payload_hash: row.get(2)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
    }

    pub fn is_workspace_deleting(&self, workspace_id: &str) -> Result<bool, HostError> {
        self.with_conn(|conn| {
            let found: Option<i64> = conn
                .query_row(
                    "SELECT 1 FROM workspace_deletions WHERE workspace_id = ?1",
                    params![workspace_id],
                    |row| row.get(0),
                )
                .optional()?;
            Ok(found.is_some())
        })
    }

    pub fn clear_pending_workspace_deletion(&self, workspace_id: &str) -> Result<(), HostError> {
        self.with_tx(|tx| {
            tx.execute(
                "DELETE FROM workspace_deletions WHERE workspace_id = ?1",
                params![workspace_id],
            )?;
            Ok(())
        })
    }

    pub fn replay_events(
        &self,
        scope: &str,
        after_seq: i64,
    ) -> Result<(bool, Vec<EventEnvelope>), HostError> {
        self.with_conn(|conn| replay_stream_events(conn, scope, after_seq))
    }

    pub fn high_water_seq(&self) -> Result<i64, HostError> {
        self.with_conn(query_high_water_seq)
    }
}

pub fn query_pending_workspace_deletion_ids(
    conn: &Connection,
) -> Result<HashSet<String>, HostError> {
    let mut stmt = conn.prepare("SELECT workspace_id FROM workspace_deletions")?;
    let ids = stmt
        .query_map([], |row| row.get(0))?
        .collect::<Result<HashSet<String>, _>>()?;
    Ok(ids)
}

pub fn query_committed_creation_workspace_ids(
    conn: &Connection,
) -> Result<HashSet<String>, HostError> {
    let mut stmt = conn.prepare(
        "SELECT response_json
         FROM command_receipts
         WHERE command_kind = 'create_workspace'",
    )?;
    let mut rows = stmt.query([])?;
    let mut ids = HashSet::new();
    while let Some(row) = rows.next()? {
        let json: String = row.get(0)?;
        if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&json) {
            if let Some(ws_id) = parsed.get("workspace_id").and_then(|v| v.as_str()) {
                if !ws_id.is_empty() {
                    ids.insert(ws_id.to_owned());
                }
            }
        }
    }
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use std::{fs, os::unix::fs::DirBuilderExt};

    use super::*;

    #[test]
    fn managed_profile_directory_upgrade_preserves_state_and_can_resume() {
        let data = tempfile::tempdir().unwrap();
        let root = data.path();
        let old = root.join("profiles/prof-old/pi-codex/codex/.codex");
        let old_work = root.join("profiles/prof-work");
        for directory in [&old, &old_work] {
            fs::DirBuilder::new()
                .mode(0o700)
                .recursive(true)
                .create(directory)
                .unwrap();
        }
        fs::write(old.join("fixture-auth"), "existing state").unwrap();
        fs::write(old_work.join("fixture-settings"), "work settings").unwrap();
        let conn = open_sqlite(&root.join("host.db")).unwrap();
        apply_migration(&conn, 1, HOST_SCHEMA_V1).unwrap();
        apply_migration(&conn, 2, HOST_SCHEMA_V2).unwrap();
        conn.execute(
            "INSERT INTO profiles (profile_id, name, created_at_ms, updated_at_ms)
             VALUES ('prof-old', 'Personal', 0, 0), ('prof-work', 'Foo Bar', 1, 1)",
            [],
        )
        .unwrap();
        drop(conn);

        let new = root.join("profiles/personal/pi-codex/codex/.codex");
        let new_work = root.join("profiles/foo-bar");
        let upgraded = HostDb::open(root).unwrap();
        assert!(!old.exists());
        assert_eq!(
            fs::read_to_string(new.join("fixture-auth")).unwrap(),
            "existing state"
        );
        assert!(new_work.join("fixture-settings").is_file());
        // Recreate an interrupted upgrade with one saved directory still to move.
        fs::rename(&new_work, &old_work).unwrap();
        upgraded
            .with_conn(|conn| {
                conn.execute("DELETE FROM schema_migrations WHERE version = 3", [])?;
                Ok(())
            })
            .unwrap();
        drop(upgraded);

        let resumed = HostDb::open(root).unwrap();
        let directory = resumed
            .with_conn(|conn| {
                Ok(conn.query_row(
                    "SELECT directory_name FROM profile_directories WHERE profile_id = 'prof-old'",
                    [],
                    |row| row.get::<_, String>(0),
                )?)
            })
            .unwrap();
        assert_eq!(directory, "personal");
        assert!(new.join("fixture-auth").is_file());
        assert!(!old_work.exists());
        assert_eq!(
            fs::read_to_string(new_work.join("fixture-settings")).unwrap(),
            "work settings"
        );
        assert!(!root.join("profiles/personal-2").exists());
    }
}
