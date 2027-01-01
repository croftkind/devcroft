use base64::{Engine, engine::general_purpose::STANDARD};
use devcroft_agent_runtime::image_codec::{self, MAX_MEDIA_IMAGE_BYTES as MAX_BYTES};
use devcroft_client::local_fs::{self, LocalFileError};
use nsh_core::prelude::*;
use std::{
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

#[derive(JsObject)]
pub struct DraftFileDto {
    pub path: String,
    pub name: String,
    pub mime_type: String,
    pub width: u32,
    pub height: u32,
    pub thumbnail_data_url: String,
}

const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

fn staging_dir_path() -> PathBuf {
    local_fs::private_staging_dir_path()
}

fn read_bounded(file: &mut File, limit: usize) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    Ok(bytes)
}

fn valid_staged_name(file: &Path) -> Option<&str> {
    let name = file.file_name()?.to_str()?;
    let stem = file.file_stem()?.to_str()?;
    let id = stem.strip_prefix("clipboard-")?;
    if !uuid::Uuid::parse_str(id).is_ok() {
        return None;
    }
    if !matches!(
        file.extension().and_then(|s| s.to_str()),
        Some("png" | "jpg" | "gif" | "webp")
    ) {
        return None;
    }
    Some(name)
}

pub(super) fn original(path: &str) -> Result<String, String> {
    original_in(&staging_dir_path(), path)
}

fn original_in(staging_dir: &Path, path: &str) -> Result<String, String> {
    let file = Path::new(path);
    let Some(name) = valid_staged_name(file) else {
        return Err("Expected a staged draft image".into());
    };
    let dir = local_fs::open_private_dir(staging_dir, false)
        .map_err(|_| "Expected a staged draft image".to_owned())?;
    let expected_dir =
        local_fs::fd_path(&dir).map_err(|_| "Expected a staged draft image".to_owned())?;
    let normalized_parent = file.parent().map(local_fs::normalize_system_path);
    if normalized_parent.as_deref() != Some(expected_dir.as_path()) {
        return Err("Expected a staged draft image".into());
    }
    let mut opened = local_fs::open_file_in(&dir, name).map_err(|e| e.to_string())?;
    let bytes = read_bounded(&mut opened, MAX_BYTES)?;
    let image = image_codec::decode(&bytes).map_err(|e| e.to_string())?;
    Ok(format!(
        "data:{};base64,{}",
        image.mime,
        STANDARD.encode(bytes)
    ))
}

fn thumbnail(path: String, name: String, bytes: &[u8]) -> Result<DraftFileDto, String> {
    let image = image_codec::decode(bytes).map_err(|e| e.to_string())?;
    let (width, height) = image.dimensions();
    let thumb = image.render(160, 0).map_err(|e| e.to_string())?;
    Ok(DraftFileDto {
        path,
        name,
        mime_type: image.mime.into(),
        width,
        height,
        thumbnail_data_url: format!("data:image/png;base64,{}", STANDARD.encode(thumb.0)),
    })
}

pub(super) fn saved(path: String) -> Result<DraftFileDto, String> {
    saved_in(&staging_dir_path(), path)
}

fn saved_in(staging_dir: &Path, path: String) -> Result<DraftFileDto, String> {
    let file = Path::new(&path);
    let Some(name) = valid_staged_name(file).map(str::to_owned) else {
        return Err("Expected a staged draft image".into());
    };
    let dir = local_fs::open_private_dir(staging_dir, false).map_err(|e| e.to_string())?;
    let expected_dir = local_fs::fd_path(&dir).map_err(|e| e.to_string())?;
    if file
        .parent()
        .map(local_fs::normalize_system_path)
        .as_deref()
        != Some(expected_dir.as_path())
    {
        return Err("Expected a staged draft image".into());
    }
    let result = local_fs::open_file_in(&dir, &name)
        .map_err(|e| e.to_string())
        .and_then(|mut opened| read_bounded(&mut opened, MAX_BYTES))
        .and_then(|bytes| thumbnail(path.clone(), name.clone(), &bytes));
    if result.is_err() {
        let _ = local_fs::unlink_in(&dir, &name);
    }
    result
}

