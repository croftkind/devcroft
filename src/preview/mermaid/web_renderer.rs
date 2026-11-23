//! Render with Mermaid's browser engine, then pass the static SVG to the native dialog.
use std::{
    future::{Future as _, poll_fn},
    io::Read as _,
    sync::LazyLock,
    task::Poll,
    time::Duration,
};

use anyhow::{Context as _, Result};
use flate2::read::GzDecoder;
use gpui_kit::{BackgroundExecutor, Window};

use crate::webview::{SANDBOX_POLICY, create_native, js_string};

const MAX_SVG_BYTES: usize = 2 * 1024 * 1024;
static MERMAID: LazyLock<Option<String>> = LazyLock::new(|| {
    let mut script = String::new();
    GzDecoder::new(&include_bytes!("../../../assets/mermaid/mermaid.min.js.gz")[..])
        .read_to_string(&mut script)
        .ok()?;
    Some(script)
});

pub(super) struct RenderRequest {
    _webview: wry::WebView,
    replies: async_channel::Receiver<String>,
}

impl RenderRequest {
    pub(super) fn new(source: &str, dark: bool, window: &Window) -> Result<Self> {
        let script = MERMAID.as_deref().context("Loading the Mermaid engine")?;
        let (sender, replies) = async_channel::bounded(1);
        let webview = create_native(window, |builder| {
            builder
                .with_visible(false)
                .with_focused(false)
                .with_initialization_script(script)
                .with_html(render_document(source, dark))
                .with_ipc_handler(move |request| {
                    let svg = request.into_body();
                    if svg.len() <= MAX_SVG_BYTES {
                        let _ = sender.try_send(svg);
                    }
                })
        })?;
        Ok(Self {
            _webview: webview,
            replies,
        })
    }

    pub(super) async fn result(self, executor: &BackgroundExecutor) -> Option<String> {
        let mut reply = std::pin::pin!(self.replies.recv());
        let mut deadline = std::pin::pin!(executor.timer(Duration::from_secs(8)));
        poll_fn(|cx| {
            if let Poll::Ready(reply) = reply.as_mut().poll(cx) {
                return Poll::Ready(reply.ok().filter(|svg| svg.starts_with("<svg")));
            }
            if deadline.as_mut().poll(cx).is_ready() {
                return Poll::Ready(None);
            }
            Poll::Pending
        })
        .await
    }
}

fn render_document(source: &str, dark: bool) -> String {
    let source = js_string(source);
    let theme = if dark { "dark" } else { "default" };
    let script = include_str!("render.js");
    format!(
        r#"<!doctype html>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="{SANDBOX_POLICY}">
<body><div id="diagram"></div><script>
const source = {source};
const theme = "{theme}";
{script}
</script></body>"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_diagram_source_is_inert_in_the_render_document() {
        let document = render_document("</script><script>alert(1)</script>", true);
        assert_eq!(document.matches("<script>").count(), 1);
        assert_eq!(document.matches("</script>").count(), 1);
        assert!(document.contains("\\u003c/script"));
        assert!(document.contains("connect-src 'none'"));
    }
}
