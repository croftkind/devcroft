//! Descriptor-relative local file access shared by host and desktop.
//! Never follow user symlinks, reject hard-link aliases, and block protected
//! host-owned media/attachment directories on the opened descriptor itself.

use std::{
    ffi::{CStr, CString, OsStr, OsString},
    fmt,
    fs::File,
    io,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, PermissionsExt},
        io::{AsRawFd, FromRawFd},
        process::CommandExt,
    },
    path::{Component, Path, PathBuf},
    process::{Command, Output},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use crate::Paths;

#[derive(Debug)]
pub enum LocalFileError {
    Protected,
    Io(io::Error),
}

impl fmt::Display for LocalFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Protected => f.write_str("Protected host attachment path"),
            Self::Io(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for LocalFileError {}

impl From<io::Error> for LocalFileError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

fn invalid(msg: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg)
}

fn c_name(name: &OsStr) -> io::Result<CString> {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.contains(&b'/') || bytes.contains(&0) {
        return Err(invalid("Invalid path component"));
    }
    CString::new(bytes).map_err(|_| invalid("Invalid path component"))
}

fn single_component(name: &str) -> io::Result<CString> {
    let mut parts = Path::new(name).components();
    match (parts.next(), parts.next()) {
        (Some(Component::Normal(part)), None) => c_name(part),
        _ => Err(invalid("Expected a single filename")),
    }
}

/// Accept macOS system aliases used by native file pickers and `temp_dir()`, never user links.
pub fn normalize_system_path(path: &Path) -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        if path.starts_with("/var") || path.starts_with("/tmp") {
            return Path::new("/private").join(path.strip_prefix("/").unwrap());
        }
    }
    path.to_owned()
}

pub fn current_uid() -> u32 {
    unsafe { libc::geteuid() }
}

pub fn private_staging_dir_path() -> PathBuf {
    normalize_system_path(&std::env::temp_dir())
        .join(format!("devcroft-attachments-{}", current_uid()))
}

pub fn fd_path(file: &File) -> io::Result<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let mut buf = [0u8; libc::PATH_MAX as usize];
        let rc = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, buf.as_mut_ptr()) };
        if rc == -1 {
            return Err(io::Error::last_os_error());
        }
        let cstr = unsafe { CStr::from_ptr(buf.as_ptr().cast()) };
        Ok(PathBuf::from(OsString::from_vec(cstr.to_bytes().to_vec())))
    }
    #[cfg(target_os = "linux")]
    {
        std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = file;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "fd_path is not supported on this platform",
        ))
    }
}

fn open_dir_component(
    dir: &File,
    name: &OsStr,
    create: bool,
    mode: libc::mode_t,
) -> io::Result<File> {
    let cname = c_name(name)?;
    if create {
        let rc = unsafe { libc::mkdirat(dir.as_raw_fd(), cname.as_ptr(), mode) };
        if rc == -1 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() != Some(libc::EEXIST) {
                return Err(err);
            }
        }
    }
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            cname.as_ptr(),
            libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_RDONLY,
            0,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn walk_dir(
    mut dir: File,
    relative: &Path,
    create_from: Option<usize>,
    mode: libc::mode_t,
) -> io::Result<File> {
    for (idx, part) in relative.components().enumerate() {
        let Component::Normal(name) = part else {
            return Err(invalid("Invalid storage path"));
        };
        let create = create_from.is_some_and(|start| idx >= start);
        dir = open_dir_component(&dir, name, create, mode)?;
    }
    Ok(dir)
}

pub fn open_file_in(dir: &File, name: &str) -> io::Result<File> {
    let cname = single_component(name)?;
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            cname.as_ptr(),
            libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK,
            0,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let file = unsafe { File::from_raw_fd(fd) };
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 {
        return Err(invalid("Expected an unaliased regular file"));
    }
    Ok(file)
}

