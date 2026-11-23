//! Shared Markdown reader for Resources and the built-in editor.
//!
//! [`PreviewView`] renders a stateful scrollable
//! [`TextView`](gpui_kit::component::text::TextView) with find and scrollspy.
//! Resources supplies comment controls and an outline rail; the editor uses
//! a comment-free reader with its own outline.

mod mermaid;
mod resource_blocks;
pub(crate) use resource_blocks::{BlockAction, CommentHandler};

use gpui_kit::base::text::{RangeHighlight, RenderedText};
use gpui_kit::base::{Scrollbar, TextView, TextViewStyle};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::text::{FrontmatterPlugin, MarkdownExtensions, TextViewState};
use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, EventEmitter, FocusHandle,
    Focusable, HighlightStyle, InteractiveElement as _, IntoElement, KeyDownEvent, ListOffset,
    MouseButton, Overflow, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, StyleRefinement, Styled as _, Subscription,
    TestSupportExt as _, Window, div, px, relative, rems,
};

/// Shared column width for document content and resource metadata.
pub(crate) const READING_WIDTH: f32 = 820.;

/// Preserve label/value metadata lines without preventing ordinary prose from
/// reflowing. Work on parsed paragraphs so fences and frontmatter stay intact.
/// This is a display copy; the saved Markdown is never rewritten.
fn metadata_line_breaks(source: &str) -> String {
    metadata_display(source).0
}

/// Also retain insertion positions in original source coordinates for comments.
fn metadata_display(source: &str) -> (String, Vec<usize>) {
    let mut options = markdown::ParseOptions::gfm();
    options.constructs.frontmatter = true;
    options.constructs.math_text = true;
    options.constructs.math_flow = true;
    let Ok(root) = markdown::to_mdast(source, &options) else {
        return (source.to_owned(), Vec::new());
    };
    let mut insertions = Vec::new();
    for node in root.children().into_iter().flatten() {
        let markdown::mdast::Node::Paragraph(paragraph) = node else {
            continue;
        };
        let Some(position) = &paragraph.position else {
            continue;
        };
        let text = &source[position.start.offset..position.end.offset];
        let lines: Vec<_> = text.lines().collect();
        if lines.len() < 2
            || !lines.iter().all(|line| {
                line.strip_prefix("**")
                    .and_then(|line| line.split_once(":**"))
                    .is_some_and(|(label, _)| !label.is_empty())
            })
        {
            continue;
        }
        for (offset, _) in text.match_indices('\n') {
            let end = position.start.offset + offset;
            let end = if source.as_bytes()[end - 1] == b'\r' {
                end - 1
            } else {
                end
            };
            if !source[..end].ends_with("  ") && !source[..end].ends_with('\\') {
                insertions.push(end);
            }
        }
    }
    let mut result = source.to_owned();
    for &offset in insertions.iter().rev() {
        result.insert_str(offset, "  ");
    }
    (result, insertions)
}

type CodeHighlights = std::collections::HashMap<
    (SharedString, Option<SharedString>, bool),
    Vec<(std::ops::Range<usize>, HighlightStyle)>,
>;

pub(crate) fn highlight_code(
    code: &str,
    language: Option<&str>,
    dark: bool,
) -> Vec<(std::ops::Range<usize>, HighlightStyle)> {
    use std::sync::LazyLock;
    use syntect::{
        easy::HighlightLines, highlighting::ThemeSet, parsing::SyntaxSet, util::LinesWithEndings,
    };
    static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(SyntaxSet::load_defaults_newlines);
    static THEMES: LazyLock<ThemeSet> = LazyLock::new(ThemeSet::load_defaults);
    let Some(syntax) = language.and_then(|lang| SYNTAXES.find_syntax_by_token(lang)) else {
        return Vec::new();
    };
    let theme = &THEMES.themes[if dark {
        "base16-ocean.dark"
    } else {
        "InspiredGitHub"
    }];
    let mut highlighter = HighlightLines::new(syntax, theme);
    let mut spans = Vec::new();
    let mut offset = 0;
    for line in LinesWithEndings::from(code) {
        if let Ok(parts) = highlighter.highlight_line(line, &SYNTAXES) {
            let mut start = offset;
            for (style, text) in parts {
                let color = style.foreground;
                spans.push((
                    start..start + text.len(),
                    HighlightStyle {
                        color: Some(
                            gpui_kit::rgba(u32::from_be_bytes([
                                color.r, color.g, color.b, color.a,
                            ]))
                            .into(),
                        ),
                        ..Default::default()
                    },
                ));
                start += text.len();
            }
        }
        offset += line.len();
    }
    spans
}

/// One table-of-contents entry: a top-level heading and the document block
/// index it renders at. The renderer maps each top-level syntax node to
/// exactly one block in order, and each block to exactly one virtualized
/// list item — so the node's position in the top-level list *is* the scroll
/// item index. Nested headings (blockquotes, list items, code fences) are
/// correctly excluded by only walking the top level.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TocEntry {
    /// Heading depth 1–6.
    pub(crate) level: u8,
    /// Plain-text title with inline markup stripped.
    pub(crate) title: String,
    /// Index of the heading's block in the document (== list item index).
    pub(crate) item_ix: usize,
}

/// Collect the table of contents from `source`, parsed with the same parser
/// and options (GFM with frontmatter) the renderer uses so heading positions
/// can never drift from the rendered blocks. Runs once per window on up to
/// 4 MiB — a brief one-time cost, never per-frame.
///
/// Returns the entries plus the number of top-level blocks, which is the
/// virtualized list's item count (`render_root` resets the list to exactly
/// `blocks.len()`).
fn extract_toc(source: &str) -> (Vec<TocEntry>, usize) {
    let mut options = markdown::ParseOptions::gfm();
    options.constructs.frontmatter = true;
    options.constructs.math_text = true;
    options.constructs.math_flow = true;
    let Ok(root) = markdown::to_mdast(source, &options) else {
        return (Vec::new(), 0);
    };
    let Some(children) = root.children() else {
        return (Vec::new(), 0);
    };
    let entries = children
        .iter()
        .enumerate()
        .filter_map(|(item_ix, node)| {
            let markdown::mdast::Node::Heading(heading) = node else {
                return None;
            };
            let title = heading_plain_text(node);
            if title.is_empty() {
                return None;
            }
            Some(TocEntry {
                level: heading.depth,
                title,
                item_ix,
            })
        })
        .collect();
    (entries, children.len())
}

