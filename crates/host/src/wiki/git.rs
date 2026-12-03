use std::{
    path::Path,
    process::{Command, Output},
};

use crate::error::HostError;

use super::{metadata, regular_file, replace_file};

fn command(root: &Path, args: &[&str]) -> Result<Output, HostError> {
    let mut cmd = Command::new("git");
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            cmd.env_remove(key);
        }
    }
    Ok(cmd
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .current_dir(root)
        .args([
            "--literal-pathspecs",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.autocrlf=false",
            "-c",
            "user.name=Devcroft Wiki",
            "-c",
            "user.email=wiki@devcroft.local",
        ])
        .args(args)
        .output()?)
}

fn run(root: &Path, args: &[&str]) -> Result<Vec<u8>, HostError> {
    let result = command(root, args)?;
    if result.status.success() {
        return Ok(result.stdout);
    }
    Err(HostError::Internal(anyhow::anyhow!(
        "Wiki git {} failed: {}",
        args[0],
        String::from_utf8_lossy(&result.stderr).trim()
    )))
}

fn text(root: &Path, args: &[&str]) -> Result<String, HostError> {
    String::from_utf8(run(root, args)?)
        .map_err(|_| HostError::FailedPrecondition("Wiki Git history is not UTF-8.".into()))
}

pub(super) fn ensure_repository(root: &Path) -> Result<(), HostError> {
    if let Some(meta) = metadata(&root.join(".git"))? {
        if !meta.is_dir() {
            return Err(HostError::FailedPrecondition(
                "The Wiki Git metadata must be a directory.".into(),
            ));
        }
    } else {
        run(root, &["init", "--quiet"])?;
    }
    if command(root, &["rev-parse", "--verify", "--quiet", "HEAD"])?
        .status
        .success()
    {
        return Ok(());
    }

    let path = root.join(".gitignore");
    if let Some(meta) = metadata(&path)?
        && !meta.is_file()
    {
        return Err(HostError::FailedPrecondition(
            "Wiki .gitignore must be a regular file.".into(),
        ));
    }
    let mut contents = String::from_utf8(regular_file(&path, 64 * 1024)?.unwrap_or_default())
        .map_err(|_| HostError::FailedPrecondition("Wiki .gitignore must be UTF-8.".into()))?;
    if !contents.lines().any(|line| line == "/.devcroft-wiki.db*") {
        if !contents.is_empty() && !contents.ends_with('\n') {
            contents.push('\n');
        }
        contents.push_str("/.devcroft-wiki.db*\n");
        replace_file(&path, Some(contents.as_bytes()))?;
    }
    commit(root, ".gitignore", true, "Initialize Devcroft Wiki")?;
    Ok(())
}

fn verify_content_attributes(root: &Path, relative: &str) -> Result<(), HostError> {
    let output = text(
        root,
        &[
            "check-attr",
            "-z",
            "filter",
            "text",
            "eol",
            "crlf",
            "ident",
            "working-tree-encoding",
            "--",
            relative,
        ],
    )?;
    for fields in output
        .split_terminator('\0')
        .collect::<Vec<_>>()
        .chunks_exact(3)
    {
        if !matches!(fields[2], "unspecified" | "unset") {
            return Err(HostError::FailedPrecondition(format!(
                "Git attribute '{}' can rewrite the bytes of Wiki file '{relative}'. Remove it before committing the file.",
                fields[1]
            )));
        }
    }
    Ok(())
}

pub(super) fn commit(
    root: &Path,
    relative: &str,
    exists: bool,
    message: &str,
) -> Result<String, HostError> {
    if exists {
        verify_content_attributes(root, relative)?;
        // A new path needs an intent-to-add entry before a path-limited commit.
        run(root, &["add", "--intent-to-add", "--force", "--", relative])?;
    }
    run(
        root,
        &[
            "commit",
            "--quiet",
            "--only",
            "--allow-empty",
            "-m",
            message,
            "--",
            relative,
        ],
    )?;
    Ok(text(root, &["rev-parse", "HEAD"])?.trim().to_owned())
}

