use super::*;

pub fn repo_diff_against_ref(repo_path: &Path, base_ref: &str) -> Result<String> {
    let temp_dir = tempfile::tempdir()?;
    let temp_index = temp_dir.path().join("diff.index");
    prepare_worktree_snapshot_index(repo_path, &temp_index)?;
    git_checked_with_index(
        repo_path,
        &temp_index,
        [
            "diff",
            "--no-ext-diff",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--cached",
            base_ref,
            "--",
        ],
    )
}

/// Computes a unified diff and line stats from `base_oid` to the current working tree
/// (including commits ahead of `base_oid`, staged edits, unstaged edits, and untracked files)
/// using a disposable `GIT_INDEX_FILE` without modifying `.git/index`. Also preserves staged
/// changes from the real index when opposing unstaged edits restored a file to `base_oid`.
pub fn compute_repo_diff_against_base(repo_path: &Path, base_oid: &str) -> Result<RepoDiffResult> {
    let head_oid = repo_head_oid(repo_path)?;
    let temp_dir = tempfile::tempdir()?;
    let temp_index = temp_dir.path().join("diff.index");
    prepare_worktree_snapshot_index(repo_path, &temp_index)?;
    let mut unified_patch = git_checked_with_index(
        repo_path,
        &temp_index,
        [
            "diff",
            "--no-ext-diff",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--cached",
            "--no-color",
            base_oid,
            "--",
        ],
    )?;
    let numstat = git_output_bytes_with_index(
        repo_path,
        &temp_index,
        ["diff", "--cached", "--numstat", "-z", base_oid, "--"],
    )?;
    let (mut lines_added, mut lines_deleted) = parse_numstat_z(&numstat);

    let missing_staged = missing_staged_paths_against(repo_path, &temp_index, base_oid)?;
    if !missing_staged.is_empty() {
        let (staged_patch, s_added, s_deleted) =
            diff_real_index_paths(repo_path, base_oid, &missing_staged)?;
        append_patch(&mut unified_patch, &staged_patch);
        lines_added = lines_added.saturating_add(s_added);
        lines_deleted = lines_deleted.saturating_add(s_deleted);
    }

    let dirty = !git_index_diff_quiet(repo_path, &temp_index, "HEAD")?
        || !git_real_index_diff_quiet(repo_path, "HEAD")?;
    Ok(RepoDiffResult {
        base_oid: base_oid.to_owned(),
        head_oid,
        unified_patch,
        lines_added,
        lines_deleted,
        dirty,
    })
}

/// Computes a unified diff and line stats of uncommitted working-tree changes (staged, unstaged,
/// and untracked files) relative to `HEAD` without modifying `.git/index`. Also preserves staged
/// changes from the real index when opposing unstaged edits restored a file to `HEAD`.
pub fn compute_repo_diff_uncommitted(repo_path: &Path) -> Result<RepoDiffResult> {
    let head_oid = repo_head_oid(repo_path)?;
    let temp_dir = tempfile::tempdir()?;
    let temp_index = temp_dir.path().join("diff.index");
    prepare_worktree_snapshot_index(repo_path, &temp_index)?;
    let mut unified_patch = git_checked_with_index(
        repo_path,
        &temp_index,
        [
            "diff",
            "--no-ext-diff",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--cached",
            "--no-color",
            "HEAD",
            "--",
        ],
    )?;
    let numstat = git_output_bytes_with_index(
        repo_path,
        &temp_index,
        ["diff", "--cached", "--numstat", "-z", "HEAD", "--"],
    )?;
    let (mut lines_added, mut lines_deleted) = parse_numstat_z(&numstat);

    let missing_staged = missing_staged_paths_against(repo_path, &temp_index, "HEAD")?;
    if !missing_staged.is_empty() {
        let (staged_patch, s_added, s_deleted) =
            diff_real_index_paths(repo_path, "HEAD", &missing_staged)?;
        append_patch(&mut unified_patch, &staged_patch);
        lines_added = lines_added.saturating_add(s_added);
        lines_deleted = lines_deleted.saturating_add(s_deleted);
    }

    let dirty = !unified_patch.is_empty() || !git_real_index_diff_quiet(repo_path, "HEAD")?;
    Ok(RepoDiffResult {
        base_oid: head_oid.clone(),
        head_oid,
        unified_patch,
        lines_added,
        lines_deleted,
        dirty,
    })
}