/// Plain text of a heading node for TOC display: concatenates text and code
/// leaves, recursing through emphasis/links/etc., collapsing whitespace
/// (setext headings can span lines).
fn heading_plain_text(node: &markdown::mdast::Node) -> String {
    let mut title = String::new();
    append_plain_text(node, &mut title);
    title.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn append_plain_text(node: &markdown::mdast::Node, title: &mut String) {
    use markdown::mdast::Node as Md;
    match node {
        Md::Text(text) => title.push_str(&text.value),
        Md::InlineCode(code) => title.push_str(&code.value),
        _ => {
            if let Some(children) = node.children() {
                for child in children {
                    append_plain_text(child, title);
                }
            }
        }
    }
}

/// Scrollspy rule (pure, unit-tested): the active entry is the last heading
/// at or above the first visible item — the section containing the viewport
/// top. Pinned to the last entry at the actual scrollable document end,
/// rather than merely when the final block becomes visible.
fn active_heading(toc: &[TocEntry], top: usize, at_end: bool) -> usize {
    if toc.is_empty() {
        return 0;
    }
    if at_end {
        return toc.len() - 1;
    }
    let mut active = 0;
    for (index, entry) in toc.iter().enumerate() {
        if entry.item_ix <= top {
            active = index;
        } else {
            break;
        }
    }
    active
}

/// Upper bound on matches collected per search: a one-character query in a
/// 4 MiB document would otherwise collect millions of ranges. A capped list
/// is marked with a trailing `+` in the find bar.
const MAX_FIND_MATCHES: usize = 10_000;

/// All non-overlapping matches of `needle` in `haystack`, ASCII-case-
/// insensitive, as byte ranges of `haystack`. Matching walks characters, so
/// every range covers whole characters; non-ASCII comparisons are exact
/// (`char::eq_ignore_ascii_case`). Returns whether the list was capped at
/// [`MAX_FIND_MATCHES`].
fn find_matches(haystack: &str, needle: &str) -> (Vec<std::ops::Range<usize>>, bool) {
    if needle.is_empty() {
        return (Vec::new(), false);
    }
    let needle: Vec<char> = needle.chars().collect();
    let first = needle[0];
    let mut matches = Vec::new();
    let mut pos = 0;
    while pos < haystack.len() {
        let candidate = haystack[pos..]
            .chars()
            .next()
            .expect("pos is a character boundary");
        if candidate.eq_ignore_ascii_case(&first) {
            let mut end = pos;
            let mut matched = true;
            for expected in &needle {
                match haystack[end..].chars().next() {
                    Some(actual) if actual.eq_ignore_ascii_case(expected) => {
                        end += actual.len_utf8();
                    }
                    _ => {
                        matched = false;
                        break;
                    }
                }
            }
            if matched {
                if matches.len() == MAX_FIND_MATCHES {
                    return (matches, true);
                }
                matches.push(pos..end);
                // Standard find semantics: matches never overlap.
                pos = end;
                continue;
            }
        }
        pos += candidate.len_utf8();
    }
    (matches, false)
}

/// Status text for the find bar: `None` for an empty query, `"No results"`
/// when nothing matched, and `"{position}/{total}{+}"` otherwise.
fn find_status_label(query: &str, total: usize, index: usize, truncated: bool) -> Option<String> {
    if query.is_empty() {
        return None;
    }
    if total == 0 {
        return Some("No results".to_owned());
    }
    Some(format!(
        "{}/{}{}",
        index + 1,
        total,
        if truncated { "+" } else { "" }
    ))
}

/// Live in-document find session: the query input, the matches computed
/// against the current rendered text, and the active match. Created on the
/// first `Cmd/Ctrl+F` and dropped when the bar closes.
struct FindState {
    input: Entity<InputState>,
    /// Owns the subscription to `input`'s events.
    _subscription: Subscription,
    /// The rendered text the matches were computed against. Comparing it with
    /// the current revision tells a landing parse or host content swap apart
    /// from the notifications the highlights themselves produce.
    searched: Option<RenderedText>,
    query: String,
    matches: Vec<std::ops::Range<usize>>,
    /// Index into `matches`; the active match is revealed and painted with
    /// the stronger highlight.
    index: usize,
    /// Whether `matches` was capped at [`MAX_FIND_MATCHES`].
    truncated: bool,
}

/// Shared document content, find state, and outline navigation.
pub(crate) struct PreviewView {
    source: SharedString,
    content: SharedString,
    source_map: std::sync::Arc<resource_blocks::SelectionMap>,
    resources: Option<resource_blocks::ResourceBlocks>,
    reference_root: Option<crate::data::DataRoot>,
    reference_generation: u64,
    reference_details: std::sync::Arc<crate::markdown_references::ReferenceDetails>,
    state: Entity<TextViewState>,
    toc: Vec<TocEntry>,
    /// Top-level block count, used to wait for the rendered document to land.
    blocks: usize,
    pending_scroll: Option<ListOffset>,
    active: usize,
    focus_handle: FocusHandle,
    toc_focus: FocusHandle,
    editor_preview: bool,
    code_highlights: std::sync::Arc<parking_lot::Mutex<CodeHighlights>>,
    /// Open find session; `None` while the bar is closed.
    find: Option<FindState>,
}

/// Scrollspy selection, emitted when the visible section changes.
pub(crate) struct TocActive(pub usize);
impl EventEmitter<TocActive> for PreviewView {}

#[derive(Clone)]
pub(crate) struct OpenReference(pub crate::markdown_references::Reference);
impl EventEmitter<OpenReference> for PreviewView {}

pub(crate) struct OpenRelativeFile(pub std::path::PathBuf);
impl EventEmitter<OpenRelativeFile> for PreviewView {}

/// A checkbox edit belongs to the exact document that produced the click.
/// Hosts reject stale events before applying the byte range to their source.
#[derive(Clone, Debug)]
pub(crate) struct TaskToggle {
    source: SharedString,
    pub(crate) marker_range: std::ops::Range<usize>,
    checked: bool,
}

impl EventEmitter<TaskToggle> for PreviewView {}

impl TaskToggle {
    pub(crate) fn new(
        source: SharedString,
        marker_range: std::ops::Range<usize>,
        checked: bool,
    ) -> Option<Self> {
        let marker = source.get(marker_range.clone())?;
        if !matches!(marker, "[ ]" | "[x]" | "[X]") || (marker != "[ ]") == checked {
            return None;
        }
        Some(Self {
            source,
            marker_range,
            checked,
        })
    }

    pub(crate) fn replacement(&self, source: &str) -> Option<&'static str> {
        (source == self.source.as_ref()).then_some(if self.checked { "[x]" } else { "[ ]" })
    }

    pub(crate) fn apply(&self, source: &str) -> Option<String> {
        let replacement = self.replacement(source)?;
        let mut content = source.to_owned();
        content.replace_range(self.marker_range.clone(), replacement);
        Some(content)
    }
}

/// A one-byte checkbox change leaves all block indices and line heights intact.
fn task_marker_changed(before: &str, after: &str) -> bool {
    if before.len() != after.len() {
        return false;
    }
    let mut changes = before
        .bytes()
        .zip(after.bytes())
        .enumerate()
        .filter(|(_, (a, b))| a != b);
    let Some((index, (a, b))) = changes.next() else {
        return false;
    };
    changes.next().is_none()
        && ((a == b' ' && matches!(b, b'x' | b'X')) || (b == b' ' && matches!(a, b'x' | b'X')))
        && index > 0
        && before.as_bytes().get(index - 1) == Some(&b'[')
        && before.as_bytes().get(index + 1) == Some(&b']')
}

const CALLOUTS: [(&str, &str); 5] = [
    ("note", "Note"),
    ("tip", "Tip"),
    ("important", "Important"),
    ("warning", "Warning"),
    ("caution", "Caution"),
];

fn markdown_extensions() -> MarkdownExtensions {
    // Keep the registry revision stable across frames. The callbacks read the
    // current theme at render time, so switching themes needs no new parse.
    static EXTENSIONS: std::sync::LazyLock<MarkdownExtensions> = std::sync::LazyLock::new(|| {
        let mut extensions = MarkdownExtensions::default().frontmatter();
        for (name, title) in CALLOUTS {
            extensions = extensions.block_surface(name, move |_, cx| {
                let color = match name {
                    "tip" => cx.theme().success,
                    "important" => cx.theme().primary,
                    "warning" => cx.theme().warning,
                    "caution" => cx.theme().danger,
                    _ => cx.theme().info,
                };
                v_flex()
                    .p_3()
                    .rounded_md()
                    .border_l_2()
                    .border_color(color)
                    .bg(color.opacity(0.08))
                    .child(
                        div()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(color)
                            .child(title),
                    )
            });
        }
        extensions
    });
    EXTENSIONS.clone()
}

/// URL paths are relative to the source document, with query/fragment suffixes
/// excluded from the filename. Leave absolute URLs and in-document anchors to
/// the existing link handler.
fn relative_file_path(url: &str) -> Option<std::path::PathBuf> {
    let path = url.split(['?', '#']).next()?;
    if path.is_empty() || path.starts_with(['/', '\\']) || path.split('/').next()?.contains(':') {
        return None;
    }
    let mut bytes = Vec::with_capacity(path.len());
    let mut input = path.bytes();
    while let Some(byte) = input.next() {
        bytes.push(if byte == b'%' {
            let high = (input.next()? as char).to_digit(16)?;
            let low = (input.next()? as char).to_digit(16)?;
            ((high << 4) | low) as u8
        } else {
            byte
        });
    }
    let decoded = String::from_utf8(bytes).ok()?;
    if decoded.starts_with(['/', '\\']) || decoded.chars().any(char::is_control) {
        return None;
    }
    let path = std::path::PathBuf::from(decoded);
    if matches!(
        path.components().next(),
        Some(std::path::Component::Prefix(_))
    ) {
        return None;
    }
    Some(path)
}

