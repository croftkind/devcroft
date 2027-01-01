//! The only raster formats accepted for conversation media. Originals are immutable.
use anyhow::{Context, Result, ensure};
use image::{
    AnimationDecoder, DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits,
    codecs::jpeg::JpegEncoder,
};
use std::io::Cursor;

pub const MAX_MEDIA_IMAGE_BYTES: usize = 12 * 1024 * 1024;
pub const LADDER: &[(u32, u8)] = &[
    (0, 0),
    (2048, 0),
    (2048, 85),
    (1600, 85),
    (1280, 75),
    (1024, 75),
    (768, 65),
];

pub struct Raster {
    pixels: DynamicImage,
    pub mime: &'static str,
    pub ext: &'static str,
}

pub fn looks_like_image(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(b"\xff\xd8\xff")
        || bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
        || (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"))
}

const MAX_ALLOC: u64 = 256 * 1024 * 1024;
const MAX_FRAMES: usize = 256;
const MAX_FRAME_PIXELS: u64 = 128_000_000;

// image-webp seeks past metadata while parsing and later allocates the
// declared extent for orientation. Check every padded extent before decoding.
fn validate_webp(bytes: &[u8]) -> Result<usize> {
    fn length(data: &[u8]) -> usize {
        u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize
    }
    fn u24(data: &[u8]) -> u32 {
        u32::from_le_bytes([data[0], data[1], data[2], 0])
    }
    fn chunks(
        mut data: &[u8],
        nested: bool,
        canvas: &mut Option<(u32, u32)>,
        cumulative_pixels: &mut u64,
    ) -> Result<usize> {
        let mut frames = 0;
        while !data.is_empty() {
            ensure!(data.len() >= 8, "Truncated WebP chunk");
            let len = length(data);
            let payload = data.get(8..8 + len).context("Invalid WebP chunk length")?;
            if !nested && &data[..4] == b"VP8X" {
                ensure!(payload.len() >= 10, "Invalid WebP VP8X chunk");
                let w = u24(&payload[4..7]) + 1;
                let h = u24(&payload[7..10]) + 1;
                *canvas = Some((w, h));
            }
            if &data[..4] == b"ANMF" {
                ensure!(
                    !nested && payload.len() > 16,
                    "Invalid WebP animation frame"
                );
                frames += 1;
                ensure!(frames <= MAX_FRAMES, "Too many animation frames");
                let x = u24(&payload[0..3]).saturating_mul(2);
                let y = u24(&payload[3..6]).saturating_mul(2);
                let fw = u24(&payload[6..9]) + 1;
                let fh = u24(&payload[9..12]) + 1;
                if let Some((cw, ch)) = *canvas {
                    ensure!(
                        x.checked_add(fw).is_some_and(|r| r <= cw)
                            && y.checked_add(fh).is_some_and(|b| b <= ch),
                        "WebP animation frame exceeds canvas dimensions"
                    );
                    let area = u64::from(cw) * u64::from(ch);
                    *cumulative_pixels = cumulative_pixels.saturating_add(area);
                    ensure!(
                        *cumulative_pixels <= MAX_FRAME_PIXELS,
                        "Animation exceeds frame budget"
                    );
                }
                chunks(&payload[16..], true, canvas, cumulative_pixels)?;
            }
            data = data
                .get(8 + len + (len % 2)..)
                .context("Missing WebP chunk padding")?;
        }
        Ok(frames)
    }
    ensure!(
        bytes.len() >= 12 && length(bytes) == bytes.len() - 8,
        "Invalid WebP container length"
    );
    let mut canvas = None;
    let mut cumulative_pixels = 0u64;
    chunks(&bytes[12..], false, &mut canvas, &mut cumulative_pixels)
}

fn validate_gif(bytes: &[u8]) -> Result<usize> {
    ensure!(
        bytes.len() >= 13 && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")),
        "Invalid GIF header"
    );
    let canvas_w = u32::from(u16::from_le_bytes([bytes[6], bytes[7]]));
    let canvas_h = u32::from(u16::from_le_bytes([bytes[8], bytes[9]]));
    ensure!(
        canvas_w <= 16384 && canvas_h <= 16384,
        "Image exceeds decoded size limit"
    );
    let canvas_area = u64::from(canvas_w) * u64::from(canvas_h);
    validate_dimensions(canvas_w, canvas_h, canvas_area * 16)?;

    let mut pos = 13usize;
    let packed = bytes[10];
    if packed & 0x80 != 0 {
        let gct_len = 3usize * (1usize << ((packed & 0x07) + 1));
        pos = pos
            .checked_add(gct_len)
            .context("Truncated GIF color table")?;
        ensure!(pos <= bytes.len(), "Truncated GIF color table");
    }

    let skip_subblocks = |pos: &mut usize| -> Result<()> {
        loop {
            let &len = bytes.get(*pos).context("Truncated GIF sub-block")?;
            *pos += 1;
            if len == 0 {
                return Ok(());
            }
            *pos = pos
                .checked_add(usize::from(len))
                .context("Truncated GIF sub-block")?;
            ensure!(*pos <= bytes.len(), "Truncated GIF sub-block");
        }
    };

    let mut frames = 0usize;
    let mut cumulative_work = 0u64;
    while pos < bytes.len() {
        let marker = bytes[pos];
        pos += 1;
        match marker {
            0x3B => break,
            0x21 => {
                ensure!(pos < bytes.len(), "Truncated GIF extension");
                pos += 1; // extension label
                skip_subblocks(&mut pos)?;
            }
            0x2C => {
                let desc = bytes
                    .get(pos..pos + 9)
                    .context("Truncated GIF image descriptor")?;
                pos += 9;
                let left = u32::from(u16::from_le_bytes([desc[0], desc[1]]));
                let top = u32::from(u16::from_le_bytes([desc[2], desc[3]]));
                let fw = u32::from(u16::from_le_bytes([desc[4], desc[5]]));
                let fh = u32::from(u16::from_le_bytes([desc[6], desc[7]]));
                let lct_packed = desc[8];
                ensure!(
                    fw > 0
                        && fh > 0
                        && left.checked_add(fw).is_some_and(|r| r <= canvas_w)
                        && top.checked_add(fh).is_some_and(|b| b <= canvas_h),
                    "GIF frame exceeds canvas dimensions"
                );
                let frame_area = u64::from(fw) * u64::from(fh);
                validate_dimensions(fw, fh, frame_area * 16)?;
                frames += 1;
                ensure!(frames <= MAX_FRAMES, "Animation exceeds frame budget");
                // Account for both the decoded frame buffer and canvas composition work.
                cumulative_work = cumulative_work.saturating_add(canvas_area.max(frame_area));
                ensure!(
                    cumulative_work <= MAX_FRAME_PIXELS,
                    "Animation exceeds frame budget"
                );
                if lct_packed & 0x80 != 0 {
                    let lct_len = 3usize * (1usize << ((lct_packed & 0x07) + 1));
                    pos = pos
                        .checked_add(lct_len)
                        .context("Truncated GIF local color table")?;
                    ensure!(pos <= bytes.len(), "Truncated GIF local color table");
                }
                ensure!(pos < bytes.len(), "Truncated GIF image data");
                pos += 1; // LZW minimum code size
                skip_subblocks(&mut pos)?;
            }
            _ => anyhow::bail!("Invalid GIF block marker"),
        }
    }
    ensure!(frames > 0, "Missing animation frame");
    Ok(frames)
}

fn animation<'a>(
    mut decoder: impl ImageDecoder + AnimationDecoder<'a>,
    limits: Limits,
    expected: usize,
) -> Result<DynamicImage> {
    ensure!(
        expected > 0 && expected <= MAX_FRAMES,
        "Animation exceeds frame budget"
    );
    decoder.set_limits(limits)?;
    let (w, h) = decoder.dimensions();
    let area = u64::from(w) * u64::from(h);
    // Retain the first frame while decoding subsequent frames, including
    // the decoder's composition canvas and intermediate RGBA buffers.
    validate_dimensions(w, h, area * 16)?;
    let orientation = decoder.orientation()?;
    let mut count = 0usize;
    let mut first = None;
    let mut frames = decoder.into_frames();
    while count < expected {
        ensure!(
            count < MAX_FRAMES && area.saturating_mul((count + 1) as u64) <= MAX_FRAME_PIXELS,
            "Animation exceeds frame budget"
        );
        let Some(frame) = frames.next() else {
            break;
        };
        count += 1;
        let frame = frame?;
        if first.is_none() {
            first = Some(DynamicImage::ImageRgba8(frame.into_buffer()));
        }
    }
    ensure!(count == expected, "Incomplete animation");
    let mut pixels = first.context("Missing animation frame")?;
    pixels.apply_orientation(orientation);
    Ok(pixels)
}