pub fn create_private_file_in(dir: &File, name: &str) -> io::Result<File> {
    let cname = single_component(name)?;
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            cname.as_ptr(),
            libc::O_RDWR | libc::O_CREAT | libc::O_EXCL | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            0o600 as libc::c_uint,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

pub fn unlink_in(dir: &File, name: &str) -> io::Result<()> {
    let cname = single_component(name)?;
    let rc = unsafe { libc::unlinkat(dir.as_raw_fd(), cname.as_ptr(), 0) };
    if rc == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn same_file(a: &File, b: &File) -> io::Result<bool> {
    let ma = a.metadata()?;
    let mb = b.metadata()?;
    Ok(ma.dev() == mb.dev() && ma.ino() == mb.ino())
}

/// Run a child command with its working directory bound directly to the retained
/// directory file descriptor (`fchdir`), preventing parent-path replacement races.
pub fn run_command_in_dir(dir: &File, cmd: &mut Command) -> io::Result<Output> {
    let dir_fd = dir.as_raw_fd();
    // SAFETY: `libc::fchdir` is async-signal-safe and `dir` stays open in the
    // parent across `output()` while the child executes `pre_exec`.
    unsafe {
        cmd.pre_exec(move || {
            if libc::fchdir(dir_fd) == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    cmd.output()
}

pub struct DirEntryMeta {
    pub name: String,
    pub is_file: bool,
    pub modified: Option<SystemTime>,
}

pub fn list_dir_entries(dir: &File) -> io::Result<Vec<DirEntryMeta>> {
    let dup_fd = unsafe { libc::fcntl(dir.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
    if dup_fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let dirp = unsafe { libc::fdopendir(dup_fd) };
    if dirp.is_null() {
        let err = io::Error::last_os_error();
        unsafe { libc::close(dup_fd) };
        return Err(err);
    }
    struct DirGuard(*mut libc::DIR);
    impl Drop for DirGuard {
        fn drop(&mut self) {
            unsafe { libc::closedir(self.0) };
        }
    }
    let _guard = DirGuard(dirp);
    let mut entries = Vec::new();
    loop {
        let entry = unsafe { libc::readdir(dirp) };
        if entry.is_null() {
            break;
        }
        let cname = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
        let Ok(name) = cname.to_str() else {
            continue;
        };
        if name == "." || name == ".." {
            continue;
        }
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        let rc = unsafe {
            libc::fstatat(
                dir.as_raw_fd(),
                cname.as_ptr(),
                &mut st,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if rc != 0 {
            continue;
        }
        let is_file = (st.st_mode & libc::S_IFMT) == libc::S_IFREG;
        let modified = if st.st_mtime >= 0 {
            UNIX_EPOCH.checked_add(Duration::from_secs(st.st_mtime as u64))
        } else {
            None
        };
        entries.push(DirEntryMeta {
            name: name.to_owned(),
            is_file,
            modified,
        });
    }
    Ok(entries)
}

/// Open a user-private directory (0700, owned by current euid) without following symlinks.
pub fn open_private_dir(path: &Path, create: bool) -> io::Result<File> {
    if !path.is_absolute()
        || path
            .as_os_str()
            .as_bytes()
            .iter()
            .any(|&b| b < 0x20 || b == 0x7f)
    {
        return Err(invalid("Invalid private directory path"));
    }
    let normalized = normalize_system_path(path);
    let rel = normalized
        .strip_prefix("/")
        .map_err(|_| invalid("Invalid private directory path"))?;
    let count = rel.components().count();
    if count == 0 {
        return Err(invalid("Invalid private directory path"));
    }
    let root = File::open("/")?;
    // Only allow creating the final private directory component.
    let dir = walk_dir(root, rel, create.then_some(count - 1), 0o700)?;
    let meta = dir.metadata()?;
    if !meta.is_dir() || meta.uid() != current_uid() || (meta.permissions().mode() & 0o077) != 0 {
        return Err(invalid(
            "Staging directory must be private and owned by current user",
        ));
    }
    Ok(dir)
}

pub fn is_protected_host_path(path: &Path) -> bool {
    let parts: Vec<_> = path
        .iter()
        .map(|s| s.to_string_lossy().to_ascii_lowercase())
        .collect();
    if parts.iter().any(|s| s == ".devcroft-media")
        || parts
            .windows(2)
            .any(|p| p == ["general-scratch", "attachments"])
        || parts
            .windows(3)
            .any(|p| p[0] == "workspaces" && p[2] == "attachments")
    {
        return true;
    }
    if let Ok(paths) = Paths::from_environment()
        && let Ok(root) = paths.root.canonicalize()
        && path.starts_with(&root)
        && path
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|n| n.eq_ignore_ascii_case("attachments"))
    {
        return true;
    }
    false
}

/// Open a user-selected local file descriptor-relatively without following any user symlinks,
/// verifying it is an unaliased regular file (`nlink == 1`) outside protected host directories.
pub fn open_local_file(path: &Path) -> Result<File, LocalFileError> {
    if !path.is_absolute()
        || path
            .as_os_str()
            .as_bytes()
            .iter()
            .any(|&b| b < 0x20 || b == 0x7f)
    {
        return Err(invalid("Invalid local file").into());
    }
    let normalized = normalize_system_path(path);
    let rel = normalized
        .strip_prefix("/")
        .map_err(|_| invalid("Invalid local file"))?;
    let parent_rel = rel.parent().ok_or_else(|| invalid("Invalid local file"))?;
    let file_name = rel
        .file_name()
        .and_then(OsStr::to_str)
        .ok_or_else(|| invalid("Invalid local file"))?;
    let parent = walk_dir(File::open("/")?, parent_rel, None, 0)?;
    let file = open_file_in(&parent, file_name)?;
    let resolved = fd_path(&file).unwrap_or(normalized);
    if is_protected_host_path(&resolved) {
        return Err(LocalFileError::Protected);
    }
    Ok(file)
}
