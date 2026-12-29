use base64::{Engine, engine::general_purpose::STANDARD};
use std::{fs, path::Path, process::Command, time::Duration};

// Match the host's MAX_FILE_ATTACHMENT_BYTES for local file anchors.
const MAX_BYTES: usize = 25 * 1024 * 1024;
const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

fn decode(data: &str, limit: usize) -> Result<Vec<u8>, String> {
    // Check before allocating, then account for padding in the last quartet.
    if data.len() > limit.div_ceil(3) * 4 {
        return Err("Pasted image exceeds the 25 MiB attachment limit".into());
    }
    let bytes = STANDARD
        .decode(data)
        .map_err(|e| format!("decode image: {e}"))?;
    if bytes.len() > limit {
        return Err("Pasted image exceeds the 25 MiB attachment limit".into());
    }
    if bytes.is_empty() {
        return Err("Pasted image is empty".into());
    }
    Ok(bytes)
}

pub(super) fn save_image(mime: &str, data: &str) -> Result<String, String> {
    let extension = match mime {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        _ => return Err(format!("Unsupported pasted image format: {mime}")),
    };
    let bytes = decode(data, MAX_BYTES)?;
    write_attachment(
        &std::env::temp_dir().join("devcroft-attachments"),
        extension,
        |path| {
            fs::write(path, bytes).map_err(|e| format!("save pasted image: {e}"))?;
            Ok(true)
        },
    )?
    .ok_or_else(|| "Pasted image is empty".into())
}

pub(super) fn paste_image() -> Result<Option<String>, String> {
    write_attachment(
        &std::env::temp_dir().join("devcroft-attachments"),
        "png",
        read_clipboard,
    )
}

fn evict_old_files(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(id) = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.strip_prefix("clipboard-"))
        else {
            continue;
        };
        // Earlier releases used milliseconds instead of UUIDs.
        if (uuid::Uuid::parse_str(id).is_ok() || id.parse::<u64>().is_ok())
            && matches!(
                path.extension().and_then(|s| s.to_str()),
                Some("png" | "jpg" | "gif" | "webp")
            )
            && let Ok(meta) = entry.metadata()
            && meta.is_file()
            && let Ok(modified) = meta.modified()
            && modified.elapsed().is_ok_and(|age| age > MAX_AGE)
        {
            let _ = fs::remove_file(path);
        }
    }
}

fn write_attachment(
    dir: &Path,
    extension: &str,
    write: impl FnOnce(&Path) -> Result<bool, String>,
) -> Result<Option<String>, String> {
    fs::create_dir_all(dir).map_err(|e| format!("create attachment dir: {e}"))?;
    if dir.is_symlink() {
        return Err("Invalid attachment directory".into());
    }
    evict_old_files(dir);
    let target = dir.join(format!("clipboard-{}.{extension}", uuid::Uuid::new_v4()));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(&target)
        .map_err(|e| format!("create attachment: {e}"))?;
    let result = write(&target).and_then(|saved| {
        if !saved {
            return Ok(None);
        }
        let len = fs::metadata(&target)
            .map_err(|e| format!("read attachment: {e}"))?
            .len();
        if len == 0 {
            return Ok(None);
        }
        if len > MAX_BYTES as u64 {
            return Err("Pasted image exceeds the 25 MiB attachment limit".into());
        }
        Ok(Some(target.to_string_lossy().into_owned()))
    });
    if !matches!(result, Ok(Some(_))) {
        let _ = fs::remove_file(target);
    }
    result
}

fn read_clipboard(target: &Path) -> Result<bool, String> {
    #[cfg(target_os = "macos")]
    {
        let script = "on run argv\nset targetPath to (item 1 of argv)\ntry\nset imgData to (the clipboard as «class PNGf»)\nset outFile to open for access (POSIX file targetPath) with write permission\nset eof outFile to 0\nwrite imgData to outFile\nclose access outFile\nreturn targetPath\non error\ntry\nclose access (POSIX file targetPath)\nend try\nreturn \"\"\nend try\nend run";
        let output = Command::new("osascript")
            .arg("-e")
            .arg(script)
            .arg("--")
            .arg(target)
            .output()
            .map_err(|e| format!("read clipboard image: {e}"))?;
        Ok(output.status.success() && !output.stdout.trim_ascii().is_empty())
    }

    #[cfg(target_os = "linux")]
    {
        let prefer_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
        let candidates: &[(&str, &[&str])] = if prefer_wayland {
            &[
                ("wl-paste", &["--no-newline", "--type", "image/png"]),
                (
                    "xclip",
                    &["-selection", "clipboard", "-t", "image/png", "-o"],
                ),
            ]
        } else {
            &[
                (
                    "xclip",
                    &["-selection", "clipboard", "-t", "image/png", "-o"],
                ),
                ("wl-paste", &["--no-newline", "--type", "image/png"]),
            ]
        };
        let mut found_tool = false;
        for (bin, args) in candidates {
            match Command::new(bin).args(*args).output() {
                Ok(output) => {
                    found_tool = true;
                    if output.status.success() && !output.stdout.is_empty() {
                        std::fs::write(target, &output.stdout)
                            .map_err(|e| format!("write clipboard image: {e}"))?;
                        return Ok(true);
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                Err(err) => return Err(format!("read clipboard image via {bin}: {err}")),
            }
        }
        if !found_tool {
            return Err(
                "Clipboard image paste on Linux requires 'wl-paste' (Wayland) or 'xclip' (X11)."
                    .to_owned(),
            );
        }
        Ok(false)
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = target;
        Err("Clipboard image paste is not supported on this platform.".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checks_encoded_and_decoded_size() {
        assert_eq!(decode("YQ==", 1).unwrap(), b"a");
        assert!(decode("YWI=", 1).is_err());
        assert!(decode("YWJjZA==", 1).is_err());
        assert!(decode("", 1).is_err());
    }
    #[test]
    fn failed_or_empty_pastes_leave_no_files() {
        let dir = tempfile::tempdir().unwrap();
        for result in [Ok(true), Ok(false), Err("failed".to_owned())] {
            let outcome = write_attachment(dir.path(), "png", |_| result);
            assert!(!matches!(outcome, Ok(Some(_))));
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        }
    }

    #[test]
    fn prunes_only_expired_attachments_and_uses_unique_names() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["clipboard-123.png", "keep.png", "clipboard-other.png"] {
            fs::File::create(dir.path().join(name))
                .unwrap()
                .set_modified(std::time::SystemTime::UNIX_EPOCH)
                .unwrap();
        }
        let save = || {
            write_attachment(dir.path(), "png", |path| {
                fs::write(path, b"image").unwrap();
                Ok(true)
            })
            .unwrap()
            .unwrap()
        };
        let first = save();
        assert_ne!(first, save());
        assert!(Path::new(&first).exists());
        assert!(!dir.path().join("clipboard-123.png").exists());
        assert!(dir.path().join("keep.png").exists());
        assert!(dir.path().join("clipboard-other.png").exists());
    }
}