/// Computes line stats `(lines_added, lines_deleted)` between two immutable Git commits using
/// `--numstat -z` without allocating or formatting a full unified patch.
pub fn compute_repo_numstat_commits(
    repo_path: &Path,
    before_oid: &str,
    after_oid: &str,
) -> Result<(i32, i32)> {
    let numstat = git_output_bytes(
        repo_path,
        [
            "--no-optional-locks",
            "diff",
            "--numstat",
            "-z",
            before_oid,
            after_oid,
            "--",
        ],
    )?;
    Ok(parse_numstat_z(&numstat))
}

/// Computes a unified diff and line stats between two immutable Git commits (e.g., an attempt
/// checkpoint's `before_oid` and `after_oid`).
pub fn compute_repo_diff_commits(
    repo_path: &Path,
    before_oid: &str,
    after_oid: &str,
    committed_head_oid: Option<&str>,
) -> Result<RepoDiffResult> {
    let unified_patch = git_checked(
        repo_path,
        [
            "diff",
            "--no-ext-diff",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--no-color",
            before_oid,
            after_oid,
            "--",
        ],
    )?;
    let numstat = git_output_bytes(
        repo_path,
        ["diff", "--numstat", "-z", before_oid, after_oid, "--"],
    )?;
    let (lines_added, lines_deleted) = parse_numstat_z(&numstat);
    let dirty = committed_head_oid.is_some_and(|h| !h.is_empty() && h != after_oid);
    Ok(RepoDiffResult {
        base_oid: before_oid.to_owned(),
        head_oid: after_oid.to_owned(),
        unified_patch,
        lines_added,
        lines_deleted,
        dirty,
    })
}

/// Computes lightweight against-base diff stats (line counts, dirty flag, and whether any diff
/// exists) strictly read-only without copying `.git/index`, running `git add`, or writing loose
/// objects to `.git/objects`. Accounts for real-index staged changes even when opposing unstaged
/// edits restored the worktree to match `HEAD`/`base_oid`.
pub fn compute_repo_stat_against_base(repo_path: &Path, base_oid: &str) -> Result<RepoDiffStat> {
    let head_oid = repo_head_oid(repo_path)?;
    let numstat = git_output_bytes(
        repo_path,
        [
            "--no-optional-locks",
            "diff",
            "--numstat",
            "-z",
            base_oid,
            "--",
        ],
    )?;
    let (mut lines_added, mut lines_deleted, numstat_paths) = parse_numstat_z_with_paths(&numstat);
    let mut has_diff = !numstat.is_empty();

    let status_bytes = git_output_bytes(
        repo_path,
        [
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
        ],
    )?;
    let dirty = !status_bytes.is_empty();

    let mut missing_staged = Vec::new();
    let mut seen_missing = std::collections::HashSet::<Vec<u8>>::new();
    let mut push_missing = |raw: &[u8]| {
        if !raw.is_empty() && !numstat_paths.contains(raw) && seen_missing.insert(raw.to_vec()) {
            missing_staged.push(bytes_to_os_string(raw));
        }
    };

    let mut status_iter = status_bytes.split(|&b| b == 0);
    while let Some(entry) = status_iter.next() {
        if entry.len() < 4 || entry[2] != b' ' {
            continue;
        }
        let x = entry[0];
        let y = entry[1];
        let path = &entry[3..];
        let orig_path = if matches!(x, b'R' | b'C') || matches!(y, b'R' | b'C') {
            status_iter.next()
        } else {
            None
        };

        if x == b'?' && y == b'?' {
            has_diff = true;
            let full_path = repo_path.join(bytes_to_os_string(path));
            lines_added = lines_added.saturating_add(count_untracked_file_lines(&full_path));
        } else if !matches!(x, b' ' | b'?' | b'!' | b'U') && !matches!(y, b' ' | b'U') {
            push_missing(path);
            if x == b'R'
                && let Some(orig) = orig_path
            {
                push_missing(orig);
            }
        }
    }

    if !missing_staged.is_empty() {
        let (s_added, s_deleted) = numstat_real_index_paths(repo_path, base_oid, &missing_staged)?;
        lines_added = lines_added.saturating_add(s_added);
        lines_deleted = lines_deleted.saturating_add(s_deleted);
        has_diff = true;
    }

    if !has_diff {
        has_diff = !git_worktree_diff_quiet(repo_path, base_oid)?
            || (dirty && !git_real_index_diff_quiet(repo_path, base_oid)?);
    }

    Ok(RepoDiffStat {
        head_oid,
        lines_added,
        lines_deleted,
        dirty,
        has_diff,
    })
}

