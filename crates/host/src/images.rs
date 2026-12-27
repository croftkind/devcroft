use crate::error::HostError;

pub(crate) const MAX_IMAGE_BYTES: usize = 2 * 1024 * 1024;

pub(crate) fn image_format(bytes: &[u8]) -> Result<(&'static str, &'static str), HostError> {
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
        "Images must be PNG, JPEG, GIF, or WebP and at most 2 MiB.".into(),
    ))
}
