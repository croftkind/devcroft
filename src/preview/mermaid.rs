use std::sync::{Arc, LazyLock};

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, WindowExt as _, button::Button, h_flex,
    scroll::ScrollableElement as _, v_flex,
};
use gpui_kit::{
    App, AppContext as _, Context, InteractiveElement as _, IntoElement as _, ObjectFit,
    ParentElement as _, Render, RenderImage, SharedString, Styled as _, StyledImage as _, Task,
    TestSupportExt as _, Window, div, img, px,
};
use mermaid_rs_renderer::{RenderOptions, Theme, layout::DiagramData};
use resvg::{tiny_skia, usvg};

use crate::fonts::TERMINAL_FONT_FAMILY;

#[cfg(target_os = "macos")]
mod web_renderer;

const MAX_SOURCE_BYTES: usize = 16 * 1024;
const MAX_RASTER_SIDE: f32 = 3072.;

struct Diagram {
    image: Arc<RenderImage>,
    width: f32,
    height: f32,
}

#[derive(Default)]
enum DiagramState {
    #[default]
    Loading,
    Ready(Diagram),
    Failed,
}

struct MermaidPreview {
    state: DiagramState,
    actual_size: bool,
    _render: Task<()>,
}

pub(super) fn open(source: SharedString, window: &mut Window, cx: &mut App) {
    let dark = cx.theme().is_dark();
    #[cfg(target_os = "macos")]
    let browser = (source.len() <= MAX_SOURCE_BYTES)
        .then(|| web_renderer::RenderRequest::new(&source, dark, window))
        .and_then(Result::ok);
    let preview = cx.new(|cx| {
        cx.on_release(|preview: &mut MermaidPreview, cx| {
            if let DiagramState::Ready(diagram) = std::mem::take(&mut preview.state) {
                cx.drop_image(diagram.image, None);
            }
        })
        .detach();
        let render = cx.spawn(async move |view, cx| {
            #[cfg(target_os = "macos")]
            let svg = match browser {
                Some(browser) => browser.result(cx.background_executor()).await,
                None => None,
            };
            #[cfg(not(target_os = "macos"))]
            let svg: Option<String> = None;
            let diagram = cx
                .background_executor()
                .spawn(async move {
                    svg.as_deref()
                        .and_then(rasterize)
                        .or_else(|| render_diagram(&source, dark))
                })
                .await;
            let state = match diagram {
                Some(diagram) => DiagramState::Ready(diagram),
                None => DiagramState::Failed,
            };
            let _ = view.update(cx, |view, cx| {
                view.state = state;
                cx.notify();
            });
        });
        MermaidPreview {
            state: DiagramState::Loading,
            actual_size: false,
            _render: render,
        }
    });
    window.open_dialog(cx, move |dialog, window, _| {
        let viewport = window.viewport_size();
        dialog
            .title("Mermaid preview")
            .w(viewport.width)
            .h(viewport.height)
            .centered()
            .content({
                let preview = preview.clone();
                move |content, _, _| content.flex_1().min_h_0().child(preview.clone())
            })
    });
}

impl Render for MermaidPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl gpui_kit::IntoElement {
        match &self.state {
            DiagramState::Loading => div().child("Rendering diagram…").into_any_element(),
            DiagramState::Failed => div()
                .id("mermaid-preview-error")
                .test_support()
                .text_color(cx.theme().muted_foreground)
                .child("This Mermaid diagram could not be rendered.")
                .into_any_element(),
            DiagramState::Ready(diagram) => v_flex()
                .id("mermaid-preview-diagram")
                .test_support()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .gap_2()
                .child(if self.actual_size {
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(
                            div()
                                .size_full()
                                .child(
                                    div()
                                        .flex()
                                        .min_w_full()
                                        .min_h_full()
                                        .w(px(diagram.width))
                                        .h(px(diagram.height))
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            img(diagram.image.clone())
                                                .w(px(diagram.width))
                                                .h(px(diagram.height))
                                                .flex_none(),
                                        ),
                                )
                                .overflow_scrollbar(),
                        )
                        .into_any_element()
                } else {
                    div()
                        .id("mermaid-fit-view")
                        .test_support()
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .items_center()
                        .justify_center()
                        .child(
                            img(diagram.image.clone())
                                .size_full()
                                .max_w(px(diagram.width))
                                .max_h(px(diagram.height))
                                .object_fit(ObjectFit::Contain),
                        )
                        .into_any_element()
                })
                .child(
                    h_flex().justify_end().child(
                        Button::new("mermaid-preview-size")
                            .outline()
                            .small()
                            .label(if self.actual_size {
                                "Fit to window"
                            } else {
                                "Actual size"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.actual_size = !this.actual_size;
                                cx.notify();
                            })),
                    ),
                )
                .into_any_element(),
        }
    }
}

