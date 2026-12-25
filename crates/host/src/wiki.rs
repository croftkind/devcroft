mod document;
mod git;
mod index;
pub(crate) mod service;

use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use devcroft_next_protocol::v1::{
    DeleteWikiEntryRequest, EventEnvelope, InspectWikiDraftRequest, RevertWikiEntryRequest,
    UpsertWikiEntryRequest, WikiEntry, WikiEntryDiff, WikiEntrySummary, WikiEntryVersion,
    WikiImage, WikiMutationResponse,
};
use serde_json::json;

use crate::{
    db::EventBus,
    error::{HostError, hash_payload},
};

pub(crate) const WIKI_SCOPE: &str = "wiki";
const MAX_IMAGE_BYTES: usize = 2 * 1024 * 1024;

pub struct WikiManager {
    root: PathBuf,
    wiki_write_lock: Mutex<WikiIndexState>,
    pub(crate) events: Arc<EventBus>,
}

#[derive(Default)]
struct WikiIndexState {
    conn: Option<rusqlite::Connection>,
    fingerprint: Vec<(PathBuf, u64, Option<std::time::SystemTime>)>,
}

pub(crate) enum WikiWriteError {
    Conflict(Option<Box<WikiEntry>>),
    Host(HostError),
}

impl From<HostError> for WikiWriteError {
    fn from(error: HostError) -> Self {
        Self::Host(error)
    }
}

#[derive(Default)]
pub(crate) struct WikiAgent {
    pub provider: String,
    pub workspace_id: String,
    pub session_id: String,
    pub conversation_id: String,
    pub attempt_id: String,
}

enum Author<'a> {
    Human,
    Agent(&'a WikiAgent),
    External,
}

impl Author<'_> {
    fn trailers(&self) -> String {
        match self {
            Self::Human => "Devcroft-Author-Kind: human".into(),
            Self::External => "Devcroft-Author-Kind: external".into(),
            Self::Agent(agent) => {
                let mut trailers = "Devcroft-Author-Kind: agent".to_owned();
                for (key, value) in [
                    ("Devcroft-Provider", &agent.provider),
                    ("Devcroft-Workspace-Id", &agent.workspace_id),
                    ("Devcroft-Session-Id", &agent.session_id),
                    ("Devcroft-Conversation-Id", &agent.conversation_id),
                    ("Devcroft-Attempt-Id", &agent.attempt_id),
                ] {
                    if !value.is_empty() {
                        trailers.push_str(&format!("\n{key}: {value}"));
                    }
                }
                trailers
            }
        }
    }
}

enum Change {
    Upsert(String),
    Delete,
    Revert { oid: String, undo: bool },
}

impl WikiManager {
    pub fn new(root: PathBuf, events: Arc<EventBus>) -> Arc<Self> {
        Arc::new(Self {
            root,
            events,
            wiki_write_lock: Mutex::new(WikiIndexState::default()),
        })
    }