pub(super) fn count_untracked_file_lines(path: &Path) -> i32 {
    use std::io::Read as _;

    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if !meta.is_file() || meta.len() == 0 {
        return 0;
    }
    let Ok(mut file) = fs::File::open(path) else {
        return 0;
    };
    let mut buf = [0u8; UNTRACKED_BINARY_SNIFF_BYTES];
    let mut total_read: usize = 0;
    let mut newlines: i64 = 0;
    let mut last_byte: u8 = b'\n';

    while total_read < UNTRACKED_LINE_COUNT_CAP_BYTES {
        let remaining = UNTRACKED_LINE_COUNT_CAP_BYTES - total_read;
        let to_read = buf.len().min(remaining);
        let n = match file.read(&mut buf[..to_read]) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => return 0,
        };
        let chunk = &buf[..n];
        if total_read < UNTRACKED_BINARY_SNIFF_BYTES {
            let sniff_end = (UNTRACKED_BINARY_SNIFF_BYTES - total_read).min(n);
            if chunk[..sniff_end].contains(&0) {
                return 0;
            }
        }
        newlines = newlines.saturating_add(chunk.iter().filter(|&&b| b == b'\n').count() as i64);
        last_byte = chunk[n - 1];
        total_read += n;
    }

    if total_read == 0 {
        return 0;
    }
    if last_byte != b'\n' {
        newlines = newlines.saturating_add(1);
    }
    newlines.min(i32::MAX as i64) as i32
}

pub(super) fn append_patch(dst: &mut String, extra: &str) {
    if extra.is_empty() {
        return;
    }
    if !dst.is_empty() && !dst.ends_with('\n') {
        dst.push('\n');
    }
    dst.push_str(extra);
}

/// Computes a pure working-tree diff from an arbitrary commit `base_oid` to `temp_index`
/// (matching `finalize_checkpoint_on_disk` semantics for unfinalized attempt checkpoints).
pub fn compute_repo_diff_worktree_against_oid(
    repo_path: &Path,
    base_oid: &str,
) -> Result<RepoDiffResult> {
    let head_oid = repo_head_oid(repo_path)?;
    let temp_dir = tempfile::tempdir()?;
    let temp_index = temp_dir.path().join("diff.index");
    prepare_worktree_snapshot_index(repo_path, &temp_index)?;
    let unified_patch = git_checked_with_index(
        repo_path,
        &temp_index,
        [
            "diff",
            "--no-ext-diff",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--cached",
            "--no-color",
            base_oid,
            "--",
        ],
    )?;
    let numstat = git_output_bytes_with_index(
        repo_path,
        &temp_index,
        ["diff", "--cached", "--numstat", "-z", base_oid, "--"],
    )?;
    let (lines_added, lines_deleted) = parse_numstat_z(&numstat);
    let dirty = !git_index_diff_quiet(repo_path, &temp_index, "HEAD")?;
    Ok(RepoDiffResult {
        base_oid: base_oid.to_owned(),
        head_oid,
        unified_patch,
        lines_added,
        lines_deleted,
        dirty,
    })
}