pub(super) fn selected(path: &str) -> Result<DraftFileDto, String> {
    selected_into(&staging_dir_path(), path)
}

fn selected_into(staging_dir: &Path, path: &str) -> Result<DraftFileDto, String> {
    let file_path = Path::new(path);
    let mut opened = local_fs::open_local_file(file_path).map_err(|err| match err {
        LocalFileError::Protected => "Use the original file to attach this image".into(),
        LocalFileError::Io(e) => e.to_string(),
    })?;
    let meta = opened.metadata().map_err(|e| e.to_string())?;
    let name = file_path
        .file_name()
        .ok_or("Missing file name")?
        .to_string_lossy()
        .into_owned();
    let ext = file_path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    let bytes = read_bounded(&mut opened, MAX_BYTES)?;
    if image_codec::looks_like_image(&bytes)
        || matches!(
            ext.as_str(),
            "png" | "jpeg" | "jpg" | "gif" | "webp" | "heic" | "bmp" | "tiff" | "svg"
        )
    {
        let mut draft = thumbnail(String::new(), name, &bytes)?;
        let ext = match draft.mime_type.as_str() {
            "image/jpeg" => "jpg",
            "image/webp" => "webp",
            "image/gif" => "gif",
            _ => "png",
        };
        draft.path = write_attachment_bytes(staging_dir, ext, &bytes)?.ok_or("Empty image")?;
        return Ok(draft);
    }
    if meta.len() > 25 * 1024 * 1024 {
        return Err("File exceeds 25 MiB".into());
    }
    Ok(DraftFileDto {
        path: path.into(),
        name,
        mime_type: "application/octet-stream".into(),
        width: 0,
        height: 0,
        thumbnail_data_url: String::new(),
    })
}

pub(super) fn capture() -> Result<Option<String>, String> {
    capture_into(&staging_dir_path(), "png", |dir, name| {
        let mut cmd = Command::new("/usr/sbin/screencapture");
        cmd.args(["-i", "-x", "-t", "png"]).arg(name);
        let output = local_fs::run_command_in_dir(dir, &mut cmd)
            .map_err(|e| format!("Screenshot failed: {e}"))?;
        capture_result(
            output.status.code(),
            &String::from_utf8_lossy(&output.stderr),
        )
    })
}

fn capture_result(code: Option<i32>, stderr: &str) -> Result<bool, String> {
    let msg = stderr.trim().to_ascii_lowercase();
    if msg.contains("permission")
        || msg.contains("not authorized")
        || msg.contains("could not create image")
        || msg.contains("not permitted")
    {
        return Err("Allow Devcroft in System Settings → Privacy & Security → Screen Recording, then try again.".into());
    }
    match code {
        Some(0) => Ok(true),
        Some(1) if msg.is_empty() || msg.contains("cancel") => Ok(false),
        _ => Err(format!("Screenshot failed ({code:?}) {stderr}")),
    }
}

pub(super) fn save_image(mime: &str, bytes: &[u8]) -> Result<DraftFileDto, String> {
    save_image_in(&staging_dir_path(), mime, bytes)
}

fn save_image_in(staging_dir: &Path, mime: &str, bytes: &[u8]) -> Result<DraftFileDto, String> {
    let extension = match mime {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        _ => return Err(format!("Unsupported pasted image format: {mime}")),
    };
    if bytes.len() > MAX_BYTES {
        return Err("Image exceeds 12 MiB".into());
    }
    let image = image_codec::decode(bytes).map_err(|e| e.to_string())?;
    let path = write_attachment_bytes(staging_dir, extension, bytes)?
        .ok_or_else(|| "Pasted image is empty".to_owned())?;
    let name = Path::new(&path)
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let (width, height) = image.dimensions();
    let thumb = image.render(160, 0).map_err(|e| e.to_string())?;
    Ok(DraftFileDto {
        path,
        name,
        mime_type: image.mime.into(),
        width,
        height,
        thumbnail_data_url: format!("data:image/png;base64,{}", STANDARD.encode(thumb.0)),
    })
}