pub(super) fn restore_untracked_index(root: &Path, relative: &str) {
    let _ = run(root, &["reset", "--quiet", "HEAD", "--", relative]);
}

pub(super) fn is_tracked(root: &Path, relative: &str) -> Result<bool, HostError> {
    Ok(!run(root, &["ls-files", "-z", "--", relative])?.is_empty())
}

pub(super) fn validate_oid(oid: &str) -> Result<(), HostError> {
    if !matches!(oid.len(), 40 | 64) || !oid.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(HostError::InvalidArgument(
            "A full Wiki commit ID is required.".into(),
        ));
    }
    Ok(())
}

pub(super) fn blob(
    root: &Path,
    revision: &str,
    relative: &str,
) -> Result<Option<Vec<u8>>, HostError> {
    let record = text(root, &["ls-tree", "-z", revision, "--", relative])?;
    if record.is_empty() {
        return Ok(None);
    }
    let mut fields = record.split_ascii_whitespace();
    let mode = fields.next();
    let kind = fields.next();
    let oid = fields.next();
    match (mode, kind, oid) {
        (Some("100644" | "100755"), Some("blob"), Some(oid)) => {
            Ok(Some(run(root, &["cat-file", "blob", oid])?))
        }
        _ => Err(HostError::FailedPrecondition(
            "The selected Wiki version is not a regular file.".into(),
        )),
    }
}

pub(super) fn parent_blob(
    root: &Path,
    oid: &str,
    relative: &str,
) -> Result<Option<Vec<u8>>, HostError> {
    let parents = text(root, &["show", "--no-patch", "--format=%P", oid])?;
    match parents.split_whitespace().next() {
        Some(parent) => blob(root, parent, relative),
        None => Ok(None),
    }
}

#[derive(Debug)]
pub(super) struct Commit {
    pub(super) oid: String,
    pub(super) time_ms: i64,
    message: String,
}

impl Commit {
    pub(super) fn trailer(&self, key: &str) -> &str {
        self.message
            .lines()
            .rev()
            .find_map(|line| {
                line.split_once(": ")
                    .filter(|(label, _)| *label == key)
                    .map(|(_, value)| value)
            })
            .unwrap_or_default()
    }
}

fn log(root: &Path, args: &[&str]) -> Result<Vec<Commit>, HostError> {
    let mut command = vec!["log", "-z", "--format=%H%x00%ct%x00%B"];
    command.extend_from_slice(args);
    let output = text(root, &command)?;
    Ok(output
        .trim_end_matches('\0')
        .split('\0')
        .collect::<Vec<_>>()
        .chunks_exact(3)
        .map(|record| Commit {
            oid: record[0].to_owned(),
            time_ms: record[1]
                .parse::<i64>()
                .unwrap_or_default()
                .saturating_mul(1000),
            message: record[2].to_owned(),
        })
        .collect())
}

pub(super) fn find_command(root: &Path, command_id: &str) -> Result<Option<Commit>, HostError> {
    let grep = format!("--grep=Devcroft-Command-Id: {command_id}");
    Ok(log(root, &["--fixed-strings", &grep, "HEAD"])?
        .into_iter()
        .find(|commit| commit.trailer("Devcroft-Command-Id") == command_id))
}

pub(super) fn history(root: &Path, relative: &str) -> Result<Vec<Commit>, HostError> {
    log(root, &["HEAD", "--", relative])
}

pub(super) fn require_entry_commit(
    root: &Path,
    relative: &str,
    oid: &str,
) -> Result<String, HostError> {
    validate_oid(oid)?;
    history(root, relative)?
        .into_iter()
        .find(|commit| commit.oid == oid)
        .map(|commit| commit.oid)
        .ok_or_else(|| {
            HostError::NotFound("This commit is not in the entry's Wiki history.".into())
        })
}