/// Finds paths staged in the repository's real `.git/index` relative to `HEAD` that do not
/// appear in `temp_index` relative to `target_ref` (which occurs when a user stages an edit or
/// rename and then reverts the working tree back to `HEAD`/`base_oid` without unstaging).
/// Uses `--name-status -z` on both indices so both endpoints of staged renames are preserved.
pub(super) fn missing_staged_paths_against(
    repo_path: &Path,
    temp_index: &Path,
    target_ref: &str,
) -> Result<Vec<OsString>> {
    if git_real_index_diff_quiet(repo_path, "HEAD")? {
        return Ok(Vec::new());
    }
    let real_bytes = git_output_bytes(
        repo_path,
        ["diff", "--cached", "--name-status", "-z", "HEAD", "--"],
    )?;
    let temp_bytes = git_output_bytes_with_index(
        repo_path,
        temp_index,
        ["diff", "--cached", "--name-status", "-z", target_ref, "--"],
    )?;
    let temp_set = collect_name_status_z_paths(&temp_bytes);
    let mut seen = std::collections::HashSet::<Vec<u8>>::new();
    let mut missing = Vec::new();
    let mut push_path = |raw: &[u8]| {
        if raw.is_empty() || !seen.insert(raw.to_vec()) {
            return;
        }
        missing.push(bytes_to_os_string(raw));
    };

    let mut iter = real_bytes.split(|&b| b == 0);
    while let Some(status) = iter.next() {
        if status.is_empty() {
            continue;
        }
        match status[0] {
            b'R' => {
                let Some(old_path) = iter.next() else {
                    break;
                };
                let Some(new_path) = iter.next() else {
                    break;
                };
                if !temp_set.contains(old_path) {
                    push_path(old_path);
                }
                if !temp_set.contains(new_path) {
                    push_path(new_path);
                }
            }
            b'C' => {
                let Some(_old_path) = iter.next() else {
                    break;
                };
                let Some(new_path) = iter.next() else {
                    break;
                };
                if !temp_set.contains(new_path) {
                    push_path(new_path);
                }
            }
            _ => {
                let Some(path) = iter.next() else {
                    break;
                };
                if !temp_set.contains(path) {
                    push_path(path);
                }
            }
        }
    }
    Ok(missing)
}

pub(super) fn collect_name_status_z_paths(stdout: &[u8]) -> std::collections::HashSet<&[u8]> {
    let mut out = std::collections::HashSet::new();
    let mut iter = stdout.split(|&b| b == 0);
    while let Some(status) = iter.next() {
        if status.is_empty() {
            continue;
        }
        match status[0] {
            b'R' | b'C' => {
                if let Some(old_path) = iter.next()
                    && !old_path.is_empty()
                {
                    out.insert(old_path);
                }
                if let Some(new_path) = iter.next()
                    && !new_path.is_empty()
                {
                    out.insert(new_path);
                }
            }
            _ => {
                if let Some(path) = iter.next()
                    && !path.is_empty()
                {
                    out.insert(path);
                }
            }
        }
    }
    out
}

pub(super) fn bytes_to_os_string(raw: &[u8]) -> OsString {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        OsStr::from_bytes(raw).to_os_string()
    }
    #[cfg(not(unix))]
    {
        OsString::from(String::from_utf8_lossy(raw).into_owned())
    }
}

pub(super) fn diff_real_index_paths(
    repo_path: &Path,
    target_ref: &str,
    paths: &[OsString],
) -> Result<(String, i32, i32)> {
    // Pass `--literal-pathspecs` so filenames containing globs (`*.txt`) or pathspec magic
    // (`:(...)`) never match sibling files and double-count their diffs.
    let mut patch_args: Vec<&OsStr> = vec![
        OsStr::new("--literal-pathspecs"),
        OsStr::new("diff"),
        OsStr::new("--no-ext-diff"),
        OsStr::new("--src-prefix=a/"),
        OsStr::new("--dst-prefix=b/"),
        OsStr::new("--cached"),
        OsStr::new("--no-color"),
        OsStr::new(target_ref),
        OsStr::new("--"),
    ];
    patch_args.extend(paths.iter().map(OsString::as_os_str));
    let patch = git_checked(repo_path, patch_args)?;
    let (added, deleted) = numstat_real_index_paths(repo_path, target_ref, paths)?;
    Ok((patch, added, deleted))
}

