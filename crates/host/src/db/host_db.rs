use std::{
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use anyhow::Result;
use devcroft_protocol::v1::EventEnvelope;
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

struct ScopedConnection {
    conn: Connection,
    scope: super::Scope,
}

impl ScopedConnection {
    fn new(conn: Connection) -> Result<Self> {
        let scope = super::bind_scope(&conn, None)?;
        super::install_views(&conn)?;
        Ok(Self { conn, scope })
    }

    fn set_scope(&self, workspace: Option<&str>) {
        *self.scope.lock().expect("workspace scope") = workspace.map(str::to_owned);
    }
}

pub struct HostDb {
    path: PathBuf,
    conn: Mutex<ScopedConnection>,
    readers: [Mutex<ScopedConnection>; 2],
    next_reader: AtomicUsize,
}

impl HostDb {
    pub fn open(data_root: &Path) -> Result<Self> {
        let path = data_root.join("host.db");
        let mut conn = open_sqlite(&path)?;
        let tx = conn.transaction()?;
        if !tx.table_exists(None, "workspaces")? {
            tx.execute_batch(SCHEMA)?;
        }
        tx.execute_batch(include_str!("../../migrations/conversation_media.sql"))?;
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('sessions') WHERE name='pinned')",
            [],
            |r| r.get::<_, bool>(0),
        )? {
            tx.execute_batch("ALTER TABLE sessions ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;")?;
        }
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('work_requests') WHERE name='cancelled_while_queued')",
            [],
            |r| r.get::<_, bool>(0),
        )? {
            tx.execute_batch(
                "ALTER TABLE work_requests ADD COLUMN cancelled_while_queued INTEGER NOT NULL DEFAULT 0;",
            )?;
        }
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('workspaces') WHERE name='idle_compaction')",
            [], |r| r.get::<_, bool>(0),
        )? {
            tx.execute_batch("ALTER TABLE workspaces ADD COLUMN idle_compaction INTEGER NOT NULL DEFAULT 0;
                ALTER TABLE workspaces ADD COLUMN warm_compaction_tokens INTEGER NOT NULL DEFAULT 80000;
                ALTER TABLE pull_requests ADD COLUMN head_changed_at_ms INTEGER;
                CREATE TRIGGER pr_head_created AFTER INSERT ON pull_requests
                WHEN NEW.session_id IS NOT NULL
                BEGIN UPDATE pull_requests SET head_changed_at_ms = NEW.synced_at_ms WHERE pull_request_id = NEW.pull_request_id; END;
                CREATE TRIGGER pr_head_changed AFTER UPDATE OF head_oid ON pull_requests
                WHEN NEW.session_id IS NOT NULL AND NEW.head_oid <> OLD.head_oid
                BEGIN UPDATE pull_requests SET head_changed_at_ms = NEW.synced_at_ms WHERE pull_request_id = NEW.pull_request_id; END;")?;
        }
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('artifacts') WHERE name='topic')",
            [],
            |r| r.get::<_, bool>(0),
        )? {
            tx.execute_batch(
                "ALTER TABLE artifacts ADD COLUMN topic TEXT NOT NULL DEFAULT '';
                CREATE INDEX idx_artifacts_topic ON artifacts(workspace_id, topic);",
            )?;
        }
        // Older databases kept only the current title. Freeze that value for legacy revisions.
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('artifact_revisions') WHERE name='title')",
            [],
            |r| r.get::<_, bool>(0),
        )? {
            tx.execute_batch("ALTER TABLE artifact_revisions ADD COLUMN title TEXT;
                UPDATE artifact_revisions SET title = (SELECT title FROM artifacts a
                    WHERE a.artifact_id = artifact_revisions.artifact_id);")?;
        }
        tx.execute_batch("CREATE TABLE IF NOT EXISTS command_receipts (
            workspace_id TEXT NOT NULL DEFAULT (current_workspace()) REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
            command_id TEXT NOT NULL, fingerprint TEXT NOT NULL,
            artifact_id TEXT NOT NULL, rev INTEGER NOT NULL, artifact_snapshot BLOB NOT NULL,
            PRIMARY KEY (workspace_id, command_id),
            FOREIGN KEY (artifact_id, rev) REFERENCES artifact_revisions(artifact_id, rev) ON DELETE CASCADE
        );")?;
        tx.execute_batch("CREATE TABLE IF NOT EXISTS workspace_cleanup_policies (
            workspace_id TEXT PRIMARY KEY DEFAULT (current_workspace()) REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
            auto_archive_merged_prs INTEGER NOT NULL DEFAULT 0 CHECK (auto_archive_merged_prs IN (0, 1)),
            merged_pr_grace_hours INTEGER NOT NULL DEFAULT 24 CHECK (merged_pr_grace_hours >= 0),
            auto_archive_idle_enabled INTEGER NOT NULL DEFAULT 0 CHECK (auto_archive_idle_enabled IN (0, 1)),
            idle_days INTEGER NOT NULL DEFAULT 14 CHECK (idle_days >= 1),
            prune_stale_pr_checkouts_enabled INTEGER NOT NULL DEFAULT 1 CHECK (prune_stale_pr_checkouts_enabled IN (0, 1)),
            pr_checkout_idle_days INTEGER NOT NULL DEFAULT 14 CHECK (pr_checkout_idle_days >= 1),
            updated_at_ms INTEGER NOT NULL DEFAULT 0
        );")?;
        tx.execute_batch("CREATE TABLE IF NOT EXISTS task_images (
            workspace_id TEXT NOT NULL DEFAULT (current_workspace()) REFERENCES workspaces(workspace_id) ON DELETE CASCADE,
            name TEXT NOT NULL, mime_type TEXT NOT NULL, content BLOB NOT NULL,
            PRIMARY KEY (workspace_id, name)
        );")?;
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('tasks') WHERE name='completed_at_ms')",
            [],
            |r| r.get::<_, bool>(0),
        )? {
            // Older tasks only recorded their last update. Preserve that estimate across edits.
            tx.execute_batch(
                "ALTER TABLE tasks ADD COLUMN completed_at_ms INTEGER;
                 UPDATE tasks SET completed_at_ms = updated_at_ms WHERE status = 'done';",
            )?;
        }
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('session_tasks') WHERE name='implementation')",
            [],
            |r| r.get::<_, bool>(0),
        )? {
            // Session creation used the same timestamp for the session and its initial task links.
            tx.execute_batch(
                "ALTER TABLE session_tasks ADD COLUMN implementation INTEGER NOT NULL DEFAULT 0;
                 UPDATE session_tasks SET implementation = 1
                 WHERE created_at_ms = (SELECT created_at_ms FROM sessions
                                        WHERE session_id = session_tasks.session_id);",
            )?;
        }
        if !tx.table_exists(None, "checkout_sources")? {
            tx.execute_batch(include_str!("../../migrations/host_0002.sql"))?;
        }
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('native_sessions') WHERE name='last_scope_hash')",
            [],
            |r| r.get::<_, bool>(0),
        )? {
            tx.execute_batch(
                "ALTER TABLE native_sessions ADD COLUMN last_scope_hash TEXT NOT NULL DEFAULT '';
                 ALTER TABLE native_sessions ADD COLUMN last_tasks_hash TEXT NOT NULL DEFAULT '';",
            )?;
        }
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('native_sessions') WHERE name='observed_cache_ttl_ms')",
            [], |r| r.get::<_, bool>(0),
        )? {
            tx.execute_batch("ALTER TABLE native_sessions ADD COLUMN observed_cache_ttl_ms INTEGER;")?;
        }
        tx.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_open_pr_session ON pull_requests(session_id)
             WHERE state = 'open' AND session_id IS NOT NULL",
        )?;
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('work_requests') WHERE name='command_fingerprint')",
            [], |r| r.get::<_, bool>(0),
        )? {
            tx.execute_batch("ALTER TABLE work_requests ADD COLUMN command_fingerprint TEXT;")?;
        }
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('profiles') WHERE name='handoff_model')",
            [],
            |r| r.get::<_, bool>(0),
        )? {
            tx.execute_batch(
                "ALTER TABLE profiles ADD COLUMN handoff_model TEXT NOT NULL DEFAULT '';",
            )?;
            crate::profiles::import_handoff_models(&tx, data_root)?;
        }
        let upgrading_ring = !tx.table_exists(None, "stream_retention")?;
        tx.execute_batch(include_str!("../../migrations/host_0003.sql"))?;
        if upgrading_ring {
            // Before per-workspace retention only the global replay floor was known.
            tx.execute_batch(
                "INSERT INTO stream_retention(scope_key, pruned_through)
                 SELECT scope_key, floor FROM (
                     SELECT workspace_id AS scope_key FROM workspaces UNION ALL SELECT ''
                 ) CROSS JOIN (SELECT MIN(seq) - 1 AS floor FROM stream_events) WHERE floor > 0;",
            )?;
        }
        tx.commit()?;
        migrate_provider_instances_opencode(&mut conn)?;
        let conn = ScopedConnection::new(conn)?;
        let reader = || -> Result<_> {
            let read =
                Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            read.busy_timeout(std::time::Duration::from_secs(5))?;
            Ok(Mutex::new(ScopedConnection::new(read)?))
        };
        Ok(Self {
            readers: [reader()?, reader()?],
            next_reader: AtomicUsize::new(0),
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
        let first = self.next_reader.fetch_add(1, Ordering::Relaxed) % self.readers.len();
        let guard = self.readers[first..]
            .iter()
            .chain(&self.readers[..first])
            .find_map(|r| r.try_lock().ok())
            .unwrap_or_else(|| self.readers[first].lock().expect("read connection"));
        guard.set_scope(scope);
        // All queries in a snapshot must observe the same WAL revision, even when
        // a turn settles between reading its timeline and its attempt status.
        let snapshot = guard.conn.unchecked_transaction()?;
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
        guard.set_scope(scope);
        let tx = guard.conn.transaction()?;
        let result = f(&tx)?;
        tx.commit()?;
        drop(guard);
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

const PROVIDER_OBJECTS: &str = "
    CREATE INDEX IF NOT EXISTS idx_provider_instances_profile
        ON provider_instances(profile_id, created_at_ms);
    CREATE TRIGGER IF NOT EXISTS invalidate_provider_models
    AFTER UPDATE OF provider, config_json ON provider_instances
    WHEN OLD.provider <> NEW.provider OR OLD.config_json <> NEW.config_json
    BEGIN DELETE FROM provider_model_catalogs WHERE provider_instance_id = OLD.provider_instance_id; END;";

fn migrate_provider_instances_opencode(conn: &mut Connection) -> Result<()> {
    let table_sql: Option<String> = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'provider_instances'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    let Some(sql) = table_sql else {
        return Ok(());
    };
    if sql.contains("'opencode'") {
        conn.execute_batch(PROVIDER_OBJECTS)?;
        return Ok(());
    }
    conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
    let migrate_result = (|| -> Result<()> {
        let tx = conn.transaction()?;
        tx.execute_batch(
            "CREATE TABLE provider_instances_new (
                provider_instance_id TEXT PRIMARY KEY,
                profile_id TEXT NOT NULL REFERENCES profiles(profile_id) ON DELETE CASCADE,
                provider TEXT NOT NULL CHECK(provider IN ('codex', 'claude', 'antigravity', 'opencode', 'scripted')),
                display_name TEXT NOT NULL,
                default_model TEXT NOT NULL DEFAULT '',
                default_effort TEXT NOT NULL DEFAULT '',
                config_json TEXT NOT NULL DEFAULT '{}',
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            INSERT INTO provider_instances_new (
                provider_instance_id, profile_id, provider, display_name,
                default_model, default_effort, config_json, created_at_ms, updated_at_ms
            )
            SELECT
                provider_instance_id, profile_id, provider, display_name,
                default_model, default_effort, config_json, created_at_ms, updated_at_ms
            FROM provider_instances;
            DROP TABLE provider_instances;
            ALTER TABLE provider_instances_new RENAME TO provider_instances;",
        )?;
        tx.execute_batch(PROVIDER_OBJECTS)?;
        tx.commit()?;
        Ok(())
    })();
    conn.execute_batch("PRAGMA foreign_keys = ON;")?;
    migrate_result?;
    let mut fk_stmt = conn.prepare("PRAGMA foreign_key_check")?;
    let has_fk_violation = fk_stmt.exists([])?;
    anyhow::ensure!(
        !has_fk_violation,
        "foreign_key_check failed after migrating provider_instances for opencode"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upgrade_preserves_primary_checkout_identity_and_path() {
        let dir = tempfile::tempdir().unwrap();
        let conn = open_sqlite(&dir.path().join("host.db")).unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn.execute_batch("
            INSERT INTO profiles(profile_id,name,created_at_ms,updated_at_ms) VALUES ('p','P',1,1);
            INSERT INTO workspaces(workspace_id,profile_id,name,created_at_ms,updated_at_ms) VALUES ('w','p','W',1,1);
            INSERT INTO sessions(workspace_id,session_id,session_rel_path,created_at_ms,updated_at_ms)
                VALUES ('w','s','sessions/s',1,1);
            INSERT INTO workspace_repos(workspace_id,workspace_repo_id,repo_name,clone_url,discovery_rel_path,default_branch,created_at_ms)
                VALUES ('w','r','api','local','repos/api','main',1);
            INSERT INTO session_repos(workspace_id,session_id,workspace_repo_id,strategy,canonical_rel_path,branch_name,base_ref,base_oid,checkout_phase,updated_at_ms)
                VALUES ('w','s','r','cow_clone','sessions/s/repos/api','feat/one','main','abc','ready',1);
        ").unwrap();
        drop(HostDb::open(dir.path()).unwrap());
        let count: i64 = conn.query_row("SELECT count(*) FROM session_repos r JOIN checkout_sources c
            ON r.workspace_repo_id = c.checkout_id WHERE c.source_repo_id = 'r' AND c.checkout_id = 'r'
            AND r.canonical_rel_path = 'sessions/s/repos/api' AND r.branch_name = 'feat/one'", [], |r| r.get(0)).unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn upgrade_marks_only_initial_session_task_links_as_implementation() {
        let dir = tempfile::tempdir().unwrap();
        let conn = open_sqlite(&dir.path().join("host.db")).unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn.execute_batch("
            INSERT INTO profiles(profile_id,name,created_at_ms,updated_at_ms) VALUES ('p','P',1,1);
            INSERT INTO workspaces(workspace_id,profile_id,name,created_at_ms,updated_at_ms) VALUES ('w','p','W',1,1);
            INSERT INTO sessions(workspace_id,session_id,session_rel_path,created_at_ms,updated_at_ms)
                VALUES ('w','source','sessions/source',1,4), ('w','work','sessions/work',3,4);
            INSERT INTO tasks(workspace_id,task_id,task_number,title,created_at_ms,updated_at_ms)
                VALUES ('w','t',1,'Task',2,4);
            INSERT INTO session_tasks(workspace_id,session_id,task_id,created_at_ms)
                VALUES ('w','source','t',2), ('w','work','t',3);
        ").unwrap();
        drop(HostDb::open(dir.path()).unwrap());
        let ids: String = conn
            .query_row(
                "SELECT group_concat(session_id) FROM session_tasks WHERE implementation",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(ids, "work");
    }

    #[test]
    fn existing_sessions_start_unpinned_after_upgrade() {
        let dir = tempfile::tempdir().unwrap();
        let conn = open_sqlite(&dir.path().join("host.db")).unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn.execute_batch("
            ALTER TABLE sessions DROP COLUMN pinned;
            INSERT INTO profiles(profile_id,name,created_at_ms,updated_at_ms) VALUES ('p','P',1,1);
            INSERT INTO workspaces(workspace_id,profile_id,name,created_at_ms,updated_at_ms) VALUES ('w','p','W',1,1);
            INSERT INTO sessions(workspace_id,session_id,session_rel_path,created_at_ms,updated_at_ms)
                VALUES ('w','s','sessions/s',1,1);
        ").unwrap();
        drop(HostDb::open(dir.path()).unwrap());
        let pinned: bool = conn
            .query_row("SELECT pinned FROM sessions", [], |row| row.get(0))
            .unwrap();
        assert!(!pinned);
    }

    #[test]
    fn freezes_artifact_titles_during_upgrade() {
        let dir = tempfile::tempdir().unwrap();
        let conn = open_sqlite(&dir.path().join("host.db")).unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn.execute_batch("
            INSERT INTO profiles(profile_id,name,created_at_ms,updated_at_ms) VALUES ('p','P',1,1);
            INSERT INTO workspaces(workspace_id,profile_id,name,created_at_ms,updated_at_ms) VALUES ('w','p','W',1,1);
            INSERT INTO artifacts(workspace_id,artifact_id,title,mime_type,created_at_ms,updated_at_ms)
                VALUES ('w','a','Original','text/html',1,1);
            INSERT INTO artifact_revisions(workspace_id,artifact_id,rev,storage_rel_path,created_at_ms)
                VALUES ('w','a',1,'body',1);
        ").unwrap();
        drop(HostDb::open(dir.path()).unwrap());
        conn.execute("UPDATE artifacts SET title='Edited'", [])
            .unwrap();
        drop(HostDb::open(dir.path()).unwrap());
        let title: String = conn
            .query_row("SELECT title FROM artifact_revisions", [], |row| row.get(0))
            .unwrap();
        assert_eq!(title, "Original");
    }

    #[test]
    fn migrates_legacy_provider_instances_check_constraint_for_opencode() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("host.db");
        {
            let conn = open_sqlite(&db_path).unwrap();
            let legacy_schema = SCHEMA.replace(
                "'codex', 'claude', 'antigravity', 'opencode', 'scripted'",
                "'codex', 'claude', 'antigravity', 'scripted'",
            );
            conn.execute_batch(&legacy_schema).unwrap();
            conn.execute(
                "INSERT INTO profiles(profile_id, name, created_at_ms, updated_at_ms)
                 VALUES ('p1', 'Personal', 1, 1)",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO provider_instances(
                    provider_instance_id, profile_id, provider, display_name,
                    created_at_ms, updated_at_ms
                 ) VALUES ('pi-1', 'p1', 'codex', 'Codex', 1, 1)",
                [],
            )
            .unwrap();
            assert!(
                conn.execute(
                    "INSERT INTO provider_instances(
                        provider_instance_id, profile_id, provider, display_name,
                        created_at_ms, updated_at_ms
                     ) VALUES ('pi-oc', 'p1', 'opencode', 'OpenCode', 1, 1)",
                    [],
                )
                .is_err()
            );
        }

        let db = HostDb::open(dir.path()).unwrap();
        db.with_tx(|tx| {
            tx.execute(
                "INSERT INTO provider_instances(
                    provider_instance_id, profile_id, provider, display_name,
                    created_at_ms, updated_at_ms
                 ) VALUES ('pi-oc', 'p1', 'opencode', 'OpenCode', 1, 1)",
                [],
            )?;
            Ok(())
        })
        .unwrap();
        let count: i64 = db
            .with_conn(|conn| {
                Ok(conn.query_row("SELECT COUNT(*) FROM provider_instances", [], |r| r.get(0))?)
            })
            .unwrap();
        assert_eq!(count, 2);
        let check_objects = |db: &HostDb| {
            db.with_tx(|tx| {
                let index: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM pragma_index_list('provider_instances') WHERE name='idx_provider_instances_profile')", [], |r| r.get(0))?;
                assert!(index);
                tx.execute_batch("INSERT INTO provider_model_catalogs VALUES ('pi-1',1,'[]',1,'','',1,0);
                    UPDATE provider_instances SET config_json = config_json || ' ' WHERE provider_instance_id='pi-1';")?;
                assert_eq!(tx.query_row("SELECT COUNT(*) FROM provider_model_catalogs", [], |r| r.get::<_,i64>(0))?,0);
                Ok(())
            }).unwrap();
        };
        check_objects(&db);
        db.with_tx(|tx| {
            tx.execute_batch("DROP INDEX idx_provider_instances_profile; DROP TRIGGER invalidate_provider_models;")?;
            Ok(())
        }).unwrap();
        drop(db);
        check_objects(&HostDb::open(dir.path()).unwrap());
    }

    #[test]
    fn post_commit_releases_writer_and_readers_keep_connection_local_scope() {
        let dir = tempfile::tempdir().unwrap();
        let db = HostDb::open(dir.path()).unwrap();
        db.with_tx_post_commit(
            |_| Ok(()),
            |_| {
                assert!(db.conn.try_lock().is_ok());
                db.with_tx(|_| Ok(()))
            },
        )
        .unwrap();
        for expected in [Some("a"), Some("b"), None, Some("c"), Some("d"), None] {
            db.read(expected, |conn| {
                assert_eq!(
                    conn.query_row("PRAGMA busy_timeout", [], |row| row.get::<_, i64>(0))?,
                    5000
                );
                assert_eq!(
                    conn.query_row("SELECT current_workspace()", [], |row| row
                        .get::<_, Option<String>>(0))?
                        .as_deref(),
                    expected
                );
                Ok(())
            })
            .unwrap();
        }
    }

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