pub(super) fn paste_image() -> Result<Option<DraftFileDto>, String> {
    let staging = staging_dir_path();
    let Some(bytes) = read_clipboard_bytes()? else {
        return Ok(None);
    };
    save_image_in(&staging, "image/png", &bytes).map(Some)
}

fn evict_old_files(dir: &File) {
    let Ok(entries) = local_fs::list_dir_entries(dir) else {
        return;
    };
    for entry in entries {
        let path = Path::new(&entry.name);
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
            && entry.is_file
            && let Some(modified) = entry.modified
            && modified.elapsed().is_ok_and(|age| age > MAX_AGE)
        {
            let _ = local_fs::unlink_in(dir, &entry.name);
        }
    }
}

fn write_attachment_bytes(
    dir_path: &Path,
    extension: &str,
    bytes: &[u8],
) -> Result<Option<String>, String> {
    if bytes.is_empty() {
        return Ok(None);
    }
    if bytes.len() > MAX_BYTES {
        return Err("Pasted image exceeds the 12 MiB attachment limit".into());
    }
    stage_attachment(dir_path, extension, |mut file, _, _| {
        file.write_all(bytes)
            .and_then(|()| file.flush())
            .map_err(|e| format!("save attachment: {e}"))?;
        Ok(true)
    })
}

fn capture_into(
    dir_path: &Path,
    extension: &str,
    run_capture: impl FnOnce(&File, &str) -> Result<bool, String>,
) -> Result<Option<String>, String> {
    stage_attachment(dir_path, extension, |_, dir, name| run_capture(dir, name))
}

fn stage_attachment(
    dir_path: &Path,
    extension: &str,
    write: impl FnOnce(&File, &File, &str) -> Result<bool, String>,
) -> Result<Option<String>, String> {
    let dir = local_fs::open_private_dir(dir_path, true)
        .map_err(|e| format!("create attachment dir: {e}"))?;
    evict_old_files(&dir);
    let name = format!("clipboard-{}.{extension}", uuid::Uuid::new_v4());
    let file = local_fs::create_private_file_in(&dir, &name)
        .map_err(|e| format!("create attachment: {e}"))?;
    let result = write(&file, &dir, &name).and_then(|saved| {
        if !saved {
            return Ok(None);
        }
        // Re-open descriptor-relatively inside the retained staging directory,
        // verifying an unaliased regular file within the size limit.
        let opened =
            local_fs::open_file_in(&dir, &name).map_err(|e| format!("read attachment: {e}"))?;
        let len = opened
            .metadata()
            .map_err(|e| format!("read attachment: {e}"))?
            .len();
        if len == 0 {
            return Ok(None);
        }
        if len > MAX_BYTES as u64 {
            return Err("Pasted image exceeds the 12 MiB attachment limit".into());
        }
        let verified = local_fs::fd_path(&opened).map_err(|e| format!("read attachment: {e}"))?;
        // Confirm the staging directory path was not replaced while writing.
        let current_dir = local_fs::open_private_dir(dir_path, false)
            .map_err(|_| "Staging directory changed during attachment staging".to_owned())?;
        if !local_fs::same_file(&dir, &current_dir)
            .map_err(|e| format!("verify attachment dir: {e}"))?
        {
            return Err("Staging directory changed during attachment staging".to_owned());
        }
        Ok(Some(verified.to_string_lossy().into_owned()))
    });
    if !matches!(result, Ok(Some(_))) {
        let _ = local_fs::unlink_in(&dir, &name);
    }
    result
}