    fn open(&self) -> Result<std::sync::MutexGuard<'_, WikiIndexState>, HostError> {
        let guard = self.wiki_write_lock.lock().expect("wiki write lock");
        ensure_directory(&self.root)?;
        ensure_directory(&self.root.join("entries"))?;
        git::ensure_repository(&self.root)?;
        Ok(guard)
    }

    fn with_fresh_index<R>(
        &self,
        state: &mut WikiIndexState,
        f: impl FnOnce(&rusqlite::Connection) -> Result<R, HostError>,
    ) -> Result<R, HostError> {
        let mut fingerprint = Vec::new();
        fingerprint_entries(&self.root.join("entries"), &mut fingerprint)?;
        fingerprint.sort_by(|a, b| a.0.cmp(&b.0));

        if state.conn.is_some() && state.fingerprint == fingerprint {
            let conn = state.conn.as_ref().expect("checked conn");
            return f(conn);
        }

        let mut entries = Vec::new();
        scan(&self.root.join("entries"), "", &mut entries)?;
        if let Some(conn) = state.conn.as_mut() {
            if index::sync_existing(conn, &entries).is_ok() {
                state.fingerprint = fingerprint;
                return f(conn);
            }
            state.conn = None;
        }
        let conn = index::synchronized(&self.root, &entries)?;
        state.fingerprint = fingerprint;
        state.conn = Some(conn);
        f(state.conn.as_ref().expect("opened conn"))
    }

    pub fn list(&self, tag: &str) -> Result<Vec<WikiEntrySummary>, HostError> {
        let mut state = self.open()?;
        self.with_fresh_index(&mut state, |conn| index::summaries(conn, "", tag, 0))
    }

    pub fn search(
        &self,
        query: &str,
        tag: &str,
        limit: u32,
    ) -> Result<Vec<WikiEntrySummary>, HostError> {
        let mut state = self.open()?;
        self.with_fresh_index(&mut state, |conn| {
            index::summaries(
                conn,
                query,
                tag,
                if limit == 0 { 50 } else { limit.min(200) },
            )
        })
    }

    fn entry(&self, path: &Path, slug: &str) -> Result<Option<WikiEntry>, HostError> {
        let Some(bytes) = regular_file(path, document::MAX_SOURCE_BYTES)? else {
            return Ok(None);
        };
        Ok(Some(document::inspect(slug, markdown(bytes)?)))
    }

    pub fn get(&self, slug: &str) -> Result<WikiEntry, HostError> {
        validate_slug(slug)?;
        let mut state = self.open()?;
        let entry = self
            .entry(&self.entry_path(slug, false)?, slug)?
            .ok_or_else(|| HostError::NotFound(format!("Wiki entry '{slug}' does not exist.")))?;
        self.with_fresh_index(&mut state, |conn| self.with_backlinks(entry, conn))
    }

    pub(crate) fn inspect(req: InspectWikiDraftRequest) -> Result<WikiEntry, HostError> {
        validate_slug(&req.slug)?;
        document::validate_source(&req.source)?;
        match req.draft {
            Some(draft) => document::compose(&req.slug, req.source, draft),
            None => Ok(document::inspect(&req.slug, req.source)),
        }
    }

    fn with_backlinks(
        &self,
        mut entry: WikiEntry,
        connection: &rusqlite::Connection,
    ) -> Result<WikiEntry, HostError> {
        let slug = &entry
            .summary
            .as_ref()
            .expect("inspected entry summary")
            .slug;
        entry.backlinks = index::backlinks(connection, slug)?;
        Ok(entry)
    }

    pub(crate) fn upsert(
        &self,
        req: UpsertWikiEntryRequest,
    ) -> Result<WikiMutationResponse, WikiWriteError> {
        self.write(
            &req.command_id,
            &req.slug,
            Some(&req.expected_content_sha256),
            Author::Human,
            Change::Upsert(req.source),
        )
    }

    pub(crate) fn delete(
        &self,
        req: DeleteWikiEntryRequest,
    ) -> Result<WikiMutationResponse, WikiWriteError> {
        self.write(
            &req.command_id,
            &req.slug,
            Some(&req.expected_content_sha256),
            Author::Human,
            Change::Delete,
        )
    }

    pub(crate) fn revert(
        &self,
        req: RevertWikiEntryRequest,
    ) -> Result<WikiMutationResponse, WikiWriteError> {
        self.write(
            &req.command_id,
            &req.slug,
            Some(&req.expected_content_sha256),
            Author::Human,
            Change::Revert {
                oid: req.commit_oid,
                undo: req.undo_change,
            },
        )
    }

    pub(crate) fn agent_write(
        &self,
        command_id: &str,
        slug: &str,
        source: Option<String>,
        agent: &WikiAgent,
    ) -> Result<WikiMutationResponse, WikiWriteError> {
        self.write(
            command_id,
            slug,
            None,
            Author::Agent(agent),
            source.map_or(Change::Delete, Change::Upsert),
        )
    }

    fn write(
        &self,
        command_id: &str,
        slug: &str,
        expected: Option<&str>,
        author: Author<'_>,
        change: Change,
    ) -> Result<WikiMutationResponse, WikiWriteError> {
        validate_slug(slug)?;
        validate_command_id(command_id)?;
        if let Change::Upsert(source) = &change {
            document::validate_source(source)?;
        }
        let payload = match &change {
            Change::Upsert(source) => json!(["upsert", source]),
            Change::Delete => json!(["delete"]),
            Change::Revert { oid, undo } => json!(["revert", oid, undo]),
        };
        let author_trailers = author.trailers();
        let hash = hash_payload(&json!([slug, expected, author_trailers, payload]));
        let mut state = self.open()?;
        let relative = format!("entries/{slug}.md");
        if let Some(commit) = git::find_command(&self.root, command_id)? {
            if commit.trailer("Devcroft-Payload-Sha256") != hash {
                return Err(HostError::CommandConflict(
                    "Wiki command ID was already used for a different change.".into(),
                )
                .into());
            }
            let entry = git::blob(&self.root, &commit.oid, &relative)?
                .map(markdown)
                .transpose()?
                .map(|source| document::inspect(slug, source));
            return Ok(self.response(&mut state, commit.oid, entry, true));
        }

        let mut path = self.entry_path(slug, false)?;
        let current = self.entry(&path, slug)?;
        if let Some(expected) = expected {
            let actual = current
                .as_ref()
                .map_or("", |entry| entry.content_sha256.as_str());
            if actual != expected {
                return Err(WikiWriteError::Conflict(current.map(Box::new)));
            }
        }

        let (next, reverts) = match change {
            Change::Upsert(source) => (Some(source), None),
            Change::Delete => {
                if current.is_none() {
                    return Err(HostError::NotFound(format!(
                        "Wiki entry '{slug}' does not exist."
                    ))
                    .into());
                }
                (None, None)
            }
            Change::Revert { oid, undo } => {
                let oid = git::require_entry_commit(&self.root, &relative, &oid)?;
                let blob = if undo {
                    git::parent_blob(&self.root, &oid, &relative)?
                } else {
                    git::blob(&self.root, &oid, &relative)?
                };
                let source = blob.map(markdown).transpose()?;
                if current.is_none() && source.is_none() {
                    return Err(HostError::FailedPrecondition(
                        "This Wiki entry is already deleted.".into(),
                    )
                    .into());
                }
                (source, Some(oid))
            }
        };

        let existing = current.as_ref().map(|entry| entry.source.as_bytes());
        if matches!(author, Author::Agent(_))
            && git::blob(&self.root, "HEAD", &relative)?.as_deref() != existing
        {
            let snapshot = format!(
                "Capture external edit to {slug}\n\n{}",
                Author::External.trailers()
            );
            git::commit(&self.root, &relative, current.is_some(), &snapshot)?;
            self.publish(slug);
        }

        let tracked = git::is_tracked(&self.root, &relative)?;
        if next.is_some() {
            path = self.entry_path(slug, true)?;
        }
        if current.as_ref().map(|entry| &entry.source) != next.as_ref() {
            replace_file(&path, next.as_deref().map(str::as_bytes))?;
        }
        let action = if reverts.is_some() {
            "Revert"
        } else if next.is_some() {
            "Save"
        } else {
            "Delete"
        };
        let mut message = format!(
            "{action} Wiki entry {slug}\n\n{author_trailers}\nDevcroft-Command-Id: {command_id}\nDevcroft-Payload-Sha256: {hash}"
        );
        if let Some(oid) = reverts {
            message.push_str(&format!("\nDevcroft-Reverts: {oid}"));
        }
        let oid = match git::commit(&self.root, &relative, next.is_some(), &message) {
            Ok(oid) => oid,
            Err(error) => {
                // Preserve any external edit that arrived after our replacement.
                if self.entry_path(slug, false).is_ok()
                    && let Ok(disk_entry) = self.entry(&path, slug)
                    && disk_entry.as_ref().map(|entry| &entry.source) == next.as_ref()
                {
                    let _ = replace_file(&path, existing);
                }
                if !tracked {
                    git::restore_untracked_index(&self.root, &relative);
                }
                return Err(error.into());
            }
        };
        self.publish(slug);
        Ok(self.response(
            &mut state,
            oid,
            next.map(|source| document::inspect(slug, source)),
            false,
        ))
    }

    fn response(
        &self,
        state: &mut WikiIndexState,
        oid: String,
        mut entry: Option<WikiEntry>,
        deduplicated: bool,
    ) -> WikiMutationResponse {
        let index_res = self.with_fresh_index(state, |index| {
            if let Some(entry) = &mut entry {
                let slug = &entry
                    .summary
                    .as_ref()
                    .expect("inspected entry summary")
                    .slug;
                if let Ok(backlinks) = index::backlinks(index, slug) {
                    entry.backlinks = backlinks;
                }
            }
            Ok(())
        });
        if let Err(error) = index_res {
            eprintln!("Refresh derived Wiki index: {error}");
        }
        WikiMutationResponse {
            commit_oid: oid,
            deduplicated,
            entry,
        }
    }

    fn publish(&self, slug: &str) {
        self.events.publish_host(EventEnvelope {
            scope: WIKI_SCOPE.into(),
            kind: "wiki_entry_changed".into(),
            payload_json: json!({ "slug": slug }).to_string(),
            ..Default::default()
        });
    }

    fn entry_path(&self, slug: &str, create_folders: bool) -> Result<PathBuf, HostError> {
        let mut current = self.root.join("entries");
        let (folders, name) = slug.rsplit_once('/').unwrap_or(("", slug));
        for folder in folders.split('/').filter(|part| !part.is_empty()) {
            current = checked_child(&current, folder)?;
            if create_folders {
                ensure_directory(&current)?;
            } else if metadata(&current)?.is_some_and(|meta| !meta.is_dir()) {
                return Err(HostError::FailedPrecondition(
                    "A Wiki folder path is not a directory.".into(),
                ));
            }
        }
        checked_child(&current, &format!("{name}.md"))
    }

    pub(crate) fn history(&self, slug: &str) -> Result<Vec<WikiEntryVersion>, HostError> {
        validate_slug(slug)?;
        let _guard = self.open()?;
        let relative = format!("entries/{slug}.md");
        git::history(&self.root, &relative)?
            .into_iter()
            .map(|commit| {
                let change = if git::blob(&self.root, &commit.oid, &relative)?.is_none() {
                    "deleted"
                } else if git::parent_blob(&self.root, &commit.oid, &relative)?.is_none() {
                    "created"
                } else {
                    "edited"
                };
                let author = commit.trailer("Devcroft-Author-Kind");
                Ok(WikiEntryVersion {
                    commit_oid: commit.oid.clone(),
                    committed_at_ms: commit.time_ms,
                    change: change.into(),
                    author_kind: if author.is_empty() {
                        "external".into()
                    } else {
                        author.into()
                    },
                    provider: commit.trailer("Devcroft-Provider").into(),
                    workspace_id: commit.trailer("Devcroft-Workspace-Id").into(),
                    session_id: commit.trailer("Devcroft-Session-Id").into(),
                    conversation_id: commit.trailer("Devcroft-Conversation-Id").into(),
                    attempt_id: commit.trailer("Devcroft-Attempt-Id").into(),
                    reverts_oid: commit.trailer("Devcroft-Reverts").into(),
                })
            })
            .collect()
    }

    pub(crate) fn diff(&self, slug: &str, oid: &str) -> Result<WikiEntryDiff, HostError> {
        validate_slug(slug)?;
        let _guard = self.open()?;
        let relative = format!("entries/{slug}.md");
        let oid = git::require_entry_commit(&self.root, &relative, oid)?;
        let old = git::parent_blob(&self.root, &oid, &relative)?;
        Ok(WikiEntryDiff {
            old_source: markdown(old.unwrap_or_default())?,
            new_source: markdown(git::blob(&self.root, &oid, &relative)?.unwrap_or_default())?,
        })
    }

    pub(crate) fn put_image(&self, content: Vec<u8>) -> Result<WikiImage, HostError> {
        let (extension, mime_type) = image_format(&content)?;
        let name = format!("{}.{}", document::content_hash(&content), extension);
        let _guard = self.open()?;
        let assets = self.root.join("assets");
        ensure_directory(&assets)?;
        let path = checked_child(&assets, &name)?;
        if let Some(existing) = regular_file(&path, MAX_IMAGE_BYTES)? {
            if existing != content {
                return Err(HostError::FailedPrecondition(
                    "Wiki image was modified on disk.".into(),
                ));
            }
        } else {
            replace_file(&path, Some(&content))?;
        }
        let relative = format!("assets/{name}");
        if git::blob(&self.root, "HEAD", &relative)?.as_deref() != Some(content.as_slice()) {
            git::commit(
                &self.root,
                &relative,
                true,
                &format!("Add Wiki image {name}\n\n{}", Author::Human.trailers()),
            )?;
        }
        Ok(WikiImage {
            name,
            mime_type: mime_type.into(),
            content: Vec::new(),
        })
    }

    pub(crate) fn get_image(&self, name: &str) -> Result<WikiImage, HostError> {
        let Some((hash, extension)) = name.split_once('.') else {
            return Err(HostError::InvalidArgument(
                "Invalid Wiki image name.".into(),
            ));
        };
        if hash.len() != 64
            || !hash.bytes().all(|byte| byte.is_ascii_hexdigit())
            || !matches!(extension, "png" | "jpg" | "gif" | "webp")
        {
            return Err(HostError::InvalidArgument(
                "Invalid Wiki image name.".into(),
            ));
        }
        let _guard = self.open()?;
        let assets = self.root.join("assets");
        if metadata(&assets)?.is_some_and(|meta| !meta.is_dir()) {
            return Err(HostError::FailedPrecondition(
                "Wiki assets path is not a directory.".into(),
            ));
        }
        let content = regular_file(&checked_child(&assets, name)?, MAX_IMAGE_BYTES)?
            .ok_or_else(|| HostError::NotFound("Wiki image not found.".into()))?;
        let (actual_extension, mime_type) = image_format(&content)?;
        if document::content_hash(&content) != hash || actual_extension != extension {
            return Err(HostError::FailedPrecondition(
                "Wiki image was modified on disk.".into(),
            ));
        }
        Ok(WikiImage {
            name: name.into(),
            mime_type: mime_type.into(),
            content,
        })
    }
}