impl PreviewView {
    #[cfg(test)]
    pub(crate) fn benchmark_list_state(&self, cx: &App) -> (gpui_kit::ListState, usize) {
        (self.state.read(cx).list_state().clone(), self.blocks)
    }

    fn reference_handler(&self, cx: &Context<Self>) -> crate::markdown_references::OpenHandler {
        let view = cx.entity().downgrade();
        std::sync::Arc::new(move |reference, _, cx| {
            let _ = view.update(cx, |_, cx| cx.emit(OpenReference(reference)));
        })
    }

    fn new(content: SharedString, cx: &mut Context<Self>) -> Self {
        let source = content;
        let (content, insertions) = metadata_display(&source);
        let source_map = std::sync::Arc::new(resource_blocks::SelectionMap::new(
            0..source.len(),
            content.len(),
            insertions,
        ));
        let (toc, blocks) = extract_toc(&content);
        let state = cx.new(|cx| TextViewState::markdown(&content, cx));
        // Find results follow the rendered text: a landing parse or a host
        // content swap re-runs the search. Setting highlights notifies this
        // same state, so the observer compares rendered-text revisions to
        // ignore its own notifications.
        cx.observe(&state, |this, state, cx| {
            this.sync_find_with_text(state, cx)
        })
        .detach();
        Self {
            source,
            content: content.into(),
            source_map,
            resources: None,
            reference_root: None,
            reference_generation: 0,
            reference_details: Default::default(),
            state,
            toc,
            blocks,
            pending_scroll: None,
            active: 0,
            focus_handle: cx.focus_handle(),
            toc_focus: cx.focus_handle().tab_stop(true),
            editor_preview: false,
            code_highlights: Default::default(),
            find: None,
        }
    }

    /// Embedded readers share Tab traversal with their surrounding controls.
    pub(crate) fn embedded(content: SharedString, cx: &mut Context<Self>) -> Self {
        let mut view = Self::new(content.clone(), cx);
        view.resources = Some(resource_blocks::ResourceBlocks::new(content, &view.content));
        view
    }

    /// Editor files use the reader without Resources' comment affordances.
    pub(crate) fn for_editor(content: SharedString, cx: &mut Context<Self>) -> Self {
        let mut view = Self::new(content, cx);
        view.editor_preview = true;
        view
    }