fn read_command_stdout_bounded(
    cmd: &mut Command,
    label: &str,
) -> Result<Option<Vec<u8>>, std::io::Error> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let stdout = child.stdout.take().expect("piped stdout");
    let mut bytes = Vec::new();
    let read_res = stdout.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes);
    if bytes.len() > MAX_BYTES {
        let _ = child.kill();
        let _ = child.wait();
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("{label}: image exceeds 12 MiB"),
        ));
    }
    let status = child.wait()?;
    read_res?;
    if status.success() && !bytes.is_empty() {
        Ok(Some(bytes))
    } else {
        Ok(None)
    }
}

#[cfg(target_os = "macos")]
fn read_clipboard_bytes() -> Result<Option<Vec<u8>>, String> {
    let script = concat!(
        "ObjC.import('AppKit');",
        "const pb = $.NSPasteboard.generalPasteboard;",
        "if (pb && !pb.isNil()) {",
        "  let data = pb.dataForType($.NSPasteboardTypePNG);",
        "  if (!data || data.isNil()) {",
        "    const tiff = pb.dataForType($.NSPasteboardTypeTIFF);",
        "    if (tiff && !tiff.isNil()) {",
        "      const rep = $.NSBitmapImageRep.imageRepWithData(tiff);",
        "      if (rep && !rep.isNil()) {",
        "        data = rep.representationUsingTypeProperties($.NSBitmapImageFileTypePNG, $({}));",
        "      }",
        "    }",
        "  }",
        "  if (data && !data.isNil()) {",
        "    $.NSFileHandle.fileHandleWithStandardOutput.writeData(data);",
        "  }",
        "}",
    );
    let mut cmd = Command::new("osascript");
    cmd.args(["-l", "JavaScript", "-e", script]);
    read_command_stdout_bounded(&mut cmd, "read clipboard image")
        .map_err(|e| format!("read clipboard image: {e}"))
}

