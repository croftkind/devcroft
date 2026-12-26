use super::*;

pub(super) fn validate_repo_rel_path(rel_path: &str) -> Result<PathBuf> {
    // Do NOT trim: filenames with leading or trailing spaces are valid on POSIX filesystems.
    ensure!(!rel_path.is_empty(), "file_path is required");
    ensure!(
        !rel_path.contains('\0'),
        "file_path must not contain NUL bytes"
    );
    let path = Path::new(rel_path);
    ensure!(!path.is_absolute(), "file_path must be relative");
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::Normal(seg) => {
                ensure!(seg != ".git", "cannot modify .git internals");
                normalized.push(seg);
            }
            std::path::Component::CurDir => {}
            _ => anyhow::bail!("file_path '{rel_path}' contains disallowed path components"),
        }
    }
    ensure!(
        !normalized.as_os_str().is_empty(),
        "file_path must point to a file"
    );
    Ok(normalized)
}

pub(super) fn ensure_parent_contained(repo_path: &Path, rel: &Path) -> Result<()> {
    let canonical_root = fs::canonicalize(repo_path)
        .with_context(|| format!("canonicalize repo root {}", repo_path.display()))?;
    let mut cur = repo_path.to_path_buf();
    if let Some(parent) = rel.parent() {
        for comp in parent.components() {
            cur.push(comp);
            if let Ok(meta) = fs::symlink_metadata(&cur) {
                ensure!(
                    !meta.file_type().is_symlink(),
                    "refusing to traverse symlink parent '{}'",
                    cur.display()
                );
                let canon = fs::canonicalize(&cur)
                    .with_context(|| format!("canonicalize parent {}", cur.display()))?;
                ensure!(
                    canon.starts_with(&canonical_root),
                    "path '{}' escapes repository root",
                    rel.display()
                );
            }
        }
    }
    Ok(())
}

pub(super) fn git_head_object_type(repo_path: &Path, rel_path: &str) -> Option<String> {
    let out = Command::new("git")
        .arg("--literal-pathspecs")
        .arg("-C")
        .arg(repo_path)
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["cat-file", "-t", &format!("HEAD:{rel_path}")])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

pub(super) fn run_git_apply_stdin(
    repo_path: &Path,
    args: &[&str],
    patch_bytes: &[u8],
) -> Result<std::process::Output> {
    use std::io::Write as _;
    use std::process::Stdio;

    let mut child = Command::new("git")
        .arg("--literal-pathspecs")
        .arg("-C")
        .arg(repo_path)
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("spawn git {:?} in {}", args, repo_path.display()))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(patch_bytes)
            .with_context(|| format!("write patch stdin to git in {}", repo_path.display()))?;
    }
    child
        .wait_with_output()
        .with_context(|| format!("wait for git {:?} in {}", args, repo_path.display()))
}