pub fn decode(bytes: &[u8]) -> Result<Raster> {
    ensure!(bytes.len() <= MAX_MEDIA_IMAGE_BYTES, "Image exceeds 12 MiB");
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(MAX_ALLOC);
    let (mime, ext) = match reader.format() {
        Some(ImageFormat::Png) => ("image/png", "png"),
        Some(ImageFormat::Jpeg) => ("image/jpeg", "jpg"),
        Some(ImageFormat::Gif) => {
            let count = validate_gif(bytes)?;
            let decoder = image::codecs::gif::GifDecoder::new(Cursor::new(bytes))?;
            return Ok(Raster {
                pixels: animation(decoder, limits, count)?,
                mime: "image/gif",
                ext: "gif",
            });
        }
        Some(ImageFormat::WebP) => {
            let count = validate_webp(bytes)?;
            let decoder = image::codecs::webp::WebPDecoder::new(Cursor::new(bytes))?;
            if decoder.has_animation() {
                return Ok(Raster {
                    pixels: animation(decoder, limits, count)?,
                    mime: "image/webp",
                    ext: "webp",
                });
            }
            ensure!(count == 0, "Unexpected WebP animation frame");
            ("image/webp", "webp")
        }
        _ => anyhow::bail!("Expected a PNG, JPEG, GIF or WebP image"),
    };
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    let (w, h) = decoder.dimensions();
    validate_dimensions(w, h, decoder.total_bytes())?;
    let orientation = decoder.orientation()?;
    let mut pixels = DynamicImage::from_decoder(decoder)?;
    pixels.apply_orientation(orientation);
    Ok(Raster { pixels, mime, ext })
}