fn render_diagram(source: &str, dark: bool) -> Option<Diagram> {
    if source.len() > MAX_SOURCE_BYTES {
        return None;
    }
    // A renderer failure leaves the original fence available as an ordinary code block.
    let svg = std::panic::catch_unwind(|| {
        let parsed = mermaid_rs_renderer::parse_mermaid_strict(source).ok()?;
        let mut theme = if dark { Theme::dark() } else { Theme::modern() };
        // Include a bundled fallback so labels rasterize on minimal systems.
        theme.font_family = format!("Arial, DejaVu Sans, Liberation Sans, {TERMINAL_FONT_FAMILY}");
        let options = RenderOptions {
            theme,
            ..Default::default()
        };
        let layout =
            mermaid_rs_renderer::compute_layout(&parsed.graph, &options.theme, &options.layout);
        if matches!(layout.diagram, DiagramData::Error(_)) {
            return None;
        }
        Some(mermaid_rs_renderer::render_svg(
            &layout,
            &options.theme,
            &options.layout,
        ))
    })
    .ok()??;
    rasterize(&svg)
}

fn rasterize(svg: &str) -> Option<Diagram> {
    let tree = usvg::Tree::from_str(svg, &SVG_OPTIONS).ok()?;
    let width = tree.size().width();
    let height = tree.size().height();
    let scale = (MAX_RASTER_SIDE / width.max(height)).min(2.);
    let raster_width = (width * scale).ceil() as u32;
    let raster_height = (height * scale).ceil() as u32;
    let mut pixmap = tiny_skia::Pixmap::new(raster_width, raster_height)?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );

    // tiny-skia stores premultiplied RGBA. GPUI uploads straight BGRA.
    let mut pixels = pixmap.take();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let color =
            tiny_skia::PremultipliedColorU8::from_rgba(pixel[0], pixel[1], pixel[2], pixel[3])?
                .demultiply();
        *pixel = [color.blue(), color.green(), color.red(), color.alpha()];
    }
    let buffer = image::RgbaImage::from_raw(raster_width, raster_height, pixels)?;
    Some(Diagram {
        image: Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])),
        width,
        height,
    })
}

static SVG_OPTIONS: LazyLock<usvg::Options<'static>> = LazyLock::new(|| {
    let mut options = usvg::Options {
        font_family: TERMINAL_FONT_FAMILY.into(),
        // Treat diagram output as a static image and disable SVG image loading.
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    let fonts = options.fontdb_mut();
    fonts.load_system_fonts();
    fonts.load_font_data(
        include_bytes!("../../assets/JetBrainsMonoNLNerdFontMono-Regular.ttf").to_vec(),
    );
    fonts.set_sans_serif_family(TERMINAL_FONT_FAMILY);
    fonts.set_serif_family(TERMINAL_FONT_FAMILY);
    options
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flowchart_labels_rasterize_in_both_themes() {
        for (dark, text_color) in [
            (false, [0x2a, 0x17, 0x0f, 0xff]),
            (true, [0xdf, 0xdf, 0xe0, 0xff]),
        ] {
            let diagram = render_diagram("flowchart LR\n A[Start] --> B[Done]", dark).unwrap();
            let pixels = diagram.image.as_bytes(0).unwrap();
            assert!(
                pixels.as_chunks::<4>().0.contains(&text_color),
                "dark={dark}"
            );
        }
    }
}