pub(super) fn verify_patch_targets_only(
    repo_path: &Path,
    expected_rel_path: &str,
    patch_bytes: &[u8],
) -> Result<()> {
    let out = run_git_apply_stdin(repo_path, &["apply", "--numstat", "-z", "-"], patch_bytes)?;
    ensure!(
        out.status.success(),
        "invalid hunk patch: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut paths = Vec::new();
    let raw = &out.stdout;
    let mut i = 0usize;
    while i < raw.len() {
        let Some(tab1) = raw[i..].iter().position(|&b| b == b'\t') else {
            break;
        };
        let after1 = i + tab1 + 1;
        let Some(tab2) = raw[after1..].iter().position(|&b| b == b'\t') else {
            break;
        };
        let path_start = after1 + tab2 + 1;
        if path_start >= raw.len() {
            break;
        }
        if raw[path_start] == 0 {
            // Rename entry: `\0<old>\0<new>\0`
            let old_start = path_start + 1;
            let Some(old_end_rel) = raw[old_start..].iter().position(|&b| b == 0) else {
                break;
            };
            let new_start = old_start + old_end_rel + 1;
            let Some(new_end_rel) = raw[new_start..].iter().position(|&b| b == 0) else {
                break;
            };
            paths.push(
                String::from_utf8_lossy(&raw[old_start..old_start + old_end_rel]).into_owned(),
            );
            paths.push(
                String::from_utf8_lossy(&raw[new_start..new_start + new_end_rel]).into_owned(),
            );
            i = new_start + new_end_rel + 1;
        } else {
            let Some(nul_rel) = raw[path_start..].iter().position(|&b| b == 0) else {
                break;
            };
            paths
                .push(String::from_utf8_lossy(&raw[path_start..path_start + nul_rel]).into_owned());
            i = path_start + nul_rel + 1;
        }
    }
    ensure!(
        paths.len() == 1 && paths[0] == expected_rel_path,
        "hunk patch targets {:?}, expected only '{expected_rel_path}'",
        paths
    );
    Ok(())
}

pub(super) fn parse_hunk_old_span(line: &str) -> Option<(usize, usize)> {
    let rest = line.strip_prefix("@@ -")?;
    let space = rest.find(' ')?;
    let old_part = &rest[..space];
    if let Some((start_s, count_s)) = old_part.split_once(',') {
        Some((start_s.parse().ok()?, count_s.parse().ok()?))
    } else {
        Some((old_part.parse().ok()?, 1))
    }
}

pub(super) fn spans_overlap(a: (usize, usize), b: (usize, usize)) -> bool {
    let (a_start, a_count) = a;
    let (b_start, b_count) = b;
    let a_end = a_start + a_count.max(1);
    let b_end = b_start + b_count.max(1);
    a_start < b_end && b_start < a_end
}

pub(super) fn build_overlapping_staged_u0_patch(
    repo_path: &Path,
    rel_str: &str,
    hunk_patch: &str,
) -> Result<Option<Vec<u8>>> {
    let target_spans: Vec<(usize, usize)> =
        hunk_patch.lines().filter_map(parse_hunk_old_span).collect();
    if target_spans.is_empty() {
        return Ok(None);
    }
    let diff_out = Command::new("git")
        .arg("--literal-pathspecs")
        .arg("-C")
        .arg(repo_path)
        .env("GIT_TERMINAL_PROMPT", "0")
        .args([
            "diff",
            "--cached",
            "--no-ext-diff",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--no-color",
            "-U0",
            "HEAD",
            "--",
            rel_str,
        ])
        .output()
        .with_context(|| format!("git diff --cached -U0 for {rel_str}"))?;
    if !diff_out.status.success() || diff_out.stdout.is_empty() {
        return Ok(None);
    }
    let text = String::from_utf8_lossy(&diff_out.stdout);
    let mut header_lines: Vec<&str> = Vec::new();
    let mut hunks: Vec<((usize, usize), Vec<&str>)> = Vec::new();
    let mut current: Option<((usize, usize), Vec<&str>)> = None;

    for line in text.lines() {
        if let Some(span) = parse_hunk_old_span(line) {
            if let Some(prev) = current.take() {
                hunks.push(prev);
            }
            current = Some((span, vec![line]));
        } else if let Some((_, ref mut lines)) = current {
            lines.push(line);
        } else {
            header_lines.push(line);
        }
    }
    if let Some(prev) = current {
        hunks.push(prev);
    }

    let mut matched_lines: Vec<&str> = Vec::new();
    for (span, lines) in hunks {
        if target_spans.iter().any(|&t| spans_overlap(t, span)) {
            matched_lines.extend(lines);
        }
    }
    if matched_lines.is_empty() {
        return Ok(None);
    }
    let mut out = String::new();
    for l in header_lines {
        out.push_str(l);
        out.push('\n');
    }
    for l in matched_lines {
        out.push_str(l);
        out.push('\n');
    }
    Ok(Some(out.into_bytes()))
}

pub fn discard_file_changes(
    repo_path: &Path,
    file_path: &str,
    old_path: Option<&str>,
) -> Result<()> {
    // Validate ALL paths, containment, and non-directory targets before any mutation.
    let rel = validate_repo_rel_path(file_path)?;
    let rel_str = rel.to_string_lossy().to_string();
    ensure_parent_contained(repo_path, &rel)?;

    let validated_old = if let Some(old) = old_path.filter(|s| !s.is_empty()) {
        let old_rel = validate_repo_rel_path(old)?;
        ensure_parent_contained(repo_path, &old_rel)?;
        let old_str = old_rel.to_string_lossy().to_string();
        if old_str != rel_str {
            let old_target = repo_path.join(&old_rel);
            if let Ok(meta) = fs::symlink_metadata(&old_target) {
                ensure!(
                    !meta.is_dir() || meta.file_type().is_symlink(),
                    "cannot discard directory target '{old_str}'"
                );
            }
            if git_head_object_type(repo_path, &old_str).as_deref() == Some("tree") {
                anyhow::bail!("cannot discard tracked directory target '{old_str}'");
            }
            Some(old_str)
        } else {
            None
        }
    } else {
        None
    };

    let target = repo_path.join(&rel);
    if let Ok(meta) = fs::symlink_metadata(&target) {
        ensure!(
            !meta.is_dir() || meta.file_type().is_symlink(),
            "cannot discard directory target '{rel_str}'"
        );
    }
    let head_type = git_head_object_type(repo_path, &rel_str);
    ensure!(
        head_type.as_deref() != Some("tree"),
        "cannot discard tracked directory target '{rel_str}'"
    );
    let in_head = head_type.is_some();

    if in_head {
        let output = Command::new("git")
            .arg("--literal-pathspecs")
            .arg("-C")
            .arg(repo_path)
            .env("GIT_TERMINAL_PROMPT", "0")
            .args(["checkout", "HEAD", "--", &rel_str])
            .output()
            .with_context(|| format!("git checkout HEAD -- {rel_str}"))?;
        ensure!(
            output.status.success(),
            "git checkout HEAD -- {rel_str} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    } else {
        // Untracked or newly staged file: unstage if needed and remove from worktree.
        let _ = Command::new("git")
            .arg("--literal-pathspecs")
            .arg("-C")
            .arg(repo_path)
            .env("GIT_TERMINAL_PROMPT", "0")
            .args([
                "rm",
                "--cached",
                "--force",
                "--ignore-unmatch",
                "--",
                &rel_str,
            ])
            .output();
        if fs::symlink_metadata(&target).is_ok() {
            fs::remove_file(&target)
                .with_context(|| format!("remove untracked file {}", target.display()))?;
        }
    }

    if let Some(old_str) = validated_old {
        if git_head_object_type(repo_path, &old_str).as_deref() == Some("blob") {
            let output = Command::new("git")
                .arg("--literal-pathspecs")
                .arg("-C")
                .arg(repo_path)
                .env("GIT_TERMINAL_PROMPT", "0")
                .args(["checkout", "HEAD", "--", &old_str])
                .output()
                .with_context(|| format!("git checkout HEAD -- {old_str}"))?;
            ensure!(
                output.status.success(),
                "git checkout HEAD -- {old_str} failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }

    Ok(())
}

pub fn discard_hunk_changes(repo_path: &Path, file_path: &str, hunk_patch: &str) -> Result<()> {
    let rel = validate_repo_rel_path(file_path)?;
    let rel_str = rel.to_string_lossy().to_string();
    ensure_parent_contained(repo_path, &rel)?;
    ensure!(!hunk_patch.trim().is_empty(), "hunk_patch is required");

    let target = repo_path.join(&rel);
    if let Ok(meta) = fs::symlink_metadata(&target) {
        ensure!(
            !meta.is_dir() || meta.file_type().is_symlink(),
            "cannot discard directory target '{rel_str}'"
        );
    }

    let mut patch_bytes = hunk_patch.as_bytes().to_vec();
    if !patch_bytes.ends_with(b"\n") {
        patch_bytes.push(b'\n');
    }

    // Bind the patch strictly to the validated target path before checking or applying.
    verify_patch_targets_only(repo_path, &rel_str, &patch_bytes)?;

    // Precheck both worktree and index applicability BEFORE mutating anything.
    let worktree_check = run_git_apply_stdin(
        repo_path,
        &["apply", "--check", "-R", "--whitespace=nowarn", "-"],
        &patch_bytes,
    )?;
    let index_check = run_git_apply_stdin(
        repo_path,
        &[
            "apply",
            "--check",
            "-R",
            "--cached",
            "--whitespace=nowarn",
            "-",
        ],
        &patch_bytes,
    )?;

    let worktree_ok = worktree_check.status.success();
    let index_ok = index_check.status.success();
    ensure!(
        worktree_ok || index_ok,
        "git apply --check -R failed in {}: {}",
        repo_path.display(),
        String::from_utf8_lossy(&worktree_check.stderr)
    );

    if !worktree_ok && index_ok {
        // Staged-only hunk (worktree already matches HEAD): reverse-apply to index only.
        let cached_out = run_git_apply_stdin(
            repo_path,
            &["apply", "-R", "--cached", "--whitespace=nowarn", "-"],
            &patch_bytes,
        )?;
        ensure!(
            cached_out.status.success(),
            "git apply -R --cached failed in {}: {}",
            repo_path.display(),
            String::from_utf8_lossy(&cached_out.stderr)
        );
        return Ok(());
    }

    // Worktree hunk applies cleanly. If the exact same hunk applies to the index, reverse
    // it there too; otherwise check for overlapping staged edits (`HEAD -> index` vs
    // `HEAD -> worktree`) and reverse only the overlapping `-U0` staged hunks.
    let overlapping_staged = if index_ok {
        None
    } else {
        build_overlapping_staged_u0_patch(repo_path, &rel_str, hunk_patch)?
    };
    if let Some(ref staged_patch) = overlapping_staged {
        let check = run_git_apply_stdin(
            repo_path,
            &[
                "apply",
                "--check",
                "-R",
                "--cached",
                "--unidiff-zero",
                "--whitespace=nowarn",
                "-",
            ],
            staged_patch,
        )?;
        ensure!(
            check.status.success(),
            "git apply --check -R --cached failed for overlapping staged hunk: {}",
            String::from_utf8_lossy(&check.stderr)
        );
    }

    if index_ok {
        let cached_out = run_git_apply_stdin(
            repo_path,
            &["apply", "-R", "--cached", "--whitespace=nowarn", "-"],
            &patch_bytes,
        )?;
        ensure!(
            cached_out.status.success(),
            "git apply -R --cached failed in {}: {}",
            repo_path.display(),
            String::from_utf8_lossy(&cached_out.stderr)
        );
    } else if let Some(ref staged_patch) = overlapping_staged {
        let cached_out = run_git_apply_stdin(
            repo_path,
            &[
                "apply",
                "-R",
                "--cached",
                "--unidiff-zero",
                "--whitespace=nowarn",
                "-",
            ],
            staged_patch,
        )?;
        ensure!(
            cached_out.status.success(),
            "git apply -R --cached failed for overlapping staged hunk: {}",
            String::from_utf8_lossy(&cached_out.stderr)
        );
    }

    let output = run_git_apply_stdin(
        repo_path,
        &["apply", "-R", "--whitespace=nowarn", "-"],
        &patch_bytes,
    )?;
    ensure!(
        output.status.success(),
        "git apply -R failed in {}: {}",
        repo_path.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}
