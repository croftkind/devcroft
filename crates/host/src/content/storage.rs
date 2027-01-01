//! Paths below the configured data root are untrusted, including workspace IDs.
//! Pin each parent while opening its child. Never follow a link on creation or reuse.
use super::*;
use devcroft_client::local_fs::{self, LocalFileError};
use rustix::fs::{AtFlags, Mode, OFlags, mkdirat, openat, renameat, unlinkat};
use std::os::unix::fs::MetadataExt;

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "Invalid storage path")
}

fn walk(mut dir: File, relative: &Path, create: bool) -> io::Result<File> {
    for part in relative.components() {
        let Component::Normal(name) = part else {
            return Err(invalid());
        };
        if create {
            match mkdirat(&dir, name, Mode::RWXU) {
                Ok(()) | Err(rustix::io::Errno::EXIST) => (),
                Err(e) => return Err(e.into()),
            }
        }
        dir = openat(
            &dir,
            name,
            OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::RDONLY,
            Mode::empty(),
        )?
        .into();
    }
    Ok(dir)
}

pub(crate) fn directory(ws: &WorkspaceDb, relative: &Path, create: bool) -> io::Result<File> {
    let scope = ws
        .workspace_dir()
        .strip_prefix(ws.data_root())
        .map_err(|_| invalid())?;
    let root = File::open(ws.data_root())?;
    walk(walk(root, scope, create)?, relative, create)
}

/// Only the configured root may have platform aliases (e.g. macOS /var).
pub(crate) fn absolute(ws: &WorkspaceDb, relative: &Path) -> io::Result<PathBuf> {
    let scope = ws
        .workspace_dir()
        .strip_prefix(ws.data_root())
        .map_err(|_| invalid())?;
    Ok(ws.data_root().canonicalize()?.join(scope).join(relative))
}

pub(crate) fn execution_root(ws: &WorkspaceDb, path: &Path, create: bool) -> io::Result<PathBuf> {
    let relative = path
        .strip_prefix(ws.workspace_dir())
        .map_err(|_| invalid())?;
    directory(ws, relative, create)?;
    absolute(ws, relative)
}

fn open_file(dir: File, relative: &Path) -> io::Result<File> {
    let parent = walk(dir, relative.parent().ok_or_else(invalid)?, false)?;
    let file: File = openat(
        parent,
        relative.file_name().ok_or_else(invalid)?,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
        Mode::empty(),
    )?
    .into();
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 {
        return Err(invalid());
    }
    Ok(file)
}

pub(crate) fn local_file(path: &Path) -> Result<File, HostError> {
    local_fs::open_local_file(path).map_err(|err| match err {
        LocalFileError::Protected => {
            HostError::InvalidArgument("Reuse saved attachments by ID".into())
        }
        LocalFileError::Io(io_err) => io_err.into(),
    })
}

pub(crate) fn read(ws: &WorkspaceDb, relative: &Path, limit: usize) -> Result<Vec<u8>, HostError> {
    let file = open_file(directory(ws, Path::new(""), false)?, relative)?;
    let mut data = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut data)?;
    if data.len() > limit {
        return Err(HostError::InvalidArgument(format!(
            "Attachment exceeds {} MiB",
            limit / 1024 / 1024
        )));
    }
    Ok(data)
}

pub(super) fn remove(dir: &File, name: &str) -> io::Result<()> {
    Ok(unlinkat(dir, name, AtFlags::empty())?)
}

/// Own the directory descriptor until the surrounding SQL transaction commits.
pub(super) struct PendingFile {
    dir: File,
    name: String,
}

impl PendingFile {
    pub(super) fn write(dir: File, name: String, data: &[u8]) -> io::Result<Self> {
        let tmp = format!("{name}.tmp");
        let mut file: File = openat(
            &dir,
            tmp.as_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::RUSR | Mode::WUSR,
        )?
        .into();
        let mut pending = Self { dir, name: tmp };
        file.write_all(data)?;
        file.sync_all()?;
        renameat(
            &pending.dir,
            pending.name.as_str(),
            &pending.dir,
            name.as_str(),
        )?;
        pending.name = name;
        Ok(pending)
    }
    pub(super) fn commit(mut self) {
        self.name.clear();
    }
}
impl Drop for PendingFile {
    fn drop(&mut self) {
        if !self.name.is_empty() {
            let _ = remove(&self.dir, &self.name);
        }
    }
}
