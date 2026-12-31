use std::{
    collections::VecDeque,
    sync::{LazyLock, Mutex},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use mermaid_rs_renderer::{RenderOptions, Theme, layout::DiagramData};
use nsh_core::prelude::*;
use resvg::{tiny_skia, usvg};

const MAX_SOURCE_BYTES: usize = 16 * 1024;
const MAX_RASTER_SIDE: f32 = 1536.;

#[module]
/// Rasterizes transcript diagrams on the native background runtime.
pub struct DiagramRenderer;

#[module]
impl DiagramRenderer {
    /// Returns a PNG data URL. The transcript falls back to source on error.
    pub async fn render_mermaid(source: String) -> Result<Option<String>, String> {
        if source.len() > MAX_SOURCE_BYTES {
            return Err("Mermaid source exceeds 16 KiB".into());
        }
        crate::media::convert(move || {
            if let Some(url) = RENDERS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&source)
            {
                return Ok(Some(url));
            }
            let url = std::panic::catch_unwind(|| render(&source))
                .map_err(|_| "Mermaid renderer panicked".to_owned())??;
            RENDERS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(source, url.clone());
            Ok(Some(url))
        })
        .await
        .inspect_err(|error| eprintln!("Mermaid preview failed: {error}"))
    }
}

static RENDERS: Mutex<RenderCache> = Mutex::new(RenderCache(VecDeque::new()));

// Most diagrams are small, but a high-entropy PNG can be several MiB.
struct RenderCache(VecDeque<(String, String)>);

impl RenderCache {
    fn get(&mut self, source: &str) -> Option<String> {
        let index = self.0.iter().position(|(key, _)| key == source)?;
        let entry = self.0.remove(index)?;
        let url = entry.1.clone();
        self.0.push_front(entry);
        Some(url)
    }

    fn insert(&mut self, source: String, url: String) {
        self.0.retain(|(key, _)| key != &source);
        self.0.push_front((source, url));
        self.0.truncate(32);
        let mut bytes = 0;
        let keep = self
            .0
            .iter()
            .take_while(|(key, url)| {
                bytes += key.len() + url.len();
                bytes <= 16 * 1024 * 1024
            })
            .count();
        self.0.truncate(keep);
    }
}

fn render(source: &str) -> Result<String, String> {
    let parsed = mermaid_rs_renderer::parse_mermaid_strict(source)
        .map_err(|e| format!("Invalid Mermaid: {e}"))?;
    let options = RenderOptions {
        theme: Theme::dark(),
        ..Default::default()
    };
    let layout =
        mermaid_rs_renderer::compute_layout(&parsed.graph, &options.theme, &options.layout);
    if matches!(layout.diagram, DiagramData::Error(_)) {
        return Err("Mermaid layout failed".into());
    }
    let svg = mermaid_rs_renderer::render_svg(&layout, &options.theme, &options.layout);
    rasterize_svg(svg.as_bytes()).map(|png| format!("data:image/png;base64,{png}"))
}

pub(crate) fn rasterize_svg(svg: &[u8]) -> Result<String, String> {
    std::panic::catch_unwind(|| rasterize(svg)).map_err(|_| "SVG renderer panicked".to_owned())?
}

fn rasterize(svg: &[u8]) -> Result<String, String> {
    let source = std::str::from_utf8(svg).map_err(|e| format!("Invalid SVG encoding: {e}"))?;
    let resolvers = usvg::Resolvers {
        font: &*SVG_FONTS,
        image_href: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _, _| None),
            resolve_string: Box::new(|_, _, _| None),
        },
    };
    let tree = usvg::Tree::from_str(source, &usvg::Options::default(), &resolvers)
        .map_err(|e| format!("Invalid SVG image: {e}"))?;
    let size = tree.size();
    let scale = (MAX_RASTER_SIDE / size.width().max(size.height())).min(2.);
    let mut pixmap = tiny_skia::Pixmap::new(
        (size.width() * scale).ceil() as u32,
        (size.height() * scale).ceil() as u32,
    )
    .ok_or("Could not allocate SVG pixmap")?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    Ok(STANDARD.encode(
        pixmap
            .encode_png()
            .map_err(|e| format!("PNG encoding failed: {e}"))?,
    ))
}

static SVG_FONTS: LazyLock<usvg::FontdbResolver> = LazyLock::new(|| {
    usvg::FontdbResolver::new(|| {
        let mut fonts = usvg::fontdb::Database::new();
        for face in [
            include_bytes!("../assets/fonts/google-sans-flex/GoogleSansFlex-Regular.ttf")
                .as_slice(),
            include_bytes!("../assets/fonts/google-sans-flex/GoogleSansFlex-SemiBold.ttf")
                .as_slice(),
            include_bytes!("../assets/fonts/google-sans-flex/GoogleSansFlex-Bold.ttf").as_slice(),
            include_bytes!("../assets/fonts/google-sans-flex/GoogleSansFlex-Italic.ttf").as_slice(),
            include_bytes!("../assets/fonts/google-sans-flex/GoogleSansFlex-SemiBoldItalic.ttf")
                .as_slice(),
            include_bytes!("../assets/fonts/google-sans-flex/GoogleSansFlex-BoldItalic.ttf")
                .as_slice(),
        ] {
            fonts.load_font_data(face.to_vec());
        }
        fonts.set_sans_serif_family("Google Sans Flex");
        fonts
    })
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_cache_promotes_hits_and_evicts_least_recently_used() {
        let mut cache = RenderCache(VecDeque::new());
        for i in 0..32 {
            cache.insert(i.to_string(), i.to_string());
        }
        assert_eq!(cache.get("0").as_deref(), Some("0"));
        cache.insert("32".into(), "new".into());
        assert!(cache.get("1").is_none());
        assert!(cache.get("0").is_some());
        cache.insert("0".into(), "updated".into());
        assert_eq!(cache.get("0").as_deref(), Some("updated"));
    }

    #[test]
    fn artifact_svg_rasterization_ignores_external_references() {
        let empty = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#;
        let external = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><image href="https://example.com/file.png" width="10" height="10"/></svg>"#;
        assert!(rasterize_svg(empty).is_ok());
        assert_eq!(rasterize_svg(empty), rasterize_svg(external));
        assert!(rasterize_svg(b"invalid").is_err());
    }

    #[test]
    fn svg_text_renders_with_the_bundled_fonts() {
        let blank = br#"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="24"/>"#;
        let label = br#"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="24"><text y="16" font-family="sans-serif">Start</text></svg>"#;
        assert_ne!(rasterize_svg(blank).unwrap(), rasterize_svg(label).unwrap());
    }

    #[test]
    fn renders_common_diagrams_and_rejects_invalid_source() {
        for source in [
            "flowchart LR\n Start --> Done",
            "sequenceDiagram\n Alice->>Bob: Hello",
        ] {
            assert!(
                render(source)
                    .unwrap()
                    .starts_with("data:image/png;base64,iVBOR")
            );
        }
        assert!(render("invalid diagram").is_err());
    }
}