fn validate_dimensions(w: u32, h: u32, allocation: u64) -> Result<()> {
    ensure!(
        w > 0 && h > 0 && u64::from(w) * u64::from(h) <= 64_000_000 && allocation <= MAX_ALLOC,
        "Image exceeds decoded size limit"
    );
    Ok(())
}

impl Raster {
    pub fn dimensions(&self) -> (u32, u32) {
        (self.pixels.width(), self.pixels.height())
    }

    /// Quality zero selects lossless PNG, including the first frame of animations.
    pub fn render(&self, edge: u32, quality: u8) -> Result<(Vec<u8>, &'static str, u32, u32)> {
        let (w, h) = self.dimensions();
        let scaled;
        let pixels = if w.max(h) > edge {
            scaled = self.pixels.thumbnail(edge, edge);
            &scaled
        } else {
            &self.pixels
        };
        let (width, height) = (pixels.width(), pixels.height());
        let mut out = Vec::new();
        let mime = if quality == 0 {
            DynamicImage::ImageRgba8(pixels.to_rgba8())
                .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)?;
            "image/png"
        } else {
            let mut rgb = pixels.to_rgb8();
            if pixels.color().has_alpha() {
                for (dst, src) in rgb.pixels_mut().zip(pixels.to_rgba8().pixels()) {
                    let alpha = u16::from(src[3]);
                    for c in &mut dst.0 {
                        *c = ((u16::from(*c) * alpha + 255 * (255 - alpha)) / 255) as u8;
                    }
                }
            }
            JpegEncoder::new_with_quality(&mut out, quality).encode_image(&rgb)?;
            "image/jpeg"
        };
        Ok((out, mime, width, height))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_first_frame_and_transparency() {
        assert!(validate_dimensions(8000, 8000, 256_000_000).is_ok());
        assert!(validate_dimensions(8001, 8000, 64_008_000).is_err());
        assert!(validate_dimensions(8000, 8000, 512_000_000).is_err());
        let png = Raster {
            pixels: DynamicImage::new_rgba8(140, 70),
            mime: "image/png",
            ext: "png",
        }
        .render(100, 0)
        .unwrap();
        let image = decode(&png.0).unwrap();
        assert_eq!(image.dimensions(), (100, 50));
        assert_eq!(image.pixels.to_rgba8()[(0, 0)][3], 0);
        assert_eq!(
            decode(&image.render(80, 75).unwrap().0).unwrap().mime,
            "image/jpeg"
        );
        assert!(decode(&png.0[..32]).is_err());
        assert!(decode(&vec![0; MAX_MEDIA_IMAGE_BYTES + 1]).is_err());
        let wide = Raster {
            pixels: DynamicImage::new_rgb8(16385, 1),
            mime: "image/png",
            ext: "png",
        }
        .render(20000, 0)
        .unwrap();
        assert!(decode(&wide.0).is_err());
    }
}