    pub(crate) fn set_reference_root(
        &mut self,
        root: Option<crate::data::DataRoot>,
        cx: &mut Context<Self>,
    ) {
        self.reference_root = root;
        self.reference_generation = self.reference_generation.wrapping_add(1);
        let generation = self.reference_generation;
        let content = self.content.clone();
        let root = self.reference_root.clone();
        cx.spawn(async move |this, cx| {
            let details = cx
                .background_spawn(async move {
                    crate::markdown_references::load_details(&content, root.as_ref())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.reference_generation == generation {
                    this.reference_details = std::sync::Arc::new(details);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Keep keyboard focus and the nearest outline position on live revisions.
    /// Unchanged Markdown never calls this, so ordinary polling preserves exact scroll.
    pub(crate) fn set_content(&mut self, content: SharedString, cx: &mut Context<Self>) {
        let heading = self.toc.get(self.active).map(|entry| entry.title.clone());
        let task_scroll = task_marker_changed(&self.source, &content)
            .then(|| self.state.read(cx).list_state().logical_scroll_top());
        let mut next = if self.editor_preview {
            Self::for_editor(content, cx)
        } else if self.resources.is_some() {
            Self::embedded(content, cx)
        } else {
            Self::new(content, cx)
        };
        next.focus_handle = self.focus_handle.clone();
        next.toc_focus = self.toc_focus.clone();
        next.reference_generation = self.reference_generation;
        next.reference_root = self.reference_root.clone();
        // An open find session survives the swap; its matches are recomputed
        // against the new text below (and again when its parse lands).
        next.find = self.find.take();
        if let Some(scroll) = task_scroll {
            next.pending_scroll = Some(scroll);
            next.active = self.active;
        } else if let Some(index) =
            heading.and_then(|title| next.toc.iter().position(|entry| entry.title == title))
        {
            next.on_toc_click(index, cx);
        }
        *self = next;
        if self.find.is_some() {
            self.refresh_find(cx);
        }
        self.set_reference_root(self.reference_root.clone(), cx);
        cx.notify();
    }

    fn set_active_heading(&mut self, active: usize, cx: &mut Context<Self>) {
        if active != self.active {
            self.active = active;
            // Hosts that render their own outline (Resources) track this to
            // highlight the visible section, including after TOC clicks.
            cx.emit(TocActive(active));
            cx.notify();
        }
    }

    /// Current outline entries plus the scrollspy-selected index, for hosts
    /// that lay out their own outline panel beside the document.
    pub(crate) fn move_navigation(&mut self, down: bool, cx: &mut Context<Self>) {
        self.state
            .read(cx)
            .list_state()
            .scroll_by(px(if down { 40. } else { -40. }));
        cx.notify();
    }

    pub(crate) fn toc_snapshot(&self) -> (Vec<TocEntry>, usize) {
        (self.toc.clone(), self.active)
    }

    /// Jump to a TOC entry, pinning its heading to the viewport top so the
    /// spy rule reselects it. (Minimal-reveal would leave the target
    /// mid-viewport under an earlier section's tail, fighting the
    /// highlight.)
    pub(crate) fn on_toc_click(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(entry) = self.toc.get(index) else {
            return;
        };
        let item_ix = entry.item_ix;
        self.set_active_heading(index, cx);
        self.state.update(cx, |state, _| {
            state.list_state().scroll_to(ListOffset {
                item_ix,
                offset_in_item: px(0.),
            });
        });
        cx.notify();
    }

    /// Open the find bar, or refocus its query input when it is already open.
    fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(find) = &self.find {
            find.input.read(cx).focus_handle(cx).focus(window, cx);
            cx.notify();
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find in document"));
        let subscription = cx.subscribe(&input, |this, _, event: &InputEvent, cx| match event {
            InputEvent::Change => this.refresh_find(cx),
            InputEvent::PressEnter { shift, .. } => {
                this.step_find(if *shift { -1 } else { 1 }, cx);
            }
            _ => {}
        });
        self.find = Some(FindState {
            input,
            _subscription: subscription,
            searched: None,
            query: String::new(),
            matches: Vec::new(),
            index: 0,
            truncated: false,
        });
        self.refresh_find(cx);
        self.find
            .as_ref()
            .expect("find was just created")
            .input
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
        cx.notify();
    }

    /// Dismiss the find bar, clear its highlights, and return focus to the
    /// document so keyboard scrolling resumes.
    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.take().is_none() {
            return;
        }
        self.state
            .update(cx, |state, cx| state.clear_range_highlights(cx));
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    /// Re-search the input's current value against the rendered text, then
    /// repaint the highlights and reveal the first match. Runs on every
    /// keystroke and after a host content swap.
    fn refresh_find(&mut self, cx: &mut Context<Self>) {
        let text = self.state.read(cx).rendered_text();
        let Some(find) = self.find.as_mut() else {
            return;
        };
        let query = find.input.read(cx).value().to_string();
        // Not every `Change` moves text (an enter/IME normalization can
        // re-emit one): only a different query restarts the active match.
        let query_changed = query != find.query;
        find.query = query;
        find.searched = Some(text.clone());
        let (matches, truncated) = find_matches(text.as_str(), &find.query);
        find.matches = matches;
        find.truncated = truncated;
        if query_changed || find.index >= find.matches.len() {
            find.index = 0;
        }
        self.apply_find_highlights(cx);
    }

    /// Re-run the search when the rendered text changed under an open find
    /// bar (a landing parse or a host content swap). The revision comparison
    /// keeps the highlights' own notifications from starting another search.
    fn sync_find_with_text(&mut self, state: Entity<TextViewState>, cx: &mut Context<Self>) {
        let Some(find) = self.find.as_mut() else {
            return;
        };
        let text = state.read(cx).rendered_text();
        if find.searched.as_ref() == Some(&text) {
            return;
        }
        find.searched = Some(text.clone());
        let (matches, truncated) = find_matches(text.as_str(), &find.query);
        find.matches = matches;
        find.truncated = truncated;
        if find.index >= find.matches.len() {
            find.index = 0;
        }
        self.apply_find_highlights(cx);
    }

    /// Move to the next (`delta = 1`) or previous (`delta = -1`) match,
    /// wrapping at either end.
    fn step_find(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(find) = self.find.as_mut() else {
            return;
        };
        if find.matches.is_empty() {
            return;
        }
        let len = find.matches.len() as isize;
        find.index = (find.index as isize + delta).rem_euclid(len) as usize;
        self.apply_find_highlights(cx);
    }

    /// Paint every match and reveal the active one. The rendered text is
    /// unchanged, so the state's notify does not re-enter the search.
    fn apply_find_highlights(&mut self, cx: &mut Context<Self>) {
        let Some(find) = self.find.as_ref() else {
            return;
        };
        let inactive = cx.theme().warning.opacity(0.28);
        let active = cx.theme().warning.opacity(0.6);
        let highlights = find
            .matches
            .iter()
            .enumerate()
            .map(|(index, range)| {
                RangeHighlight::new(
                    range.clone(),
                    if index == find.index {
                        active
                    } else {
                        inactive
                    },
                )
            })
            .collect::<Vec<_>>();
        let reveal = find.matches.get(find.index).cloned();
        self.state.update(cx, |state, cx| {
            if highlights.is_empty() {
                state.clear_range_highlights(cx);
            } else {
                // Ranges come from the current rendered text; a rejected set
                // (e.g. the text moved under us) stays unhighlighted until
                // the next sync.
                let _ = state.set_range_highlights(highlights, cx);
            }
            if let Some(range) = reveal {
                let _ = state.reveal_range(range, cx);
            }
        });
        cx.notify();
    }

    /// Floating find widget over the reading column: query input, match
    /// counter, previous/next and close. Rendered only while find is open.
    fn render_find_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(find) = self.find.as_ref() else {
            return div().into_any_element();
        };
        let status = find_status_label(&find.query, find.matches.len(), find.index, find.truncated);
        h_flex()
            .id("preview-find")
            .absolute()
            .top(px(4.))
            .right_0()
            .max_w_full()
            .items_center()
            .gap_1()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .shadow_lg()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.close_find(window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .child(
                Input::new(&find.input)
                    .small()
                    .appearance(false)
                    .w(px(190.)),
            )
            .when_some(status, |this, status| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(status),
                )
            })
            .child(
                Button::new("find-prev")
                    .ghost()
                    .xsmall()
                    .icon(IconName::ChevronUp)
                    .tooltip("Previous match")
                    .accessibility_label("Previous match")
                    .on_click(cx.listener(|this, _, _, cx| this.step_find(-1, cx))),
            )
            .child(
                Button::new("find-next")
                    .ghost()
                    .xsmall()
                    .icon(IconName::ChevronDown)
                    .tooltip("Next match")
                    .accessibility_label("Next match")
                    .on_click(cx.listener(|this, _, _, cx| this.step_find(1, cx))),
            )
            .child(
                Button::new("find-close")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Close)
                    .tooltip("Close find")
                    .accessibility_label("Close find")
                    .on_click(cx.listener(|this, _, window, cx| this.close_find(window, cx))),
            )
            .into_any_element()
    }

    /// Editor outline rail beside the document.
    fn render_editor_outline(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id("editor-preview-outline")
            .test_support()
            .debug_selector(|| "editor-preview-outline".into())
            .track_focus(&self.toc_focus)
            .w(px(240.))
            .max_w(relative(0.3))
            .flex_shrink_0()
            .h_full()
            .min_h_0()
            .border_l_1()
            .border_color(cx.theme().border)
            .child(div().px_3().py_2().text_sm().child("On this page"))
            .child(
                v_flex()
                    .id("editor-preview-outline-entries")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_2()
                    .pb_4()
                    .gap_1()
                    .when(self.toc.is_empty(), |outline| {
                        outline.child(
                            div()
                                .p_3()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child("No headings on this page"),
                        )
                    })
                    .children(self.toc.iter().enumerate().map(|(index, entry)| {
                        div()
                            .id(("editor-preview-heading", index))
                            .test_support()
                            .debug_selector(move || format!("editor-preview-heading-{index}"))
                            .flex_none()
                            .w_full()
                            .py(px(6.))
                            .pl(px(8. + f32::from(entry.level.saturating_sub(1)) * 12.))
                            .pr(px(8.))
                            .rounded_md()
                            .cursor_pointer()
                            .text_ellipsis()
                            .text_sm()
                            .when(index == self.active, |row| {
                                row.bg(cx.theme().accent)
                                    .text_color(cx.theme().accent_foreground)
                            })
                            .when(index != self.active, |row| {
                                row.text_color(cx.theme().muted_foreground)
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| this.on_toc_click(index, cx)),
                            )
                            .child(entry.title.clone())
                    })),
            )
    }
}

impl Focusable for PreviewView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for PreviewView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Embedded readers sit below the host view's own compact header,
        // so they keep only a small top margin. Bottom keeps 32px to
        // match the scrollbar insets below.
        let reader_top = px(8.);
        let list_state = self.state.read(cx).list_state().clone();
        if list_state.item_count() == self.blocks
            && let Some(scroll) = self.pending_scroll.take()
        {
            list_state.scroll_to(scroll);
        }
        // Read the live offset during render: the wheel callback reports the
        // previous range and does not run for scrollbar or keyboard movement.
        // This also registers the offset dependency with GPUI Fast so scrolling
        // invalidates the outline instead of only translating the cached list.
        let top = list_state.logical_scroll_top().item_ix;
        let at_end = list_state.is_scrolled_to_end() == Some(true);
        if list_state.item_count() == self.blocks {
            self.set_active_heading(active_heading(&self.toc, top, at_end), cx);
        }
        let mut table = StyleRefinement::default();
        table.overflow.x = Some(Overflow::Scroll);
        let mut code_block = div()
            .px_4()
            .py_3()
            .rounded_md()
            .bg(cx.theme().accent.opacity(0.6))
            .text_size(px(14.))
            .line_height(px(23.))
            .whitespace_nowrap()
            .style()
            .clone();
        code_block.overflow.x = Some(Overflow::Scroll);
        // Scrollable code blocks are opt-in: with `overflow.y = Scroll`
        // plus a max height, long blocks cap their height, get their own
        // scrollbar, and retain wheel gestures inside the block even at
        // its edge (gpui-kit v0.8.0).
        code_block.overflow.y = Some(Overflow::Scroll);
        code_block = code_block.max_h(px(320.));
        let table_head = div()
            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
            .bg(cx.theme().accent.opacity(0.5))
            .style()
            .clone();
        let table_cell = div().px_3().py_2().style().clone();
        let body = cx.theme().foreground.opacity(0.85);
        let style = TextViewStyle::from_theme(&gpui_kit::base::Theme::global(cx))
            .with_foreground(body)
            .with_paragraph_gap(rems(1.))
            // Level-aware refinements layer over the renderer's built-in
            // heading weight and spacing, so only the sizes are overridden.
            .with_heading(|level| {
                StyleRefinement::default().text_size(px(match level {
                    1 => 30.,
                    2 => 23.,
                    3 => 20.,
                    4 => 18.,
                    _ => 16.,
                }))
            })
            .with_inline_code_style(
                div()
                    .font_family(crate::fonts::TERMINAL_FONT_FAMILY)
                    .text_size(px(14.))
                    .text_color(cx.theme().foreground)
                    .bg(cx.theme().foreground.opacity(0.08))
                    .px(px(4.))
                    .rounded(px(4.))
                    .style()
                    .clone(),
            )
            .with_list_style(
                StyleRefinement::default().text_color(cx.theme().foreground.opacity(0.7)),
            )
            .with_blockquote_style(
                div()
                    .border_color(cx.theme().foreground.opacity(0.25))
                    .bg(cx.theme().foreground.opacity(0.04))
                    .px_3()
                    .py_1()
                    .style()
                    .clone(),
            )
            .with_code_block(code_block)
            .with_table(table)
            .with_table_head(table_head)
            .with_table_cell(table_cell);
        // Both hosts use a bounded reading column. Embedded width must follow
        // the pane rather than the window (Resources can have side rails).
        let find_bar = self.find.is_some().then(|| self.render_find_bar(cx));
        let reader = h_flex()
            .id("preview-reader")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let modifiers = event.keystroke.modifiers;
                let find_focused = this
                    .find
                    .as_ref()
                    .is_some_and(|find| find.input.read(cx).focus_handle(cx).is_focused(window));
                if event.keystroke.key == "f"
                    && !modifiers.shift
                    && !modifiers.alt
                    && crate::command_palette::is_primary_modifier(
                        modifiers.platform,
                        modifiers.control,
                    )
                    && !find_focused
                {
                    this.open_find(window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                if event.keystroke.key == "escape" && this.find.is_some() {
                    this.close_find(window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .relative()
            .size_full()
            .justify_center()
            .bg(cx.theme().background)
            .text_color(body)
            .font_family(crate::fonts::MARKDOWN_FONT_FAMILY)
            .child(
                div()
                    .relative()
                    .w_full()
                    .max_w(px(READING_WIDTH))
                    .min_w_0()
                    .h_full()
                    .pt(reader_top)
                    .pb(px(32.))
                    .text_size(px(16.))
                    // Keep 26px body lines, while allowing larger headings to
                    // inherit proportionate spacing when they wrap.
                    .line_height(relative(26. / 16.))
                    .child(
                        // TextView always draws a 16px scrollbar in scrollable
                        // mode. Clip that gutter (including hitboxes) and bind
                        // an edge-docked scrollbar to the same list, so the
                        // thumb sits at the pane edge instead of mid-content.
                        // Keeping the virtualized list preserves TOC offsets,
                        // selection, and keyboard scrolling.
                        div().relative().size_full().overflow_hidden().child(
                            self.text_view(
                                &self.state,
                                style.clone(),
                                self.editor_preview.then(|| self.source_map.clone()),
                                cx,
                            )
                            .when(self.resources.is_some(), |view| {
                                view.plugin(self.resource_plugin(style, cx))
                            })
                            .scrollable(true)
                            // Both hosts stretch 16px past the clip box to
                            // hide the built-in scrollbar. w_auto is
                            // required: the scrollable TextView defaults to
                            // width 100%, which would otherwise win over
                            // the inset and leave its scrollbar visible.
                            .absolute()
                            .left_0()
                            .top_0()
                            .bottom_0()
                            .right(px(-16.))
                            .w_auto()
                            .pr(px(16.)),
                        ),
                    )
                    .when_some(find_bar, |this, find_bar| this.child(find_bar)),
            )
            // Both hosts dock the thumb to the pane edge. Match the column's
            // insets so its viewport height and the scrollbar stay in sync.
            .child(
                div()
                    .absolute()
                    .right_0()
                    .top(reader_top)
                    .bottom(px(32.))
                    .w(px(16.))
                    .child(
                        Scrollbar::vertical(&list_state)
                            .id("preview-scrollbar")
                            .viewport_from_layout(),
                    ),
            );
        if self.editor_preview {
            h_flex()
                .size_full()
                .min_w_0()
                .min_h_0()
                .items_stretch()
                .child(div().flex_1().min_w_0().h_full().child(reader))
                .child(self.render_editor_outline(cx))
                .into_any_element()
        } else {
            reader.into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::test::TestWindowExt as _;

    #[test]
    fn task_toggle_rejects_stale_source_invalid_ranges_and_unchanged_state() {
        let source: SharedString = "λ\n- [ ] Parent\n  - [X] Child\n".into();
        let start = source.find("[X]").unwrap();
        let event = TaskToggle::new(source.clone(), start..start + 3, false).unwrap();
        assert_eq!(
            event.apply(&source).unwrap(),
            "λ\n- [ ] Parent\n  - [ ] Child\n"
        );
        assert!(event.apply(&format!("{source}\nNewer edit")).is_none());
        assert!(TaskToggle::new(source.clone(), 1..4, true).is_none());
        assert!(TaskToggle::new(source.clone(), 0..usize::MAX, true).is_none());
        assert!(TaskToggle::new(source, start..start + 3, true).is_none());
    }

    #[gpui_kit::test]
    fn task_toggle_preserves_scroll_within_a_long_section(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let source = format!(
            "# Tasks\n\n{}",
            (0..80)
                .map(|i| { format!("Paragraph {i}.\n\n- [ ] Task {i}\n\n") })
                .collect::<String>()
        );
        for embedded in [false, true] {
            let reader = cx.new(|cx| {
                if embedded {
                    PreviewView::embedded(source.clone().into(), cx)
                } else {
                    PreviewView::for_editor(source.clone().into(), cx)
                }
            });
            let view = reader.clone();
            let (_, test_cx) = cx.add_window_view(move |window, cx| {
                gpui_kit::component::Root::new(view, window, cx)
            });
            for _ in 0..3 {
                test_cx.run_until_parked();
                test_cx.update(|window, cx| window.render_frame(cx));
            }
            reader.update(test_cx, |reader, cx| {
                reader.state.read(cx).list_state().scroll_to(ListOffset {
                    item_ix: 61,
                    offset_in_item: px(6.),
                });
            });
            test_cx.update(|window, cx| window.render_frame(cx));
            let before = reader.read_with(test_cx, |reader, cx| {
                reader.state.read(cx).list_state().logical_scroll_top()
            });
            let marker = source.find("[ ] Task 30").unwrap();
            let next = TaskToggle::new(source.clone().into(), marker..marker + 3, true)
                .unwrap()
                .apply(&source)
                .unwrap();
            reader.update(test_cx, |reader, cx| reader.set_content(next.into(), cx));
            for _ in 0..3 {
                test_cx.run_until_parked();
                test_cx.update(|window, cx| window.render_frame(cx));
            }
            reader.read_with(test_cx, |reader, cx| {
                let after = reader.state.read(cx).list_state().logical_scroll_top();
                assert_eq!(after.item_ix, before.item_ix, "embedded: {embedded}");
                assert_eq!(
                    after.offset_in_item, before.offset_in_item,
                    "embedded: {embedded}"
                );
            });
        }
    }

    #[test]
    fn relative_file_links_decode_paths_and_exclude_url_suffixes() {
        for (url, expected) in [
            ("file.md", "file.md"),
            ("./src/main.rs", "./src/main.rs"),
            ("../notes.md#heading", "../notes.md"),
            ("notes.md?view=1#heading", "notes.md"),
            ("folder/My%20Notes%23%3F.md", "folder/My Notes#?.md"),
            ("%E6%97%A5%E6%9C%AC.md", "日本.md"),
            ("a+b.md", "a+b.md"),
        ] {
            assert_eq!(relative_file_path(url), Some(expected.into()), "{url}");
        }
        for url in [
            "",
            "#heading",
            "?view=1",
            "/absolute.md",
            "//example.com/file.md",
            "https://example.com/file.md",
            "mailto:me@example.com",
            "devcroft:repository/test",
            "file:///tmp/file.md",
            "C:/file.md",
            "\\\\server\\file.md",
            "%2Fabsolute.md",
            "bad%",
            "bad%GG.md",
            "%FF.md",
            "bad%00.md",
        ] {
            assert_eq!(relative_file_path(url), None, "{url}");
        }
        #[cfg(not(windows))]
        assert_eq!(
            relative_file_path("report%3A2026.md"),
            Some("report:2026.md".into())
        );
        #[cfg(windows)]
        assert_eq!(relative_file_path("C%3A/file.md"), None);
    }

    #[gpui_kit::test]
    fn editor_preview_stays_comment_free_after_content_updates(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let preview = cx.new(|cx| PreviewView::for_editor("# First\n\nText\n".into(), cx));
        preview.update(cx, |view, cx| {
            assert!(view.resources.is_none());
            assert!(view.editor_preview);
            view.set_content("# Updated\n\n## Section\n".into(), cx);
            assert!(view.resources.is_none());
            assert!(view.editor_preview);
            assert_eq!(view.toc_snapshot().0.len(), 2);
            assert_eq!(view.toc_snapshot().0[0].title, "Updated");
        });
        let resources = cx.new(|cx| PreviewView::embedded("# Resource\n".into(), cx));
        resources.update(cx, |view, cx| {
            assert!(view.resources.is_some());
            view.set_content("# Updated resource\n".into(), cx);
            assert!(view.resources.is_some());
            assert!(!view.editor_preview);
        });
    }

    #[test]
    fn scrollspy_tracks_wheel_keyboard_scrollbar_and_toc_in_both_readers() {
        use gpui_kit::component::Root;
        use gpui_kit::{
            Bounds, PlatformInput, ScrollDelta, ScrollEvent, TestApp, WindowBounds, WindowOptions,
            point, size,
        };
        use std::{cell::Cell, rc::Rc};

        let content = (1..=3)
            .map(|section| {
                format!(
                    "## Section {section}\n\n{}",
                    "A paragraph of body text.\n\n".repeat(20)
                )
            })
            .collect::<String>();
        let mut app = TestApp::new();
        app.update(gpui_kit::init);
        for embedded in [false, true] {
            let mut reader = None;
            let mut window = app.open_window_with_options(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(1000.), px(700.)),
                    ))),
                    ..Default::default()
                },
                |window, cx| {
                    let view = cx.new(|cx| {
                        if embedded {
                            PreviewView::embedded(content.clone().into(), cx)
                        } else {
                            PreviewView::for_editor(content.clone().into(), cx)
                        }
                    });
                    reader = Some(view.clone());
                    Root::new(view, window, cx)
                },
            );
            window.draw();
            app.run_until_parked();
            window.draw();
            let reader = reader.unwrap();
            let list = window.read(|_, cx| reader.read(cx).state.read(cx).list_state().clone());
            let emitted = Rc::new(Cell::new(None));
            let observed = emitted.clone();
            let _subscription = window.update(|_, _, cx| {
                cx.subscribe(&reader, move |_, _, event: &TocActive, _| {
                    observed.set(Some(event.0));
                })
            });

            window.update(|_, window, cx| {
                window.dispatch_event(
                    PlatformInput::Scroll(ScrollEvent {
                        position: list.viewport_bounds().center(),
                        delta: ScrollDelta::Pixels(point(px(0.), px(-1200.))),
                        ..Default::default()
                    }),
                    cx,
                );
            });
            window.draw();
            window.read(|_, cx| {
                let view = reader.read(cx);
                let top = list.logical_scroll_top().item_ix;
                assert!(top >= view.toc[1].item_ix && top < view.toc[2].item_ix);
                assert_eq!(
                    view.active, 1,
                    "wheel scrolling selects the current section"
                );
            });
            assert_eq!(emitted.get(), Some(1));

            window.update(|_, _, cx| {
                reader.update(cx, |view, cx| {
                    for _ in 0..30 {
                        view.move_navigation(false, cx);
                    }
                });
            });
            window.draw();
            assert_eq!(list.logical_scroll_top().item_ix, 0);
            assert_eq!(window.read(|_, cx| reader.read(cx).active), 0);
            assert_eq!(emitted.get(), Some(0));

            for (offset, expected) in [
                (list.max_offset_for_scrollbar(), 2),
                (point(px(0.), px(0.)), 0),
            ] {
                window.update(|_, _, cx| {
                    list.set_offset_from_scrollbar(-offset);
                    reader.update(cx, |_, cx| cx.notify());
                });
                window.draw();
                assert_eq!(window.read(|_, cx| reader.read(cx).active), expected);
                assert_eq!(emitted.get(), Some(expected));
            }

            window.update(|_, _, cx| {
                reader.update(cx, |view, cx| view.on_toc_click(1, cx));
            });
            window.draw();
            assert_eq!(window.read(|_, cx| reader.read(cx).active), 1);
            assert_eq!(emitted.get(), Some(1), "Resources receives TOC clicks");

            // Preserving a late heading while replacing the document must
            // settle back to the first entry when the new content all fits.
            window.update(|_, _, cx| {
                reader.update(cx, |view, cx| {
                    view.set_content("## Section 1\n\n## Section 2\n\n## Section 3\n".into(), cx);
                });
            });
            window.draw();
            app.run_until_parked();
            window.draw();
            window.read(|_, cx| {
                let view = reader.read(cx);
                assert_eq!(
                    view.state
                        .read(cx)
                        .list_state()
                        .logical_scroll_top()
                        .item_ix,
                    0
                );
                assert_eq!(view.active, 0, "selection follows the settled new layout");
            });
            assert_eq!(emitted.get(), Some(0));
        }
    }

    #[gpui_kit::test]
    fn scrollspy_follows_scroll_position_clamped_by_resize(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use gpui_kit::{point, size};

        cx.update(gpui_kit::init);
        let content = format!(
            "# First\n\n{}## Last\n\n{}",
            "Paragraph.\n\n".repeat(10),
            "Tail.\n\n".repeat(10)
        );
        let reader = cx.new(|cx| PreviewView::for_editor(content.into(), cx));
        let view = reader.clone();
        let (_, cx) =
            cx.add_window_view(move |window, cx| gpui_kit::component::Root::new(view, window, cx));
        let handle = cx.update(|window, _| window.window_handle());
        cx.simulate_window_resize(handle, size(px(1000.), px(500.)));
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
        reader.update(cx, |view, cx| view.on_toc_click(1, cx));
        cx.update(|window, cx| window.render_frame(cx));
        reader.read_with(cx, |view, cx| {
            assert!(
                view.state
                    .read(cx)
                    .list_state()
                    .logical_scroll_top()
                    .item_ix
                    > 0
            );
            assert_eq!(view.active, 1);
        });

        cx.simulate_window_resize(handle, size(px(1000.), px(2000.)));
        cx.update(|window, cx| window.render_frame(cx));
        cx.run_until_parked();
        reader.read_with(cx, |view, cx| {
            let list = view.state.read(cx).list_state();
            assert_eq!(list.scroll_px_offset_for_scrollbar(), point(px(0.), px(0.)));
            assert_eq!(
                view.active, 0,
                "all content fits after layout clamps the scroll"
            );
        });
    }

    #[test]
    fn core_and_resources_reserve_space_for_wrapped_headings() {
        use gpui_kit::component::Root;
        use gpui_kit::{Bounds, Pixels, TestApp, WindowBounds, WindowOptions, point, size};

        const CONTENT: &str = "# Release checklist: verify document rendering and comment layout before shipping\n\nStatus: revised design proposal.\n";

        let mut app = TestApp::new();
        app.update(gpui_kit::init);
        for column_width in [320., 820.] {
            let mut layouts = Vec::new();
            for embedded in [false, true] {
                let mut reader = None;
                // Compare the core reader and Resources at the same column width.
                let width = column_width;
                let mut window = app.open_window_with_options(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            point(px(0.), px(0.)),
                            size(px(width), px(700.)),
                        ))),
                        ..Default::default()
                    },
                    |window, cx| {
                        let view = cx.new(|cx| {
                            if embedded {
                                PreviewView::embedded(CONTENT.into(), cx)
                            } else {
                                PreviewView::new(CONTENT.into(), cx)
                            }
                        });
                        reader = Some(view.clone());
                        Root::new(view, window, cx)
                    },
                );
                window.draw();
                app.run_until_parked();
                window.draw();
                let (heading, paragraph) = window.read(|_, cx| {
                    let view = reader.as_ref().unwrap().read(cx);
                    let list = view.state.read(cx).list_state();
                    (
                        list.bounds_for_item(0).expect("heading must render"),
                        list.bounds_for_item(1).expect("paragraph must render"),
                    )
                });
                assert!(
                    heading.size.height > px(60.),
                    "wrapped 30px heading needs more than two 26px body lines: {heading:?}"
                );
                assert!(paragraph.top() >= heading.bottom());
                layouts.push((heading.size, paragraph.size));
            }
            let close = |a: Pixels, b: Pixels| (a - b).abs() < px(0.1);
            assert!(close(layouts[0].0.width, layouts[1].0.width));
            // Resources reserves a comment gutter inside the same column.
            // Its narrower text may wrap onto more lines, but never reserve
            // less height or overlap the following block.
            assert!(layouts[1].0.height >= layouts[0].0.height);
            assert!(layouts[1].1.height >= layouts[0].1.height);
        }
    }

    #[test]
    fn metadata_breaks_preserve_prose_fences_and_outline() {
        let source = "# Title\n\n**Status:** proposed\n**Repository:** example\n**Date:** today\n\nHard wrapped\nprose with **bold** text.\n\n```md\n**A:** one\n**B:** two\n```\n\n## Next\n";
        let rendered = metadata_line_breaks(source);
        assert!(
            rendered.contains("**Status:** proposed  \n**Repository:** example  \n**Date:** today")
        );
        assert!(rendered.contains("Hard wrapped\nprose with **bold** text."));
        assert!(rendered.contains("```md\n**A:** one\n**B:** two\n```"));
        assert_eq!(extract_toc(source), extract_toc(&rendered));
        assert_eq!(metadata_line_breaks(&rendered), rendered);
    }

    #[test]
    fn metadata_breaks_handle_crlf_and_existing_hard_breaks() {
        let source = "**Status:** proposed\r\n**Date:** today";
        assert_eq!(
            metadata_line_breaks(source),
            "**Status:** proposed  \r\n**Date:** today"
        );
        let source = "**Status:** proposed\\\n**Date:** today";
        assert_eq!(metadata_line_breaks(source), source);
    }

    #[test]
    fn fenced_code_has_language_and_theme_aware_colors() {
        for (language, code) in [
            ("go", "// café\ntype Example struct { Name string }\n"),
            ("sql", "SELECT id FROM snapshots WHERE id = 1;\n"),
            ("python", "def foo():\n    return 42\n"),
            ("py", "def foo():\n    return 42\n"),
            ("rust", "fn main() {}\n"),
            ("rs", "fn main() {}\n"),
        ] {
            let dark = highlight_code(code, Some(language), true);
            let light = highlight_code(code, Some(language), false);
            assert!(!dark.is_empty(), "{language} should have syntax styles");
            assert!(
                dark.windows(2)
                    .any(|spans| spans[0].1.color != spans[1].1.color)
            );
            assert_ne!(dark, light);
            assert_eq!(dark.first().unwrap().0.start, 0);
            assert_eq!(dark.last().unwrap().0.end, code.len());
            for (range, _) in dark {
                assert!(code.get(range).is_some());
            }
        }
        assert!(highlight_code("plain", None, true).is_empty());
        assert!(highlight_code("plain", Some("unknown-language"), true).is_empty());
    }

    #[test]
    fn toc_counts_frontmatter_as_one_block_without_metadata_headings() {
        for metadata in ["title: Example", "config:\n  theme: dark"] {
            let source = format!("---\n{metadata}\n---\n\n# Title\n\nBody\n\n## Section\n");
            let (toc, blocks) = extract_toc(&source);
            assert_eq!(blocks, 4);
            assert_eq!(toc.len(), 2);
            assert_eq!(toc[0].title, "Title");
            assert_eq!(toc[0].item_ix, 1);
            assert_eq!(toc[1].item_ix, 3);
        }
    }

    #[test]
    fn toc_collects_top_level_headings_with_item_indices() {
        let (toc, blocks) =
            extract_toc("# Title\n\nSome text.\n\n## Section *one*\n\n### `code` head\n");
        assert_eq!(blocks, 4);
        assert_eq!(toc.len(), 3);
        assert_eq!(
            toc[0],
            TocEntry {
                level: 1,
                title: "Title".to_owned(),
                item_ix: 0,
            }
        );
        assert_eq!(
            toc[1],
            TocEntry {
                level: 2,
                title: "Section one".to_owned(),
                item_ix: 2,
            }
        );
        assert_eq!(
            toc[2],
            TocEntry {
                level: 3,
                title: "code head".to_owned(),
                item_ix: 3,
            }
        );
    }

    #[test]
    fn toc_includes_setext_headings() {
        let (toc, blocks) = extract_toc("Title\n=====\n\nSubtitle\n--------\n");
        assert_eq!(blocks, 2);
        assert_eq!(toc.len(), 2);
        assert_eq!(toc[0].level, 1);
        assert_eq!(toc[0].item_ix, 0);
        assert_eq!(toc[1].level, 2);
        assert_eq!(toc[1].item_ix, 1);
    }

    #[test]
    fn toc_skips_nested_and_non_heading_content() {
        // Quoted, listed, and fenced `#` lines are nested blocks, and the
        // link definition is its own non-heading node: none are top-level
        // headings, so the item indices must not shift.
        let source =
            "# Top\n\n> # Quoted\n\n- item\n\n```\n# fenced\n```\n\n[ref]: /url\n\n## End\n";
        let (toc, blocks) = extract_toc(source);
        assert_eq!(blocks, 6);
        assert_eq!(toc.len(), 2);
        assert_eq!(toc[0].title, "Top");
        assert_eq!(toc[0].item_ix, 0);
        assert_eq!(toc[1].title, "End");
        assert_eq!(toc[1].item_ix, 5);
    }

    #[test]
    fn toc_is_empty_without_headings() {
        let (toc, blocks) = extract_toc("Just *text*.\n\n- a\n- b\n");
        assert!(toc.is_empty());
        assert_eq!(blocks, 2);
        let (toc, blocks) = extract_toc("");
        assert!(toc.is_empty());
        assert_eq!(blocks, 0);
    }

    fn sample_toc() -> Vec<TocEntry> {
        [(1, 0), (2, 10), (2, 20)]
            .into_iter()
            .map(|(level, item_ix)| TocEntry {
                level,
                title: String::new(),
                item_ix,
            })
            .collect()
    }

    #[test]
    fn spy_selects_section_containing_viewport_top() {
        let toc = sample_toc();
        assert_eq!(active_heading(&toc, 0, false), 0);
        assert_eq!(active_heading(&toc, 10, false), 1);
        assert_eq!(active_heading(&toc, 15, false), 1);
    }

    #[test]
    fn spy_pins_to_last_entry_at_document_end() {
        let toc = sample_toc();
        assert_eq!(active_heading(&toc, 15, true), 2);
    }

    #[test]
    fn spy_stays_on_first_entry_when_everything_fits() {
        let toc = sample_toc();
        assert_eq!(active_heading(&toc, 0, false), 0);
    }

    #[test]
    fn spy_is_zero_without_headings() {
        assert_eq!(active_heading(&[], 5, false), 0);
    }

    #[test]
    fn find_matches_are_ascii_case_insensitive_and_non_overlapping() {
        let haystack = "Alpha beta ALPHA gamma alpha.";
        let (matches, truncated) = find_matches(haystack, "alpha");
        assert_eq!(matches.len(), 3);
        assert!(!truncated);
        for range in &matches {
            assert!(
                haystack.get(range.clone()).is_some(),
                "whole-character range"
            );
            assert_eq!(&haystack[range.clone()].to_ascii_lowercase(), "alpha");
        }

        // Empty or missing needles never match; matches never overlap.
        assert!(find_matches(haystack, "").0.is_empty());
        assert!(find_matches(haystack, "missing").0.is_empty());
        assert_eq!(find_matches("aaaa", "aa").0, vec![0..2, 2..4]);

        // Case folding is ASCII-only: accented letters compare exactly.
        let haystack = "Café CAFÉ café";
        let (matches, _) = find_matches(haystack, "café");
        assert_eq!(matches.len(), 2);
        assert_eq!(&haystack[matches[0].clone()], "Café");
    }

    #[test]
    fn find_matches_cap_the_result_count() {
        let haystack = "a".repeat(MAX_FIND_MATCHES + 5);
        let (matches, truncated) = find_matches(&haystack, "a");
        assert_eq!(matches.len(), MAX_FIND_MATCHES);
        assert!(truncated);
    }

    #[test]
    fn find_status_labels_report_progress_and_truncation() {
        assert_eq!(find_status_label("", 0, 0, false), None);
        assert_eq!(
            find_status_label("x", 0, 0, false).as_deref(),
            Some("No results")
        );
        assert_eq!(find_status_label("x", 3, 0, false).as_deref(), Some("1/3"));
        assert_eq!(find_status_label("x", 3, 2, false).as_deref(), Some("3/3"));
        assert_eq!(
            find_status_label("x", MAX_FIND_MATCHES, 0, true).as_deref(),
            Some("1/10000+")
        );
    }

    /// End-to-end find session in a real window: open with the OS-primary
    /// chord, type a query, step through the matches, and close with Escape.
    #[test]
    fn find_in_document_searches_navigates_and_closes() {
        use gpui_kit::component::Root;
        use gpui_kit::{Bounds, TestApp, WindowBounds, WindowOptions, point, size};

        const CONTENT: &str =
            "# Alpha\n\nfirst alpha paragraph\n\n## Beta\n\nsecond ALPHA paragraph\n";

        let mut app = TestApp::new();
        app.update(gpui_kit::init);
        let mut reader = None;
        let mut window = app.open_window_with_options(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(0.), px(0.)),
                    size(px(900.), px(700.)),
                ))),
                ..Default::default()
            },
            |window, cx| {
                let view = cx.new(|cx| PreviewView::new(CONTENT.into(), cx));
                reader = Some(view.clone());
                Root::new(view, window, cx)
            },
        );
        window.draw();
        app.run_until_parked();
        window.draw();

        let reader = reader.unwrap();
        window.update(|_, window, cx| {
            reader.read(cx).focus_handle(cx).focus(window, cx);
        });

        const OPEN: &str = if cfg!(target_os = "macos") {
            "cmd-f"
        } else {
            "ctrl-f"
        };
        window.simulate_keystroke(OPEN);
        window.draw();
        assert_eq!(
            window.read(|_, cx| reader.read(cx).find.as_ref().map(|f| f.query.clone())),
            Some(String::new()),
            "the shortcut opens the find bar with an empty query"
        );

        window.simulate_input("alpha");
        window.draw();
        let (total, index, truncated) = window.read(|_, cx| {
            let find = reader.read(cx).find.as_ref().unwrap();
            (find.matches.len(), find.index, find.truncated)
        });
        assert_eq!(
            (total, index),
            (3, 0),
            "all three alpha matches, first active"
        );
        assert!(!truncated);

        let input_focused = window.update(|_, window, cx| {
            window.focused(cx)
                == Some(
                    reader
                        .read(cx)
                        .find
                        .as_ref()
                        .unwrap()
                        .input
                        .read(cx)
                        .focus_handle(cx),
                )
        });
        assert!(input_focused, "the find input owns focus after typing");

        window.simulate_keystroke("enter");
        window.draw();
        assert_eq!(
            window.read(|_, cx| reader.read(cx).find.as_ref().unwrap().index),
            1,
            "Enter steps to the next match"
        );
        window.simulate_keystroke("shift-enter");
        window.draw();
        assert_eq!(
            window.read(|_, cx| reader.read(cx).find.as_ref().unwrap().index),
            0,
            "Shift+Enter steps back"
        );
        window.simulate_keystroke("shift-enter");
        window.draw();
        assert_eq!(
            window.read(|_, cx| reader.read(cx).find.as_ref().unwrap().index),
            2,
            "stepping back from the first match wraps to the last"
        );

        window.simulate_keystroke("escape");
        window.draw();
        assert!(
            window.read(|_, cx| reader.read(cx).find.is_none()),
            "Escape closes the find bar"
        );
        let focused = window.update(|_, window, cx| window.focused(cx));
        assert_eq!(
            focused,
            Some(window.read(|_, cx| reader.read(cx).focus_handle(cx))),
            "closing returns focus to the document"
        );
    }

    /// Stepping to a match below the fold scrolls the document to it
    /// (`reveal_range`), not just highlights it.
    #[test]
    fn find_reveals_a_match_below_the_viewport() {
        use gpui_kit::component::Root;
        use gpui_kit::{Bounds, TestApp, WindowBounds, WindowOptions, point, size};

        // Enough filler between the hits that the second one starts well
        // below a 700px viewport.
        let mut content = String::from("# Top\n\nneedle one\n\n");
        for index in 0..40 {
            content.push_str(&format!("filler paragraph {index}\n\n"));
        }
        content.push_str("needle two\n");

        let mut app = TestApp::new();
        app.update(gpui_kit::init);
        let mut reader = None;
        let mut window = app.open_window_with_options(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(0.), px(0.)),
                    size(px(900.), px(700.)),
                ))),
                ..Default::default()
            },
            |window, cx| {
                let view = cx.new(|cx| PreviewView::new(content.clone().into(), cx));
                reader = Some(view.clone());
                Root::new(view, window, cx)
            },
        );
        window.draw();
        app.run_until_parked();
        window.draw();

        let reader = reader.unwrap();
        window.update(|_, window, cx| {
            reader.read(cx).focus_handle(cx).focus(window, cx);
        });
        window.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-f"
        } else {
            "ctrl-f"
        });
        window.draw();
        window.simulate_input("needle");
        window.draw();
        let scroll_top = |window: &mut gpui_kit::TestAppWindow<Root>| {
            window.read(|_, cx| {
                reader
                    .read(cx)
                    .state
                    .read(cx)
                    .list_state()
                    .logical_scroll_top()
                    .item_ix
            })
        };
        let before = scroll_top(&mut window);
        assert_eq!(
            window.read(|_, cx| reader.read(cx).find.as_ref().unwrap().matches.len()),
            2
        );

        window.simulate_keystroke("enter");
        window.draw();
        app.run_until_parked();
        window.draw();
        let after = scroll_top(&mut window);
        assert!(
            after > before,
            "stepping to the off-screen match scrolls to it: {before} -> {after}"
        );
    }

    /// An open find session re-searches when the host replaces the content
    /// (`set_content`), like the Resources reader does on live revisions.
    #[test]
    fn find_follows_a_content_replacement() {
        use gpui_kit::component::Root;
        use gpui_kit::{Bounds, TestApp, WindowBounds, WindowOptions, point, size};

        let mut app = TestApp::new();
        app.update(gpui_kit::init);
        let mut reader = None;
        let mut window = app.open_window_with_options(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(0.), px(0.)),
                    size(px(900.), px(700.)),
                ))),
                ..Default::default()
            },
            |window, cx| {
                let view = cx.new(|cx| PreviewView::new("Hello there.\n".into(), cx));
                reader = Some(view.clone());
                Root::new(view, window, cx)
            },
        );
        window.draw();
        app.run_until_parked();
        window.draw();

        let reader = reader.unwrap();
        window.update(|_, window, cx| {
            reader.read(cx).focus_handle(cx).focus(window, cx);
        });
        window.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-f"
        } else {
            "ctrl-f"
        });
        window.draw();
        window.simulate_input("beta");
        window.draw();
        assert_eq!(
            window.read(|_, cx| reader.read(cx).find.as_ref().unwrap().matches.len()),
            0,
            "the initial content has no beta"
        );

        window.update(|_, _, cx| {
            reader.update(cx, |view, cx| {
                view.set_content("# Beta\n\nbeta again\n".into(), cx);
            });
        });
        app.run_until_parked();
        window.draw();
        assert_eq!(
            window.read(|_, cx| reader.read(cx).find.as_ref().unwrap().matches.len()),
            2,
            "the open session re-searches the replaced content"
        );
    }
}
