use std::sync::LazyLock;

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
    /// Returns a PNG data URL, or no image when the source cannot be rendered.
    pub async fn render_mermaid(source: String) -> Result<Option<String>, String> {
        if source.len() > MAX_SOURCE_BYTES {
            return Ok(None);
        }
        background(async move { std::panic::catch_unwind(|| render(&source)).ok().flatten() })
            .await
            .map_err(|error| error.to_string())
    }
}

fn render(source: &str) -> Option<String> {
    let parsed = mermaid_rs_renderer::parse_mermaid_strict(source).ok()?;
    let options = RenderOptions {
        theme: Theme::dark(),
        ..Default::default()
    };
    let layout =
        mermaid_rs_renderer::compute_layout(&parsed.graph, &options.theme, &options.layout);
    if matches!(layout.diagram, DiagramData::Error(_)) {
        return None;
    }
    let svg = mermaid_rs_renderer::render_svg(&layout, &options.theme, &options.layout);
    rasterize_svg(svg.as_bytes()).map(|png| format!("data:image/png;base64,{png}"))
}

pub(crate) fn rasterize_svg(svg: &[u8]) -> Option<String> {
    let tree = usvg::Tree::from_str(std::str::from_utf8(svg).ok()?, &SVG_OPTIONS).ok()?;
    let size = tree.size();
    let scale = (MAX_RASTER_SIDE / size.width().max(size.height())).min(2.);
    let mut pixmap = tiny_skia::Pixmap::new(
        (size.width() * scale).ceil() as u32,
        (size.height() * scale).ceil() as u32,
    )?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    Some(STANDARD.encode(pixmap.encode_png().ok()?))
}

static SVG_OPTIONS: LazyLock<usvg::Options<'static>> = LazyLock::new(|| {
    let mut options = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    let fonts = options.fontdb_mut();
    for face in [
        include_bytes!("../assets/fonts/google-sans-flex/GoogleSansFlex-Regular.ttf").as_slice(),
        include_bytes!("../assets/fonts/google-sans-flex/GoogleSansFlex-SemiBold.ttf").as_slice(),
        include_bytes!("../assets/fonts/google-sans-flex/GoogleSansFlex-Bold.ttf").as_slice(),
        include_bytes!("../assets/fonts/google-sans-flex/GoogleSansFlex-Italic.ttf").as_slice(),
        include_bytes!("../assets/fonts/google-sans-flex/GoogleSansFlex-SemiBoldItalic.ttf")
            .as_slice(),
        include_bytes!("../assets/fonts/google-sans-flex/GoogleSansFlex-BoldItalic.ttf").as_slice(),
    ] {
        fonts.load_font_data(face.to_vec());
    }
    fonts.set_sans_serif_family("Google Sans Flex");
    options
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artifact_svg_rasterization_ignores_external_references() {
        let empty = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#;
        let external = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><image href="https://example.com/file.png" width="10" height="10"/></svg>"#;
        assert!(rasterize_svg(empty).is_some());
        assert_eq!(rasterize_svg(empty), rasterize_svg(external));
        assert!(rasterize_svg(b"invalid").is_none());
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
        assert!(render("invalid diagram").is_none());
    }
}
