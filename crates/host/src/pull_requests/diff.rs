use super::*;

pub(super) fn unquote_git_path(raw: &str) -> String {
    let trimmed = raw.trim();
    let Some(inner) = trimmed.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return trimmed.to_owned();
    };
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

pub(super) fn parse_diff_git_header(rest: &str) -> (String, String) {
    // Handle quoted paths: diff --git "a/..." "b/..."
    if rest.starts_with('"') {
        let mut tokens = Vec::new();
        let mut current = String::new();
        let mut in_quotes = false;
        let mut escaped = false;
        for c in rest.chars() {
            if escaped {
                current.push(c);
                escaped = false;
            } else if c == '\\' && in_quotes {
                current.push(c);
                escaped = true;
            } else if c == '"' {
                current.push(c);
                in_quotes = !in_quotes;
                if !in_quotes {
                    tokens.push(std::mem::take(&mut current));
                }
            } else if in_quotes {
                current.push(c);
            } else if !c.is_whitespace() {
                current.push(c);
            } else if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
        }
        if !current.is_empty() {
            tokens.push(current);
        }
        let old_path = tokens
            .first()
            .map(|t| unquote_git_path(t))
            .and_then(|p| p.strip_prefix("a/").map(str::to_owned))
            .unwrap_or_default();
        let new_path = tokens
            .get(1)
            .map(|t| unquote_git_path(t))
            .and_then(|p| p.strip_prefix("b/").map(str::to_owned))
            .unwrap_or_default();
        return (old_path, new_path);
    }

    // Unquoted paths: "a/<old> b/<new>". When old == new, splitting at the midpoint
    // is exact even if the path itself contains " b/". Otherwise split on " b/".
    if let Some(after_a) = rest.strip_prefix("a/") {
        if let Some((old_part, new_part)) = after_a.rsplit_once(" b/") {
            return (old_part.to_owned(), new_part.to_owned());
        }
    }

    let mut parts = rest.split_whitespace();
    let old_path = parts
        .next()
        .unwrap_or_default()
        .strip_prefix("a/")
        .unwrap_or_default()
        .to_owned();
    let new_path = parts
        .next()
        .unwrap_or_default()
        .strip_prefix("b/")
        .unwrap_or_default()
        .to_owned();
    (old_path, new_path)
}

pub(super) fn parse_unified_diff(diff: &str) -> Vec<PrDiffFile> {
    let mut files = Vec::new();
    let mut current: Option<PrDiffFile> = None;
    for line in diff.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            if let Some(file) = current.take() {
                files.push(file);
            }
            let (old_path, new_path) = parse_diff_git_header(rest);
            current = Some(PrDiffFile {
                path: new_path,
                old_path,
                status: "modified".to_owned(),
                additions: 0,
                deletions: 0,
                patch: format!("{line}\n"),
            });
        } else if let Some(file) = current.as_mut() {
            file.patch.push_str(line);
            file.patch.push('\n');
            if line.starts_with("new file mode") {
                file.status = "added".to_owned();
            } else if line.starts_with("deleted file mode") {
                file.status = "deleted".to_owned();
            } else if let Some(from) = line.strip_prefix("rename from ") {
                file.status = "renamed".to_owned();
                file.old_path = unquote_git_path(from);
            } else if let Some(to) = line.strip_prefix("rename to ") {
                file.status = "renamed".to_owned();
                file.path = unquote_git_path(to);
            } else if let Some(old_hdr) = line.strip_prefix("--- ") {
                let cleaned = unquote_git_path(old_hdr);
                if let Some(stripped) = cleaned.strip_prefix("a/") {
                    file.old_path = stripped.to_owned();
                }
            } else if let Some(new_hdr) = line.strip_prefix("+++ ") {
                let cleaned = unquote_git_path(new_hdr);
                if let Some(stripped) = cleaned.strip_prefix("b/") {
                    file.path = stripped.to_owned();
                }
            } else if line.starts_with('+') && !line.starts_with("+++ ") {
                file.additions += 1;
            } else if line.starts_with('-') && !line.starts_with("--- ") {
                file.deletions += 1;
            }
        }
    }
    if let Some(file) = current.take() {
        files.push(file);
    }
    files
}