fn validate_slug(slug: &str) -> Result<(), HostError> {
    if slug.len() > 384 || !slug.split('/').all(valid_segment) {
        return Err(HostError::InvalidArgument(
            "Wiki paths use slash-separated names starting with a letter or digit, with letters, digits, hyphens, or underscores.".into(),
        ));
    }
    Ok(())
}

fn valid_segment(segment: &str) -> bool {
    segment.len() <= 80
        && segment
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && segment
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn validate_command_id(id: &str) -> Result<(), HostError> {
    if id.is_empty()
        || id.len() > 256
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b':' | b'.'))
    {
        return Err(HostError::InvalidArgument(
            "A Wiki command ID with no spaces is required.".into(),
        ));
    }
    Ok(())
}

fn metadata(path: &Path) -> Result<Option<Metadata>, HostError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_symlink() => Err(HostError::FailedPrecondition(format!(
            "Wiki paths cannot use symlinks: {}",
            path.display()
        ))),
        Ok(meta) => Ok(Some(meta)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn ensure_directory(path: &Path) -> Result<(), HostError> {
    match metadata(path)? {
        Some(meta) if meta.is_dir() => Ok(()),
        Some(_) => Err(HostError::FailedPrecondition(format!(
            "Wiki path must be a directory: {}",
            path.display()
        ))),
        None => Ok(fs::create_dir(path)?),
    }
}

fn checked_child(parent: &Path, name: &str) -> Result<PathBuf, HostError> {
    let children = match fs::read_dir(parent) {
        Ok(children) => Some(children),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    for child in children.into_iter().flatten() {
        let existing = child?.file_name();
        if existing != name
            && existing
                .to_str()
                .is_some_and(|existing| existing.eq_ignore_ascii_case(name))
        {
            return Err(HostError::FailedPrecondition(format!(
                "Wiki name '{name}' conflicts with '{}'.",
                existing.to_string_lossy()
            )));
        }
    }
    let path = parent.join(name);
    metadata(&path)?;
    Ok(path)
}

fn regular_file(path: &Path, limit: usize) -> Result<Option<Vec<u8>>, HostError> {
    let Some(meta) = metadata(path)? else {
        return Ok(None);
    };
    if !meta.is_file() || meta.len() > limit as u64 {
        return Err(HostError::FailedPrecondition(format!(
            "Wiki file is not a regular file within its size limit: {}",
            path.display()
        )));
    }
    let mut bytes = Vec::new();
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(HostError::FailedPrecondition(
            "Wiki file exceeds its size limit.".into(),
        ));
    }
    Ok(Some(bytes))
}

fn fingerprint_entries(
    directory: &Path,
    out: &mut Vec<(PathBuf, u64, Option<std::time::SystemTime>)>,
) -> Result<(), HostError> {
    if let Ok(meta) = fs::symlink_metadata(directory) {
        out.push((directory.to_path_buf(), meta.len(), meta.modified().ok()));
    }
    for child in fs::read_dir(directory)? {
        let child = child?;
        let name = child.file_name();
        let Some(name) = name.to_str() else { continue };
        let path = child.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() && valid_segment(name) {
            fingerprint_entries(&path, out)?;
        } else if meta.is_file() && name.ends_with(".md") {
            out.push((path, meta.len(), meta.modified().ok()));
        }
    }
    Ok(())
}

fn scan(directory: &Path, prefix: &str, entries: &mut Vec<WikiEntry>) -> Result<(), HostError> {
    for child in fs::read_dir(directory)? {
        let child = child?;
        let name = child.file_name();
        let Some(name) = name.to_str() else { continue };
        let kind = child.file_type()?;
        if kind.is_dir() && valid_segment(name) {
            let slug = format!("{prefix}{name}");
            if validate_slug(&slug).is_ok() {
                scan(&child.path(), &format!("{slug}/"), entries)?;
            }
        } else if kind.is_file()
            && let Some(name) = name.strip_suffix(".md")
        {
            let slug = format!("{prefix}{name}");
            if validate_slug(&slug).is_ok()
                && let Ok(Some(bytes)) = regular_file(&child.path(), document::MAX_SOURCE_BYTES)
                && let Ok(source) = markdown(bytes)
            {
                entries.push(document::inspect(&slug, source));
            }
        }
    }
    Ok(())
}

fn markdown(bytes: Vec<u8>) -> Result<String, HostError> {
    let source = String::from_utf8(bytes)
        .map_err(|_| HostError::FailedPrecondition("Wiki content is not UTF-8.".into()))?;
    document::validate_source(&source)?;
    Ok(source)
}

fn replace_file(path: &Path, contents: Option<&[u8]>) -> Result<(), HostError> {
    if let Some(contents) = contents {
        let parent = path.parent().expect("Wiki file parent");
        let mut staged = tempfile::NamedTempFile::new_in(parent)?;
        staged.write_all(contents)?;
        staged.as_file().sync_all()?;
        staged
            .persist(path)
            .map_err(|error| HostError::from(error.error))?;
        File::open(parent)?.sync_all()?;
    } else {
        fs::remove_file(path)?;
        File::open(path.parent().expect("Wiki file parent"))?.sync_all()?;
    }
    Ok(())
}

fn image_format(bytes: &[u8]) -> Result<(&'static str, &'static str), HostError> {
    if bytes.len() <= MAX_IMAGE_BYTES {
        let format = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            Some(("png", "image/png"))
        } else if bytes.starts_with(b"\xff\xd8\xff") {
            Some(("jpg", "image/jpeg"))
        } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            Some(("gif", "image/gif"))
        } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
            Some(("webp", "image/webp"))
        } else {
            None
        };
        if let Some(format) = format {
            return Ok(format);
        }
    }
    Err(HostError::InvalidArgument(
        "Wiki images must be PNG, JPEG, GIF, or WebP and at most 2 MiB.".into(),
    ))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use devcroft_next_protocol::v1::WikiDraft;

    use super::*;

    #[test]
    fn wiki_paths_reject_traversal_case_collisions_and_symlinks() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("wiki");
        let wiki = WikiManager::new(root.clone(), EventBus::new());
        let write = |slug: &str| {
            wiki.upsert(UpsertWikiEntryRequest {
                command_id: "write-entry".into(),
                slug: slug.into(),
                source: "content".into(),
                ..Default::default()
            })
        };

        for slug in [
            "/tmp/page",
            "../page",
            "folder/../page",
            "folder/.git/config",
            "folder//page",
            "folder/page.md",
        ] {
            assert!(
                matches!(
                    write(slug),
                    Err(WikiWriteError::Host(HostError::InvalidArgument(_)))
                ),
                "{slug}"
            );
        }
        wiki.list("").unwrap();
        let outside = directory.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("page.md"), "untouched").unwrap();
        symlink(&outside, root.join("entries/folder")).unwrap();
        symlink(outside.join("page.md"), root.join("entries/page.md")).unwrap();
        fs::create_dir(root.join("entries/Guide")).unwrap();
        fs::write(root.join("entries/Guide/Start.md"), "# Start").unwrap();
        for slug in ["folder/page", "page", "guide/start", "Guide/start"] {
            assert!(
                matches!(
                    write(slug),
                    Err(WikiWriteError::Host(HostError::FailedPrecondition(_)))
                ),
                "{slug}"
            );
        }
        assert_eq!(wiki.list("").unwrap()[0].slug, "Guide/Start");
        assert_eq!(
            fs::read_to_string(outside.join("page.md")).unwrap(),
            "untouched"
        );
    }

    #[test]
    fn wiki_frontmatter_and_backlinks_survive_body_edits() {
        let raw = "---\r\n# preserve this\r\ntitle: Guide\r\ntags: [test, TEST]\r\ncustom: { group: team }\r\n---\r\n\r\nBefore\r\n";
        let body = "See [[setup/start]] and [reference](devcroft:wiki/reference).\n\n`[[inline]]`\n\n```md\n[[example]]\n```\n";
        let entry = WikiManager::inspect(InspectWikiDraftRequest {
            slug: "guide".into(),
            source: raw.into(),
            draft: Some(WikiDraft {
                title: "Guide".into(),
                tags: vec!["test".into()],
                markdown: body.into(),
            }),
        })
        .unwrap();
        assert_eq!(
            entry.source,
            format!("{}{body}", document::split_frontmatter(raw).0)
        );
        assert_eq!(entry.markdown, body);
        assert_eq!(
            document::links(body).into_iter().collect::<Vec<_>>(),
            ["reference", "setup/start"]
        );

        let changed = WikiManager::inspect(InspectWikiDraftRequest {
            slug: "guide".into(),
            source: entry.source,
            draft: Some(WikiDraft {
                title: "New Title".into(),
                tags: vec!["example".into()],
                markdown: body.into(),
            }),
        })
        .unwrap();
        assert_eq!(changed.summary.unwrap().title, "New Title");
        assert!(changed.source.contains("group: team"));
        assert_eq!(changed.markdown, body);
    }

    #[test]
    fn wiki_rejects_git_attributes_that_can_change_committed_bytes() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("wiki");
        let wiki = WikiManager::new(root.clone(), EventBus::new());
        wiki.list("").unwrap();
        fs::write(root.join("entries/guide.md"), "external\r\n").unwrap();
        fs::write(root.join(".gitattributes"), "entries/*.md text eol=lf\n").unwrap();

        let original = wiki.get("guide").unwrap();
        let rejected = wiki.upsert(UpsertWikiEntryRequest {
            command_id: "wiki-edited".into(),
            slug: "guide".into(),
            source: "modified\r\n".into(),
            expected_content_sha256: original.content_sha256,
        });
        assert!(matches!(
            rejected,
            Err(WikiWriteError::Host(HostError::FailedPrecondition(_)))
        ));
        assert_eq!(
            fs::read(root.join("entries/guide.md")).unwrap(),
            b"external\r\n"
        );
        assert!(wiki.history("guide").unwrap().is_empty());
    }

    #[test]
    fn wiki_assets_are_content_addressed_and_index_recovers_from_corruption() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("wiki");
        let wiki = WikiManager::new(root.clone(), EventBus::new());
        wiki.list("").unwrap();
        let image = b"\x89PNG\r\n\x1a\nimage bytes".to_vec();
        let stored = wiki.put_image(image.clone()).unwrap();
        assert_eq!(wiki.get_image(&stored.name).unwrap().content, image);
        assert_eq!(wiki.put_image(image).unwrap().name, stored.name);

        fs::write(root.join(".devcroft-wiki.db"), "a non-database cache").unwrap();
        fs::write(root.join("entries/test.md"), "Sanity content").unwrap();
        let entries = wiki.search("san", "", 1).unwrap();
        assert_eq!(entries[0].slug, "test");
    }
}