#[cfg(target_os = "linux")]
fn read_clipboard_bytes() -> Result<Option<Vec<u8>>, String> {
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
        let mut cmd = Command::new(bin);
        cmd.args(*args);
        match read_command_stdout_bounded(&mut cmd, bin) {
            Ok(Some(bytes)) => return Ok(Some(bytes)),
            Ok(None) => {
                found_tool = true;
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
    Ok(None)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn read_clipboard_bytes() -> Result<Option<Vec<u8>>, String> {
    Err("Clipboard image paste is not supported on this platform.".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn picker_stages_a_preview_and_preserves_the_original() {
        let dir = tempfile::tempdir().unwrap();
        let staging = dir.path().join("staging");
        let path = dir.path().join("shot.png");
        let bytes = include_bytes!("../../fixtures/paste.png");
        fs::write(&path, bytes).unwrap();
        let image = selected_into(&staging, path.to_str().unwrap()).unwrap();
        assert_eq!(image.name, "shot.png");
        assert_eq!(image.mime_type, "image/png");
        assert!(image.width > 0 && image.height > 0);
        assert_eq!(
            fs::metadata(&staging).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let png = STANDARD
            .decode(image.thumbnail_data_url.split_once(',').unwrap().1)
            .unwrap();
        let (w, h) = image_codec::decode(&png).unwrap().dimensions();
        assert!(w.max(h) <= 160);
        fs::remove_file(&path).unwrap();
        assert_eq!(
            original_in(&staging, &image.path).unwrap(),
            format!("data:image/png;base64,{}", STANDARD.encode(bytes))
        );
        fs::remove_file(image.path).unwrap();
    }

    #[test]
    fn picker_rejects_protected_hard_links_and_swapped_parent_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let staging = dir.path().join("staging");
        let bytes = include_bytes!("../../fixtures/paste.png");

        // Protected host media directory and legacy attachments directory.
        let media_dir = dir.path().join("workspaces/ws-1/.devcroft-media");
        let legacy_dir = dir.path().join("workspaces/ws-1/attachments");
        fs::create_dir_all(&media_dir).unwrap();
        fs::create_dir_all(&legacy_dir).unwrap();
        let secret_media = media_dir.join("med-secret.png");
        let secret_legacy = legacy_dir.join("old.png");
        fs::write(&secret_media, bytes).unwrap();
        fs::write(&secret_legacy, bytes).unwrap();

        // Direct paths are rejected.
        assert!(selected_into(&staging, secret_media.to_str().unwrap()).is_err());
        assert!(selected_into(&staging, secret_legacy.to_str().unwrap()).is_err());

        // Hard-link aliases outside protected directories are rejected (nlink > 1).
        let hard_alias = dir.path().join("innocent-copy.png");
        fs::hard_link(&secret_media, &hard_alias).unwrap();
        assert!(selected_into(&staging, hard_alias.to_str().unwrap()).is_err());

        let legacy_alias = dir.path().join("innocent-legacy.png");
        fs::hard_link(&secret_legacy, &legacy_alias).unwrap();
        assert!(selected_into(&staging, legacy_alias.to_str().unwrap()).is_err());

        // Symlinked parent directory (swapped parent) is rejected even for an ordinary image.
        let real_dir = dir.path().join("real");
        fs::create_dir_all(&real_dir).unwrap();
        let ordinary = real_dir.join("ok.png");
        fs::write(&ordinary, bytes).unwrap();
        let linked_parent = dir.path().join("swapped-parent");
        symlink(&real_dir, &linked_parent).unwrap();
        assert!(selected_into(&staging, linked_parent.join("ok.png").to_str().unwrap()).is_err());
        // The non-symlinked ordinary path succeeds.
        let staged = selected_into(&staging, ordinary.to_str().unwrap()).unwrap();
        assert!(original_in(&staging, &staged.path).is_ok());

        // Hard-linking a staged file causes original() to reject it.
        let staged_alias = dir.path().join("staged-alias.png");
        fs::hard_link(&staged.path, &staged_alias).unwrap();
        assert!(original_in(&staging, &staged.path).is_err());
        fs::remove_file(&staged_alias).unwrap();
        assert!(original_in(&staging, &staged.path).is_ok());

        // A symlinked staging directory is rejected by both staging and original().
        let sym_staging = dir.path().join("sym-staging");
        symlink(&staging, &sym_staging).unwrap();
        assert!(selected_into(&sym_staging, ordinary.to_str().unwrap()).is_err());
        let forged = sym_staging.join(Path::new(&staged.path).file_name().unwrap());
        assert!(original_in(&sym_staging, forged.to_str().unwrap()).is_err());

        // A world-accessible staging directory is rejected.
        let public_staging = dir.path().join("public-staging");
        fs::create_dir_all(&public_staging).unwrap();
        fs::set_permissions(&public_staging, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(selected_into(&public_staging, ordinary.to_str().unwrap()).is_err());
    }

    #[test]
    fn capture_reports_permissions_cancel_and_process_errors() {
        assert!(!capture_result(Some(1), "").unwrap());
        assert!(
            capture_result(Some(1), "permission denied")
                .unwrap_err()
                .contains("Screen Recording")
        );
        assert!(capture_result(Some(2), "failed").is_err());
        assert!(original("/tmp/some.png").is_err());
        assert!(save_image("image/png", b"bad").is_err());
    }

    #[test]
    fn failed_or_empty_pastes_leave_no_files() {
        let dir = tempfile::tempdir().unwrap();
        let staging = dir.path().join("staging");
        for result in [Ok(true), Ok(false), Err("failed".to_owned())] {
            let mut called = false;
            let outcome = capture_into(&staging, "png", |_, _| {
                called = true;
                result
            });
            assert!(called);
            assert!(!matches!(outcome, Ok(Some(_))));
            assert_eq!(fs::read_dir(&staging).unwrap().count(), 0);
        }
    }

    #[test]
    fn capture_cannot_escape_when_staging_parent_is_replaced_mid_write() {
        let dir = tempfile::tempdir().unwrap();
        let staging = dir.path().join("staging");
        let moved = dir.path().join("staging-moved");
        let outside = dir.path().join("outside");
        fs::create_dir(&outside).unwrap();

        // Normal capture stays inside staging via descriptor-bound fchdir.
        let normal = capture_into(&staging, "png", |staging_dir, name| {
            let mut cmd = Command::new("/bin/sh");
            cmd.args(["-c", "printf 'PNGDATA' > \"$1\"", "--", name]);
            let output =
                local_fs::run_command_in_dir(staging_dir, &mut cmd).map_err(|e| e.to_string())?;
            Ok(output.status.success())
        })
        .unwrap()
        .expect("staged capture path");
        assert_eq!(fs::read(&normal).unwrap(), b"PNGDATA");
        fs::remove_file(&normal).unwrap();

        // Replacing the staging parent mid-write must neither write into `outside`
        // nor silently report cancellation (`Ok(None)`).
        let raced = capture_into(&staging, "png", |staging_dir, name| {
            fs::rename(&staging, &moved).unwrap();
            symlink(&outside, &staging).unwrap();
            let mut cmd = Command::new("/bin/sh");
            cmd.args(["-c", "printf 'PNGDATA' > \"$1\"", "--", name]);
            let output =
                local_fs::run_command_in_dir(staging_dir, &mut cmd).map_err(|e| e.to_string())?;
            Ok(output.status.success())
        });
        assert!(
            raced.is_err(),
            "expected error when staging dir changed, got {raced:?}"
        );
        assert_eq!(
            fs::read_dir(&outside).unwrap().count(),
            0,
            "external writer escaped into replaced staging target"
        );
        assert_eq!(
            fs::read_dir(&moved).unwrap().count(),
            0,
            "aborted capture left orphaned file in original staging dir"
        );
    }

    #[test]
    fn attachment_write_rejects_replaced_directory_and_removes_original() {
        let root = tempfile::tempdir().unwrap();
        let staging = root.path().join("staging");
        let moved = root.path().join("moved");
        let result = stage_attachment(&staging, "png", |mut file, _, name| {
            file.write_all(b"image").unwrap();
            fs::rename(&staging, &moved).unwrap();
            local_fs::open_private_dir(&staging, true).unwrap();
            fs::write(staging.join(name), b"replacement").unwrap();
            Ok(true)
        });
        assert!(result.unwrap_err().contains("Staging directory changed"));
        assert_eq!(fs::read_dir(&moved).unwrap().count(), 0);
        let replacement = fs::read_dir(&staging).unwrap().next().unwrap().unwrap();
        assert_eq!(fs::read(replacement.path()).unwrap(), b"replacement");
    }

    #[test]
    fn prunes_only_expired_attachments_and_uses_unique_names() {
        let dir = tempfile::tempdir().unwrap();
        let staging = dir.path().join("staging");
        fs::create_dir(&staging).unwrap();
        fs::set_permissions(&staging, fs::Permissions::from_mode(0o700)).unwrap();
        for name in ["clipboard-123.png", "keep.png", "clipboard-other.png"] {
            fs::File::create(staging.join(name))
                .unwrap()
                .set_modified(std::time::SystemTime::UNIX_EPOCH)
                .unwrap();
        }
        let save = || {
            write_attachment_bytes(&staging, "png", b"image")
                .unwrap()
                .unwrap()
        };
        let first = save();
        assert_ne!(first, save());
        assert!(Path::new(&first).exists());
        assert!(!staging.join("clipboard-123.png").exists());
        assert!(staging.join("keep.png").exists());
        assert!(staging.join("clipboard-other.png").exists());
    }
}