#[cfg(test)]
mod containers {
    use super::*;
    #[test]
    fn signatures_require_supported_formats() {
        for text in [
            b"P1 example".as_slice(),
            b"BM notes",
            b"GIF8",
            b"ordinaryWEBP",
        ] {
            assert!(!looks_like_image(text));
        }
    }

    fn chunk(tag: &[u8], payload: &[u8]) -> Vec<u8> {
        let mut data = [tag, &(payload.len() as u32).to_le_bytes(), payload].concat();
        if payload.len() % 2 == 1 {
            data.push(0)
        }
        data
    }
    #[test]
    fn webp_metadata_and_later_frames_are_bounded() {
        let mut webp = Cursor::new(Vec::new());
        DynamicImage::new_rgba8(1, 1)
            .write_to(&mut webp, ImageFormat::WebP)
            .unwrap();
        let image = webp.into_inner();
        assert!(decode(&image).is_ok());
        let frame = chunk(b"ANMF", &[&[0; 16][..], &image[12..]].concat());
        let header = chunk(b"VP8X", &[0x12, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        let mut animated = chunk(
            b"RIFF",
            &[
                b"WEBP".as_slice(),
                &header,
                &chunk(b"ANIM", &[0; 6]),
                &frame,
                &frame,
            ]
            .concat(),
        );
        decode(&animated).unwrap();
        let last = animated.len() - frame.len();
        animated[last + 32] = 0; // corrupt only the second VP8L signature
        assert!(decode(&animated).is_err());
        let oversized = chunk(
            b"RIFF",
            &[
                b"WEBP".as_slice(),
                &chunk(b"VP8X", &[8, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
                &image[12..],
                b"EXIF\xff\xff\xff\x7f",
            ]
            .concat(),
        );
        assert!(
            decode(&oversized)
                .err()
                .unwrap()
                .to_string()
                .contains("chunk length")
        );
    }
    #[test]
    fn gif_later_frames_and_canvas_budget() {
        let mut gif = vec![];
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut gif);
            for _ in 0..2 {
                encoder
                    .encode_frame(image::Frame::new(image::RgbaImage::new(2, 2)))
                    .unwrap();
            }
        }
        decode(&gif).unwrap();
        let mut corrupt = gif.clone();
        corrupt.truncate(gif.len() - 4);
        assert!(decode(&corrupt).is_err());
        gif[6..10].copy_from_slice(&[1, 16, 0, 16]); // 4097 x 4096, four RGBA canvases
        assert!(
            decode(&gif)
                .err()
                .unwrap()
                .to_string()
                .contains("decoded size")
        );
        gif[6..10].copy_from_slice(&[0, 16, 0, 16]);
        decode(&gif).unwrap();
    }

    #[test]
    fn gif_rejects_out_of_canvas_frames_and_cumulative_budget_overflow() {
        // Build a valid 10x10 3-frame GIF, then shrink its logical canvas to 1x1.
        let mut gif = vec![];
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut gif);
            for _ in 0..3 {
                encoder
                    .encode_frame(image::Frame::new(image::RgbaImage::new(10, 10)))
                    .unwrap();
            }
        }
        decode(&gif).unwrap();
        let mut shrunk = gif.clone();
        shrunk[6..10].copy_from_slice(&[1, 0, 1, 0]); // 1x1 logical canvas with 10x10 frames
        assert!(
            decode(&shrunk)
                .err()
                .unwrap()
                .to_string()
                .contains("exceeds canvas")
        );

        // Exceed cumulative pixel budget (9 frames * 4096 * 4096 = 150,994,944 > 128,000,000).
        let mut big_canvas = vec![];
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut big_canvas);
            for _ in 0..9 {
                encoder
                    .encode_frame(image::Frame::new(image::RgbaImage::new(2, 2)))
                    .unwrap();
            }
        }
        big_canvas[6..10].copy_from_slice(&[0, 16, 0, 16]); // 4096x4096 logical canvas
        assert!(
            decode(&big_canvas)
                .err()
                .unwrap()
                .to_string()
                .contains("frame budget")
        );

        // Exceed frame count (> 256 frames).
        let mut too_many = vec![];
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut too_many);
            for _ in 0..=MAX_FRAMES {
                encoder
                    .encode_frame(image::Frame::new(image::RgbaImage::new(1, 1)))
                    .unwrap();
            }
        }
        assert!(
            decode(&too_many)
                .err()
                .unwrap()
                .to_string()
                .contains("frame budget")
        );
    }
}
