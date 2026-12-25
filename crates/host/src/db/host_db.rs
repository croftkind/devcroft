use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

use anyhow::Result;
use devcroft_next_protocol::v1::EventEnvelope;
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::{
    db::{open_sqlite, query_high_water_seq, replay_stream_events},
    error::HostError,
};

const SCHEMA: &str = include_str!("../../migrations/host_0001.sql");

#[derive(Debug, Clone)]
pub struct PendingWorkspaceDeletion {
    pub workspace_id: String,
}

pub struct HostDb {
    path: PathBuf,
    conn: Mutex<Connection>,
    readers: [Mutex<Connection>; 2],
}

impl HostDb {
    pub fn open(data_root: &Path) -> Result<Self> {
        let path = data_root.join("host.db");
        let mut conn = open_sqlite(&path)?;
        let tx = conn.transaction()?;
        if !tx.table_exists(None, "workspaces")? {
            tx.execute_batch(SCHEMA)?;
        }
        tx.commit()?;
        super::configure_scope(&conn, None)?;
        let reader = || -> Result<_> {
            let read =
                Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            super::configure_scope(&read, None)?;
            Ok(Mutex::new(read))
        };
        Ok(Self {
            readers: [reader()?, reader()?],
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
        self.read(None, f)
    }
    pub(super) fn read<T>(
        &self,
        scope: Option<&str>,
        f: impl FnOnce(&Connection) -> Result<T, HostError>,
    ) -> Result<T, HostError> {
        let guard = self
            .readers
            .iter()
            .find_map(|r| r.try_lock().ok())
            .unwrap_or_else(|| self.readers[0].lock().expect("read connection"));
        super::set_scope(&guard, scope)?;
        // All queries in a snapshot must observe the same WAL revision, even when
        // a turn settles between reading its timeline and its attempt status.
        let snapshot = guard.unchecked_transaction()?;
        let result = f(&snapshot)?;
        snapshot.commit()?;
        Ok(result)
    }
    pub fn with_tx<T>(
        &self,
        f: impl FnOnce(&Transaction<'_>) -> Result<T, HostError>,
    ) -> Result<T, HostError> {
        self.write(None, f, |_| Ok(()))
    }
    pub fn with_tx_post_commit<T>(
        &self,
        f: impl FnOnce(&Transaction<'_>) -> Result<T, HostError>,
        post: impl FnOnce(&T) -> Result<(), HostError>,
    ) -> Result<T, HostError> {
        self.write(None, f, post)
    }
    pub(super) fn write<T>(
        &self,
        scope: Option<&str>,
        f: impl FnOnce(&Transaction<'_>) -> Result<T, HostError>,
        post: impl FnOnce(&T) -> Result<(), HostError>,
    ) -> Result<T, HostError> {
        let mut guard = self.conn.lock().expect("host.db writer");
        super::set_scope(&guard, scope)?;
        let tx = guard.transaction()?;
        let result = f(&tx)?;
        tx.commit()?;
        post(&result)?;
        Ok(result)
    }

    pub fn workspace_exists(&self, id: &str) -> Result<bool, HostError> {
        self.with_conn(|conn| {
            Ok(conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM workspaces WHERE workspace_id=?1
                 AND NOT EXISTS (SELECT 1 FROM workspace_deletions WHERE workspace_id=?1))",
                [id],
                |row| row.get(0),
            )?)
        })
    }

    pub fn list_pending_workspace_deletions(
        &self,
    ) -> Result<Vec<PendingWorkspaceDeletion>, HostError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT workspace_id
                 FROM workspace_deletions
                 ORDER BY created_at_ms ASC",
            )?;
            let rows = stmt
                .query_map([], |row| {
                    Ok(PendingWorkspaceDeletion {
                        workspace_id: row.get(0)?,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_snapshot_stays_consistent_across_a_writer_commit() {
        let dir = tempfile::tempdir().unwrap();
        let db = HostDb::open(dir.path()).unwrap();
        let count = |conn: &Connection| -> Result<i64, HostError> {
            Ok(conn.query_row("SELECT COUNT(*) FROM profiles", [], |row| row.get(0))?)
        };
        db.with_conn(|reader| {
            assert_eq!(count(reader)?, 0);
            db.with_tx(|tx| {
                tx.execute(
                    "INSERT INTO profiles(profile_id, name, created_at_ms, updated_at_ms)
                     VALUES ('p', 'Profile', 1, 1)",
                    [],
                )?;
                Ok(())
            })?;
            assert_eq!(count(reader)?, 0);
            Ok(())
        })
        .unwrap();
        assert_eq!(db.with_conn(count).unwrap(), 1);
    }
}
