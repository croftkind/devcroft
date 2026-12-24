use std::{collections::HashMap, fs, path::Path};

use devcroft_next_protocol::v1::{WikiEntry, WikiEntrySummary};
use rusqlite::{Connection, ErrorCode, params};

use crate::error::HostError;

use super::{document, metadata};

const INDEX_NAME: &str = ".devcroft-wiki.db";
const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS wiki_entries (
    slug TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    tags TEXT NOT NULL,
    sha256 TEXT NOT NULL
);
CREATE VIRTUAL TABLE IF NOT EXISTS wiki_fts USING fts5(slug UNINDEXED, title, tags, markdown);
CREATE TABLE IF NOT EXISTS wiki_links (
    source TEXT NOT NULL,
    target TEXT NOT NULL,
    PRIMARY KEY (source, target)
);
CREATE INDEX IF NOT EXISTS wiki_links_target ON wiki_links(target);
CREATE TABLE IF NOT EXISTS wiki_meta (schema_version INTEGER NOT NULL);
INSERT INTO wiki_meta SELECT 1 WHERE NOT EXISTS (SELECT 1 FROM wiki_meta);
";

pub(super) fn sync_existing(
    connection: &mut Connection,
    entries: &[WikiEntry],
) -> Result<(), HostError> {
    sync_entries(connection, entries)
}

pub(super) fn synchronized(root: &Path, entries: &[WikiEntry]) -> Result<Connection, HostError> {
    let path = root.join(INDEX_NAME);
    let open = || -> Result<Connection, HostError> {
        check_files(root)?;
        let mut connection = Connection::open(&path)?;
        connection.execute_batch(SCHEMA)?;
        sync_entries(&mut connection, entries)?;
        Ok(connection)
    };
    match open() {
        Err(HostError::Internal(error))
            if error
                .downcast_ref::<rusqlite::Error>()
                .is_some_and(|error| {
                    matches!(error, rusqlite::Error::SqliteFailure(inner, _)
                    if matches!(inner.code, ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase))
                }) =>
        {
            for suffix in ["", "-journal", "-wal", "-shm"] {
                let file = root.join(format!("{INDEX_NAME}{suffix}"));
                if metadata(&file)?.is_some() {
                    fs::remove_file(file)?;
                }
            }
            open()
        }
        result => result,
    }
}

fn check_files(root: &Path) -> Result<(), HostError> {
    for suffix in ["", "-journal", "-wal", "-shm"] {
        let path = root.join(format!("{INDEX_NAME}{suffix}"));
        if metadata(&path)?.is_some_and(|meta| !meta.is_file()) {
            return Err(HostError::FailedPrecondition(format!(
                "Wiki index path is not a regular file: {}",
                path.display()
            )));
        }
    }
    Ok(())
}

fn sync_entries(connection: &mut Connection, entries: &[WikiEntry]) -> Result<(), HostError> {
    let tx = connection.transaction()?;
    let mut stored: HashMap<String, String> = {
        let mut stmt = tx.prepare("SELECT slug, sha256 FROM wiki_entries")?;
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?
    };

    for entry in entries {
        let summary = entry.summary.as_ref().expect("inspected entry summary");
        let slug = summary.slug.as_str();
        if stored.remove(slug).as_ref() == Some(&entry.content_sha256) {
            continue;
        }
        let tags = serde_json::to_string(&summary.tags)?;
        tx.execute(
            "INSERT OR REPLACE INTO wiki_entries (slug, title, tags, sha256) VALUES (?1, ?2, ?3, ?4)",
            params![slug, summary.title, tags, entry.content_sha256],
        )?;
        tx.execute("DELETE FROM wiki_fts WHERE slug = ?1", [slug])?;
        tx.execute(
            "INSERT INTO wiki_fts VALUES (?1, ?2, ?3, ?4)",
            params![slug, summary.title, summary.tags.join(" "), entry.markdown],
        )?;
        tx.execute("DELETE FROM wiki_links WHERE source = ?1", [slug])?;
        for target in document::links(&entry.markdown) {
            tx.execute(
                "INSERT INTO wiki_links VALUES (?1, ?2)",
                params![slug, target],
            )?;
        }
    }
    for slug in stored.keys() {
        tx.execute("DELETE FROM wiki_entries WHERE slug = ?1", [slug])?;
        tx.execute("DELETE FROM wiki_fts WHERE slug = ?1", [slug])?;
        tx.execute("DELETE FROM wiki_links WHERE source = ?1", [slug])?;
    }
    tx.commit()?;
    Ok(())
}

pub(super) fn summaries(
    connection: &Connection,
    query: &str,
    tag: &str,
    limit: u32,
) -> Result<Vec<WikiEntrySummary>, HostError> {
    if query.len() > 1024 {
        return Err(HostError::InvalidArgument(
            "Wiki search is limited to 1024 bytes.".into(),
        ));
    }
    let term = query
        .split_whitespace()
        .filter(|part| part.chars().any(char::is_alphanumeric))
        .map(|part| format!("\"{}\"*", part.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" ");
    if !query.trim().is_empty() && term.is_empty() {
        return Ok(Vec::new());
    }
    let tag = tag.trim().to_lowercase();
    let (sql, limit) = if term.is_empty() {
        (
            "SELECT w.slug, w.title, w.tags FROM wiki_entries w
             WHERE (?2 = '' OR EXISTS (SELECT 1 FROM json_each(w.tags) WHERE lower(value) = ?2))
             ORDER BY w.slug COLLATE NOCASE, w.slug LIMIT ?3",
            if limit == 0 { -1 } else { i64::from(limit) },
        )
    } else {
        (
            "SELECT w.slug, w.title, w.tags FROM wiki_fts
             JOIN wiki_entries w ON w.slug = wiki_fts.slug
             WHERE wiki_fts MATCH ?1
               AND (?2 = '' OR EXISTS (SELECT 1 FROM json_each(w.tags) WHERE lower(value) = ?2))
             ORDER BY rank, w.slug LIMIT ?3",
            i64::from(if limit == 0 { 50 } else { limit.min(200) }),
        )
    };
    let mut stmt = connection.prepare(sql)?;
    let rows = stmt.query_map(params![term, tag, limit], summary_row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub(super) fn backlinks(
    connection: &Connection,
    slug: &str,
) -> Result<Vec<WikiEntrySummary>, HostError> {
    let mut stmt = connection.prepare(
        "SELECT w.slug, w.title, w.tags FROM wiki_links l
         JOIN wiki_entries w ON w.slug = l.source
         WHERE l.target = ?1 ORDER BY w.slug COLLATE NOCASE, w.slug",
    )?;
    let rows = stmt.query_map([slug], summary_row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn summary_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<WikiEntrySummary> {
    let tags: String = row.get(2)?;
    let tags = serde_json::from_str(&tags).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, Box::new(error))
    })?;
    Ok(WikiEntrySummary {
        slug: row.get(0)?,
        title: row.get(1)?,
        tags,
    })
}