pub(super) fn numstat_real_index_paths(
    repo_path: &Path,
    target_ref: &str,
    paths: &[OsString],
) -> Result<(i32, i32)> {
    let mut args: Vec<&OsStr> = vec![
        OsStr::new("--no-optional-locks"),
        OsStr::new("--literal-pathspecs"),
        OsStr::new("diff"),
        OsStr::new("--cached"),
        OsStr::new("--numstat"),
        OsStr::new("-z"),
        OsStr::new(target_ref),
        OsStr::new("--"),
    ];
    args.extend(paths.iter().map(OsString::as_os_str));
    let numstat = git_output_bytes(repo_path, args)?;
    Ok(parse_numstat_z(&numstat))
}

/// Returns `Ok(true)` if the working tree matches `target_ref` (no tracked differences),
/// `Ok(false)` if differences exist, and `Err` on actual Git failure.
pub(super) fn git_worktree_diff_quiet(repo_path: &Path, target_ref: &str) -> Result<bool> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["--no-optional-locks", "diff", "--quiet", target_ref, "--"])
        .output()
        .with_context(|| format!("execute git diff --quiet in {}", repo_path.display()))?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => anyhow::bail!(
            "git diff --quiet {target_ref} failed in {}: {}",
            repo_path.display(),
            String::from_utf8_lossy(&output.stderr)
        ),
    }
}

/// Returns `Ok(true)` if the repository's real `.git/index` matches `target_ref` (no staged
/// differences), `Ok(false)` if staged differences exist, and `Err` on actual Git failure.
pub(super) fn git_real_index_diff_quiet(repo_path: &Path, target_ref: &str) -> Result<bool> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo_path)
        .env("GIT_TERMINAL_PROMPT", "0")
        .args([
            "--no-optional-locks",
            "diff",
            "--cached",
            "--quiet",
            target_ref,
            "--",
        ])
        .output()
        .with_context(|| {
            format!(
                "execute git diff --cached --quiet in {}",
                repo_path.display()
            )
        })?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => anyhow::bail!(
            "git diff --cached --quiet {target_ref} failed in {}: {}",
            repo_path.display(),
            String::from_utf8_lossy(&output.stderr)
        ),
    }
}

pub(super) fn parse_numstat_z(stdout: &[u8]) -> (i32, i32) {
    let (added, deleted, _) = parse_numstat_z_with_paths(stdout);
    (added, deleted)
}

pub(super) fn parse_numstat_z_with_paths(
    stdout: &[u8],
) -> (i32, i32, std::collections::HashSet<&[u8]>) {
    let mut added: i64 = 0;
    let mut deleted: i64 = 0;
    let mut paths = std::collections::HashSet::new();
    let mut iter = stdout.split(|&b| b == 0);
    while let Some(rec) = iter.next() {
        if rec.is_empty() {
            continue;
        }
        let mut tabs = rec
            .iter()
            .enumerate()
            .filter_map(|(idx, &b)| (b == b'\t').then_some(idx));
        let Some(t1) = tabs.next() else {
            continue;
        };
        let Some(t2) = tabs.next() else {
            continue;
        };
        if let Ok(a_str) = std::str::from_utf8(&rec[..t1])
            && let Ok(a) = a_str.parse::<i64>()
        {
            added = added.saturating_add(a);
        }
        if let Ok(d_str) = std::str::from_utf8(&rec[t1 + 1..t2])
            && let Ok(d) = d_str.parse::<i64>()
        {
            deleted = deleted.saturating_add(d);
        }
        // In `-z` mode, renames/copies emit `<added>\t<deleted>\t\0<old>\0<new>\0`.
        if t2 + 1 == rec.len() {
            if let Some(old_path) = iter.next()
                && !old_path.is_empty()
            {
                paths.insert(old_path);
            }
            if let Some(new_path) = iter.next()
                && !new_path.is_empty()
            {
                paths.insert(new_path);
            }
        } else {
            let path = &rec[t2 + 1..];
            if !path.is_empty() {
                paths.insert(path);
            }
        }
    }
    (
        added.min(i32::MAX as i64) as i32,
        deleted.min(i32::MAX as i64) as i32,
        paths,
    )
}
