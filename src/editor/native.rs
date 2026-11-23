//! A deliberately small checkout editor: one UTF-8 file, explicit save, and
//! protection against overwriting a file changed by an agent on disk.

mod file_finder;
mod git_markers;

use std::{
    borrow::Cow,
    cell::RefCell,
    collections::{HashMap, HashSet, hash_map::DefaultHasher},
    fs,
    hash::{Hash as _, Hasher as _},
    io::{self, Write as _},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use super::drafts::{self, Draft, Journal};
use super::finder::{self, Finder};
use super::lsp::{Client, DiagnosticEvent, LspProviders, file_uri};
use super::lsp::{catalog::ServerId, install, manager::Manager};
use super::project::{self, ProjectFile, TextMatch};
use crate::editor::{ExternalEditor, ExternalEditorKind};
use anyhow::{Context as _, Result, bail};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Selectable as _, Sizable as _,
    WindowExt as _,
    button::{Button, ButtonVariants as _},
    dialog::{Confirm, DialogFooter},
    h_flex,
    input::{
        Editor, EditorState, Input, InputEditsEvent, InputEvent, InputState, MoveDown, MoveUp,
        Position, ShowCompletions, highlight_characters,
    },
    menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem},
    scroll::ScrollableElement as _,
    v_flex,
};
use gpui_kit::img;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement, Render,
    ScrollHandle, StatefulInteractiveElement, Styled, TestSupportExt as _, Window, div, px, rgb,
};

const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;

/// Default and limits for the editor's file browser sidebar.
const SIDEBAR_DEFAULT_WIDTH: f32 = 300.;
const SIDEBAR_MIN_WIDTH: f32 = 200.;
const SIDEBAR_MAX_WIDTH: f32 = 520.;
/// Draggable strip between the sidebar and the code pane.
const SIDEBAR_RESIZER_WIDTH: f32 = 5.;

/// How often the open file is compared with its on-disk contents. A poll
/// keeps concurrent agent edits visible without a platform file-watcher
/// dependency; reads are bounded by `MAX_FILE_BYTES` and page-cached.
const DISK_POLL_INTERVAL: Duration = Duration::from_secs(2);

pub(crate) struct NativeEditor {
    root: PathBuf,
    canonical_root: PathBuf,
    editor: Entity<EditorState>,
    path: Option<PathBuf>,
    saved: Option<String>,
    dirty: bool,
    error: Option<String>,
    pending_open: Option<(PathBuf, Option<usize>)>,
    pending_line: Option<usize>,
    pending_lsp_position: Option<lsp_types::Position>,
    external_editors: HashMap<String, bool>,
    lsp: Option<LspSession>,
    language_servers: Manager,
    lsp_data_root: Option<PathBuf>,
    lsp_packages: HashMap<ServerId, Option<String>>,
    lsp_dismissed: HashSet<ServerId>,
    lsp_trusted: bool,
    lsp_status: String,
    /// Origins of follow-definition jumps (engine positions), newest last.
    /// Pushed by the `show_document` hook before the engine jumps.
    jump_back: Rc<RefCell<Vec<Position>>>,
    /// Last disk observation; prevents the poll from re-reporting the same
    /// external change on every tick.
    disk_seen: Option<DiskSeen>,
    /// Set when the file changed on disk while the buffer had unsaved
    /// changes. Cleared by an explicit reload, a save, or when the disk
    /// returns to the saved contents.
    conflict: bool,
    /// One-line status about disk activity (reload, deletion, format).
    disk_notice: Option<String>,
    tabs: Vec<PathBuf>,
    inactive_documents: HashMap<PathBuf, StashedDocument>,
    close_pending: Option<PathBuf>,
    files: Vec<ProjectFile>,
    created_files: HashSet<PathBuf>,
    icon_tiles: crate::review::icons::IconTiles,
    file_selection: usize,
    finder: Option<Arc<Mutex<Finder>>>,
    finder_error: Option<String>,
    buffer_finder: Option<Arc<Mutex<Finder>>>,
    buffer_finder_error: Option<String>,
    buffer_index_generation: u64,
    file_matches: Vec<ProjectFile>,
    file_total: usize,
    file_searching: bool,
    file_generation: Arc<AtomicU64>,
    preview_generation: u64,
    preview_text: Option<finder::Preview>,
    preview_first_line: usize,
    preview_editor: Entity<EditorState>,
    finder_previous: BrowserMode,
    finder_scroll: gpui_kit::UniformListScrollHandle,
    index_generation: u64,
    scan_in_flight: bool,
    file_changes: project::FileChanges,
    file_query: Entity<InputState>,
    text_query: Entity<InputState>,
    line_query: Entity<InputState>,
    new_file_query: Entity<InputState>,
    /// Floating in-file find bar: query, replacement, and presentation state.
    /// The matches live in the editor's own search session.
    find_query: Entity<InputState>,
    find_replacement: Entity<InputState>,
    find_open: bool,
    find_replace_mode: bool,
    find_case_insensitive: bool,
    search_results: Vec<TextMatch>,
    browser: BrowserMode,
    indexing: bool,
    search_truncated: bool,
    search_error: Option<String>,
    expanded_dirs: HashSet<String>,
    tree_limits: HashMap<String, usize>,
    sidebar_focus: FocusHandle,
    /// Width of the file browser sidebar in logical pixels.
    sidebar_width: f32,
    /// Pointer x and sidebar width when a sidebar resize drag started.
    sidebar_resize: Option<(f32, f32)>,
    tree_scroll: ScrollHandle,
    navigation_active: bool,
    markdown_preview: Option<Entity<crate::preview::PreviewView>>,
    markdown_preview_source: String,
    tree_cursor: Option<String>,
    disk_comparison: Option<String>,
    back_locations: Vec<HistoryLocation>,
    forward_locations: Vec<HistoryLocation>,
    navigating_history: bool,
    journal_path: Option<PathBuf>,
    journal_lock: Arc<Mutex<()>>,
    journal_generation: Arc<AtomicU64>,
    journal_digest: Option<u64>,
    git_markers: git_markers::Markers,
}

struct JournalWrite {
    path: PathBuf,
    journal: Journal,
    lock: Arc<Mutex<()>>,
    generation: Arc<AtomicU64>,
    expected_generation: u64,
}

impl JournalWrite {
    fn write(self) -> Result<()> {
        let _guard = self.lock.lock().expect("draft journal lock poisoned");
        if self.generation.load(Ordering::Acquire) == self.expected_generation {
            drafts::write(&self.path, &self.journal)?;
        }
        Ok(())
    }
}

#[derive(Clone)]
struct HistoryLocation {
    path: PathBuf,
    position: Position,
}

struct StashedDocument {
    editor: Entity<EditorState>,
    saved: String,
    dirty: bool,
    disk_seen: Option<DiskSeen>,
    conflict: bool,
    disk_notice: Option<String>,
    jump_back: Rc<RefCell<Vec<Position>>>,
    subscribed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BrowserMode {
    Closed,
    Files,
    Buffers,
    Tree,
    Text,
    Line,
}

#[derive(Clone, Copy)]
enum CloseChoice {
    Save,
    Discard,
    Cancel,
}

/// What the last disk check observed. `Content` hashes the bytes so an
/// unchanged external change is reported once, not every tick.
#[derive(Clone, PartialEq, Eq)]
enum DiskSeen {
    Missing,
    Unreadable(String),
    Content(u64),
}

/// A difference between the open document and its file. `Reload` carries
/// text that already passed the format checks.
enum DiskChange {
    /// The buffer was clean and the file changed: adopt the disk contents.
    Reload(String),
    /// The disk now matches the unsaved draft: treat it as saved.
    Adopted,
    /// The buffer has unsaved changes and the file changed underneath it.
    Conflict,
    /// The file is gone from disk.
    Deleted,
    /// The file changed into something the editor cannot represent.
    Unreadable(String),
    /// Disk matches the saved contents again: clear stale notices.
    Settled,
}

/// The active document binding; its client belongs to the checkout workspace.
struct LspSession {
    client: Arc<Client>,
    uri: String,
}

struct TreeRow {
    key: String,
    label: String,
    depth: usize,
    file: Option<PathBuf>,
    more: bool,
    ignored: bool,
}

impl TreeRow {
    fn id(&self) -> String {
        let kind = if self.more {
            "more"
        } else if self.file.is_some() {
            "file"
        } else {
            "dir"
        };
        format!("native-tree-{kind}-{}", self.key)
    }

    fn directory(&self) -> String {
        if self.file.is_some() {
            self.key
                .rsplit_once('/')
                .map_or_else(String::new, |(parent, _)| parent.to_owned())
        } else {
            self.key.clone()
        }
    }
}

const TREE_PAGE_SIZE: usize = 100;

fn merge_created_files(
    canonical_root: &Path,
    files: &mut Vec<ProjectFile>,
    created_files: &HashSet<PathBuf>,
) {
    for path in created_files {
        if files.iter().any(|file| &file.path == path) || !path.is_file() {
            continue;
        }
        let Ok(relative) = path.strip_prefix(canonical_root) else {
            continue;
        };
        files.push(ProjectFile {
            path: path.clone(),
            label: relative
                .components()
                .map(|component| component.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/"),
            ignored: false,
        });
    }
}

/// Sort the index once in the background, before rendering or paginating
/// the tree. At each level, directories precede files and siblings sort by
/// name; a directory's descendants stay together.
fn sort_tree_files(files: &mut [ProjectFile]) {
    files.sort_unstable_by(|a, b| {
        let mut a = a.label.split('/').peekable();
        let mut b = b.label.split('/').peekable();
        while let (Some(a_name), Some(b_name)) = (a.next(), b.next()) {
            let order = a
                .peek()
                .is_none()
                .cmp(&b.peek().is_none())
                .then_with(|| a_name.cmp(b_name));
            if !order.is_eq() {
                return order;
            }
        }
        std::cmp::Ordering::Equal
    });
}

/// `files` must be ordered by `sort_tree_files`.
fn tree_rows(
    files: &[ProjectFile],
    expanded: &HashSet<String>,
    limits: &HashMap<String, usize>,
) -> Vec<TreeRow> {
    let mut rows = Vec::new();
    let mut seen_dirs = HashSet::new();
    let mut child_counts: HashMap<String, usize> = HashMap::new();
    let mut more_rows = HashSet::new();
    for file in files {
        let parts: Vec<_> = file.label.split('/').collect();
        let mut parent = String::new();
        for (depth, part) in parts.iter().enumerate() {
            if !expanded.contains(&parent) {
                break;
            }
            let key = if parent.is_empty() {
                (*part).to_owned()
            } else {
                format!("{parent}/{part}")
            };
            let is_file = depth + 1 == parts.len();
            if !is_file && seen_dirs.contains(&key) {
                parent = key;
                continue;
            }
            let count = child_counts.entry(parent.clone()).or_default();
            if *count >= limits.get(&parent).copied().unwrap_or(TREE_PAGE_SIZE) {
                if more_rows.insert(parent.clone()) {
                    rows.push(TreeRow {
                        key: parent.clone(),
                        label: "Show more".into(),
                        depth,
                        file: None,
                        more: true,
                        ignored: false,
                    });
                }
                break;
            }
            *count += 1;
            if is_file {
                rows.push(TreeRow {
                    key: key.clone(),
                    label: (*part).to_owned(),
                    depth,
                    file: Some(file.path.clone()),
                    more: false,
                    ignored: file.ignored,
                });
            } else if seen_dirs.insert(key.clone()) {
                rows.push(TreeRow {
                    key: key.clone(),
                    label: (*part).to_owned(),
                    depth,
                    file: None,
                    more: false,
                    ignored: false,
                });
            }
            parent = key;
        }
    }
    rows
}

impl NativeEditor {
    pub(crate) fn new(
        root: &Path,
        external_editors: HashMap<String, bool>,
        data_root: Option<&Path>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let journal_path = data_root.map(|data_root| drafts::journal_path(data_root, root));
        let recovered = journal_path
            .as_ref()
            .map_or_else(Vec::new, |path| drafts::read(path, root));
        let mut inactive_documents = HashMap::new();
        let mut tabs = Vec::new();
        for mut draft in recovered {
            draft.path = draft.path.canonicalize().unwrap_or_else(|_| {
                draft
                    .path
                    .parent()
                    .and_then(|parent| parent.canonicalize().ok())
                    .zip(draft.path.file_name())
                    .map(|(parent, name)| parent.join(name))
                    .unwrap_or_else(|| draft.path.clone())
            });
            let document = cx.new(|cx| {
                let mut editor = EditorState::new(window, cx).searchable(false);
                editor.set_highlighter(language_for(&draft.path), cx);
                editor.set_value(draft.text.clone(), window, cx);
                editor
            });
            if document.read(cx).value().as_ref() != draft.text {
                continue;
            }
            tabs.push(draft.path.clone());
            inactive_documents.insert(
                draft.path,
                StashedDocument {
                    editor: document,
                    saved: draft.saved,
                    dirty: true,
                    disk_seen: None,
                    conflict: false,
                    disk_notice: Some("Recovered unsaved draft from the last session.".into()),
                    jump_back: Rc::new(RefCell::new(Vec::new())),
                    subscribed: false,
                },
            );
        }
        tabs.sort();
        let editor = cx.new(|cx| EditorState::new(window, cx).searchable(false));
        cx.subscribe(&editor, |this, editor, event: &InputEditsEvent, cx| {
            this.handle_input_edits(&editor, event, cx);
        })
        .detach();
        let file_query = cx.new(|cx| InputState::new(window, cx).placeholder("Find a file…"));
        cx.subscribe(&file_query, |this, _, event: &InputEvent, cx| match event {
            InputEvent::Change => this.search_files(cx),
            InputEvent::PressEnter { .. } => this.accept_file(cx),
            _ => {}
        })
        .detach();
        let preview_editor = cx.new(|cx| EditorState::new(window, cx));
        let text_query =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search project text…"));
        cx.subscribe(&text_query, |this, _, event: &InputEvent, cx| match event {
            InputEvent::Change => this.search_project(cx),
            InputEvent::PressEnter { .. } => this.accept_file(cx),
            _ => {}
        })
        .detach();
        let line_query = cx.new(|cx| InputState::new(window, cx).placeholder("Line number…"));
        cx.subscribe(&line_query, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.pending_line = this.line_query.read(cx).value().parse().ok();
                cx.notify();
            }
        })
        .detach();
        let new_file_query =
            cx.new(|cx| InputState::new(window, cx).placeholder("path/to/file.rs"));
        let find_query = cx.new(|cx| InputState::new(window, cx).placeholder("Find in file…"));
        cx.subscribe(&find_query, |this, _, event: &InputEvent, cx| match event {
            InputEvent::Change => {
                let query = this.find_query.read(cx).value().to_string();
                this.update_find_query(query, cx);
            }
            InputEvent::PressEnter { shift, .. } => {
                this.step_find(if *shift { -1 } else { 1 }, cx);
            }
            _ => {}
        })
        .detach();
        let find_replacement =
            cx.new(|cx| InputState::new(window, cx).placeholder("Replace with…"));
        cx.subscribe_in(
            &find_replacement,
            window,
            |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.replace_find_match(window, cx);
                }
            },
        )
        .detach();
        let file_changes = project::FileChanges::new(root);
        let scan_root = root.to_owned();
        cx.spawn_in(window, async move |view, cx| {
            let (files, finder) = cx
                .background_spawn(async move {
                    let mut files = project::scan(&scan_root);
                    let finder = Finder::new(&files);
                    sort_tree_files(&mut files);
                    (files, finder)
                })
                .await;
            let _ = view.update(cx, |this, cx| {
                if this.index_generation == 0 {
                    let mut files = files;
                    merge_created_files(&this.canonical_root, &mut files, &this.created_files);
                    sort_tree_files(&mut files);
                    crate::review::icons::ensure_tiles(
                        files.iter().map(|file| file.label.as_str()),
                        &mut this.icon_tiles,
                        cx,
                    );
                    this.files = files;
                    this.scan_in_flight = false;
                    this.indexing = false;
                    this.install_finder(finder, cx);
                    cx.notify();
                }
            });
        })
        .detach();
        // Watch the open file and checkout index for external edits (agents
        // and terminal commands). The loop lives with the entity.
        cx.spawn_in(window, async move |view, cx| {
            loop {
                cx.background_executor().timer(DISK_POLL_INTERVAL).await;
                let change = view.update(cx, |this, cx| {
                    this.refresh_files_if_changed(cx);
                    this.detect_disk_change(cx)
                });
                let Ok(change) = change else {
                    break;
                };
                if let Some(change) = change {
                    let applied = cx.update(|window, cx| {
                        view.update(cx, |this, cx| this.apply_disk_change(change, window, cx))
                    });
                    if !matches!(applied, Ok(Ok(()))) {
                        break;
                    }
                }
                let write = view.update(cx, |this, cx| this.journal_if_changed(cx));
                let _ = view.update(cx, |this, cx| this.poll_git_markers(cx));
                if let Ok(Some(write)) = write {
                    let result = cx.background_spawn(async move { write.write() }).await;
                    if let Err(error) = result {
                        let _ = view.update(cx, |this, cx| {
                            this.journal_digest = None;
                            this.error = Some(format!("Could not save recovery draft: {error:#}"));
                            cx.notify();
                        });
                    }
                }
            }
        })
        .detach();
        cx.on_app_quit(|this, cx| {
            let snapshot = this.journal_path.clone().map(|path| {
                let journal = this.draft_snapshot(cx);
                let write = this.prepare_journal_write(path, journal);
                cx.background_spawn(async move {
                    let _ = write.write();
                })
            });
            async move {
                if let Some(task) = snapshot {
                    task.await;
                }
            }
        })
        .detach();
        cx.on_release(|this, cx| {
            if let Some(path) = this.journal_path.as_ref() {
                let journal = this.draft_snapshot(cx);
                let _ = this.prepare_journal_write(path.clone(), journal).write();
            }
        })
        .detach();
        Self {
            root: root.to_owned(),
            canonical_root: root.canonicalize().unwrap_or_else(|_| root.to_owned()),
            editor,
            path: None,
            saved: None,
            dirty: false,
            error: None,
            pending_open: None,
            pending_line: None,
            pending_lsp_position: None,
            external_editors,
            lsp: None,
            language_servers: Manager::default(),
            lsp_data_root: data_root.map(Path::to_owned),
            lsp_packages: HashMap::new(),
            lsp_dismissed: HashSet::new(),
            lsp_trusted: false,
            lsp_status: "Language servers".into(),
            jump_back: Rc::new(RefCell::new(Vec::new())),
            disk_seen: None,
            conflict: false,
            disk_notice: None,
            tabs,
            inactive_documents,
            close_pending: None,
            files: Vec::new(),
            created_files: HashSet::new(),
            icon_tiles: HashMap::new(),
            file_selection: 0,
            finder: None,
            finder_error: None,
            buffer_finder: None,
            buffer_finder_error: None,
            buffer_index_generation: 0,
            file_matches: Vec::new(),
            file_total: 0,
            file_searching: false,
            file_generation: Arc::new(AtomicU64::new(0)),
            preview_generation: 0,
            preview_text: None,
            preview_first_line: 1,
            preview_editor,
            finder_previous: BrowserMode::Tree,
            finder_scroll: gpui_kit::UniformListScrollHandle::new(),
            index_generation: 0,
            scan_in_flight: true,
            file_changes,
            file_query,
            text_query,
            line_query,
            new_file_query,
            find_query,
            find_replacement,
            find_open: false,
            find_replace_mode: false,
            find_case_insensitive: true,
            search_results: Vec::new(),
            browser: BrowserMode::Tree,
            indexing: true,
            search_truncated: false,
            search_error: None,
            expanded_dirs: HashSet::from([String::new()]),
            tree_limits: HashMap::new(),
            sidebar_focus: cx.focus_handle().tab_stop(true),
            sidebar_width: SIDEBAR_DEFAULT_WIDTH,
            sidebar_resize: None,
            tree_scroll: ScrollHandle::new(),
            navigation_active: false,
            markdown_preview: None,
            markdown_preview_source: String::new(),
            tree_cursor: None,
            disk_comparison: None,
            back_locations: Vec::new(),
            forward_locations: Vec::new(),
            navigating_history: false,
            journal_path,
            journal_lock: Arc::new(Mutex::new(())),
            journal_generation: Arc::new(AtomicU64::new(0)),
            journal_digest: None,
            git_markers: git_markers::Markers::default(),
        }
    }

    pub(crate) fn supports_markdown_preview(&self) -> bool {
        self.path
            .as_ref()
            .is_some_and(|path| language_for(path) == "markdown")
    }

    pub(crate) fn toggle_markdown_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.supports_markdown_preview() {
            return;
        }
        if self.markdown_preview.take().is_none() {
            // The preview draws its own find bar; close the code editor's
            // floating bar so Escape and the shortcut have one owner.
            self.close_find(window, cx);
            let content = self.editor.read(cx).value().to_string();
            self.markdown_preview_source = content.clone();
            let preview = cx.new(|cx| crate::preview::PreviewView::for_editor(content.into(), cx));
            cx.subscribe_in(
                &preview,
                window,
                |_, _, event: &crate::preview::OpenReference, window, cx| {
                    crate::markdown_references::open_in_workspace(event.0.clone(), window, cx);
                },
            )
            .detach();
            let directory = self
                .path
                .as_ref()
                .and_then(|path| path.parent())
                .unwrap()
                .to_owned();
            cx.subscribe_in(
                &preview,
                window,
                move |this, _, event: &crate::preview::OpenRelativeFile, window, cx| {
                    this.error = this
                        .open(&directory.join(&event.0), None, window, cx)
                        .err()
                        .map(|error| format!("Could not open reference: {error:#}"));
                    cx.notify();
                },
            )
            .detach();
            cx.subscribe_in(
                &preview,
                window,
                |this, preview, event: &crate::preview::TaskToggle, window, cx| {
                    if this.markdown_preview.as_ref() == Some(preview) {
                        this.toggle_preview_task(event, window, cx);
                    }
                },
            )
            .detach();
            self.markdown_preview = Some(preview);
        }
        self.editor_focus(cx).focus(window, cx);
        cx.notify();
    }

    fn toggle_preview_task(
        &mut self,
        event: &crate::preview::TaskToggle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.supports_markdown_preview() || self.markdown_preview.is_none() {
            return;
        }
        let value = self.editor.read(cx).value();
        let Some(replacement) = event.replacement(value.as_ref()) else {
            self.error = Some("The document changed. Try the checkbox again.".into());
            cx.notify();
            return;
        };
        // An ordinary atomic edit retains undo and emits InputEditsEvent for
        // dirty tracking, LSP and Git markers. The three-byte marker replacement
        // leaves the code view's existing selection at the same source offsets.
        self.editor.update(cx, |editor, cx| {
            let selection = editor.selected_range();
            let reversed = editor.is_selection_reversed();
            editor.set_selected_range(event.marker_range.clone(), cx);
            editor.replace(replacement, window, cx);
            editor.set_selected_range_with_direction(selection, reversed, cx);
        });
        self.error = None;
        cx.notify();
    }

    pub(crate) fn editor_focus(&self, cx: &App) -> FocusHandle {
        if let Some(preview) = &self.markdown_preview {
            preview.read(cx).focus_handle(cx)
        } else {
            self.editor.read(cx).focus_handle(cx)
        }
    }

    /// The floating find bar only covers the code pane: the Markdown preview
    /// has its own find bar, and a tab without a file has nothing to search.
    fn find_visible(&self) -> bool {
        self.find_open && self.markdown_preview.is_none() && self.path.is_some()
    }

    /// Open the floating find bar over the code pane, or refocus it when it is
    /// already showing. The query seeds from the editor selection, matching
    /// the built-in editor search. The bar owns the input so it can float
    /// above the code instead of taking a row in the pane layout.
    fn open_find(&mut self, replace_mode: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.markdown_preview.is_some() || self.path.is_none() {
            return;
        }
        let selection = self.editor.read(cx).selected_text().to_string();
        let query = if selection.is_empty() {
            self.find_query.read(cx).value().to_string()
        } else {
            selection
        };
        self.find_open = true;
        self.find_replace_mode |= replace_mode;
        self.find_query.update(cx, |input, cx| {
            input.set_value(query.clone(), window, cx);
            input.select_all(window, cx);
        });
        self.update_find_query(query, cx);
        // Replace mode only reveals the replacement row; the query keeps
        // focus so the user can type the search first, like gpui-kit's panel.
        self.find_query.read(cx).focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    /// Mirror the query input into the editor's search session. The editor is
    /// deliberately not `searchable`, so this highlights matches without
    /// showing gpui-kit's in-flow search panel.
    fn update_find_query(&mut self, query: String, cx: &mut Context<Self>) {
        if !self.find_open {
            return;
        }
        let case_insensitive = self.find_case_insensitive;
        self.editor.update(cx, |editor, cx| {
            if query.is_empty() {
                editor.close_search(cx);
            } else {
                editor.set_search_query(query, case_insensitive, cx);
            }
        });
        cx.notify();
    }

    fn step_find(&mut self, delta: isize, cx: &mut Context<Self>) {
        if !self.find_open {
            return;
        }
        self.editor.update(cx, |editor, cx| {
            if delta < 0 {
                editor.previous_search_match(cx);
            } else {
                editor.next_search_match(cx);
            }
        });
        cx.notify();
    }

    fn toggle_find_case(&mut self, cx: &mut Context<Self>) {
        self.find_case_insensitive = !self.find_case_insensitive;
        let query = self.find_query.read(cx).value().to_string();
        self.update_find_query(query, cx);
    }

    fn toggle_find_replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find_replace_mode = !self.find_replace_mode;
        let focus = if self.find_replace_mode {
            self.find_replacement.read(cx).focus_handle(cx)
        } else {
            self.find_query.read(cx).focus_handle(cx)
        };
        focus.focus(window, cx);
        cx.notify();
    }

    fn replace_find_match(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let replacement = self.find_replacement.read(cx).value().to_string();
        self.editor.update(cx, |editor, cx| {
            editor.replace_current_search_match(&replacement, window, cx);
        });
        cx.notify();
    }

    fn replace_all_find_matches(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let replacement = self.find_replacement.read(cx).value().to_string();
        self.editor.update(cx, |editor, cx| {
            editor.replace_all_search_matches(&replacement, window, cx);
        });
        cx.notify();
    }

    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.find_open {
            return;
        }
        let focus_editor = self.path.is_some() && self.markdown_preview.is_none();
        self.clear_find(cx);
        if focus_editor {
            self.editor_focus(cx).focus(window, cx);
        }
        cx.notify();
    }

    /// End the find session without deciding where focus lands. Used when the
    /// document behind the bar is swapped or closed.
    fn clear_find(&mut self, cx: &mut Context<Self>) {
        self.find_open = false;
        self.find_replace_mode = false;
        self.editor.update(cx, |editor, cx| editor.close_search(cx));
    }

    pub(crate) fn navigation_panes(&self, cx: &App) -> Vec<(&'static str, FocusHandle)> {
        let mut panes = Vec::new();
        let mode = if self.finder_open() {
            self.finder_previous
        } else {
            self.browser
        };
        if mode != BrowserMode::Closed {
            panes.push(("Files", self.sidebar_focus.clone()));
        }
        panes.push(("Editor", self.editor_focus(cx)));
        panes
    }

    pub(crate) fn navigation_in_tree(&self, pane: usize) -> bool {
        pane == 0 && self.browser == BrowserMode::Tree && !self.finder_open()
    }

    fn tree_cursor_index(&self, rows: &[TreeRow]) -> Option<usize> {
        rows.iter()
            .position(|row| self.tree_cursor.as_ref() == Some(&row.id()))
            .or_else(|| {
                rows.iter().position(|row| {
                    row.file.as_ref().is_some_and(|path| {
                        self.path.as_ref().is_some_and(|active| {
                            active == path || active == &self.canonical_root.join(&row.key)
                        })
                    })
                })
            })
            .or_else(|| (!rows.is_empty()).then_some(0))
    }

    pub(crate) fn set_navigation_active(&mut self, active: bool, cx: &mut Context<Self>) {
        self.navigation_active = active;
        self.tree_cursor = None;
        if active {
            // Completion/code-action menus own Up/Down while open. Cancel
            // pending requests as well so navigation always moves the code.
            self.editor
                .update(cx, |editor, cx| editor.dismiss_lsp_overlays(cx));
            let rows = tree_rows(&self.files, &self.expanded_dirs, &self.tree_limits);
            if let Some(index) = self.tree_cursor_index(&rows) {
                self.tree_cursor = Some(rows[index].id());
                self.tree_scroll.scroll_to_item(index);
            }
        }
        cx.notify();
    }

    pub(crate) fn move_navigation_item(
        &mut self,
        pane: usize,
        down: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.navigation_in_tree(pane) {
            let rows = tree_rows(&self.files, &self.expanded_dirs, &self.tree_limits);
            if let Some(index) = self.tree_cursor_index(&rows) {
                let index = crate::navigation::move_index(index, rows.len(), down);
                self.tree_cursor = Some(rows[index].id());
                self.tree_scroll.scroll_to_item(index);
                self.sidebar_focus.focus(window, cx);
                cx.notify();
            }
        } else if self
            .navigation_panes(cx)
            .get(pane)
            .is_some_and(|(label, _)| *label == "Editor")
        {
            self.editor_focus(cx).focus(window, cx);
            if let Some(preview) = &self.markdown_preview {
                preview.update(cx, |preview, cx| preview.move_navigation(down, cx));
                return;
            }
            // Use the editor's own vertical motion so wrapped lines, folds,
            // preferred columns and scrolling behave like the arrow keys.
            if down {
                window.dispatch_action(Box::new(MoveDown), cx);
            } else {
                window.dispatch_action(Box::new(MoveUp), cx);
            }
        }
    }

    /// Returns true after toggling a folder so navigation can continue in
    /// the tree with the same row highlighted.
    pub(crate) fn activate_navigation_cursor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let rows = tree_rows(&self.files, &self.expanded_dirs, &self.tree_limits);
        if let Some(index) = self.tree_cursor_index(&rows) {
            let row = &rows[index];
            let toggled_folder = row.file.is_none() && !row.more;
            self.tree_cursor = Some(row.id());
            self.activate_tree_row(row, window, cx);
            if toggled_folder {
                self.sidebar_focus.focus(window, cx);
            }
            return toggled_folder;
        }
        false
    }

    fn activate_tree_row(&mut self, row: &TreeRow, window: &mut Window, cx: &mut Context<Self>) {
        if row.more {
            *self
                .tree_limits
                .entry(row.key.clone())
                .or_insert(TREE_PAGE_SIZE) += TREE_PAGE_SIZE;
        } else if let Some(path) = &row.file {
            self.error = self
                .open(path, None, window, cx)
                .err()
                .map(|error| format!("{error:#}"));
        } else if !self.expanded_dirs.insert(row.key.clone()) {
            self.expanded_dirs.remove(&row.key);
        }
        cx.notify();
    }

    pub(crate) fn has_jump_history(&self) -> bool {
        !self.jump_back.borrow().is_empty() || !self.back_locations.is_empty()
    }

    pub(crate) fn open_file_finder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.finder_open() {
            self.finder_previous = self.browser;
        }
        self.browser = BrowserMode::Files;
        self.file_query
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.search_files(cx);
        self.file_query.read(cx).focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    pub(crate) fn open_live_grep(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.finder_open() {
            self.finder_previous = self.browser;
        }
        self.browser = BrowserMode::Text;
        self.text_query
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.search_project(cx);
        self.text_query.read(cx).focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    pub(crate) fn open_buffer_finder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.finder_open() {
            self.finder_previous = self.browser;
        }
        self.browser = BrowserMode::Buffers;
        self.file_query
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.refresh_buffer_finder(cx);
        self.file_query.read(cx).focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn show_browser(&mut self, mode: BrowserMode, window: &mut Window, cx: &mut Context<Self>) {
        if mode == BrowserMode::Files {
            self.open_file_finder(window, cx);
            return;
        }
        if mode == BrowserMode::Text {
            self.open_live_grep(window, cx);
            return;
        }
        if mode == BrowserMode::Buffers {
            self.open_buffer_finder(window, cx);
            return;
        }
        self.browser = if self.browser == mode {
            BrowserMode::Closed
        } else {
            mode
        };
        let input = match self.browser {
            BrowserMode::Files | BrowserMode::Buffers => Some(&self.file_query),
            BrowserMode::Text => Some(&self.text_query),
            BrowserMode::Line => Some(&self.line_query),
            BrowserMode::Closed | BrowserMode::Tree => None,
        };
        if let Some(input) = input {
            input.read(cx).focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    pub(crate) fn activate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.check_disk(window, cx);
        self.refresh_files_if_changed(cx);
    }

    pub(crate) fn refresh_files_if_changed(&mut self, cx: &mut Context<Self>) {
        if !self.scan_in_flight && self.file_changes.take_changed() {
            self.refresh_files_in_background(cx);
        }
    }

    fn refresh_files_in_background(&mut self, cx: &mut Context<Self>) {
        self.index_generation += 1;
        let generation = self.index_generation;
        self.scan_in_flight = true;
        self.file_changes.take_changed();
        let root = self.root.clone();
        let canonical_root = self.canonical_root.clone();
        let created_files = self.created_files.clone();
        cx.spawn(async move |view, cx| {
            let (files, finder) = cx
                .background_spawn(async move {
                    let mut files = project::scan(&root);
                    merge_created_files(&canonical_root, &mut files, &created_files);
                    let finder = Finder::new(&files);
                    sort_tree_files(&mut files);
                    (files, finder)
                })
                .await;
            let _ = view.update(cx, |this, cx| {
                if this.index_generation == generation {
                    this.scan_in_flight = false;
                    this.indexing = false;
                    let files_changed = this.files != files;
                    if files_changed || this.finder.is_none() {
                        crate::review::icons::ensure_tiles(
                            files.iter().map(|file| file.label.as_str()),
                            &mut this.icon_tiles,
                            cx,
                        );
                        this.files = files;
                        this.install_finder(finder, cx);
                        cx.notify();
                    } else if this.browser == BrowserMode::Text {
                        this.search_project(cx);
                    }
                }
            });
        })
        .detach();
    }

    fn refresh_files(&mut self, cx: &mut Context<Self>) {
        if self.browser == BrowserMode::Buffers {
            self.refresh_buffer_finder(cx);
            return;
        }
        self.index_generation += 1;
        let generation = self.index_generation;
        self.scan_in_flight = true;
        self.file_changes.take_changed();
        self.indexing = true;
        self.finder = None;
        self.reset_finder_results();
        let root = self.root.clone();
        let canonical_root = self.canonical_root.clone();
        let created_files = self.created_files.clone();
        cx.spawn(async move |view, cx| {
            let (files, finder) = cx
                .background_spawn(async move {
                    let mut files = project::scan(&root);
                    merge_created_files(&canonical_root, &mut files, &created_files);
                    let finder = Finder::new(&files);
                    sort_tree_files(&mut files);
                    (files, finder)
                })
                .await;
            let _ = view.update(cx, |this, cx| {
                if this.index_generation == generation {
                    crate::review::icons::ensure_tiles(
                        files.iter().map(|file| file.label.as_str()),
                        &mut this.icon_tiles,
                        cx,
                    );
                    this.files = files;
                    this.scan_in_flight = false;
                    this.indexing = false;
                    this.install_finder(finder, cx);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Resize the file browser sidebar from an active edge drag.
    fn resize_sidebar(&mut self, pointer_x: f32, cx: &mut Context<Self>) {
        let Some((start_x, start_width)) = self.sidebar_resize else {
            return;
        };
        let width = (start_width + pointer_x - start_x).clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH);
        if (width - self.sidebar_width).abs() > 0.1 {
            self.sidebar_width = width;
            cx.notify();
        }
    }

    fn active_file_directory(&self) -> String {
        self.path
            .as_ref()
            .and_then(|path| path.parent())
            .and_then(|parent| parent.strip_prefix(&self.canonical_root).ok())
            .map(|relative| {
                relative
                    .components()
                    .map(|part| part.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/")
            })
            .unwrap_or_default()
    }

    fn expand_parent_directories(&mut self, path: &Path) {
        let Ok(relative) = path.strip_prefix(&self.canonical_root) else {
            return;
        };
        for parent in relative.ancestors().skip(1) {
            self.expanded_dirs.insert(
                parent
                    .components()
                    .map(|part| part.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/"),
            );
        }
    }

    fn open_new_file_dialog(
        &mut self,
        directory: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prefix = directory.trim_matches('/');
        let initial = if prefix.is_empty() {
            String::new()
        } else {
            format!("{prefix}/")
        };
        self.new_file_query
            .update(cx, |input, cx| input.set_value(initial, window, cx));
        // Focus a persistent editor/sidebar handle before opening the dialog so
        // cancelling the dialog never tries to restore focus to a dismissed menu.
        if self.path.is_some() {
            self.editor_focus(cx).focus(window, cx);
        } else {
            self.sidebar_focus.focus(window, cx);
        }
        let view = cx.entity().downgrade();
        let input = self.new_file_query.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            let view = view.clone();
            let input = input.clone();
            let input_for_ok = input.clone();
            dialog
                .title("New file")
                .w(px(420.))
                .child(
                    v_flex()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(0x858989))
                                .child("Enter a file path relative to the checkout root."),
                        )
                        .child(Input::new(&input)),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("cancel-new-file")
                                .label("Cancel")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("confirm-new-file")
                                .primary()
                                .label("Create")
                                .on_click(|_, window, cx| {
                                    window
                                        .dispatch_action(Box::new(Confirm { secondary: false }), cx)
                                }),
                        ),
                )
                .on_ok(move |_, window, cx| {
                    let path = input_for_ok.read(cx).value().to_string();
                    let result = view.update(cx, |this, cx| this.create_file(&path, window, cx));
                    if let Ok(Err(error)) = result {
                        window.push_notification(format!("{error:#}"), cx);
                    }
                    false
                })
        });
        self.new_file_query
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
        cx.notify();
    }

    fn create_file(
        &mut self,
        relative_path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let trimmed = relative_path.trim();
        if trimmed.is_empty() || trimmed.ends_with('/') || trimmed.ends_with('\\') {
            bail!("Enter a file name.");
        }
        let candidate = Path::new(trimmed);
        if candidate.is_absolute() {
            bail!("Choose a relative path inside this checkout.");
        }
        let mut parts = Vec::new();
        for component in candidate.components() {
            match component {
                std::path::Component::Normal(part) => {
                    if project::is_git_component(part) {
                        bail!("Cannot create files inside .git.");
                    }
                    parts.push(part.to_os_string());
                }
                std::path::Component::CurDir => {}
                _ => bail!("Choose a path inside this checkout."),
            }
        }
        if parts.is_empty() {
            bail!("Enter a file name.");
        }
        let canonical_root = self
            .root
            .canonicalize()
            .context("Checkout is unavailable")?;
        let mut current = canonical_root.clone();
        for dir_name in &parts[..parts.len() - 1] {
            current.push(dir_name);
            match fs::symlink_metadata(&current) {
                Ok(metadata) => {
                    if metadata.file_type().is_symlink() {
                        bail!("Choose a path inside this checkout.");
                    }
                    if !metadata.is_dir() {
                        bail!("{} is not a directory.", current.display());
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    fs::create_dir(&current)
                        .with_context(|| format!("Could not create {}", current.display()))?;
                }
                Err(error) => {
                    return Err(error)
                        .with_context(|| format!("Could not inspect {}", current.display()));
                }
            }
        }
        let parent_canonical = current
            .canonicalize()
            .context("Could not resolve parent directory")?;
        let Ok(relative_parent) = parent_canonical.strip_prefix(&canonical_root) else {
            bail!("Choose a file inside this checkout.");
        };
        if relative_parent
            .components()
            .any(|component| project::is_git_component(component.as_os_str()))
        {
            bail!("Cannot create files inside .git.");
        }
        if let Ok(repo) = gix::discover(&canonical_root) {
            for git_dir in [repo.git_dir(), repo.common_dir()] {
                if let Ok(canonical_git) = git_dir.canonicalize()
                    && parent_canonical.starts_with(&canonical_git)
                {
                    bail!("Cannot create files inside .git.");
                }
            }
        }
        let file_name = parts.last().unwrap();
        let target = parent_canonical.join(file_name);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
        {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                bail!("{trimmed} already exists.");
            }
            Err(error) => {
                return Err(error).with_context(|| format!("Could not create {trimmed}"));
            }
        }
        let target = target.canonicalize().unwrap_or(target);
        let relative = target
            .strip_prefix(&canonical_root)
            .context("Created file escaped checkout")?;
        let label = relative
            .components()
            .map(|component| component.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        if self.browser == BrowserMode::Closed {
            self.browser = BrowserMode::Tree;
        }
        crate::review::icons::ensure_tiles(
            std::iter::once(label.as_str()),
            &mut self.icon_tiles,
            cx,
        );
        self.created_files.insert(target.clone());
        if !self.files.iter().any(|file| file.path == target) {
            self.files.push(ProjectFile {
                path: target.clone(),
                label,
                ignored: false,
            });
            sort_tree_files(&mut self.files);
        }
        self.file_changes.mark_changed();
        self.refresh_files_if_changed(cx);
        window.close_dialog(cx);
        self.error = None;
        self.open(&target, None, window, cx)?;
        cx.notify();
        Ok(())
    }

    fn open_delete_file_dialog(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let label = path.strip_prefix(&self.canonical_root).unwrap_or(path);
        let dirty = if self.path.as_deref() == Some(path) {
            self.dirty
        } else {
            self.inactive_documents
                .get(path)
                .is_some_and(|document| document.dirty)
        };
        let mut message = format!(
            "\"{}\" will be permanently deleted from disk. This cannot be undone.",
            label.display()
        );
        if dirty {
            message.push_str(" Its unsaved changes will also be discarded.");
        }
        // Restore focus to a persistent handle when the menu/dialog dismisses.
        if self.path.is_some() {
            self.editor_focus(cx).focus(window, cx);
        } else {
            self.sidebar_focus.focus(window, cx);
        }
        let view = cx.entity().downgrade();
        let path = path.to_owned();
        window.open_dialog(cx, move |dialog, _, _| {
            let view = view.clone();
            let path = path.clone();
            dialog
                .title("Delete file?")
                .w(px(420.))
                .child(message.clone())
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("cancel-delete-file")
                                .label("Cancel")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("confirm-delete-file")
                                .danger()
                                .label("Delete")
                                .on_click(|_, window, cx| {
                                    window
                                        .dispatch_action(Box::new(Confirm { secondary: false }), cx)
                                }),
                        ),
                )
                .on_ok(move |_, window, cx| {
                    let result = view.update(cx, |this, cx| this.delete_file(&path, window, cx));
                    if let Ok(Err(error)) = result {
                        window.push_notification(format!("Could not delete file: {error:#}"), cx);
                    }
                    false
                })
        });
    }

    fn delete_file(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        remove_checkout_file(&self.canonical_root, path)?;
        // Only discard the buffer after filesystem removal succeeds.
        window.close_dialog(cx);
        if self.close_pending.as_deref() == Some(path) {
            self.close_pending = None;
        }
        if self
            .pending_open
            .as_ref()
            .is_some_and(|(pending, _)| pending == path)
        {
            self.pending_open = None;
            self.pending_lsp_position = None;
        }
        self.back_locations.retain(|location| location.path != path);
        self.forward_locations
            .retain(|location| location.path != path);
        self.created_files.remove(path);
        self.files.retain(|file| file.path != path);
        if self.tree_cursor.as_deref().is_some_and(|cursor| {
            path.strip_prefix(&self.canonical_root).ok() == Some(Path::new(cursor))
        }) {
            self.tree_cursor = None;
        }
        self.error = None;
        self.finish_close(path, window, cx);
        if let Err(error) = self.persist_recovery_drafts(cx) {
            self.error = Some(format!(
                "File deleted, but could not update recovery drafts: {error:#}"
            ));
        }
        self.finder = None;
        if self.browser != BrowserMode::Buffers {
            self.reset_finder_results();
        }
        // Supersede any scan started before deletion, even in buffer mode.
        self.refresh_files_in_background(cx);
        if self.path.is_none() {
            self.sidebar_focus.focus(window, cx);
        }
        cx.notify();
        Ok(())
    }

    fn compare_with_disk(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.path.as_ref() else {
            return;
        };
        match read_text_file(path) {
            Ok(disk) => {
                let draft = self.editor.read(cx).value().to_string();
                let diff = similar::TextDiff::from_lines(&disk, &draft);
                let comparison = diff.unified_diff().header("disk", "draft").to_string();
                let preview: String = comparison.chars().take(20_000).collect();
                self.disk_comparison = Some(if preview.len() < comparison.len() {
                    format!(
                        "{preview}\n… diff truncated; use Review or an external editor for the full file"
                    )
                } else {
                    preview
                });
                self.error = None;
            }
            Err(error) => self.error = Some(format!("Could not compare: {error:#}")),
        }
        cx.notify();
    }

    fn save_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.path.clone() else {
            return;
        };
        let Some(parent) = path.parent() else {
            return;
        };
        let picker =
            cx.prompt_for_new_path(parent, path.file_name().and_then(|name| name.to_str()));
        let draft = self.editor.read(cx).value().to_string();
        let copy = self
            .saved
            .as_deref()
            .map_or_else(
                || Cow::Borrowed(draft.as_str()),
                |saved| file_bytes_for_buffer(saved, &draft),
            )
            .into_owned();
        cx.spawn_in(window, async move |view, cx| {
            let Some(target) = picker.await.ok().into_iter().flatten().flatten().next() else {
                return;
            };
            let result = (|| -> Result<()> {
                let parent = target.parent().context("Save location has no parent")?;
                let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
                if copy.len() as u64 > MAX_FILE_BYTES {
                    bail!("The draft is larger than 2 MiB. Open it in Zed or VS Code.");
                }
                temporary.write_all(copy.as_bytes())?;
                temporary.as_file().sync_all()?;
                temporary
                    .persist_noclobber(&target)
                    .context("Could not create the copy")?;
                Ok(())
            })();
            let _ = view.update(cx, |this, cx| {
                match result {
                    Ok(()) => {
                        this.disk_notice = Some(format!(
                            "Saved a copy to {}. The original draft is still open.",
                            target.display()
                        ));
                        this.error = None;
                        this.file_changes.mark_changed();
                        this.refresh_files_if_changed(cx);
                    }
                    Err(error) => this.error = Some(format!("Could not save a copy: {error:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn stash_active(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.path.take() else {
            return;
        };
        // The find bar and its highlighted matches belong to the document
        // being stashed; the next tab starts with a clean editor.
        self.clear_find(cx);
        self.disk_comparison = None;
        self.clear_lsp_providers(cx);
        self.lsp.take();
        self.inactive_documents.insert(
            path,
            StashedDocument {
                editor: self.editor.clone(),
                saved: self.saved.take().unwrap_or_default(),
                dirty: self.dirty,
                disk_seen: self.disk_seen.take(),
                conflict: self.conflict,
                disk_notice: self.disk_notice.take(),
                jump_back: Rc::clone(&self.jump_back),
                subscribed: true,
            },
        );
    }

    fn draft_snapshot(&self, cx: &App) -> Journal {
        let mut drafts = Vec::new();
        if self.dirty
            && let (Some(path), Some(saved)) = (&self.path, &self.saved)
        {
            drafts.push(Draft {
                path: path.clone(),
                saved: saved.clone(),
                text: self.editor.read(cx).value().to_string(),
            });
        }
        for (path, document) in &self.inactive_documents {
            if document.dirty {
                drafts.push(Draft {
                    path: path.clone(),
                    saved: document.saved.clone(),
                    text: document.editor.read(cx).value().to_string(),
                });
            }
        }
        drafts.sort_by(|a, b| a.path.cmp(&b.path));
        Journal {
            root: self.root.clone(),
            drafts,
        }
    }

    fn prepare_journal_write(&self, path: PathBuf, journal: Journal) -> JournalWrite {
        JournalWrite {
            path,
            journal,
            lock: Arc::clone(&self.journal_lock),
            generation: Arc::clone(&self.journal_generation),
            expected_generation: self.journal_generation.fetch_add(1, Ordering::AcqRel) + 1,
        }
    }

    fn persist_recovery_drafts(&mut self, cx: &App) -> Result<()> {
        if let Some(path) = self.journal_path.clone() {
            let journal = self.draft_snapshot(cx);
            self.journal_digest = None;
            let digest = content_hash(&serde_json::to_vec(&journal)?);
            // Force a new generation even when a matching snapshot was queued
            // by the poll but has not reached disk yet.
            self.prepare_journal_write(path, journal).write()?;
            self.journal_digest = Some(digest);
        }
        Ok(())
    }

    fn journal_if_changed(&mut self, cx: &App) -> Option<JournalWrite> {
        let path = self.journal_path.clone()?;
        let journal = self.draft_snapshot(cx);
        let digest = content_hash(&serde_json::to_vec(&journal).ok()?);
        if self.journal_digest == Some(digest) {
            return None;
        }
        self.journal_digest = Some(digest);
        Some(self.prepare_journal_write(path, journal))
    }

    fn subscribe_changes(&self, editor: &Entity<EditorState>, cx: &mut Context<Self>) {
        cx.subscribe(editor, |this, editor, event: &InputEditsEvent, cx| {
            this.handle_input_edits(&editor, event, cx);
        })
        .detach();
    }

    fn handle_input_edits(
        &mut self,
        editor: &Entity<EditorState>,
        event: &InputEditsEvent,
        cx: &mut Context<Self>,
    ) {
        if self.editor.entity_id() == editor.entity_id() {
            self.dirty = self.saved.as_ref().is_some_and(|saved| {
                file_bytes_for_buffer(saved, editor.read(cx).value().as_ref()) != saved.as_str()
            });
            if let Some(session) = &self.lsp {
                let _ = session.client.did_edit(&session.uri, event.edits());
            }
            self.refresh_git_markers(true, cx);
        } else if let Some((path, doc)) = self
            .inactive_documents
            .iter_mut()
            .find(|(_, doc)| doc.editor.entity_id() == editor.entity_id())
        {
            doc.dirty = file_bytes_for_buffer(&doc.saved, editor.read(cx).value().as_ref())
                != doc.saved.as_str();
            if let Some(client) = self.language_servers.client(path)
                && let Ok(uri) = file_uri(path)
            {
                let _ = client.did_edit(uri.as_str(), event.edits());
            }
        }
        cx.notify();
    }

    /// A Review event has no Window handle. Apply it on the next render, when
    /// the editor can safely set text and place the caret.
    pub(crate) fn request_open(
        &mut self,
        path: PathBuf,
        line: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        self.pending_open = Some((path, line));
        cx.notify();
    }

    /// Absolute paths whose built-in editor buffers contain unsaved text.
    /// Git uses this snapshot to block operations
    /// that would replace or remove a working-tree file.
    pub(crate) fn dirty_paths(&self) -> HashSet<PathBuf> {
        let mut paths = self
            .inactive_documents
            .iter()
            .filter(|(_, document)| document.dirty)
            .map(|(path, _)| path.clone())
            .collect::<HashSet<_>>();
        if self.dirty
            && let Some(path) = &self.path
        {
            paths.insert(path.clone());
        }
        paths
    }

    fn open(
        &mut self,
        path: &Path,
        line: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let canonical_root = self
            .root
            .canonicalize()
            .context("Checkout is unavailable")?;
        let canonical =
            if self.path.as_deref() == Some(path) || self.inactive_documents.contains_key(path) {
                path.to_owned()
            } else {
                path.canonicalize()
                    .with_context(|| format!("Could not open {}", path.display()))?
            };
        if !canonical.starts_with(&canonical_root) {
            bail!("Choose a file inside this checkout.");
        }
        let origin = self.path.as_ref().map(|path| HistoryLocation {
            path: path.clone(),
            position: self.editor.read(cx).cursor_position(),
        });
        if self.path.as_deref() == Some(canonical.as_path()) {
            if line.is_some() {
                self.markdown_preview = None;
            }
            self.place_cursor(line, window, cx);
            if self
                .lsp
                .as_ref()
                .is_none_or(|session| !session.client.is_alive())
            {
                self.restart_lsp(&canonical, language_for(&canonical), window, cx);
            }
            let moved = line.is_some_and(|line| {
                origin
                    .as_ref()
                    .is_some_and(|origin| origin.position.line != line.saturating_sub(1) as u32)
            });
            self.record_origin(origin, moved, cx);
            self.expand_parent_directories(&canonical);
            cx.notify();
            return Ok(());
        }
        let opened_new_tab = !self.inactive_documents.contains_key(&canonical);
        if let Some(stashed) = self.inactive_documents.remove(&canonical) {
            self.stash_active(cx);
            let subscribed = stashed.subscribed;
            self.editor = stashed.editor;
            if !subscribed {
                self.subscribe_changes(&self.editor, cx);
            }
            self.saved = Some(stashed.saved);
            self.dirty = stashed.dirty;
            self.disk_seen = stashed.disk_seen;
            self.conflict = stashed.conflict;
            self.disk_notice = stashed.disk_notice;
            self.jump_back = stashed.jump_back;
        } else {
            let contents = read_text_file(&canonical)?;
            let language = language_for(&canonical);
            let next_editor = cx.new(|cx| {
                let mut editor = EditorState::new(window, cx).searchable(false);
                editor.set_highlighter(language, cx);
                editor.set_value(contents.clone(), window, cx);
                editor
            });
            if next_editor.read(cx).value().as_ref() != contents {
                bail!(
                    "This file's text format cannot be preserved by the built-in editor. Open it in Zed or VS Code."
                );
            }
            self.stash_active(cx);
            self.editor = next_editor;
            self.subscribe_changes(&self.editor, cx);
            self.saved = Some(contents);
            self.dirty = false;
            self.conflict = false;
            self.disk_notice = None;
            self.disk_seen = None;
            self.jump_back = Rc::new(RefCell::new(Vec::new()));
            self.tabs.push(canonical.clone());
        }
        self.markdown_preview = None;
        self.path = Some(canonical.clone());
        self.refresh_git_markers(false, cx);
        self.place_cursor(line, window, cx);
        self.check_disk(window, cx);
        self.restart_lsp(&canonical, language_for(&canonical), window, cx);
        self.record_origin(origin, true, cx);
        if opened_new_tab && self.browser == BrowserMode::Buffers {
            self.refresh_buffer_finder(cx);
        }
        self.expand_parent_directories(&canonical);
        cx.notify();
        Ok(())
    }

    fn record_origin(
        &mut self,
        origin: Option<HistoryLocation>,
        moved: bool,
        cx: &mut Context<Self>,
    ) {
        if moved
            && !self.navigating_history
            && let Some(origin) = origin
        {
            if self.back_locations.len() >= 100 {
                self.back_locations.remove(0);
            }
            self.back_locations.push(origin);
            self.forward_locations.clear();
            cx.notify();
        }
    }

    fn place_cursor(&mut self, line: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |editor, cx| {
            if let Some(line) = line.filter(|line| *line > 0) {
                editor.set_cursor_position(
                    Position::new((line - 1).min(u32::MAX as usize) as u32, 0),
                    window,
                    cx,
                );
            }
        });
        self.editor_focus(cx).focus(window, cx);
    }

    fn close_tab(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let dirty = if self.path.as_deref() == Some(path) {
            self.dirty
        } else {
            self.inactive_documents
                .get(path)
                .is_some_and(|document| document.dirty)
        };
        if dirty {
            self.close_pending = Some(path.to_owned());
            cx.notify();
        } else {
            self.finish_close(path, window, cx);
        }
    }

    fn confirm_close(&mut self, choice: CloseChoice, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.close_pending.clone() else {
            return;
        };
        match choice {
            CloseChoice::Cancel => {
                self.close_pending = None;
                cx.notify();
            }
            CloseChoice::Discard => {
                self.close_pending = None;
                self.finish_close(&path, window, cx);
            }
            CloseChoice::Save => {
                if self.path.as_deref() == Some(path.as_path()) {
                    self.save(window, cx);
                    if self.dirty {
                        return;
                    }
                } else if let Some(document) = self.inactive_documents.get_mut(&path) {
                    let draft = document.editor.read(cx).value().to_string();
                    let replacement = file_bytes_for_buffer(&document.saved, &draft);
                    if let Err(error) =
                        save_if_unchanged(&path, document.saved.as_bytes(), replacement.as_bytes())
                    {
                        self.error = Some(format!("Could not save: {error:#}"));
                        cx.notify();
                        return;
                    }
                }
                if self.path.as_ref() != Some(&path)
                    && let Some(client) = self.language_servers.client(&path)
                    && let Ok(uri) = file_uri(&path)
                {
                    let _ = client.did_save(uri.as_str());
                }
                self.close_pending = None;
                self.finish_close(&path, window, cx);
            }
        }
    }

    fn finish_close(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        self.language_servers.close(path);
        self.tabs.retain(|tab| tab != path);
        if self.path.as_deref() == Some(path) {
            self.clear_find(cx);
            self.disk_comparison = None;
            self.lsp.take();
            self.markdown_preview = None;
            self.path = None;
            self.saved = None;
            self.dirty = false;
            self.conflict = false;
            self.disk_seen = None;
            self.disk_notice = None;
            self.jump_back.borrow_mut().clear();
            if let Some(next) = self.tabs.last().cloned() {
                self.error = self
                    .open(&next, None, window, cx)
                    .err()
                    .map(|error| format!("{error:#}"));
            } else {
                let editor = cx.new(|cx| EditorState::new(window, cx).searchable(false));
                self.editor = editor;
                self.subscribe_changes(&self.editor, cx);
                self.refresh_git_markers(false, cx);
            }
        } else {
            self.inactive_documents.remove(path);
        }
        if self.browser == BrowserMode::Buffers {
            self.refresh_buffer_finder(cx);
        }
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.dirty {
            return;
        }
        let Some(path) = self.path.clone() else {
            return;
        };
        let Some(saved) = self.saved.clone() else {
            return;
        };
        let draft = self.editor.read(cx).value().to_string();
        let contents = file_bytes_for_buffer(&saved, &draft).into_owned();
        match save_if_unchanged(&path, saved.as_bytes(), contents.as_bytes()) {
            Ok(()) => {
                if let Some(session) = &self.lsp {
                    let _ = session.client.did_save(&session.uri);
                }
                self.saved = Some(contents);
                self.dirty = false;
                self.error = None;
                self.conflict = false;
                self.disk_notice = None;
                self.disk_seen = None;
            }
            Err(error) => {
                self.error = Some(format!("Could not save: {error:#}"));
                // A failed save caused by a concurrent write should surface
                // the conflict banner immediately, not on the next poll tick.
                if let Some(change) = self.detect_disk_change(cx) {
                    self.apply_disk_change(change, window, cx);
                }
            }
        }
        cx.notify();
    }

    fn discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(saved) = self.saved.clone() {
            self.editor
                .update(cx, |editor, cx| editor.set_value(saved, window, cx));
            self.dirty = false;
            self.error = None;
            cx.notify();
            // The server saw the draft, so restore its copy of the saved
            // text before the disk check possibly replaces it again.
            self.push_text_to_server(cx);
            // Discarding means returning to the disk state, so pick up an
            // external change now instead of waiting for the next tick.
            self.check_disk(window, cx);
        }
    }

    /// One disk-poll step: detect an external change and apply it. The timer
    /// loop calls this every `DISK_POLL_INTERVAL`; tests call it directly.
    fn check_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.language_servers.prune();
        let mut restart_active = false;
        for server in ServerId::ALL {
            let pref = install::preferences(self.lsp_data_root.as_deref(), server);
            let package = self
                .lsp_data_root
                .as_deref()
                .and_then(|r| install::installed(r, server).ok().flatten());
            let changed_package = self
                .lsp_packages
                .get(&server)
                .is_some_and(|old| *old != package);
            self.lsp_packages.insert(server, package);
            let changed: Vec<_> = self
                .language_servers
                .slots
                .iter()
                .filter(|(key, slot)| {
                    key.server == server
                        && (slot.preference != pref || (changed_package && slot.client.is_none()))
                })
                .map(|(key, _)| key.clone())
                .collect();
            for key in changed {
                if self
                    .path
                    .as_ref()
                    .and_then(|p| self.language_servers.documents.get(p))
                    == Some(&key)
                {
                    restart_active = true;
                }
                self.language_servers.slots.remove(&key);
            }
        }
        if restart_active {
            self.restart_language_server(window, cx);
        }
        if let Some(path) = self.path.clone() {
            let retry = self
                .language_servers
                .client(&path)
                .is_some_and(|c| !c.is_alive());
            if retry {
                self.restart_lsp(&path, language_for(&path), window, cx);
            }
            self.refresh_lsp_status();
            cx.notify();
        }
        if let Some(change) = self.detect_disk_change(cx) {
            self.apply_disk_change(change, window, cx);
        }
    }

    /// Compare the open document with the file on disk and report what
    /// changed. Reads at most one bounded file per call.
    fn detect_disk_change(&mut self, cx: &mut Context<Self>) -> Option<DiskChange> {
        let path = self.path.clone()?;
        self.saved.as_ref()?;
        let metadata = match fs::metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return self.missing_once();
            }
            Err(error) => return self.unreadable_once(format!("{error:#}")),
        };
        if !metadata.is_file() {
            return self.unreadable_once("The path is no longer a regular file.".into());
        }
        // Check the size before reading so an oversized replacement never
        // lands in memory.
        if metadata.len() > MAX_FILE_BYTES {
            return self.unreadable_once(
                "This file is larger than 2 MiB. Open it in Zed or VS Code.".into(),
            );
        }
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return self.missing_once();
            }
            Err(error) => return self.unreadable_once(format!("{error:#}")),
        };
        let seen = DiskSeen::Content(content_hash(&bytes));
        let unchanged = self.disk_seen.as_ref() == Some(&seen);
        let matches_saved = self
            .saved
            .as_deref()
            .is_some_and(|saved| bytes == saved.as_bytes());
        if matches_saved {
            self.disk_seen = Some(seen);
            return (self.conflict || self.disk_notice.is_some()).then_some(DiskChange::Settled);
        }
        // Compare against the buffer before the repeat guard: a user action
        // (typing the disk text, or discarding) can make them match even
        // though the disk bytes are the ones already seen.
        if bytes
            == file_bytes_for_buffer(
                self.saved.as_deref().unwrap_or_default(),
                self.editor.read(cx).value().as_ref(),
            )
            .as_bytes()
        {
            self.disk_seen = Some(seen);
            return Some(DiskChange::Adopted);
        }
        if self.dirty {
            // The same conflicting content was already announced; re-reporting
            // every tick would only repaint the banner.
            if unchanged {
                return None;
            }
            self.disk_seen = Some(seen);
            return Some(DiskChange::Conflict);
        }
        // A clean buffer follows the disk. Only suppress a repeat when an
        // earlier reload already failed and left its reason in the notice.
        if unchanged && self.disk_notice.is_some() {
            return None;
        }
        self.disk_seen = Some(seen);
        match text_from_bytes(&bytes) {
            Ok(contents) => Some(DiskChange::Reload(contents)),
            Err(error) => Some(DiskChange::Unreadable(format!("{error:#}"))),
        }
    }

    /// Report a missing file once, until the observation changes.
    fn missing_once(&mut self) -> Option<DiskChange> {
        if self.disk_seen == Some(DiskSeen::Missing) {
            return None;
        }
        self.disk_seen = Some(DiskSeen::Missing);
        Some(DiskChange::Deleted)
    }

    /// Report an unreadable file once per distinct reason.
    fn unreadable_once(&mut self, reason: String) -> Option<DiskChange> {
        if self.disk_seen == Some(DiskSeen::Unreadable(reason.clone())) {
            return None;
        }
        self.disk_seen = Some(DiskSeen::Unreadable(reason.clone()));
        Some(DiskChange::Unreadable(reason))
    }

    /// Apply a detected disk change. A reload that the engine cannot
    /// represent leaves the draft open together with a notice.
    fn apply_disk_change(
        &mut self,
        change: DiskChange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match change {
            DiskChange::Reload(contents) => {
                if let Err(error) = self.adopt_disk_contents(contents, window, cx) {
                    self.disk_notice = Some(format!("{error:#}"));
                }
            }
            DiskChange::Adopted => {
                self.saved = Some(self.editor.read(cx).value().to_string());
                self.dirty = false;
                self.conflict = false;
                self.disk_notice = Some("The file on disk now matches your draft.".into());
                self.error = None;
            }
            DiskChange::Conflict => {
                self.conflict = true;
                self.disk_notice = None;
            }
            DiskChange::Deleted => {
                self.conflict = false;
                self.disk_notice = Some(
                    "This file was deleted on disk. The buffer is unchanged; saving will not recreate it silently."
                        .into(),
                );
            }
            DiskChange::Unreadable(reason) => {
                // An unreadable change can only leave a stale conflict banner
                // when the buffer has no unsaved changes of its own.
                self.conflict = self.dirty;
                self.disk_notice = Some(format!(
                    "This file changed on disk but cannot be reloaded: {reason}"
                ));
            }
            DiskChange::Settled => {
                self.disk_notice = if std::mem::take(&mut self.conflict) {
                    Some("The file on disk matches the saved version again.".into())
                } else {
                    None
                };
            }
        }
        cx.notify();
    }

    /// Replace the buffer with disk contents, keeping the draft when the
    /// engine cannot preserve the text format.
    fn adopt_disk_contents(
        &mut self,
        contents: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let previous = self.editor.read(cx).value().to_string();
        self.editor.update(cx, |editor, cx| {
            editor.set_value(contents.clone(), window, cx)
        });
        if self.editor.read(cx).value().as_ref() != contents {
            self.editor
                .update(cx, |editor, cx| editor.set_value(previous, window, cx));
            bail!(
                "This file's text format cannot be preserved by the built-in editor. Open it in Zed or VS Code."
            );
        }
        self.saved = Some(contents);
        self.dirty = false;
        self.conflict = false;
        self.disk_notice = Some("Reloaded changes from disk.".into());
        self.error = None;
        self.push_text_to_server(cx);
        Ok(())
    }

    /// Explicit "Reload from disk": drop the draft for the file's current
    /// contents, or keep it when the disk cannot be read.
    fn reload_from_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.path.clone() else {
            return;
        };
        let result = match read_text_file(&path) {
            Ok(contents) => {
                // The user asked for the disk state: restore it whenever the
                // buffer is not already showing exactly those bytes. (The
                // conflict may have been resolved by an external revert.)
                if self.editor.read(cx).value().as_ref() == contents {
                    if self.saved.as_deref() != Some(contents.as_str()) {
                        // The buffer already matches disk; only the saved
                        // bookkeeping is stale, so no `set_value` is needed.
                        self.saved = Some(contents);
                        self.dirty = false;
                        self.error = None;
                    }
                    self.conflict = false;
                    self.disk_notice = None;
                    Ok(())
                } else {
                    self.adopt_disk_contents(contents, window, cx)
                }
            }
            Err(error) => Err(error),
        };
        match result {
            Ok(()) => cx.notify(),
            Err(error) => {
                self.error = Some(format!("Could not reload: {error:#}"));
                cx.notify();
            }
        }
    }

    pub(crate) fn set_external_editors(
        &mut self,
        external_editors: HashMap<String, bool>,
        cx: &mut Context<Self>,
    ) {
        self.external_editors = external_editors;
        cx.notify();
    }

    /// Push the current buffer to the server after an edit. Silent on
    /// failure: the client records the failure and the next edit retries,
    /// so a struggling server never interrupts typing.
    fn push_text_to_server(&mut self, cx: &mut Context<Self>) {
        self.refresh_git_markers(false, cx);
        let Some(session) = self.lsp.as_ref() else {
            return;
        };
        let text = self.editor.read(cx).value().to_string();
        let _ = session.client.did_change(&session.uri, &text);
    }

    fn refresh_lsp_status(&mut self) {
        let Some(path) = &self.path else {
            self.lsp_status = "Language servers".into();
            return;
        };
        let Some(server) = super::languages::detect(path).server else {
            self.lsp_status = "Syntax highlighting".into();
            return;
        };
        if !self.lsp_trusted {
            self.lsp_status = format!("{}: click to enable language support", server.label());
            return;
        }
        self.lsp_status = self
            .language_servers
            .documents
            .get(path)
            .and_then(|key| self.language_servers.slots.get(key))
            .map(|slot| {
                if let Some(client) = &slot.client {
                    if !client.is_alive() {
                        format!("{}: stopped — click to restart", server.id())
                    } else if let Some(e) = client.last_error() {
                        format!("{}: {e}", server.id())
                    } else {
                        format!("{}: ready", server.id())
                    }
                } else {
                    format!("{}: {}", server.id(), slot.status)
                }
            })
            .unwrap_or_else(|| format!("{}: click to configure", server.label()));
    }

    fn restart_lsp(
        &mut self,
        path: &Path,
        _language: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_lsp_providers(cx);
        self.lsp = None;
        let language = super::languages::detect(path);
        let Some(server) = language.server else {
            self.refresh_lsp_status();
            return;
        };
        if !self.lsp_trusted {
            self.refresh_lsp_status();
            return;
        }
        let pref = install::preferences(self.lsp_data_root.as_deref(), server);
        let key = Manager::key(server, path, &self.canonical_root, &pref);
        self.language_servers.bind(path.to_owned(), key.clone());
        if let Some(slot) = self.language_servers.slots.get(&key) {
            let retry = slot.client.as_ref().is_some_and(|c| !c.is_alive())
                && slot.attempts < 3
                && slot.started.elapsed() > Duration::from_secs(3 * u64::from(slot.attempts));
            if let Some(client) = slot.client.clone().filter(|c| c.is_alive())
                && let Ok(uri) = file_uri(path)
            {
                let _ = client.did_open(&uri, language.id, self.editor.read(cx).value().as_ref());
                self.attach_lsp(client, uri, cx);
            }
            if !retry {
                self.refresh_lsp_status();
                return;
            }
        }
        self.lsp_packages.entry(server).or_insert_with(|| {
            self.lsp_data_root
                .as_deref()
                .and_then(|r| install::installed(r, server).ok().flatten())
        });
        let generation = self.language_servers.start(key.clone(), pref.clone());
        if pref.disabled {
            let slot = self.language_servers.slots.get_mut(&key).unwrap();
            slot.starting = false;
            slot.status = "Disabled".into();
            self.refresh_lsp_status();
            return;
        }
        self.refresh_lsp_status();
        let checkout = self.canonical_root.clone();
        let data_root = self.lsp_data_root.clone();
        let launch_key = key.clone();
        let (tx, rx) = async_channel::bounded(128);
        cx.spawn_in(window, async move |view, cx| {
            let result = cx
                .background_spawn(async move {
                    let spec = install::resolve(data_root.as_deref(), &checkout, server, &pref)?;
                    let description = spec.description.clone();
                    Client::launch(spec, &launch_key.root, tx).map(|client| (client, description))
                })
                .await;
            let accepted = view
                .update_in(cx, |this, _, cx| {
                    if !this.language_servers.accepts(&key, generation) {
                        return false;
                    }
                    let slot = this.language_servers.slots.get_mut(&key).unwrap();
                    slot.starting = false;
                    match result {
                        Err(e) => {
                            slot.status = format!("{e:#}");
                            this.refresh_lsp_status();
                            cx.notify();
                            false
                        }
                        Ok((client, description)) => {
                            slot.status = description;
                            slot.client = Some(client.clone());
                            // Replay all matching drafts; a tab switch while starting must not lose didOpen.
                            let preference = slot.preference.clone();
                            let paths = this.tabs.clone();
                            for path in paths {
                                if super::languages::detect(&path).server != Some(server)
                                    || Manager::key(
                                        server,
                                        &path,
                                        &this.canonical_root,
                                        &preference,
                                    ) != key
                                {
                                    continue;
                                }
                                let text = if this.path.as_ref() == Some(&path) {
                                    Some(this.editor.read(cx).value().to_string())
                                } else {
                                    this.inactive_documents
                                        .get(&path)
                                        .map(|doc| doc.editor.read(cx).value().to_string())
                                };
                                if let Some(text) = text
                                    && let Ok(uri) = file_uri(&path)
                                {
                                    this.language_servers.bind(path.clone(), key.clone());
                                    let _ = client.did_open(
                                        &uri,
                                        super::languages::detect(&path).id,
                                        &text,
                                    );
                                    if this.path.as_ref() == Some(&path) {
                                        this.attach_lsp(client.clone(), uri, cx);
                                    }
                                }
                            }
                            this.refresh_lsp_status();
                            cx.notify();
                            true
                        }
                    }
                })
                .unwrap_or(false);
            if !accepted {
                return;
            }
            while let Ok(event) = rx.recv().await {
                let active = view
                    .update(cx, |this, cx| {
                        if !this.language_servers.accepts(&key, generation) {
                            return false;
                        }
                        let event_path = event
                            .uri
                            .parse::<lsp_types::Uri>()
                            .ok()
                            .and_then(|uri| super::lsp::path_from_uri(&uri).ok());
                        if event_path.as_deref().is_some_and(|path| {
                            this.language_servers
                                .accepts_document(&key, generation, path)
                        }) {
                            this.apply_diagnostics(&event, cx);
                        }
                        true
                    })
                    .unwrap_or(false);
                if !active {
                    break;
                }
            }
        })
        .detach();
    }

    fn installation_offer(&self) -> Option<ServerId> {
        let path = self.path.as_ref()?;
        let server = super::languages::detect(path).server?;
        if self.lsp_dismissed.contains(&server) || self.lsp_data_root.is_none() {
            return None;
        }
        let slot = self
            .language_servers
            .documents
            .get(path)
            .and_then(|key| self.language_servers.slots.get(key))?;
        (slot.client.is_none() && !slot.starting && slot.status.contains("is not installed"))
            .then_some(server)
    }

    fn open_language_servers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panel = cx.new(|cx| {
            super::lsp::settings::LanguageServers::new(
                self.lsp_data_root.clone(),
                Some(self.canonical_root.clone()),
                window,
                cx,
            )
        });
        let details = self
            .path
            .as_ref()
            .and_then(|p| self.language_servers.documents.get(p))
            .and_then(|k| {
                self.language_servers.slots.get(k).map(|s| {
                    format!(
                        "Root: {}\n{}\n{}",
                        k.root.display(),
                        s.status,
                        s.client.as_ref().map(|c| c.logs()).unwrap_or_default()
                    )
                })
            })
            .unwrap_or_default();
        let view = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, _| {
            let view = view.clone();
            dialog
                .title("Language servers")
                .w(px(720.))
                .child(panel.clone())
                .child(
                    div()
                        .id("language-server-runtime-log")
                        .max_h(px(100.))
                        .overflow_y_scroll()
                        .text_xs()
                        .child(details.clone()),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("restart-active-language-server")
                                .label("Restart active server")
                                .on_click(move |_, window, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        this.restart_language_server(window, cx)
                                    });
                                    window.close_dialog(cx);
                                }),
                        )
                        .child(
                            Button::new("close-language-servers")
                                .label("Done")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        ),
                )
        });
    }

    fn attach_lsp(&mut self, client: Arc<Client>, uri: lsp_types::Uri, cx: &mut Context<Self>) {
        debug_assert_eq!(client.position_encoding(), "utf-16");
        let providers = LspProviders::new(Arc::clone(&client), uri.clone());
        let target_view = cx.entity().downgrade();
        self.editor.update(cx, |editor, _| {
            let lsp = editor.lsp_mut();
            lsp.set_completion_highlighter(Rc::new(highlight_characters));
            lsp.hover_provider = client
                .supports("textDocument/hover")
                .then(|| providers.clone() as Rc<dyn gpui_kit::component::input::HoverProvider>);
            lsp.completion_provider = client.supports("textDocument/completion").then(|| {
                providers.clone() as Rc<dyn gpui_kit::component::input::CompletionProvider>
            });
            lsp.definition_provider = client.supports("textDocument/definition").then(|| {
                providers.clone() as Rc<dyn gpui_kit::component::input::DefinitionProvider>
            });
            lsp.show_document = Some(Rc::new(
                move |params: &lsp_types::ShowDocumentParams,
                      _window: &mut Window,
                      cx: &mut App| {
                    let target = super::lsp::path_from_uri(&params.uri);
                    let position = params.selection.map(|range| range.start);
                    let view = target_view.clone();
                    cx.defer(move |cx| {
                        let _ = view.update(cx, |this, cx| {
                            match target {
                                Ok(path) => {
                                    this.pending_open = Some((path, None));
                                    this.pending_lsp_position = position;
                                }
                                Err(error) => {
                                    this.error =
                                        Some(format!("Could not follow definition: {error:#}"))
                                }
                            }
                            cx.notify();
                        });
                    });
                    true
                },
            ));
        });
        self.lsp = Some(LspSession {
            client,
            uri: uri.to_string(),
        });
    }

    fn clear_lsp_providers(&mut self, cx: &mut Context<Self>) {
        self.editor.update(cx, |editor, cx| {
            let lsp = editor.lsp_mut();
            lsp.hover_provider = None;
            lsp.completion_provider = None;
            lsp.definition_provider = None;
            lsp.show_document = None;
            cx.notify();
        });
    }

    fn apply_diagnostics(&mut self, event: &DiagnosticEvent, cx: &mut Context<Self>) {
        let path = event
            .uri
            .parse::<lsp_types::Uri>()
            .ok()
            .and_then(|u| super::lsp::path_from_uri(&u).ok());
        let client = path
            .as_deref()
            .and_then(|p| self.language_servers.client(p))
            .or_else(|| {
                self.lsp
                    .as_ref()
                    .filter(|s| s.uri == event.uri)
                    .map(|s| &s.client)
            });
        let Some(client) = client else {
            return;
        };
        let version = client.doc_version(&event.uri);
        if version == 0 || event.version.is_some_and(|v| v != version) {
            return;
        }
        let target = if self
            .path
            .as_ref()
            .and_then(|p| file_uri(p).ok())
            .is_some_and(|u| u.as_str() == event.uri)
        {
            Some(self.editor.clone())
        } else {
            self.inactive_documents
                .iter()
                .find(|(path, _)| file_uri(path).is_ok_and(|u| u.as_str() == event.uri))
                .map(|(_, doc)| doc.editor.clone())
        };
        let Some(target) = target else {
            return;
        };
        target.update(cx, |editor, cx| {
            let text = editor.text().clone();
            if let Some(set) = editor.diagnostics_mut() {
                set.reset(&text);
                set.extend(event.diagnostics.iter().cloned().map(|mut diagnostic| {
                    diagnostic.range.start = super::lsp::providers::lsp_to_editor_position(
                        &text,
                        diagnostic.range.start,
                    );
                    diagnostic.range.end =
                        super::lsp::providers::lsp_to_editor_position(&text, diagnostic.range.end);
                    diagnostic
                }));
                cx.notify();
            }
        });
    }

    /// Return to the origin of the last follow-definition jump, if any.
    pub(crate) fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.back_locations.pop() else {
            if let Some(position) = self.jump_back.borrow_mut().pop() {
                self.editor.update(cx, |editor, cx| {
                    editor.set_cursor_position(position, window, cx);
                    editor.focus(window, cx);
                });
                cx.notify();
            }
            return;
        };
        let current = self.path.as_ref().map(|path| HistoryLocation {
            path: path.clone(),
            position: self.editor.read(cx).cursor_position(),
        });
        self.navigating_history = true;
        let result = self.open(&target.path, None, window, cx);
        self.navigating_history = false;
        if let Err(error) = result {
            self.back_locations.push(target);
            self.error = Some(format!("Could not go back: {error:#}"));
            return;
        }
        self.editor.update(cx, |editor, cx| {
            editor.set_cursor_position(target.position, window, cx)
        });
        if let Some(current) = current {
            self.forward_locations.push(current);
        }
        cx.notify();
    }

    pub(crate) fn go_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.forward_locations.pop() else {
            return;
        };
        let current = self.path.as_ref().map(|path| HistoryLocation {
            path: path.clone(),
            position: self.editor.read(cx).cursor_position(),
        });
        self.navigating_history = true;
        let result = self.open(&target.path, None, window, cx);
        self.navigating_history = false;
        if let Err(error) = result {
            self.forward_locations.push(target);
            self.error = Some(format!("Could not go forward: {error:#}"));
            return;
        }
        self.editor.update(cx, |editor, cx| {
            editor.set_cursor_position(target.position, window, cx)
        });
        if let Some(current) = current {
            self.back_locations.push(current);
        }
        cx.notify();
    }

    fn open_external(&mut self, kind: ExternalEditorKind, cx: &mut Context<Self>) {
        if !self
            .external_editors
            .get(kind.id())
            .copied()
            .unwrap_or(true)
        {
            return;
        }
        match ExternalEditor::new(kind, None).launch(&self.root, None, None) {
            Ok(()) => self.error = None,
            Err(error) => {
                self.error = Some(format!(
                    "Could not launch {}: {error:#}. Install the application or its command-line launcher, then choose Check again in Settings → Editor.",
                    kind.label()
                ));
            }
        }
        cx.notify();
    }

    fn file_icon(&self, name: &str) -> AnyElement {
        use crate::review::icons::{FALLBACK, icon_key};
        match self
            .icon_tiles
            .get(icon_key(name))
            .or_else(|| self.icon_tiles.get(FALLBACK))
        {
            Some(tile) => img(tile.clone())
                .size(px(16.))
                .flex_shrink_0()
                .into_any_element(),
            None => Icon::new(IconName::File)
                .size(px(16.))
                .text_color(rgb(0x858989))
                .into_any_element(),
        }
    }

    fn render_tabs(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut row = h_flex()
            .debug_selector(|| "native-tab-strip".into())
            .h(px(43.))
            .flex_1()
            .min_w_0()
            .gap_1()
            .px_2()
            .overflow_x_scrollbar();
        for path in &self.tabs {
            let selected = self.path.as_deref() == Some(path.as_path());
            let dirty = if selected {
                self.dirty
            } else {
                self.inactive_documents
                    .get(path)
                    .is_some_and(|document| document.dirty)
            };
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let tab_path = path.clone();
            let close_path = path.clone();
            row = row.child(
                h_flex()
                    .h(px(32.))
                    .flex_shrink_0()
                    .gap_0()
                    .pr_1()
                    .rounded_md()
                    .when(selected, |row| row.bg(rgb(0x1c1e22)))
                    .child(
                        Button::new(format!("native-tab-{}", path.display()))
                            .small()
                            .ghost()
                            .accessibility_label(name.clone())
                            .child(
                                h_flex()
                                    .gap_2()
                                    .text_color(rgb(if selected { 0xe0e2e5 } else { 0x8b9099 }))
                                    .child(self.file_icon(&name))
                                    .child(name),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.error = this
                                    .open(&tab_path, None, window, cx)
                                    .err()
                                    .map(|e| format!("{e:#}"));
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new(format!("native-close-{}", path.display()))
                            .accessibility_label("Close file")
                            .label(if dirty { "●" } else { "×" })
                            .small()
                            .ghost()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.close_tab(&close_path, window, cx);
                            })),
                    ),
            );
        }
        row.into_any_element()
    }

    /// Grant trust for this checkout and start language tooling. Only reachable
    /// through the status-bar trust dialog: trusting may run project tools,
    /// so it asks for explicit confirmation instead of living in the menu.
    fn trust_checkout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.lsp_trusted {
            return;
        }
        self.lsp_trusted = true;
        self.restart_language_server(window, cx);
    }

    /// Drop the current language-server state and start over. Used by the
    /// editor menu's Restart entry; restarting never changes trust.
    fn restart_language_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = &self.path
            && let Some(key) = self.language_servers.documents.get(path).cloned()
        {
            self.language_servers.slots.remove(&key);
        }
        self.lsp = None;
        if let Some(path) = self.path.clone() {
            self.restart_lsp(&path, language_for(&path), window, cx);
        }
        cx.notify();
    }

    /// Confirm checkout trust in a dialog. Opened by clicking the disabled
    /// Rust status indicator in the footer.
    fn open_trust_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.lsp_trusted {
            return;
        }
        let view = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, _| {
            let view = view.clone();
            dialog
                .title("Trust this checkout?")
                .child("Trusting enables language servers and may run project tools in this checkout. This lasts for the editor workspace's lifetime.")
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("cancel-trust-checkout")
                                .label("Cancel")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("confirm-trust-checkout")
                                .primary()
                                .label("Trust checkout")
                                .on_click(|_, window, cx| {
                                    window.dispatch_action(Box::new(Confirm { secondary: false }), cx)
                                }),
                        ),
                )
                .on_ok(move |_, window, cx| {
                    view.update(cx, |this, cx| this.trust_checkout(window, cx))
                        .is_ok()
                })
        });
    }

    /// Floating find bar over the code pane. Absolute positioning keeps the
    /// text from moving when it opens; it sits inside the pane's `relative`
    /// wrapper so it stays clear of the toolbar without taking a layout row.
    fn render_find_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.find_visible() {
            return None;
        }
        let query = self.find_query.read(cx).value();
        let (has_matches, status) = {
            let session = self.editor.read(cx).search_session();
            let matcher = &session.matcher;
            (
                !matcher.is_empty(),
                (!query.is_empty()).then(|| {
                    if matcher.is_empty() {
                        "No results".to_owned()
                    } else {
                        matcher.label()
                    }
                }),
            )
        };
        let case_insensitive = self.find_case_insensitive;
        let replace_mode = self.find_replace_mode;
        Some(
            v_flex()
                .id("native-find")
                .debug_selector(|| "native-find".into())
                .test_support()
                .occlude()
                .absolute()
                .top(px(8.))
                .right(px(12.))
                .w(px(if replace_mode { 430. } else { 360. }))
                .max_w_full()
                .gap_1()
                .p_2()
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
                    h_flex()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Input::new(&self.find_query).small().appearance(false)),
                        )
                        .when_some(status, |row, status| {
                            row.child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(status),
                            )
                        })
                        .child(
                            Button::new("native-find-case")
                                .ghost()
                                .xsmall()
                                .icon(IconName::CaseSensitive)
                                .selected(!case_insensitive)
                                .tooltip(if case_insensitive {
                                    "Match case"
                                } else {
                                    "Ignore case"
                                })
                                .accessibility_label("Match case")
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_find_case(cx))),
                        )
                        .child(
                            Button::new("native-find-prev")
                                .ghost()
                                .xsmall()
                                .icon(IconName::ChevronUp)
                                .disabled(!has_matches)
                                .tooltip("Previous match")
                                .accessibility_label("Previous match")
                                .on_click(cx.listener(|this, _, _, cx| this.step_find(-1, cx))),
                        )
                        .child(
                            Button::new("native-find-next")
                                .ghost()
                                .xsmall()
                                .icon(IconName::ChevronDown)
                                .disabled(!has_matches)
                                .tooltip("Next match")
                                .accessibility_label("Next match")
                                .on_click(cx.listener(|this, _, _, cx| this.step_find(1, cx))),
                        )
                        .child(
                            Button::new("native-find-replace-toggle")
                                .ghost()
                                .xsmall()
                                .icon(IconName::Replace)
                                .selected(replace_mode)
                                .tooltip("Toggle replace")
                                .accessibility_label("Toggle replace")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_find_replace(window, cx)
                                })),
                        )
                        .child(
                            Button::new("native-find-close")
                                .ghost()
                                .xsmall()
                                .icon(IconName::Close)
                                .tooltip("Close find")
                                .accessibility_label("Close find")
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.close_find(window, cx)),
                                ),
                        ),
                )
                .when(replace_mode, |bar| {
                    bar.child(
                        h_flex()
                            .items_center()
                            .gap_1()
                            .child(div().flex_1().min_w_0().child(
                                Input::new(&self.find_replacement).small().appearance(false),
                            ))
                            .child(
                                Button::new("native-find-replace")
                                    .small()
                                    .label("Replace")
                                    .disabled(!has_matches)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.replace_find_match(window, cx)
                                    })),
                            )
                            .child(
                                Button::new("native-find-replace-all")
                                    .small()
                                    .label("Replace All")
                                    .disabled(!has_matches)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.replace_all_find_matches(window, cx)
                                    })),
                            ),
                    )
                })
                .into_any_element(),
        )
    }

    fn render_editor_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let has_file = self.path.is_some();
        let can_find = has_file && self.markdown_preview.is_none();
        let dirty = self.dirty;
        let external_editors = self.external_editors.clone();
        let can_go_back = self.has_jump_history();
        let can_go_forward = !self.forward_locations.is_empty();
        let editor = self.editor.read(cx);
        let can_complete = has_file
            && self.markdown_preview.is_none()
            && editor.is_editable()
            && editor.lsp().completion_provider.is_some();
        let completion_focus = self.editor_focus(cx);
        Button::new("native-editor-actions")
            .label("⋯")
            .small()
            .ghost()
            .accessibility_label("Editor actions")
            .dropdown_menu(move |mut menu, _, _| {
                menu = menu.action_context(completion_focus.clone()).item(
                    PopupMenuItem::new("Show completions")
                        .action(Box::new(ShowCompletions))
                        .disabled(!can_complete),
                );
                for (label, action, enabled) in [
                    ("Find in file", 0, can_find),
                    ("Replace in file", 1, can_find),
                    ("Go to line", 2, has_file),
                    ("Go back", 12, can_go_back),
                    ("Go forward", 13, can_go_forward),
                    ("New file", 14, true),
                    ("Save", 3, dirty),
                    ("Save as", 4, has_file),
                    ("Discard changes", 5, dirty),
                    ("Delete file", 15, has_file),
                    ("Find file", 6, true),
                    ("Search project", 7, true),
                    ("Show file tree", 8, true),
                    ("Refresh files", 9, true),
                    ("Restart language server", 10, true),
                ] {
                    let view = view.clone();
                    menu = menu.item(PopupMenuItem::new(label).disabled(!enabled).on_click(
                        move |_, window, cx| {
                            view.update(cx, |this, cx| match action {
                                0 | 1 => this.open_find(action == 1, window, cx),
                                2 => this.show_browser(BrowserMode::Line, window, cx),
                                3 => this.save(window, cx),
                                4 => this.save_as(window, cx),
                                5 => this.discard(window, cx),
                                6 => this.open_file_finder(window, cx),
                                7 => this.show_browser(BrowserMode::Text, window, cx),
                                8 => {
                                    this.browser = BrowserMode::Tree;
                                    cx.notify();
                                }
                                9 => this.refresh_files(cx),
                                12 => this.go_back(window, cx),
                                13 => this.go_forward(window, cx),
                                14 => {
                                    let dir = this.active_file_directory();
                                    this.open_new_file_dialog(&dir, window, cx);
                                }
                                15 => {
                                    if let Some(path) = this.path.clone() {
                                        this.open_delete_file_dialog(&path, window, cx);
                                    }
                                }
                                10 => this.restart_language_server(window, cx),
                                _ => {}
                            })
                            .ok();
                        },
                    ));
                }
                menu = menu.separator();
                for kind in ExternalEditorKind::ALL {
                    if !external_editors.get(kind.id()).copied().unwrap_or(true)
                        || kind.installed_executable().is_none()
                    {
                        continue;
                    }
                    let view = view.clone();
                    menu = menu.item(
                        PopupMenuItem::new(format!("Open in {}", kind.label())).on_click(
                            move |_, _, cx| {
                                view.update(cx, |this, cx| this.open_external(kind, cx))
                                    .ok();
                            },
                        ),
                    );
                }
                menu
            })
    }

    fn render_browser(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.browser == BrowserMode::Closed {
            return None;
        }
        let mut panel = v_flex()
            .id("native-tree-rows")
            .flex_1()
            .min_h_0()
            .gap_0()
            .px_2()
            .py_2()
            .track_scroll(&self.tree_scroll)
            .overflow_y_scroll()
            .vertical_scrollbar(&self.tree_scroll);
        let mode = if self.finder_open() {
            self.finder_previous
        } else {
            self.browser
        };
        if mode == BrowserMode::Closed {
            return None;
        }
        match mode {
            BrowserMode::Files | BrowserMode::Buffers | BrowserMode::Text => unreachable!(),
            BrowserMode::Tree => {
                let rows = tree_rows(&self.files, &self.expanded_dirs, &self.tree_limits);
                let cursor = self
                    .navigation_active
                    .then(|| self.tree_cursor_index(&rows))
                    .flatten();
                for (index, item) in rows.into_iter().enumerate() {
                    let expanded = self.expanded_dirs.contains(&item.key);
                    let selected = item.file.is_some()
                        && self
                            .path
                            .as_ref()
                            .and_then(|path| path.strip_prefix(&self.canonical_root).ok())
                            .is_some_and(|path| path == Path::new(&item.key));
                    let icon = if item.file.is_some() {
                        self.file_icon(&item.label)
                    } else {
                        h_flex()
                            .gap_1()
                            .flex_shrink_0()
                            .child(
                                Icon::new(if expanded {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .size(px(16.))
                                .text_color(rgb(0x737983)),
                            )
                            .when(!item.more, |row| {
                                row.child(
                                    Icon::new(if expanded {
                                        IconName::FolderOpen
                                    } else {
                                        IconName::FolderClosed
                                    })
                                    .size(px(16.))
                                    .text_color(rgb(0xa4a9b2)),
                                )
                            })
                            .into_any_element()
                    };
                    let id = item.id();
                    let row_dir = item.directory();
                    let row_file = item.file.clone();
                    let view = cx.entity().downgrade();
                    panel = panel.child(
                        Button::new(id)
                            .ghost()
                            .small()
                            .h(px(28.))
                            .w_full()
                            .p_0()
                            .accessibility_label(if item.ignored {
                                format!("{} (gitignored)", item.label)
                            } else {
                                item.label.clone()
                            })
                            .tooltip(item.key.clone())
                            .when(selected, |row| row.bg(rgb(0x222b36)))
                            .when(cursor == Some(index), |row| {
                                row.border_1().border_color(rgb(0x61afef))
                            })
                            .child(
                                h_flex()
                                    .w_full()
                                    .gap_2()
                                    .pl(px(10. + item.depth as f32 * 16.))
                                    .pr_2()
                                    .text_color(rgb(if selected {
                                        0x61afef
                                    } else if item.ignored {
                                        0x737983
                                    } else {
                                        0xa4a9b2
                                    }))
                                    .child(icon)
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_ellipsis()
                                            .child(item.label.clone()),
                                    )
                                    .when(selected && self.dirty, |row| row.child("●")),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.activate_tree_row(&item, window, cx);
                            }))
                            .context_menu(move |mut menu, _, _| {
                                let create_view = view.clone();
                                let refresh_view = view.clone();
                                let dir = row_dir.clone();
                                menu = menu
                                    .item(PopupMenuItem::new("New file").on_click(
                                        move |_, window, cx| {
                                            let _ = create_view.update(cx, |this, cx| {
                                                this.open_new_file_dialog(&dir, window, cx);
                                            });
                                        },
                                    ))
                                    .item(PopupMenuItem::new("Refresh files").on_click(
                                        move |_, _, cx| {
                                            let _ = refresh_view
                                                .update(cx, |this, cx| this.refresh_files(cx));
                                        },
                                    ));
                                if let Some(path) = row_file.clone() {
                                    let delete_view = view.clone();
                                    menu = menu.item(PopupMenuItem::new("Delete file").on_click(
                                        move |_, window, cx| {
                                            let _ = delete_view.update(cx, |this, cx| {
                                                this.open_delete_file_dialog(&path, window, cx);
                                            });
                                        },
                                    ));
                                }
                                menu
                            }),
                    );
                }
            }
            BrowserMode::Line => {
                panel = panel.child(Input::new(&self.line_query).small()).child(
                    Button::new("native-go-line")
                        .label("Go to line")
                        .outline()
                        .on_click(cx.listener(|this, _, window, cx| {
                            let line = this.line_query.read(cx).value().parse().ok();
                            if let Some(path) = this.path.clone() {
                                this.error = this
                                    .open(&path, line, window, cx)
                                    .err()
                                    .map(|error| format!("{error:#}"));
                            }
                            this.browser = BrowserMode::Tree;
                            cx.notify();
                        })),
                );
            }
            BrowserMode::Closed => unreachable!(),
        }
        let project_name = self
            .root
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let sidebar_view = cx.entity().downgrade();
        Some(
            v_flex()
                .debug_selector(|| "native-sidebar".into())
                .id("native-sidebar")
                .test_support()
                .track_focus(&self.sidebar_focus)
                .w(px(self.sidebar_width))
                .h_full()
                .flex_shrink_0()
                .min_h_0()
                .bg(rgb(0x121416))
                .border_r_1()
                .border_color(rgb(if self.sidebar_focus.contains_focused(window, cx) {
                    0x61afef
                } else {
                    0x26292e
                }))
                .child(
                    h_flex()
                        .h(px(44.))
                        .flex_shrink_0()
                        .px_3()
                        .gap_1()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .text_sm()
                                .text_color(rgb(0xd3d6dc))
                                .child(project_name),
                        )
                        .child(
                            Button::new("native-new-file")
                                .icon(IconName::Plus)
                                .small()
                                .ghost()
                                .accessibility_label("New file")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_new_file_dialog("", window, cx)
                                })),
                        )
                        .child(
                            Button::new("native-open-file")
                                .icon(IconName::Search)
                                .small()
                                .ghost()
                                .accessibility_label("Find file")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_file_finder(window, cx)
                                })),
                        )
                        .child(
                            Button::new("native-file-tree")
                                .icon(IconName::FolderClosed)
                                .small()
                                .ghost()
                                .accessibility_label("Show file tree")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.browser = BrowserMode::Tree;
                                    cx.notify();
                                })),
                        ),
                )
                .child(panel)
                .context_menu(move |menu, _, _| {
                    let create_view = sidebar_view.clone();
                    let refresh_view = sidebar_view.clone();
                    menu.item(
                        PopupMenuItem::new("New file").on_click(move |_, window, cx| {
                            let _ = create_view.update(cx, |this, cx| {
                                this.open_new_file_dialog("", window, cx);
                            });
                        }),
                    )
                    .item(
                        PopupMenuItem::new("Refresh files").on_click(move |_, _, cx| {
                            let _ = refresh_view.update(cx, |this, cx| this.refresh_files(cx));
                        }),
                    )
                })
                .into_any_element(),
        )
    }
}

/// The tree-sitter grammar for `path`, with any vendored highlight query for
/// it installed first: every native-editor highlighter is created from this
/// name, so installing here means none is built before its query exists (see
/// `super::highlighting`).
pub(crate) fn language_for(path: &Path) -> &'static str {
    let grammar = super::languages::detect(path).grammar;
    super::highlighting::ensure_for(grammar);
    grammar
}

/// Read a file the editor can represent: a regular file, at most
/// `MAX_FILE_BYTES`, UTF-8, and free of NUL bytes.
fn read_text_file(path: &Path) -> Result<String> {
    let metadata = fs::metadata(path)?;
    if !metadata.is_file() {
        bail!("Choose a regular file.");
    }
    if metadata.len() > MAX_FILE_BYTES {
        bail!("This file is larger than 2 MiB. Open it in Zed or VS Code.");
    }
    text_from_bytes(&fs::read(path)?)
}

fn text_from_bytes(bytes: &[u8]) -> Result<String> {
    if bytes.contains(&0) {
        bail!("This appears to be a binary file. Open it in Zed or VS Code.");
    }
    String::from_utf8(bytes.to_vec()).context("This file is not UTF-8; open it in Zed or VS Code")
}

/// Keep a file's consistent newline convention when the editor inserts a
/// newline or text is pasted. Mixed-newline files are left byte-for-byte as
/// edited because there is no unambiguous style to apply.
pub(crate) fn file_bytes_for_buffer<'a>(saved: &str, draft: &'a str) -> Cow<'a, str> {
    let has_crlf = saved.contains("\r\n");
    let has_lone_lf = saved.as_bytes().iter().enumerate().any(|(index, byte)| {
        *byte == b'\n' && (index == 0 || saved.as_bytes()[index - 1] != b'\r')
    });
    if has_crlf && !has_lone_lf {
        let lone = draft.as_bytes().iter().enumerate().any(|(index, byte)| {
            *byte == b'\n' && (index == 0 || draft.as_bytes()[index - 1] != b'\r')
        });
        if lone {
            return Cow::Owned(draft.replace("\r\n", "\n").replace('\n', "\r\n"));
        }
    } else if !has_crlf && has_lone_lf && draft.contains("\r\n") {
        return Cow::Owned(draft.replace("\r\n", "\n"));
    }
    Cow::Borrowed(draft)
}

fn content_hash(bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

/// Validate the path again at confirmation time, without following symlinks.
fn remove_checkout_file(canonical_root: &Path, path: &Path) -> Result<()> {
    let relative = path
        .strip_prefix(canonical_root)
        .context("Choose a file inside this checkout.")?;
    if relative.as_os_str().is_empty() {
        bail!("Choose a regular file.");
    }
    let mut current = canonical_root.to_owned();
    for component in relative.components() {
        let std::path::Component::Normal(part) = component else {
            bail!("Choose a file inside this checkout.");
        };
        if project::is_git_component(part) {
            bail!("Cannot delete files inside .git.");
        }
        current.push(part);
        if fs::symlink_metadata(&current)?.file_type().is_symlink() {
            bail!("Cannot delete files through symbolic links.");
        }
    }
    let canonical = path.canonicalize().context("Could not resolve file")?;
    if !canonical.starts_with(canonical_root) {
        bail!("Choose a file inside this checkout.");
    }
    if let Ok(repo) = gix::discover(canonical_root) {
        for git_dir in [repo.git_dir(), repo.common_dir()] {
            if let Ok(canonical_git) = git_dir.canonicalize()
                && canonical.starts_with(canonical_git)
            {
                bail!("Cannot delete files inside .git.");
            }
        }
    }
    if !fs::symlink_metadata(path)?.is_file() {
        bail!("Choose a regular file.");
    }
    fs::remove_file(path).with_context(|| format!("Could not remove {}", path.display()))
}

pub(crate) fn save_if_unchanged(path: &Path, original: &[u8], replacement: &[u8]) -> Result<()> {
    if replacement.len() as u64 > MAX_FILE_BYTES {
        bail!("The draft is larger than 2 MiB. Open it in Zed or VS Code.");
    }
    let current =
        fs::read(path).with_context(|| format!("Could not re-read {}", path.display()))?;
    if current != original {
        bail!(
            "The file changed on disk. Your draft is still open; copy it before reloading the file."
        );
    }
    let metadata = fs::metadata(path)?;
    let parent = path.parent().context("File has no parent directory")?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.write_all(replacement)?;
    temporary
        .as_file()
        .set_permissions(metadata.permissions())?;
    temporary.as_file().sync_all()?;
    // Check again immediately before replacement to catch ordinary concurrent
    // agent edits. The draft stays open on any failure.
    if fs::read(path)? != original {
        bail!("The file changed on disk while saving. Your draft is still open.");
    }
    temporary
        .persist(path)
        .context("Could not replace the file")?;
    #[cfg(unix)]
    fs::File::open(parent)?.sync_all()?;
    Ok(())
}

impl Focusable for NativeEditor {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor_focus(cx)
    }
}

impl Render for NativeEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let definition_origin = self.pending_lsp_position.and_then(|_| {
            self.path.as_ref().map(|path| HistoryLocation {
                path: path.clone(),
                position: self.editor.read(cx).cursor_position(),
            })
        });
        if let Some((path, line)) = self.pending_open.take() {
            self.error = self
                .open(&path, line, window, cx)
                .err()
                .map(|e| format!("{e:#}"));
        }
        if let Some(position) = self.pending_lsp_position.take()
            && self.error.is_none()
        {
            self.editor.update(cx, |editor, cx| {
                let position =
                    super::lsp::providers::lsp_to_editor_position(editor.text(), position);
                editor.set_cursor_position(position, window, cx);
            });
            if let Some(origin) = definition_origin
                && self.path.as_ref() == Some(&origin.path)
                && self.editor.read(cx).cursor_position() != origin.position
            {
                self.record_origin(Some(origin), true, cx);
            }
        }
        if let Some(line) = self.pending_line.take() {
            if let Some(path) = self.path.clone() {
                self.error = self
                    .open(&path, Some(line), window, cx)
                    .err()
                    .map(|error| format!("{error:#}"));
            }
            self.browser = BrowserMode::Tree;
        }
        if let Some(preview) = self.preview_text.take() {
            self.preview_first_line = preview.first_line;
            let selected = self.selected_finder_file();
            let language = selected
                .as_ref()
                .map(|(file, _)| language_for(&file.path))
                .unwrap_or("text");
            let target = selected.and_then(|(_, line)| line);
            let query = self.text_query.read(cx).value().to_string();
            let match_range = target.and_then(|line| preview.match_range(line, &query));
            // Highlight the actual matched spelling so Unicode case folding
            // also works with the editor's ASCII-insensitive search painter.
            let matched_text = match_range
                .as_ref()
                .map(|range| preview.text[range.clone()].to_owned());
            self.preview_editor.update(cx, |editor, cx| {
                editor.set_highlighter(language, cx);
                editor.set_line_number(target.is_none(), window, cx);
                editor.set_value(preview.text, window, cx);
                editor.close_search(cx);
                if let Some(text) = matched_text {
                    editor.set_search_query(text, true, cx);
                }
                if let Some(line) = target {
                    editor.set_cursor_position(
                        Position::new(line.saturating_sub(preview.first_line) as u32, 0),
                        window,
                        cx,
                    );
                }
                if let Some(range) = match_range {
                    editor.set_selected_range(range, cx);
                }
            });
            if self.finder_open() {
                let query = if self.browser == BrowserMode::Text {
                    &self.text_query
                } else {
                    &self.file_query
                };
                query.read(cx).focus_handle(cx).focus(window, cx);
            }
        }
        let label = self
            .path
            .as_ref()
            .and_then(|path| path.strip_prefix(&self.canonical_root).ok())
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "No file open".into());
        if let Some(preview) = &self.markdown_preview {
            let content = self.editor.read(cx).value().to_string();
            if content != self.markdown_preview_source {
                self.markdown_preview_source = content.clone();
                preview.update(cx, |preview, cx| preview.set_content(content.into(), cx));
            }
        }
        let browser = self.render_browser(window, cx);
        let tabs = self.render_tabs(cx);
        let actions = self.render_editor_menu(cx).into_any_element();
        let code = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .min_h_0()
            .overflow_hidden()
            .bg(rgb(0x0c0e10))
            .child(
                h_flex()
                    .debug_selector(|| "native-toolbar".into())
                    .h(px(44.))
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(rgb(0x202328))
                    .child(tabs)
                    .when(self.supports_markdown_preview(), |bar| {
                        bar.child(
                            Button::new("native-markdown-preview-toggle")
                                .debug_selector(|| "native-markdown-preview-toggle".into())
                                .small()
                                .ghost()
                                .label(if self.markdown_preview.is_some() {
                                    "Code"
                                } else {
                                    "Preview"
                                })
                                .accessibility_label("Toggle Markdown preview (navigation mode: p)")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_markdown_preview(window, cx)
                                })),
                        )
                    })
                    .child(actions),
            )
            .when_some(self.close_pending.clone(), |view, path| {
                view.child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(div().text_sm().child(format!(
                            "Save changes to {} before closing?",
                            path.display()
                        )))
                        .child(
                            Button::new("native-close-save")
                                .label("Save")
                                .primary()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.confirm_close(CloseChoice::Save, window, cx)
                                })),
                        )
                        .child(
                            Button::new("native-close-discard")
                                .label("Discard")
                                .outline()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.confirm_close(CloseChoice::Discard, window, cx)
                                })),
                        )
                        .child(
                            Button::new("native-close-cancel")
                                .label("Cancel")
                                .ghost()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.confirm_close(CloseChoice::Cancel, window, cx)
                                })),
                        ),
                )
            })
            .when_some(self.error.clone(), |view, error| {
                view.child(div().text_sm().text_color(rgb(0xf87171)).child(error))
            })
            .when_some(self.disk_notice.clone(), |view, notice| {
                view.child(div().text_sm().text_color(rgb(0x60a5fa)).child(notice))
            })
            .when(self.conflict, |view| {
                view.child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div().text_sm().text_color(rgb(0xfbbf24)).child(
                                "This file changed on disk and the buffer has unsaved changes.",
                            ),
                        )
                        .child(
                            Button::new("native-reload-file")
                                .label("Reload from disk")
                                .outline()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.reload_from_disk(window, cx)
                                })),
                        )
                        .child(
                            Button::new("native-compare-file")
                                .label("Compare")
                                .outline()
                                .on_click(cx.listener(|this, _, _, cx| this.compare_with_disk(cx))),
                        ),
                )
            })
            .when_some(self.disk_comparison.clone(), |view, comparison| {
                view.child(
                    v_flex()
                        .max_h(px(220.))
                        .overflow_y_scrollbar()
                        .p_2()
                        .border_1()
                        .border_color(rgb(0x454545))
                        .child(div().text_sm().child("Disk → draft"))
                        .child(div().text_xs().child(comparison)),
                )
            })
            .child(
                div()
                    .debug_selector(|| "native-code-pane".into())
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_hidden()
                    .when(self.markdown_preview.is_none(), |pane| pane.pt_2())
                    .child(if let Some(preview) = &self.markdown_preview {
                        preview.clone().into_any_element()
                    } else {
                        Editor::new(&self.editor)
                            .h_full()
                            .appearance(false)
                            .into_any_element()
                    })
                    .children(self.render_find_bar(cx)),
            )
            .when_some(self.installation_offer(), |v, server| {
                let job = self
                    .lsp_data_root
                    .as_deref()
                    .and_then(|r| install::job(r, server));
                let busy = job.as_ref().is_some_and(|j| j.busy);
                v.child(
                    h_flex()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .child(
                            div()
                                .text_xs()
                                .child(job.map(|j| j.status).unwrap_or_else(|| {
                                    format!("Add {} completion and diagnostics?", server.label())
                                })),
                        )
                        .when(server.has_managed_install(), |offer| {
                            offer.child(
                                Button::new("install-language-server")
                                    .small()
                                    .label(if busy { "Installing…" } else { "Install" })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(root) = this.lsp_data_root.clone() {
                                            install::begin(root, server, install::Action::Install);
                                        }
                                        cx.notify();
                                    })),
                            )
                        })
                        .child(
                            Button::new("use-existing-language-server")
                                .small()
                                .ghost()
                                .label(if server == ServerId::Swift {
                                    "Set up Swift"
                                } else {
                                    "Use existing"
                                })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_language_servers(window, cx)
                                })),
                        )
                        .child(
                            Button::new("dismiss-language-server")
                                .small()
                                .ghost()
                                .label("Not now")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.lsp_dismissed.insert(server);
                                    cx.notify();
                                })),
                        ),
                )
            })
            .child(
                h_flex()
                    .h(px(24.))
                    .flex_shrink_0()
                    .px_3()
                    .gap_2()
                    .text_xs()
                    .text_color(rgb(0x727985))
                    .border_t_1()
                    .border_color(rgb(0x202328))
                    .child(div().flex_1().min_w_0().overflow_hidden().child(label))
                    .when(self.dirty, |row| row.child("Modified"))
                    .when(self.git_markers.unavailable, |row| {
                        row.child("Git indicators unavailable")
                    })
                    .child(
                        div()
                            .max_w(px(420.))
                            .text_ellipsis()
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    if !this.lsp_trusted
                                        && this.path.as_ref().is_some_and(|p| {
                                            super::languages::detect(p).server.is_some()
                                        })
                                    {
                                        this.open_trust_dialog(window, cx);
                                    } else {
                                        this.open_language_servers(window, cx);
                                    }
                                }),
                            )
                            .child(self.lsp_status.clone()),
                    )
                    .child("UTF-8"),
            );
        let finder = self.render_file_finder(cx);
        h_flex()
            .relative()
            .size_full()
            .min_h_0()
            .items_stretch()
            .overflow_hidden()
            // Save captures before the focused editor/input sees the key, so
            // `Cmd+S`/`Ctrl+S` saves even when the code pane (or its
            // find/replace bar) has focus. This mirrors the file finder's
            // own `capture_key_down` below. Escape stays on bubble so inner
            // find bars close before the banner/browser does.
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if crate::command_palette::is_save_shortcut(
                    &event.keystroke.key,
                    event.keystroke.modifiers.platform,
                    event.keystroke.modifiers.control,
                    event.keystroke.modifiers.shift,
                    event.keystroke.modifiers.alt,
                ) && this.path.is_some()
                {
                    this.save(window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                // The editor's own `Input` bindings only fire while the text
                // area has focus. Opening a file from the sidebar leaves focus
                // there, so handle the find/replace chords for the whole
                // built-in editor pane. The editor's search panel is disabled
                // (`searchable(false)`) so these actions bubble to this pane
                // instead of drawing gpui-kit's in-flow panel. The markdown
                // preview owns its own find bar.
                if this.markdown_preview.is_none() && this.path.is_some() && !this.finder_open() {
                    if crate::command_palette::is_find_shortcut(
                        &event.keystroke.key,
                        event.keystroke.modifiers.platform,
                        event.keystroke.modifiers.control,
                        event.keystroke.modifiers.shift,
                        event.keystroke.modifiers.alt,
                    ) {
                        this.open_find(false, window, cx);
                        window.prevent_default();
                        cx.stop_propagation();
                        return;
                    }
                    if crate::command_palette::is_replace_shortcut(
                        &event.keystroke.key,
                        event.keystroke.modifiers.platform,
                        event.keystroke.modifiers.control,
                        event.keystroke.modifiers.shift,
                        event.keystroke.modifiers.alt,
                    ) {
                        this.open_find(true, window, cx);
                        window.prevent_default();
                        cx.stop_propagation();
                        return;
                    }
                }
                if event.keystroke.key == "escape"
                    && (matches!(
                        this.browser,
                        BrowserMode::Files
                            | BrowserMode::Buffers
                            | BrowserMode::Text
                            | BrowserMode::Line
                    ) || this.disk_comparison.is_some())
                {
                    if this.finder_open() {
                        this.close_file_finder(window, cx);
                    } else {
                        this.browser = BrowserMode::Tree;
                    }
                    this.disk_comparison = None;
                    this.editor_focus(cx).focus(window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if this.find_visible() && event.keystroke.key == "escape" {
                    this.close_find(window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if this.sidebar_resize.is_some() {
                    if event.pressed_button == Some(MouseButton::Left) {
                        this.resize_sidebar(event.position.x.as_f32(), cx);
                    } else {
                        this.sidebar_resize = None;
                        cx.notify();
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.sidebar_resize.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.sidebar_resize.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .when_some(browser, |row, browser| {
                row.child(browser).child(
                    div()
                        .id("native-sidebar-resizer")
                        .debug_selector(|| "native-sidebar-resizer".into())
                        .w(px(SIDEBAR_RESIZER_WIDTH))
                        .h_full()
                        .flex_shrink_0()
                        .bg(rgb(0x0c0e10))
                        .hover(|style| style.bg(rgb(0x2a2e33)))
                        .cursor_col_resize()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, event: &MouseDownEvent, _, cx| {
                                this.sidebar_resize =
                                    Some((event.position.x.as_f32(), this.sidebar_width));
                                cx.stop_propagation();
                            }),
                        ),
                )
            })
            .child(code)
            .when_some(finder, |row, finder| row.child(finder))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::test::TestWindowExt as _;

    #[test]
    fn tree_sorts_folders_before_files_at_each_level() {
        let mut files: Vec<_> = [
            "a.txt",
            "zfolder/a.txt",
            "bfolder/x.txt",
            ".gitignore",
            "zfolder/zfolder/c.txt",
            "bfolder/zfolder/file.txt",
        ]
        .into_iter()
        .map(|label| ProjectFile {
            path: PathBuf::from(label),
            label: label.into(),
            ignored: false,
        })
        .collect();
        sort_tree_files(&mut files);
        let expanded = [
            "",
            "bfolder",
            "bfolder/zfolder",
            "zfolder",
            "zfolder/zfolder",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        let rows = tree_rows(&files, &expanded, &HashMap::new());
        assert_eq!(
            rows.iter().map(|row| row.key.as_str()).collect::<Vec<_>>(),
            [
                "bfolder",
                "bfolder/zfolder",
                "bfolder/zfolder/file.txt",
                "bfolder/x.txt",
                "zfolder",
                "zfolder/zfolder",
                "zfolder/zfolder/c.txt",
                "zfolder/a.txt",
                ".gitignore",
                "a.txt",
            ]
        );
    }

    #[test]
    fn tree_paginates_after_sorting_folders_first() {
        let mut files: Vec<_> = (0..105)
            .map(|index| {
                let label = format!("a-{index:03}.txt");
                ProjectFile {
                    path: PathBuf::from(&label),
                    label,
                    ignored: false,
                }
            })
            .collect();
        files.push(ProjectFile {
            path: "zfolder/child.txt".into(),
            label: "zfolder/child.txt".into(),
            ignored: false,
        });
        sort_tree_files(&mut files);
        let rows = tree_rows(&files, &HashSet::from([String::new()]), &HashMap::new());
        assert_eq!(rows[0].key, "zfolder", "folders must be on the first page");
        assert_eq!(rows[1].key, "a-000.txt");
        assert_eq!(
            rows.iter().filter(|row| row.file.is_some()).count(),
            TREE_PAGE_SIZE - 1
        );
        assert!(
            rows.last().unwrap().more,
            "Show more follows the sorted siblings"
        );
        let rows = tree_rows(
            &files,
            &HashSet::from([String::new()]),
            &HashMap::from([(String::new(), 200)]),
        );
        assert_eq!(rows[0].key, "zfolder");
        assert_eq!(rows.last().unwrap().key, "a-104.txt");
        assert!(!rows.iter().any(|row| row.more));
    }

    #[test]
    fn expanded_tree_keeps_later_top_level_folders_visible() {
        let mut files: Vec<ProjectFile> = (0..350)
            .map(|index| ProjectFile {
                path: PathBuf::from(format!("a/{index:03}.txt")),
                label: format!("a/{index:03}.txt"),
                ignored: false,
            })
            .collect();
        files.push(ProjectFile {
            path: PathBuf::from("z/last.txt"),
            label: "z/last.txt".into(),
            ignored: false,
        });
        let expanded = HashSet::from([String::new(), "a".into()]);
        let rows = tree_rows(&files, &expanded, &HashMap::new());
        assert!(rows.iter().any(|row| row.key == "z"));
        assert!(rows.iter().any(|row| row.more && row.key == "a"));
        assert_eq!(
            rows.iter().filter(|row| row.file.is_some()).count(),
            TREE_PAGE_SIZE
        );
    }

    #[test]
    fn save_preserves_draft_when_disk_changed_and_keeps_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("বাংলা file.rs");
        fs::write(&path, "before\n").unwrap();
        fs::write(&path, "agent edit\n").unwrap();
        assert!(save_if_unchanged(&path, b"before\n", b"human edit\n").is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "agent edit\n");
        save_if_unchanged(&path, b"agent edit\n", b"human edit\n").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "human edit\n");
    }

    #[cfg(unix)]
    #[test]
    fn save_keeps_posix_mode_and_symlink_target() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target.txt");
        let link = dir.path().join("link.txt");
        fs::write(&target, "before\n").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o640)).unwrap();
        symlink(&target, &link).unwrap();
        save_if_unchanged(&target, b"before\n", b"after\n").unwrap();
        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o640
        );
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read_to_string(&link).unwrap(), "after\n");
    }

    /// Test host: a real window plus a bare `NativeEditor`, without entering
    /// any repository workspace.
    pub(super) fn test_editor<'a>(
        cx: &'a mut gpui_kit::TestAppContext,
        dir: &std::path::Path,
    ) -> (Entity<NativeEditor>, &'a mut gpui_kit::VisualTestContext) {
        test_editor_with_data(cx, dir, None)
    }

    fn test_editor_with_data<'a>(
        cx: &'a mut gpui_kit::TestAppContext,
        dir: &std::path::Path,
        data_root: Option<PathBuf>,
    ) -> (Entity<NativeEditor>, &'a mut gpui_kit::VisualTestContext) {
        use std::{cell::RefCell, rc::Rc};
        let holder: Rc<RefCell<Option<Entity<NativeEditor>>>> = Rc::new(RefCell::new(None));
        let holder_for_window = holder.clone();
        let root = dir.to_owned();
        let (_, test_cx) = cx.add_window_view(move |window, cx| {
            let editor = cx.new(|cx| {
                NativeEditor::new(&root, HashMap::new(), data_root.as_deref(), window, cx)
            });
            *holder_for_window.borrow_mut() = Some(editor.clone());
            gpui_kit::component::Root::new(editor, window, cx)
        });
        (holder.borrow().clone().unwrap(), test_cx)
    }

    #[derive(Default)]
    struct ManualCompletions {
        requests: RefCell<Vec<(String, usize, lsp_types::CompletionContext)>>,
        pending: RefCell<Option<async_channel::Receiver<lsp_types::CompletionResponse>>>,
    }

    impl gpui_kit::component::input::CompletionProvider for ManualCompletions {
        fn completions(
            &self,
            text: &gpui_kit::component::input::Rope,
            offset: usize,
            trigger: lsp_types::CompletionContext,
            _: &mut Window,
            cx: &mut App,
        ) -> gpui_kit::Task<Result<lsp_types::CompletionResponse>> {
            self.requests
                .borrow_mut()
                .push((text.to_string(), offset, trigger));
            if let Some(response) = self.pending.borrow_mut().take() {
                cx.spawn(async move |_| Ok(response.recv().await?))
            } else {
                gpui_kit::Task::ready(Ok(lsp_types::CompletionResponse::Array(vec![
                    lsp_types::CompletionItem {
                        label: "print".into(),
                        ..Default::default()
                    },
                ])))
            }
        }

        fn is_completion_trigger(&self, _: usize, _: &str, _: &mut App) -> bool {
            false
        }
    }

    fn completion_shortcut() -> &'static str {
        if cfg!(target_os = "macos") {
            "cmd-shift-space"
        } else {
            "ctrl-shift-space"
        }
    }

    #[gpui_kit::test]
    fn manual_completion_shortcut_requests_at_caret_and_leaves_finder_inputs_alone(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        cx.update(crate::bind_app_keys);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("empty.txt");
        fs::write(&file, "").unwrap();
        let provider = Rc::new(ManualCompletions::default());
        let (view, test_cx) = test_editor(cx, dir.path());
        test_cx.run_until_parked();
        view.update_in(test_cx, |view, window, cx| {
            view.open(&file, None, window, cx).unwrap();
            view.editor.update(cx, |editor, cx| {
                editor.lsp_mut().completion_provider = Some(provider.clone());
                editor.focus(window, cx);
            });
        });
        test_cx.update(|window, cx| window.render_frame(cx));
        test_cx.simulate_keystrokes(completion_shortcut());
        test_cx.run_until_parked();
        view.read_with(test_cx, |view, cx| {
            assert_eq!(view.editor.read(cx).value(), "");
            assert!(!view.dirty, "requesting suggestions is not an edit");
            assert!(view.editor.read(cx).completion_menu_state().open);
        });
        assert_eq!(provider.requests.borrow().len(), 1);
        assert_eq!(provider.requests.borrow()[0].0, "");
        assert_eq!(provider.requests.borrow()[0].1, 0);
        assert_eq!(
            provider.requests.borrow()[0].2.trigger_kind,
            lsp_types::CompletionTriggerKind::INVOKED
        );
        assert!(provider.requests.borrow()[0].2.trigger_character.is_none());
        test_cx.update(|window, cx| window.press("enter", cx));
        test_cx.run_until_parked();
        view.read_with(test_cx, |view, cx| {
            assert_eq!(view.editor.read(cx).value(), "print");
            assert!(
                view.dirty,
                "accepting a suggestion uses the normal edit lifecycle"
            );
        });

        view.update_in(test_cx, |view, window, cx| {
            view.open_file_finder(window, cx)
        });
        test_cx.update(|window, cx| window.render_frame(cx));
        test_cx.simulate_keystrokes(completion_shortcut());
        test_cx.run_until_parked();
        assert_eq!(provider.requests.borrow().len(), 1);
        view.read_with(test_cx, |view, cx| {
            assert!(view.finder_open());
            assert_eq!(view.file_query.read(cx).value(), "");
            assert_eq!(view.editor.read(cx).value(), "print");
        });
        view.update_in(test_cx, |view, window, cx| {
            view.close_file_finder(window, cx);
            view.editor.update(cx, |editor, cx| {
                editor.set_value("printable", window, cx);
                editor.set_selected_range(3..3, cx);
            });
        });
        test_cx.update(|window, cx| window.render_frame(cx));
        test_cx.simulate_keystrokes(completion_shortcut());
        test_cx.run_until_parked();
        assert_eq!(provider.requests.borrow().len(), 2);
        assert_eq!(provider.requests.borrow()[1].0, "printable");
        assert_eq!(provider.requests.borrow()[1].1, 3);
        view.read_with(test_cx, |view, cx| {
            assert_eq!(view.editor.read(cx).value(), "printable")
        });
    }

    #[gpui_kit::test]
    fn manual_completion_menu_returns_focus_to_editor_and_requests_suggestions(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        cx.update(crate::bind_app_keys);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("menu.txt");
        fs::write(&file, "pri").unwrap();
        let provider = Rc::new(ManualCompletions::default());
        let (view, test_cx) = test_editor(cx, dir.path());
        test_cx.run_until_parked();
        view.update_in(test_cx, |view, window, cx| {
            view.open(&file, None, window, cx).unwrap();
            view.editor.update(cx, |editor, cx| {
                editor.lsp_mut().completion_provider = Some(provider.clone());
                editor.set_selected_range(3..3, cx);
            });
        });
        test_cx.update(|window, cx| {
            window.render_frame(cx);
            window.click("native-editor-actions", cx);
        });
        test_cx.run_until_parked();
        test_cx.update(|window, cx| {
            window.press("down", cx);
            window.press("enter", cx);
        });
        test_cx.run_until_parked();
        assert_eq!(provider.requests.borrow().len(), 1);
        assert_eq!(provider.requests.borrow()[0].1, 3);
        view.read_with(test_cx, |view, cx| {
            assert_eq!(view.editor.read(cx).value(), "pri");
            assert!(!view.dirty);
            assert!(view.editor.read(cx).completion_menu_state().open);
        });
        test_cx.update(|window, cx| window.press("enter", cx));
        test_cx.run_until_parked();
        view.read_with(test_cx, |view, cx| {
            assert_eq!(view.editor.read(cx).value(), "print")
        });
    }

    #[gpui_kit::test]
    fn manual_completion_skips_unavailable_readonly_disabled_and_preview_editors(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        cx.update(crate::bind_app_keys);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("protected.md");
        fs::write(&file, "# Heading").unwrap();
        let provider = Rc::new(ManualCompletions::default());
        let (view, test_cx) = test_editor(cx, dir.path());
        test_cx.run_until_parked();
        view.update_in(test_cx, |view, window, cx| {
            view.open(&file, None, window, cx).unwrap();
            view.editor
                .update(cx, |editor, cx| editor.focus(window, cx));
        });
        test_cx.update(|window, cx| window.press(completion_shortcut(), cx));
        test_cx.run_until_parked();
        view.read_with(test_cx, |view, cx| {
            assert!(!view.editor.read(cx).completion_menu_state().open)
        });
        view.update_in(test_cx, |view, window, cx| {
            view.editor.update(cx, |editor, cx| {
                editor.lsp_mut().completion_provider = Some(provider.clone());
                editor.set_readonly(true, cx);
            });
            // NativeEditor renders an editable view. Exercise the state guard
            // before that presentation policy is reapplied by the next frame.
            window.dispatch_action(Box::new(ShowCompletions), cx);
        });
        test_cx.run_until_parked();
        assert!(provider.requests.borrow().is_empty());
        view.update_in(test_cx, |view, window, cx| {
            view.editor.update(cx, |editor, cx| {
                editor.set_readonly(false, cx);
                editor.set_disabled(true, cx);
            });
            window.dispatch_action(Box::new(ShowCompletions), cx);
        });
        test_cx.run_until_parked();
        assert!(provider.requests.borrow().is_empty());
        view.update_in(test_cx, |view, window, cx| {
            view.editor
                .update(cx, |editor, cx| editor.set_disabled(false, cx));
            view.toggle_markdown_preview(window, cx);
        });
        test_cx.update(|window, cx| window.press(completion_shortcut(), cx));
        test_cx.run_until_parked();
        assert!(provider.requests.borrow().is_empty());
        view.read_with(test_cx, |view, cx| {
            assert!(view.markdown_preview.is_some());
            assert_eq!(view.editor.read(cx).value(), "# Heading");
            assert!(!view.dirty);
            assert!(!view.editor.read(cx).completion_menu_state().open);
        });
    }

    #[gpui_kit::test]
    fn manual_completion_ignores_ime_and_discards_a_response_after_editing(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::EntityInputHandler as _;
        cx.update(gpui_kit::init);
        cx.update(crate::bind_app_keys);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("deferred.txt");
        fs::write(&file, "").unwrap();
        let provider = Rc::new(ManualCompletions::default());
        let (sender, response) = async_channel::bounded(1);
        *provider.pending.borrow_mut() = Some(response);
        let (view, test_cx) = test_editor(cx, dir.path());
        test_cx.run_until_parked();
        view.update_in(test_cx, |view, window, cx| {
            view.open(&file, None, window, cx).unwrap();
            view.editor.update(cx, |editor, cx| {
                editor.lsp_mut().completion_provider = Some(provider.clone());
                editor.focus(window, cx);
                editor.replace_and_mark_text_in_range(None, "中", Some(1..1), window, cx);
            });
        });
        test_cx.update(|window, cx| window.render_frame(cx));
        test_cx.simulate_keystrokes(completion_shortcut());
        test_cx.run_until_parked();
        assert!(provider.requests.borrow().is_empty());
        view.update_in(test_cx, |view, window, cx| {
            view.editor.update(cx, |editor, cx| {
                editor.unmark_text(window, cx);
                editor.set_value("", window, cx);
                editor.focus(window, cx);
            });
        });
        test_cx.update(|window, cx| window.render_frame(cx));
        test_cx.simulate_keystrokes(completion_shortcut());
        test_cx.run_until_parked();
        assert_eq!(provider.requests.borrow().len(), 1);
        test_cx.simulate_keystrokes("x");
        let response = sender.try_send(lsp_types::CompletionResponse::Array(vec![
            lsp_types::CompletionItem {
                label: "print".into(),
                ..Default::default()
            },
        ]));
        assert!(
            response.is_ok() || matches!(response, Err(async_channel::TrySendError::Closed(_))),
            "editing may cancel the pending provider task"
        );
        test_cx.run_until_parked();
        view.read_with(test_cx, |view, cx| {
            assert_eq!(view.editor.read(cx).value(), "x");
            assert!(!view.editor.read(cx).completion_menu_state().open);
        });
    }

    #[gpui_kit::test]
    fn navigation_tree_moves_without_opening_and_activates_folders_files_and_more(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("src")).unwrap();
        let files: Vec<_> = (0..105)
            .map(|index| {
                let label = format!("src/file-{index:03}.txt");
                let path = dir.path().join(&label);
                fs::write(&path, "hello\nworld\n").unwrap();
                ProjectFile {
                    path,
                    label,
                    ignored: false,
                }
            })
            .collect();
        let (view, test_cx) = test_editor(cx, dir.path());
        test_cx.run_until_parked();
        view.update_in(test_cx, |view, window, cx| {
            view.files = files;
            view.set_navigation_active(true, cx);
            assert_eq!(view.navigation_panes(cx).len(), 2);
            view.move_navigation_item(0, false, window, cx);
            assert_eq!(view.tree_cursor.as_deref(), Some("native-tree-dir-src"));
            assert!(view.path.is_none());
            assert!(view.activate_navigation_cursor(window, cx));
            assert!(view.expanded_dirs.contains("src"));
            view.move_navigation_item(0, true, window, cx);
            assert_eq!(
                view.tree_cursor.as_deref(),
                Some("native-tree-file-src/file-000.txt")
            );
            assert!(view.path.is_none(), "movement only highlights the row");
            view.activate_navigation_cursor(window, cx);
            assert_eq!(
                view.path,
                Some(view.canonical_root.join("src/file-000.txt"))
            );
            view.editor
                .update(cx, |editor, cx| editor.set_value("draft", window, cx));
            view.move_navigation_item(0, true, window, cx);
            view.activate_navigation_cursor(window, cx);
            assert!(
                view.inactive_documents
                    .values()
                    .any(|doc| doc.editor.read(cx).text() == "draft")
            );
            for _ in 0..110 {
                view.move_navigation_item(0, true, window, cx);
            }
            assert_eq!(view.tree_cursor.as_deref(), Some("native-tree-more-src"));
            view.activate_navigation_cursor(window, cx);
            assert_eq!(view.tree_limits.get("src"), Some(&200));
            assert!(
                tree_rows(&view.files, &view.expanded_dirs, &view.tree_limits)
                    .iter()
                    .any(|row| row.key == "src/file-104.txt")
            );
            view.set_navigation_active(false, cx);
            assert!(!view.navigation_active);
            assert!(view.tree_cursor.is_none());
            view.browser = BrowserMode::Closed;
            assert_eq!(view.navigation_panes(cx).len(), 1);
            assert!(!view.navigation_in_tree(0));
            view.files.clear();
            view.browser = BrowserMode::Tree;
            view.set_navigation_active(true, cx);
            view.move_navigation_item(0, true, window, cx);
            view.activate_navigation_cursor(window, cx);
            assert!(
                view.tree_cursor.is_none(),
                "empty trees consume movement safely"
            );
        });
    }

    #[gpui_kit::test]
    fn navigation_tree_scrolls_highlighted_rows_into_view(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        test_cx.run_until_parked();
        view.update(test_cx, |view, cx| {
            view.files = (0..80)
                .map(|index| {
                    let label = format!("file-{index:03}.txt");
                    ProjectFile {
                        path: dir.path().join(&label),
                        label,
                        ignored: false,
                    }
                })
                .collect();
            view.set_navigation_active(true, cx);
        });
        test_cx.update(|window, cx| window.render_frame(cx));
        view.update_in(test_cx, |view, window, cx| {
            for _ in 0..79 {
                view.move_navigation_item(0, true, window, cx);
            }
        });
        test_cx.update(|window, cx| window.render_frame(cx));
        view.read_with(test_cx, |view, _| {
            assert!(view.tree_scroll.offset().y < px(0.));
            let viewport = view.tree_scroll.bounds();
            let row = view.tree_scroll.bounds_for_item(79).unwrap();
            let bottom = row.bottom() + view.tree_scroll.offset().y;
            assert!(
                bottom <= viewport.bottom(),
                "highlighted row must be visible"
            );
        });
    }

    #[gpui_kit::test]
    fn navigation_editor_moves_vertically_without_changing_text(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("hello.txt");
        let text = "hello\nx\nworld\n";
        fs::write(&file, text).unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        view.update_in(test_cx, |view, window, cx| {
            view.open(&file, None, window, cx).unwrap();
            view.editor.update(cx, |editor, cx| {
                editor.set_cursor_position(Position::new(0, 4), window, cx)
            });
            view.editor.update(cx, |editor, cx| {
                editor.present_completion_items(
                    0,
                    "",
                    vec![lsp_types::CompletionItem {
                        label: "hello".into(),
                        ..Default::default()
                    }],
                    cx,
                );
                editor.set_overlay_action_handler(|_, _, _, _| true);
                assert!(editor.completion_menu_state().open);
            });
            view.set_navigation_active(true, cx);
            assert!(!view.editor.read(cx).completion_menu_state().open);
        });
        test_cx.update(|window, cx| window.render_frame(cx));
        for (down, row, column) in [
            (true, 1, 1),
            (true, 2, 4),
            (false, 1, 1),
            (false, 0, 4),
            (false, 0, 4),
        ] {
            view.update_in(test_cx, |view, window, cx| {
                view.move_navigation_item(1, down, window, cx)
            });
            test_cx.run_until_parked();
            test_cx.update(|window, cx| window.render_frame(cx));
            view.read_with(test_cx, |view, cx| {
                assert_eq!(
                    view.editor.read(cx).cursor_position(),
                    Position::new(row, column)
                );
                assert_eq!(view.editor.read(cx).text().to_string(), text);
                assert!(!view.dirty);
            });
        }
        view.update_in(test_cx, |view, window, cx| {
            view.browser = BrowserMode::Closed;
            view.move_navigation_item(0, true, window, cx);
        });
        test_cx.run_until_parked();
        view.read_with(test_cx, |view, cx| {
            assert_eq!(view.editor.read(cx).cursor_position().line, 1)
        });
    }

    #[gpui_kit::test]
    fn markdown_task_toggle_is_undoable_and_saves_through_the_editor(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("tasks.md");
        let source = "# λ Tasks\n\n- [ ] Parent\n  - [ ] 子 task\n";
        fs::write(&file, source).unwrap();
        let (view, cx) = test_editor(cx, dir.path());
        view.update_in(cx, |view, window, cx| {
            view.open(&file, None, window, cx).unwrap();
            view.toggle_markdown_preview(window, cx);
        });
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update(|window, cx| window.render_frame(cx));
        }
        let child = source.rfind("- [ ]").unwrap();
        let toggle =
            crate::preview::TaskToggle::new(source.into(), child + 2..child + 5, true).unwrap();
        let preview = view.read_with(cx, |view, _| view.markdown_preview.clone().unwrap());
        preview.update(cx, |_, cx| cx.emit(toggle));
        cx.run_until_parked();
        let mut expected = source.to_owned();
        expected.replace_range(child + 2..child + 5, "[x]");
        view.read_with(cx, |view, cx| {
            assert!(view.dirty);
            assert_eq!(view.editor.read(cx).value(), expected);
        });
        assert_eq!(fs::read_to_string(&file).unwrap(), source);
        view.update_in(cx, |view, window, cx| {
            view.toggle_markdown_preview(window, cx);
        });
        cx.update(|window, cx| {
            window.dispatch_action(Box::new(gpui_kit::component::input::Undo), cx)
        });
        cx.run_until_parked();
        view.read_with(cx, |view, cx| {
            assert_eq!(view.editor.read(cx).value(), source);
            assert!(!view.dirty);
        });
        cx.update(|window, cx| {
            window.dispatch_action(Box::new(gpui_kit::component::input::Redo), cx)
        });
        cx.run_until_parked();
        view.update_in(cx, |view, window, cx| {
            assert_eq!(view.editor.read(cx).value(), expected);
            view.save(window, cx);
            assert!(!view.dirty);
        });
        assert_eq!(fs::read_to_string(&file).unwrap(), expected);
    }

    #[gpui_kit::test]
    fn markdown_preview_uses_draft_and_preserves_code_state(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let markdown = dir.path().join("notes.md");
        let plain = dir.path().join("notes.txt");
        fs::write(&markdown, "# Saved\n").unwrap();
        fs::write(&plain, "plain\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        test_cx.run_until_parked();
        view.update_in(test_cx, |view, window, cx| {
            view.open(&markdown, None, window, cx).unwrap();
            view.editor.update(cx, |editor, cx| {
                editor.set_value("# Unsaved\n\nDraft body\n", window, cx);
                editor.set_cursor_position(Position::new(2, 3), window, cx);
            });
            view.dirty = true;
        });
        test_cx.run_until_parked();
        view.update_in(test_cx, |view, window, cx| {
            let editor = view.editor.clone();
            let cursor = editor.read(cx).cursor_position();
            assert!(view.dirty);
            view.toggle_markdown_preview(window, cx);
            assert_eq!(view.markdown_preview_source, "# Unsaved\n\nDraft body\n");
            assert_eq!(
                view.markdown_preview
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .toc_snapshot()
                    .0[0]
                    .title,
                "Unsaved"
            );
            view.move_navigation_item(1, true, window, cx);
            assert_eq!(editor.read(cx).cursor_position(), cursor);
            view.toggle_markdown_preview(window, cx);
            assert!(view.markdown_preview.is_none());
            assert_eq!(view.editor.entity_id(), editor.entity_id());
            assert_eq!(editor.read(cx).cursor_position(), cursor);
            assert!(view.dirty);
            assert_eq!(fs::read_to_string(&markdown).unwrap(), "# Saved\n");
            view.toggle_markdown_preview(window, cx);
            view.open(&plain, None, window, cx).unwrap();
            assert!(!view.supports_markdown_preview());
            assert!(view.markdown_preview.is_none());
            view.toggle_markdown_preview(window, cx);
            assert!(view.markdown_preview.is_none());
        });
        test_cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("native-markdown-preview-toggle").is_none());
        });
        view.update_in(test_cx, |view, window, cx| {
            view.open(&markdown, None, window, cx).unwrap()
        });
        test_cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(window.find("native-markdown-preview-toggle").visible());
            window.click("native-markdown-preview-toggle", cx);
        });
        view.read_with(test_cx, |view, _| assert!(view.markdown_preview.is_some()));
        view.update_in(test_cx, |view, window, cx| {
            view.editor.update(cx, |editor, cx| {
                editor.set_value(
                    format!("# First\n\n{}## Destination\n", "Paragraph.\n\n".repeat(50)),
                    window,
                    cx,
                );
            });
            cx.notify();
        });
        test_cx.run_until_parked();
        test_cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(window.find("editor-preview-outline").visible());
            assert!(window.find(("editor-preview-heading", 1usize)).visible());
            assert!(window.try_find(("block-comments", 0usize)).is_none());
            window.click(("editor-preview-heading", 1usize), cx);
        });
        view.read_with(test_cx, |view, cx| {
            assert_eq!(
                view.markdown_preview
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .toc_snapshot()
                    .1,
                1
            );
        });
    }

    #[gpui_kit::test]
    fn markdown_preview_opens_a_mermaid_dialog_from_an_unsaved_buffer(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("diagrams.md");
        fs::write(&path, "# Saved\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        let draft = "~~~mermaid\nflowchart LR\n  A[Start] --> B[Done]\n~~~\n\n## Next\n\n```mermaid\nunrecognized diagram\n```\n\n```text\nflowchart LR\n  C --> D\n```\n";
        view.update_in(test_cx, |view, window, cx| {
            view.open(&path, None, window, cx).unwrap();
            view.editor
                .update(cx, |editor, cx| editor.set_value(draft, window, cx));
            view.toggle_markdown_preview(window, cx);
        });
        test_cx.run_until_parked();
        let invalid_offset = draft.find("```mermaid").unwrap();
        let text_offset = draft.find("```text").unwrap();
        test_cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("mermaid-preview-diagram").is_none());
            let ordinary = window.within(("codeblock", text_offset));
            assert!(ordinary.find("copy").visible());
            assert!(ordinary.try_find("preview-mermaid").is_none());
            let mut mermaid = window.within(("codeblock", 0usize));
            let copy = mermaid.find("copy");
            let preview = mermaid.find("preview-mermaid");
            assert!(copy.visible() && preview.visible());
            assert!(copy.bounds().left() - preview.bounds().right() >= px(6.));
            mermaid.click("preview-mermaid", cx);
        });
        test_cx.run_until_parked();
        test_cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(window.has_active_dialog(cx));
            let diagram = window.find("mermaid-preview-diagram");
            assert!(diagram.visible());
            assert!(diagram.bounds().size.height > px(100.));
            assert!(window.find("mermaid-fit-view").visible());
            window.click("mermaid-preview-size", cx);
            window.render_frame(cx);
            assert!(window.try_find("mermaid-fit-view").is_none());
            window.click("mermaid-preview-size", cx);
            window.render_frame(cx);
            assert!(window.find("mermaid-fit-view").visible());
            window.press("escape", cx);
        });
        test_cx.update(|window, cx| {
            assert!(!window.has_active_dialog(cx));
            window.render_frame(cx);
            assert!(window.try_find("mermaid-preview-diagram").is_none());
            window
                .within(("codeblock", invalid_offset))
                .click("preview-mermaid", cx);
        });
        test_cx.run_until_parked();
        test_cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(window.find("mermaid-preview-error").visible());
            window.press("escape", cx);
        });
        view.read_with(test_cx, |view, cx| {
            let outline = view
                .markdown_preview
                .as_ref()
                .unwrap()
                .read(cx)
                .toc_snapshot()
                .0;
            assert_eq!(outline[0].item_ix, 1);
            assert_eq!(view.editor.read(cx).value(), draft);
            assert_eq!(fs::read_to_string(&path).unwrap(), "# Saved\n");
        });
    }

    #[gpui_kit::test]
    fn markdown_relative_reference_opens_tab_and_preserves_source_draft(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("checkout");
        fs::create_dir_all(root.join("docs")).unwrap();
        let source = root.join("docs/source.md");
        let target = root.join("My Notes.txt");
        fs::write(&source, "# Saved\n").unwrap();
        fs::write(&target, "Target\n").unwrap();
        fs::write(dir.path().join("outside.txt"), "Outside\n").unwrap();
        let (view, test_cx) = test_editor(cx, &root);
        test_cx.run_until_parked();
        let preview = view.update_in(test_cx, |view, window, cx| {
            view.open(&source, None, window, cx).unwrap();
            view.editor.update(cx, |editor, cx| {
                editor.set_value("# Draft\n\n[Target](../My%20Notes.txt)\n", window, cx);
            });
            view.dirty = true;
            view.toggle_markdown_preview(window, cx);
            view.markdown_preview.clone().unwrap()
        });
        // Missing files and paths outside the checkout keep the source open.
        for path in ["missing.txt", "../../outside.txt"] {
            preview.update(test_cx, |_, cx| {
                cx.emit(crate::preview::OpenRelativeFile(path.into()));
            });
            test_cx.run_until_parked();
            view.read_with(test_cx, |view, _| {
                assert_eq!(view.path, Some(source.canonicalize().unwrap()));
                assert_eq!(view.tabs.len(), 1);
                assert!(view.markdown_preview.is_some());
                assert!(
                    view.error
                        .as_ref()
                        .unwrap()
                        .contains("Could not open reference")
                );
            });
        }
        preview.update(test_cx, |_, cx| {
            cx.emit(crate::preview::OpenRelativeFile("../My Notes.txt".into()));
        });
        test_cx.run_until_parked();
        view.read_with(test_cx, |view, cx| {
            assert_eq!(view.path, Some(target.canonicalize().unwrap()));
            assert_eq!(view.tabs.len(), 2);
            assert!(view.error.is_none());
            let draft = &view.inactive_documents[&source.canonicalize().unwrap()];
            assert!(draft.dirty);
            assert!(draft.editor.read(cx).value().starts_with("# Draft"));
            assert_eq!(fs::read_to_string(&source).unwrap(), "# Saved\n");
        });
        // Following the same reference again selects the existing target tab.
        let preview = view.update_in(test_cx, |view, window, cx| {
            view.open(&source, None, window, cx).unwrap();
            view.toggle_markdown_preview(window, cx);
            view.markdown_preview.clone().unwrap()
        });
        preview.update(test_cx, |_, cx| {
            cx.emit(crate::preview::OpenRelativeFile("../My Notes.txt".into()));
        });
        test_cx.run_until_parked();
        view.read_with(test_cx, |view, _| {
            assert_eq!(view.path, Some(target.canonicalize().unwrap()));
            assert_eq!(view.tabs.len(), 2);
        });
    }

    #[gpui_kit::test]
    fn opening_files_expands_parents_for_new_current_and_existing_tabs(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("src/nested")).unwrap();
        fs::create_dir(dir.path().join("invalid")).unwrap();
        let nested = dir.path().join("src/nested/module.txt");
        let root_file = dir.path().join("root.txt");
        let invalid = dir.path().join("invalid/binary.txt");
        fs::write(&nested, "nested\n").unwrap();
        fs::write(&root_file, "root\n").unwrap();
        fs::write(&invalid, [0]).unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        test_cx.run_until_parked();
        view.update_in(test_cx, |view, window, cx| {
            let initial = HashSet::from([String::new(), "other".into()]);
            let expanded = HashSet::from([
                String::new(),
                "other".into(),
                "src".into(),
                "src/nested".into(),
            ]);
            view.expanded_dirs = initial.clone();
            view.open(&nested, None, window, cx).unwrap();
            assert_eq!(view.expanded_dirs, expanded);
            assert!(
                tree_rows(&view.files, &view.expanded_dirs, &view.tree_limits)
                    .iter()
                    .any(|row| row.key == "src/nested/module.txt" && row.file.is_some())
            );
            let document = view.editor.entity_id();

            // Opening the current file again re-expands manually collapsed parents.
            view.expanded_dirs = initial.clone();
            view.open(&nested, None, window, cx).unwrap();
            assert_eq!(view.expanded_dirs, expanded);
            assert_eq!(view.editor.entity_id(), document);

            // Switching to an existing tab also reveals its parent folders.
            view.open(&root_file, None, window, cx).unwrap();
            view.expanded_dirs = initial.clone();
            view.browser = BrowserMode::Closed;
            view.open(&nested, None, window, cx).unwrap();
            assert_eq!(view.expanded_dirs, expanded);
            assert_eq!(view.editor.entity_id(), document);
            assert_eq!(view.browser, BrowserMode::Closed);

            // A rejected file leaves both the active file and folder state intact.
            view.expanded_dirs = initial.clone();
            assert!(view.open(&invalid, None, window, cx).is_err());
            assert_eq!(view.expanded_dirs, initial);
            assert_eq!(view.editor.entity_id(), document);
            assert_eq!(view.path, Some(nested.canonicalize().unwrap()));
        });
    }

    #[gpui_kit::test]
    fn file_finder_controls_open_a_checkout_file(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("src/nested")).unwrap();
        let file = dir.path().join("src/nested/hello world.txt");
        fs::write(&file, "hello\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        test_cx.run_until_parked();
        test_cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(window.find("native-open-file").visible());
            window.click("native-open-file", cx);
        });
        test_cx.run_until_parked();
        test_cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(window.find("native-finder-close").visible());
            assert!(window.find("native-file-0").visible());
            window.click("native-file-0", cx);
            window.render_frame(cx);
        });
        view.read_with(test_cx, |view, cx| {
            assert_eq!(
                view.path.as_deref(),
                Some(file.canonicalize().unwrap().as_path())
            );
            assert_eq!(view.editor.read(cx).value().as_ref(), "hello\n");
            assert_eq!(view.browser, BrowserMode::Tree);
            assert!(view.expanded_dirs.contains("src"));
            assert!(view.expanded_dirs.contains("src/nested"));
        });
    }

    #[gpui_kit::test]
    fn buffer_finder_searches_only_open_tabs_and_keeps_unsaved_documents(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("navigation.txt");
        let second = dir.path().join("settings.txt");
        fs::write(&first, "first\nsecond\n").unwrap();
        fs::write(&second, "settings\n").unwrap();
        fs::write(dir.path().join("navigation-closed.txt"), "closed\n").unwrap();
        fs::write(dir.path().join(".gitignore"), "navigation.txt\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        test_cx.run_until_parked();
        let document_id = view.update_in(test_cx, |view, window, cx| {
            view.open(&first, None, window, cx).unwrap();
            view.editor.update(cx, |editor, cx| {
                editor.set_value("unsaved buffer\nsecond\n", window, cx);
                editor.set_cursor_position(Position::new(1, 3), window, cx);
            });
            view.dirty = true;
            let id = view.editor.entity_id();
            view.open(&second, None, window, cx).unwrap();
            view.open_buffer_finder(window, cx);
            id
        });
        test_cx.run_until_parked();
        test_cx.update(|window, cx| window.render_frame(cx));
        view.read_with(test_cx, |view, cx| {
            assert_eq!(view.browser, BrowserMode::Buffers);
            assert_eq!(view.file_total, 2);
            assert_eq!(view.file_matches.len(), 2);
            assert!(
                view.file_matches
                    .iter()
                    .all(|file| view.tabs.contains(&file.path))
            );
            assert_eq!(
                view.preview_editor.read(cx).value().as_ref(),
                "unsaved buffer\nsecond\n"
            );
            assert!(
                view.files
                    .iter()
                    .any(|file| file.label == "navigation.txt" && file.ignored),
                "ignored open tabs stay in the project index"
            );
        });
        test_cx.simulate_keystrokes("n a v i g a t o n");
        test_cx.run_until_parked();
        view.read_with(test_cx, |view, _| {
            assert_eq!(view.file_matches.len(), 1);
            assert_eq!(view.file_matches[0].label, "navigation.txt");
        });
        test_cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(window.find("native-file-0").visible());
        });
        test_cx.simulate_keystrokes("enter");
        test_cx.update(|window, cx| window.render_frame(cx));
        view.read_with(test_cx, |view, cx| {
            assert_eq!(view.path.as_ref(), Some(&first.canonicalize().unwrap()));
            assert_eq!(view.editor.entity_id(), document_id);
            assert_eq!(
                view.editor.read(cx).value().as_ref(),
                "unsaved buffer\nsecond\n"
            );
            assert_eq!(view.editor.read(cx).cursor_position(), Position::new(1, 3));
            assert!(view.dirty);
            assert_eq!(view.tabs.len(), 2);
            assert_eq!(view.browser, BrowserMode::Tree);
        });
        assert_eq!(fs::read_to_string(first).unwrap(), "first\nsecond\n");
        view.update_in(test_cx, |view, window, cx| {
            view.open_buffer_finder(window, cx);
        });
        test_cx.run_until_parked();
        test_cx.simulate_keystrokes("down");
        test_cx.run_until_parked();
        view.read_with(test_cx, |view, cx| {
            assert_eq!(view.file_selection, 1);
            assert_eq!(view.preview_editor.read(cx).value().as_ref(), "settings\n");
        });
        test_cx.simulate_keystrokes("escape");
        view.read_with(test_cx, |view, _| {
            assert_eq!(view.editor.entity_id(), document_id);
            assert_eq!(view.browser, BrowserMode::Tree);
        });
    }

    #[gpui_kit::test]
    fn buffer_finder_previews_large_unicode_drafts_and_switches_deleted_tabs(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("deleted.txt");
        let second = dir.path().join("keep.txt");
        fs::write(&first, "original\n").unwrap();
        fs::write(&second, "keep\n").unwrap();
        let canonical = first.canonicalize().unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        test_cx.run_until_parked();
        let document_id = view.update_in(test_cx, |view, window, cx| {
            view.open(&first, None, window, cx).unwrap();
            view.editor.update(cx, |editor, cx| {
                editor.set_value("界".repeat(20_000), window, cx)
            });
            view.dirty = true;
            let id = view.editor.entity_id();
            fs::remove_file(&first).unwrap();
            view.open(&second, None, window, cx).unwrap();
            view.open_buffer_finder(window, cx);
            id
        });
        test_cx.run_until_parked();
        test_cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(window.find("native-file-0").visible());
        });
        view.read_with(test_cx, |view, cx| {
            assert_eq!(view.file_matches[0].path, canonical);
            let text = view.preview_editor.read(cx).value();
            assert!(text.starts_with("界"));
            assert!(text.len() < 40_100);
            assert!(text.ends_with("… Preview truncated\n"));
        });
        test_cx.update(|window, cx| {
            window.click("native-file-0", cx);
            window.render_frame(cx);
        });
        view.read_with(test_cx, |view, cx| {
            assert_eq!(view.path.as_ref(), Some(&canonical));
            assert_eq!(view.editor.entity_id(), document_id);
            assert_eq!(view.editor.read(cx).text().len(), 60_000);
            assert!(view.dirty);
            assert!(view.error.is_none());
        });
        // Accepting the already-active deleted buffer must also keep it open.
        view.update_in(test_cx, |view, window, cx| {
            view.open_buffer_finder(window, cx)
        });
        test_cx.run_until_parked();
        test_cx.simulate_keystrokes("enter");
        test_cx.update(|window, cx| window.render_frame(cx));
        view.read_with(test_cx, |view, _| {
            assert_eq!(view.path.as_ref(), Some(&canonical));
            assert_eq!(view.editor.entity_id(), document_id);
            assert!(view.error.is_none());
            assert_eq!(view.tabs.len(), 2);
        });
    }

    #[gpui_kit::test]
    fn buffer_finder_handles_empty_tabs_and_rebuilds_after_closing_a_tab(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("hello.txt");
        fs::write(&file, "hello\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        test_cx.run_until_parked();
        view.update_in(test_cx, |view, window, cx| {
            view.browser = BrowserMode::Closed;
            view.open_buffer_finder(window, cx);
        });
        test_cx.run_until_parked();
        test_cx.simulate_keystrokes("enter");
        view.read_with(test_cx, |view, _| {
            assert!(view.file_matches.is_empty());
            assert_eq!(view.browser, BrowserMode::Buffers);
            assert!(view.path.is_none());
        });
        test_cx.simulate_keystrokes("escape");
        view.update_in(test_cx, |view, window, cx| {
            assert_eq!(view.browser, BrowserMode::Closed);
            view.open_buffer_finder(window, cx);
        });
        test_cx.run_until_parked();
        view.update_in(test_cx, |view, window, cx| {
            // External opens must appear while the picker is already visible.
            view.open(&file, None, window, cx).unwrap();
        });
        test_cx.run_until_parked();
        view.update_in(test_cx, |view, window, cx| {
            assert_eq!(view.file_matches.len(), 1);
            view.close_tab(&file.canonicalize().unwrap(), window, cx);
        });
        test_cx.run_until_parked();
        view.read_with(test_cx, |view, _| {
            assert!(view.tabs.is_empty());
            assert!(view.file_matches.is_empty());
            assert!(view.pending_open.is_none());
            assert_eq!(view.browser, BrowserMode::Buffers);
        });
        view.update_in(test_cx, |view, _, cx| {
            // A stale result arriving after close must never reopen the tab.
            view.file_matches.push(ProjectFile {
                path: file.canonicalize().unwrap(),
                label: "hello.txt".into(),
                ignored: false,
            });
            view.accept_file(cx);
            assert!(view.pending_open.is_none());
        });
        test_cx.run_until_parked();
        test_cx.simulate_keystrokes("escape");
        view.update_in(test_cx, |view, window, cx| {
            view.open_buffer_finder(window, cx);
            view.open_file_finder(window, cx);
        });
        test_cx.run_until_parked();
        view.read_with(test_cx, |view, _| {
            assert_eq!(view.browser, BrowserMode::Files);
            assert_eq!(view.file_matches.len(), 1);
            assert_eq!(view.file_matches[0].label, "hello.txt");
        });
    }

    fn settle_live_grep(cx: &mut gpui_kit::VisualTestContext) {
        cx.run_until_parked();
        cx.background_executor
            .advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        cx.update(|window, cx| window.render_frame(cx));
    }

    #[gpui_kit::test]
    fn tree_and_finder_include_gitignored_files(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(".gitignore"), "local.env\nbuild/\n").unwrap();
        fs::write(dir.path().join("local.env"), "TOKEN=dev\n").unwrap();
        fs::write(dir.path().join("visible.rs"), "fn visible() {}\n").unwrap();
        fs::create_dir(dir.path().join("build")).unwrap();
        fs::write(dir.path().join("build/generated.rs"), "fn generated() {}\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        test_cx.run_until_parked();
        view.read_with(test_cx, |view, _| {
            let ignored = |label: &str| {
                view.files
                    .iter()
                    .find(|file| file.label == label)
                    .is_some_and(|file| file.ignored)
            };
            assert!(ignored("local.env"));
            assert!(ignored("build/generated.rs"));
            assert!(!ignored("visible.rs"));
            let rows = tree_rows(&view.files, &view.expanded_dirs, &view.tree_limits);
            assert!(rows.iter().any(|row| row.key == "local.env" && row.ignored));
            assert!(rows.iter().any(|row| row.key == "build"));
        });
        test_cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(window.find("native-tree-file-local.env").visible());
        });
        view.update_in(test_cx, |view, window, cx| {
            view.open_file_finder(window, cx)
        });
        test_cx.run_until_parked();
        test_cx.simulate_keystrokes("l o c a l");
        test_cx.run_until_parked();
        view.read_with(test_cx, |view, _| {
            assert!(
                view.file_matches
                    .iter()
                    .any(|file| file.label == "local.env"),
                "ignored files stay findable"
            );
        });
    }

    #[gpui_kit::test]
    fn live_grep_keeps_alphabetical_priority_when_tree_is_folder_first(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("zfolder")).unwrap();
        fs::write(dir.path().join("a.txt"), "needle\n").unwrap();
        fs::write(dir.path().join("zfolder/child.txt"), "needle\n".repeat(201)).unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        test_cx.run_until_parked();
        view.update_in(test_cx, |view, window, cx| {
            assert_eq!(view.files[0].label, "zfolder/child.txt");
            view.open_live_grep(window, cx);
        });
        test_cx.update(|window, cx| window.render_frame(cx));
        test_cx.simulate_keystrokes("n e e d l e");
        settle_live_grep(test_cx);
        view.read_with(test_cx, |view, _| {
            assert!(view.search_truncated);
            assert_eq!(view.search_results.len(), 200);
            assert_eq!(view.search_results[0].label, "a.txt");
            assert_eq!(view.search_results[1].label, "zfolder/child.txt");
        });
    }

    #[gpui_kit::test]
    fn live_grep_updates_on_typing_previews_and_opens_the_matching_line(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        fs::write(
            &file,
            format!(
                "{}let needle = 1;\nlet NEEDLE = 2;\n",
                "// context\n".repeat(350)
            ),
        )
        .unwrap();
        fs::write(dir.path().join("b.rs"), "// needle\n").unwrap();
        fs::write(dir.path().join(".gitignore"), "ignored.rs\n").unwrap();
        fs::write(dir.path().join("ignored.rs"), "needle\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        test_cx.run_until_parked();
        view.update_in(test_cx, |view, window, cx| {
            view.browser = BrowserMode::Closed;
            view.open_live_grep(window, cx);
        });
        test_cx.update(|window, cx| window.render_frame(cx));
        test_cx.simulate_keystrokes("n e e d l e");
        settle_live_grep(test_cx);
        view.read_with(test_cx, |view, cx| {
            assert_eq!(view.browser, BrowserMode::Text);
            assert_eq!(view.search_results.len(), 3);
            assert_eq!(view.search_results[0].line, 351);
            assert_eq!(view.preview_first_line, 331);
            assert!(
                view.preview_editor
                    .read(cx)
                    .value()
                    .contains("let needle = 1;")
            );
            let preview = view.preview_editor.read(cx);
            assert_eq!(&preview.value()[preview.selected_range()], "needle");
            let search = preview.search_session();
            assert!(search.is_active());
            assert!(
                !search.open,
                "preview highlighting must not open a second search panel"
            );
            assert_eq!(search.matcher.len(), 2);
        });
        test_cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(window.find("native-finder-close").visible());
            assert!(window.find("native-search-0").visible());
        });
        test_cx.simulate_keystrokes("down ctrl-n ctrl-p");
        test_cx.run_until_parked();
        view.read_with(test_cx, |view, cx| {
            assert_eq!(view.file_selection, 1);
            let preview = view.preview_editor.read(cx);
            assert_eq!(&preview.value()[preview.selected_range()], "NEEDLE");
            assert_eq!(view.text_query.read(cx).value().as_ref(), "needle");
        });
        test_cx.simulate_keystrokes("enter");
        test_cx.update(|window, cx| window.render_frame(cx));
        view.read_with(test_cx, |view, cx| {
            assert_eq!(
                view.path.as_deref(),
                Some(file.canonicalize().unwrap().as_path())
            );
            assert_eq!(
                view.editor.read(cx).cursor_position(),
                Position::new(351, 0)
            );
            assert_eq!(view.browser, BrowserMode::Closed);
        });
        view.update_in(test_cx, |view, window, cx| {
            view.open_file_finder(window, cx)
        });
        test_cx.run_until_parked();
        test_cx.update(|window, cx| window.render_frame(cx));
        view.read_with(test_cx, |view, cx| {
            assert!(
                !view.preview_editor.read(cx).search_session().is_active(),
                "file previews must clear grep word highlights"
            );
        });
    }

    #[gpui_kit::test]
    fn live_grep_cancels_old_queries_refreshes_and_restores_previous_view(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.txt"), "old\nnew\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        test_cx.run_until_parked();
        view.update_in(test_cx, |view, window, cx| {
            view.open_file_finder(window, cx);
            view.open_live_grep(window, cx);
        });
        test_cx.run_until_parked();
        test_cx.update(|window, cx| window.render_frame(cx));
        test_cx.simulate_keystrokes("o l d");
        test_cx.run_until_parked();
        test_cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-a n e w"
        } else {
            "ctrl-a n e w"
        });
        settle_live_grep(test_cx);
        view.read_with(test_cx, |view, _| {
            assert_eq!(view.search_results.len(), 1);
            assert_eq!(view.search_results[0].line, 2);
            assert!(!view.file_searching);
        });
        fs::write(dir.path().join("b.txt"), "new\n").unwrap();
        test_cx.update(|window, cx| window.click("native-finder-refresh", cx));
        settle_live_grep(test_cx);
        view.read_with(test_cx, |view, _| assert_eq!(view.search_results.len(), 2));
        test_cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-a backspace"
        } else {
            "ctrl-a backspace"
        });
        settle_live_grep(test_cx);
        view.read_with(test_cx, |view, cx| {
            assert!(!view.preview_editor.read(cx).search_session().is_active())
        });
        test_cx.simulate_keystrokes("enter");
        view.read_with(test_cx, |view, _| {
            assert!(view.search_results.is_empty());
            assert_eq!(view.browser, BrowserMode::Text);
            assert!(view.path.is_none());
        });
        test_cx.simulate_keystrokes("o l d");
        test_cx.run_until_parked();
        test_cx.simulate_keystrokes("escape");
        settle_live_grep(test_cx);
        view.read_with(test_cx, |view, _| {
            assert_eq!(view.browser, BrowserMode::Tree);
            assert!(view.search_results.is_empty());
            assert!(view.preview_text.is_none());
        });
        test_cx.update(|window, cx| window.render_frame(cx));
        assert!(test_cx.debug_bounds("native-file-finder").is_none());
    }

    #[gpui_kit::test]
    fn file_finder_keyboard_selection_preview_and_escape(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        for index in 0..80 {
            fs::write(
                dir.path().join(format!("file-{index:03}.rs")),
                format!("fn file_{index}() {{}}\n"),
            )
            .unwrap();
        }
        let (view, test_cx) = test_editor(cx, dir.path());
        test_cx.run_until_parked();
        view.update_in(test_cx, |view, window, cx| {
            view.browser = BrowserMode::Closed;
            view.open_file_finder(window, cx);
        });
        test_cx.run_until_parked();
        test_cx.update(|window, cx| window.render_frame(cx));
        test_cx.simulate_keystrokes("down ctrl-n ctrl-p");
        test_cx.run_until_parked();
        view.read_with(test_cx, |view, cx| {
            assert_eq!(view.file_selection, 1);
            assert_eq!(
                view.preview_editor.read(cx).value().as_ref(),
                "fn file_1() {}\n"
            );
        });
        for _ in 0..40 {
            test_cx.simulate_keystrokes("down");
        }
        test_cx.run_until_parked();
        test_cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(window.find("native-file-41").visible());
        });
        test_cx.simulate_keystrokes("escape");
        view.read_with(test_cx, |view, _| {
            assert_eq!(view.browser, BrowserMode::Closed);
            assert!(view.path.is_none());
        });
        view.update_in(test_cx, |view, window, cx| {
            view.open_file_finder(window, cx)
        });
        test_cx.run_until_parked();
        test_cx.simulate_keystrokes("down enter");
        test_cx.update(|window, cx| window.render_frame(cx));
        view.read_with(test_cx, |view, _| {
            assert_eq!(
                view.path.as_deref(),
                Some(
                    dir.path()
                        .join("file-001.rs")
                        .canonicalize()
                        .unwrap()
                        .as_path()
                )
            );
        });
    }

    #[gpui_kit::test]
    fn editor_layout_keeps_chrome_compact_and_code_fills_remaining_height(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("hello.txt");
        fs::write(&file, "hello\nworld\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.open(&file, None, window, cx).unwrap();
                view.browser = BrowserMode::Tree;
                cx.notify();
            })
            .unwrap();
        test_cx.update(|window, cx| window.render_frame(cx));
        let toolbar = test_cx.debug_bounds("native-toolbar").unwrap();
        let tabs = test_cx.debug_bounds("native-tab-strip").unwrap();
        let sidebar = test_cx.debug_bounds("native-sidebar").unwrap();
        let code = test_cx.debug_bounds("native-code-pane").unwrap();
        assert_eq!(toolbar.size.height, px(44.));
        assert_eq!(tabs.size.height, px(43.));
        assert_eq!(tabs.top(), toolbar.top());
        assert_eq!(code.top(), toolbar.bottom());
        assert_eq!(toolbar.top(), sidebar.top());
        assert_eq!(code.bottom() + px(24.), sidebar.bottom());
        assert_eq!(sidebar.size.width, px(SIDEBAR_DEFAULT_WIDTH));
        assert_eq!(
            code.left(),
            sidebar.right() + px(SIDEBAR_RESIZER_WIDTH),
            "the resizer sits between the sidebar and code"
        );
        assert!(
            code.size.height > px(300.),
            "code pane must fill the window"
        );
    }

    #[gpui_kit::test]
    fn editor_sidebar_can_be_widened_by_dragging_its_edge(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let (_, test_cx) = test_editor(cx, dir.path());
        test_cx.update(|window, cx| window.render_frame(cx));
        let before = test_cx.debug_bounds("native-sidebar").unwrap();
        let handle = test_cx.debug_bounds("native-sidebar-resizer").unwrap();
        let from = handle.center();
        let to = gpui_kit::point(from.x + px(80.), from.y);
        test_cx.update(|window, cx| window.drag(from, to, cx));
        test_cx.update(|window, cx| window.render_frame(cx));
        let after = test_cx.debug_bounds("native-sidebar").unwrap();
        assert!(
            after.size.width > before.size.width + px(60.),
            "dragging the edge must widen the sidebar: {before:?} -> {after:?}"
        );
        assert!(
            after.size.width <= px(SIDEBAR_MAX_WIDTH),
            "the sidebar must respect its maximum width"
        );
    }

    #[gpui_kit::test]
    fn disk_comparison_clears_when_switching_tabs(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first.txt");
        let second = dir.path().join("second.txt");
        fs::write(&first, "first\n").unwrap();
        fs::write(&second, "second\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.open(&first, None, window, cx).unwrap();
                view.compare_with_disk(cx);
                assert!(view.disk_comparison.is_some());
                view.open(&second, None, window, cx).unwrap();
                assert!(view.disk_comparison.is_none());
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn dirty_tabs_keep_separate_buffers_and_close_requires_a_choice(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first.txt");
        let second = dir.path().join("second.txt");
        fs::write(&first, "first\n").unwrap();
        fs::write(&second, "second\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.open(&first, None, window, cx).unwrap();
                view.editor
                    .update(cx, |editor, cx| editor.set_value("draft\n", window, cx));
                view.dirty = true;
                assert!(view.dirty);
                view.open(&second, None, window, cx).unwrap();
                view.editor.update(cx, |editor, cx| {
                    editor.set_value("other draft\n", window, cx)
                });
                view.dirty = true;
                view.open(&first, None, window, cx).unwrap();
                assert_eq!(view.editor.read(cx).value().as_ref(), "draft\n");
                assert!(view.dirty);
                view.close_tab(&first.canonicalize().unwrap(), window, cx);
                assert!(view.close_pending.is_some());
                view.confirm_close(CloseChoice::Cancel, window, cx);
                assert_eq!(
                    view.path.as_deref(),
                    Some(first.canonicalize().unwrap().as_path())
                );
                view.close_tab(&first.canonicalize().unwrap(), window, cx);
                view.confirm_close(CloseChoice::Discard, window, cx);
                assert_eq!(view.editor.read(cx).value().as_ref(), "other draft\n");
                assert_eq!(fs::read_to_string(&first).unwrap(), "first\n");
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn save_shortcut_cmd_and_ctrl_save_the_active_file(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("hello.txt");
        fs::write(&file, "before\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.open(&file, None, window, cx).unwrap();
                view.editor
                    .update(cx, |editor, cx| editor.set_value("after cmd\n", window, cx));
                view.dirty = true;
            })
            .unwrap();
        test_cx.run_until_parked();
        test_cx.update(|window, cx| window.render_frame(cx));
        test_cx.simulate_keystrokes("cmd-s");
        test_cx.run_until_parked();
        view.read_with(test_cx, |view, _| assert!(!view.dirty));
        assert_eq!(fs::read_to_string(&file).unwrap(), "after cmd\n");
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.editor.update(cx, |editor, cx| {
                    editor.set_value("after ctrl\n", window, cx)
                });
                view.dirty = true;
            })
            .unwrap();
        test_cx.run_until_parked();
        test_cx.update(|window, cx| window.render_frame(cx));
        test_cx.simulate_keystrokes("ctrl-s");
        test_cx.run_until_parked();
        view.read_with(test_cx, |view, _| assert!(!view.dirty));
        assert_eq!(fs::read_to_string(&file).unwrap(), "after ctrl\n");
    }

    #[gpui_kit::test]
    fn find_shortcut_opens_the_editor_search_from_the_sidebar(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        cx.update(crate::bind_app_keys);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("hello.txt");
        fs::write(&file, "alpha beta alpha\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.open(&file, None, window, cx).unwrap();
                view.editor
                    .update(cx, |editor, cx| editor.set_selected_range(6..10, cx));
                // Opening a file from the sidebar leaves focus there; the find
                // shortcut must still find in the file that is open.
                view.sidebar_focus.focus(window, cx);
            })
            .unwrap();
        test_cx.run_until_parked();
        test_cx.update(|window, cx| window.render_frame(cx));
        test_cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-f"
        } else {
            "ctrl-f"
        });
        test_cx.run_until_parked();
        test_cx.update(|window, cx| window.render_frame(cx));
        assert!(
            test_cx.debug_bounds("native-find").is_some(),
            "the find bar must float over the code pane"
        );
        view.read_with(test_cx, |view, cx| {
            assert!(view.find_open, "the find shortcut must open the bar");
            assert!(!view.find_replace_mode);
            assert_eq!(
                view.find_query.read(cx).value().as_ref(),
                "beta",
                "the find bar seeds from the editor selection"
            );
            let editor = view.editor.read(cx);
            assert!(
                !editor.search_session().open,
                "the in-flow gpui-kit search panel must not render"
            );
            assert!(editor.search_session().is_active());
            assert_eq!(editor.search_session().matcher.len(), 1);
        });

        // The bar owns focus, so typing replaces the seeded selection without
        // touching the document.
        test_cx.simulate_keystrokes("g a m m a");
        test_cx.run_until_parked();
        view.read_with(test_cx, |view, cx| {
            assert_eq!(view.find_query.read(cx).value().as_ref(), "gamma");
            assert!(
                view.editor.read(cx).search_session().matcher.is_empty(),
                "typing a new query must refresh the matches"
            );
            assert_eq!(view.editor.read(cx).value().as_ref(), "alpha beta alpha\n");
        });

        // `ctrl-f` is the user's habit on macOS too, and the built-in editor
        // never forwards keys to a pty, so both chords find in the file.
        view.update_in(test_cx, |view, window, cx| {
            view.editor
                .update(cx, |editor, cx| editor.focus(window, cx));
        });
        test_cx.run_until_parked();
        test_cx.update(|window, cx| window.render_frame(cx));
        test_cx.simulate_keystrokes("ctrl-f");
        test_cx.run_until_parked();
        view.read_with(test_cx, |view, cx| {
            assert!(view.find_open, "Ctrl-F must also open the find bar");
            assert_eq!(
                view.editor.read(cx).value().as_ref(),
                "alpha beta alpha\n",
                "the find shortcut must not insert its control character"
            );
            assert!(!view.editor.read(cx).search_session().open);
        });
    }

    #[gpui_kit::test]
    fn floating_find_bar_replaces_all_matches(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        cx.update(crate::bind_app_keys);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("hello.txt");
        fs::write(&file, "alpha beta alpha\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.open(&file, None, window, cx).unwrap();
                view.open_find(true, window, cx);
                view.find_query
                    .update(cx, |input, cx| input.set_value("alpha", window, cx));
                view.update_find_query("alpha".into(), cx);
                view.find_replacement
                    .update(cx, |input, cx| input.set_value("gamma", window, cx));
            })
            .unwrap();
        test_cx.run_until_parked();
        test_cx.update(|window, cx| window.render_frame(cx));
        assert!(test_cx.debug_bounds("native-find").is_some());
        view.read_with(test_cx, |view, cx| {
            assert!(view.find_replace_mode);
            assert_eq!(view.editor.read(cx).search_session().matcher.len(), 2);
        });
        test_cx.update(|window, cx| window.click("native-find-replace-all", cx));
        test_cx.run_until_parked();
        view.read_with(test_cx, |view, cx| {
            assert_eq!(
                view.editor.read(cx).value().as_ref(),
                "gamma beta gamma\n",
                "Replace All must rewrite every match"
            );
            assert!(view.dirty, "a replacement dirties the tab");
            assert_eq!(view.editor.read(cx).search_session().matcher.len(), 0);
        });

        // Escape closes the bar and restores editing focus.
        test_cx.update(|window, cx| window.render_frame(cx));
        test_cx.simulate_keystrokes("escape");
        test_cx.run_until_parked();
        view.read_with(test_cx, |view, cx| {
            assert!(!view.find_open);
            assert!(!view.editor.read(cx).search_session().is_active());
        });
    }

    #[gpui_kit::test]
    fn back_and_forward_restore_file_locations(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first.txt");
        let second = dir.path().join("second.txt");
        fs::write(&first, "one\ntwo\n").unwrap();
        fs::write(&second, "a\nb\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.open(&first, Some(2), window, cx).unwrap();
                view.open(&second, None, window, cx).unwrap();
                view.go_back(window, cx);
                assert_eq!(
                    view.path.as_deref(),
                    Some(first.canonicalize().unwrap().as_path())
                );
                assert_eq!(view.editor.read(cx).cursor_position().line, 1);
                view.go_forward(window, cx);
                assert_eq!(
                    view.path.as_deref(),
                    Some(second.canonicalize().unwrap().as_path())
                );
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn recovery_opens_a_draft_without_replacing_changed_disk(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let checkout = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let file = checkout.path().join("main.txt");
        fs::write(&file, "agent\n").unwrap();
        let journal_path = drafts::journal_path(data.path(), checkout.path());
        drafts::write(
            &journal_path,
            &Journal {
                root: checkout.path().to_owned(),
                drafts: vec![Draft {
                    path: file.clone(),
                    saved: "before\n".into(),
                    text: "human\n".into(),
                }],
            },
        )
        .unwrap();
        let (view, test_cx) =
            test_editor_with_data(cx, checkout.path(), Some(data.path().to_owned()));
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                assert_eq!(view.tabs.len(), 1);
                view.open(&file, None, window, cx).unwrap();
                assert_eq!(view.editor.read(cx).value().as_ref(), "human\n");
                assert!(view.conflict);
                assert_eq!(fs::read_to_string(&file).unwrap(), "agent\n");
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn crlf_content_survives_open_and_save(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("windows.txt");
        fs::write(&file, b"one\r\ntwo\r\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.open(&file, None, window, cx).unwrap();
                view.editor.update(cx, |editor, cx| {
                    editor.set_value("one\r\nchanged\r\n", window, cx)
                });
                view.dirty = true;
                view.save(window, cx);
                assert_eq!(fs::read(&file).unwrap(), b"one\r\nchanged\r\n");
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn typing_a_newline_keeps_crlf_style(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("windows.txt");
        fs::write(&file, b"one\r\ntwo\r\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.open(&file, None, window, cx).unwrap();
                view.editor.update(cx, |editor, cx| {
                    editor.set_cursor_position(Position::new(1, 3), window, cx)
                });
            })
            .unwrap();
        test_cx.update(|window, cx| window.input("\nnew", cx));
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                assert!(view.dirty);
                view.save(window, cx);
            })
            .unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"one\r\ntwo\r\nnew\r\n");
    }

    /// Non-Rust files never start a session and expose no providers. Runs
    /// identically with or without rust-analyzer installed.
    #[gpui_kit::test]
    fn non_rust_open_leaves_language_features_off(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notes.txt");
        std::fs::write(&file, "hello\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.open(&file, None, window, cx)
            })
            .unwrap()
            .unwrap();
        view.downgrade()
            .update_in(test_cx, |view, _, cx| {
                assert!(view.lsp.is_none());
                let lsp = view.editor.read(cx).lsp();
                assert!(lsp.hover_provider.is_none());
                assert!(lsp.completion_provider.is_none());
                assert!(lsp.definition_provider.is_none());
            })
            .unwrap();
    }

    /// Opening a Rust file keeps session and providers consistent however
    /// discovery resolves: either both exist or neither does. Discovery
    /// itself is environment-dependent (covered by the live integration
    /// test); this pins the glue invariant.
    #[gpui_kit::test]
    fn rust_open_keeps_session_and_providers_consistent(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("main.rs");
        std::fs::write(&file, "fn main() {}\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.open(&file, None, window, cx)
            })
            .unwrap()
            .unwrap();
        view.downgrade()
            .update_in(test_cx, |view, _, cx| {
                let lsp = view.editor.read(cx).lsp();
                let providers = lsp.hover_provider.is_some()
                    || lsp.completion_provider.is_some()
                    || lsp.definition_provider.is_some();
                assert_eq!(
                    view.lsp.is_some(),
                    providers,
                    "session and providers must agree"
                );
                assert_eq!(view.editor.read(cx).value().as_ref(), "fn main() {}\n");
            })
            .unwrap();
    }

    /// A stub-backed session applies diagnostics and restores the jump
    /// origin, exercising the same wiring `restart_lsp` installs without
    /// the environment-dependent discovery step.
    #[gpui_kit::test]
    fn workspace_lsp_reuses_server_and_closes_only_closed_tabs(cx: &mut gpui_kit::TestAppContext) {
        use crate::editor::lsp::transport::{Transport, test_util::stub_server};
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first.rs");
        let second = dir.path().join("second.rs");
        fs::write(&first, "fn first() {}\n").unwrap();
        fs::write(&second, "fn second() {}\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        let (reader, writer) = stub_server();
        let (transport, messages) = Transport::new(reader, writer);
        let (tx, _) = async_channel::unbounded();
        let client = Client::handshake(transport, dir.path(), messages, tx).unwrap();
        let first_uri = file_uri(&first.canonicalize().unwrap()).unwrap();
        let second_uri = file_uri(&second.canonicalize().unwrap()).unwrap();
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.open(&first, None, window, cx).unwrap();
                assert!(!view.lsp_trusted && view.language_servers.slots.is_empty());
                view.lsp_trusted = true;
                let key = Manager::key(
                    ServerId::Rust,
                    &view.canonical_root.join("main.rs"),
                    &view.canonical_root,
                    &Default::default(),
                );
                view.language_servers.start(key.clone(), Default::default());
                let slot = view.language_servers.slots.get_mut(&key).unwrap();
                slot.client = Some(client.clone());
                slot.starting = false;
                view.open(&first, None, window, cx).unwrap();
                view.open(&second, None, window, cx).unwrap();
                assert!(Arc::ptr_eq(&view.lsp.as_ref().unwrap().client, &client));
                let completion = lsp_types::CompletionItem {
                    label: "file_loader".into(),
                    ..Default::default()
                };
                let lsp = view.editor.read(cx).lsp();
                assert_eq!(
                    (lsp.completion_highlighter())("fl", &completion),
                    vec![0..1, 2..3],
                    "attached sessions highlight non-contiguous label matches"
                );
                assert!(client.doc_version(first_uri.as_str()) > 0);
                let version = client.doc_version(first_uri.as_str());
                view.open(&first, None, window, cx).unwrap();
                assert_eq!(client.doc_version(first_uri.as_str()), version);
                view.finish_close(&second.canonicalize().unwrap(), window, cx);
                assert_eq!(client.doc_version(second_uri.as_str()), 0);
                assert!(client.doc_version(first_uri.as_str()) > 0);
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn queued_edits_sync_their_own_inactive_document_and_undo_redo_stay_in_sync(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::editor::lsp::transport::{Transport, test_util::stub_server_with_sync};
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first.rs");
        let second = dir.path().join("second.rs");
        fs::write(&first, "fn first() {}\n").unwrap();
        fs::write(&second, "fn second() {}\n").unwrap();
        let (reader, writer) = stub_server_with_sync(2);
        let (transport, messages) = Transport::new(reader, writer);
        let (tx, _) = async_channel::unbounded();
        let client = Client::handshake(transport, dir.path(), messages, tx).unwrap();
        let uri = file_uri(&first.canonicalize().unwrap()).unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        view.update_in(test_cx, |view, window, cx| {
            view.open(&first, None, window, cx).unwrap();
            view.lsp_trusted = true;
            let key = Manager::key(
                ServerId::Rust,
                &first,
                &view.canonical_root,
                &Default::default(),
            );
            view.language_servers.start(key.clone(), Default::default());
            let slot = view.language_servers.slots.get_mut(&key).unwrap();
            slot.client = Some(client.clone());
            slot.starting = false;
            view.open(&first, None, window, cx).unwrap();
            view.editor
                .update(cx, |editor, cx| editor.insert("🎉\n", window, cx));
            // The event is delivered after this update, when its editor is inactive.
            view.open(&second, None, window, cx).unwrap();
        });
        test_cx.run_until_parked();
        view.read_with(test_cx, |view, cx| {
            let doc = &view.inactive_documents[&first.canonicalize().unwrap()];
            assert!(doc.dirty);
            assert_eq!(
                client.synchronized_text(uri.as_str()),
                doc.editor.read(cx).value().to_string()
            );
        });
        view.update_in(test_cx, |view, window, cx| {
            use gpui_kit::EntityInputHandler as _;
            view.open(&first, None, window, cx).unwrap();
            view.editor.update(cx, |editor, cx| {
                editor.replace_and_mark_text_in_range(None, "n", None, window, cx);
                editor.replace_and_mark_text_in_range(None, "ni", None, window, cx);
                editor.replace_and_mark_text_in_range(None, "你", None, window, cx);
                // macOS confirms a candidate with insertText:, rather than
                // unmarkText; marked preedit intentionally emits no change.
                editor.replace_text_in_range(None, "你", window, cx);
            });
        });
        test_cx.run_until_parked();
        view.read_with(test_cx, |view, cx| {
            assert!(view.editor.read(cx).value().contains('你'));
            assert_eq!(
                client.synchronized_text(uri.as_str()),
                view.editor.read(cx).value().to_string()
            );
        });
        let committed =
            view.read_with(test_cx, |view, cx| view.editor.read(cx).value().to_string());
        for action in ["undo", "redo"] {
            test_cx.update(|window, cx| {
                if action == "undo" {
                    window.dispatch_action(Box::new(gpui_kit::component::input::Undo), cx);
                } else {
                    window.dispatch_action(Box::new(gpui_kit::component::input::Redo), cx);
                }
            });
            test_cx.run_until_parked();
            view.read_with(test_cx, |view, cx| {
                let text = view.editor.read(cx).value().to_string();
                if action == "undo" {
                    assert_ne!(text, committed);
                } else {
                    assert_eq!(text, committed);
                }
                assert_eq!(client.synchronized_text(uri.as_str()), text)
            });
        }
    }

    #[gpui_kit::test]
    fn mixed_language_roots_keep_clients_and_drafts_independent(cx: &mut gpui_kit::TestAppContext) {
        use crate::editor::lsp::transport::{Transport, test_util::stub_server};
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        for folder in ["a", "b", "go"] {
            fs::create_dir(dir.path().join(folder)).unwrap();
        }
        for folder in ["a", "b"] {
            fs::write(
                dir.path().join(folder).join("Cargo.toml"),
                format!("[package]\nname='{folder}'\nversion='0.1.0'\n"),
            )
            .unwrap();
            fs::write(dir.path().join(folder).join("main.rs"), "fn main() {}\n").unwrap();
        }
        fs::write(
            dir.path().join("go/go.mod"),
            "module example.test/fixture\ngo 1.23\n",
        )
        .unwrap();
        fs::write(dir.path().join("go/main.go"), "package main\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                let mut clients = vec![];
                for (relative, server) in [
                    ("a/main.rs", ServerId::Rust),
                    ("b/main.rs", ServerId::Rust),
                    ("go/main.go", ServerId::Go),
                ] {
                    let path = view.canonical_root.join(relative);
                    let key =
                        Manager::key(server, &path, &view.canonical_root, &Default::default());
                    let (reader, writer) = stub_server();
                    let (transport, messages) = Transport::new(reader, writer);
                    let (tx, _) = async_channel::unbounded();
                    let client = Client::handshake(transport, &key.root, messages, tx).unwrap();
                    view.language_servers.start(key.clone(), Default::default());
                    let slot = view.language_servers.slots.get_mut(&key).unwrap();
                    slot.starting = false;
                    slot.client = Some(client.clone());
                    clients.push((path, key, client));
                }
                view.lsp_trusted = true;
                for (path, _, client) in &clients {
                    view.open(path, None, window, cx).unwrap();
                    assert!(Arc::ptr_eq(&view.lsp.as_ref().unwrap().client, client));
                    view.editor.update(cx, |editor, cx| {
                        editor.set_value("unsaved draft", window, cx)
                    });
                }
                assert_eq!(view.language_servers.slots.len(), 3);
                view.language_servers.slots.remove(&clients[1].1);
                view.open(&clients[0].0, None, window, cx).unwrap();
                assert_eq!(view.editor.read(cx).value().as_ref(), "unsaved draft");
                assert!(Arc::ptr_eq(
                    &view.lsp.as_ref().unwrap().client,
                    &clients[0].2
                ));
                view.open(&clients[2].0, None, window, cx).unwrap();
                assert_eq!(view.editor.read(cx).value().as_ref(), "unsaved draft");
                assert!(Arc::ptr_eq(
                    &view.lsp.as_ref().unwrap().client,
                    &clients[2].2
                ));
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn same_file_definition_preserves_back_history(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("main.rs");
        fs::write(&file, "fn one() {}\nfn two() {}\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.open(&file, Some(1), window, cx).unwrap();
                view.pending_open = Some((file.clone(), None));
                view.pending_lsp_position = Some(lsp_types::Position::new(1, 3));
                cx.notify();
            })
            .unwrap();
        test_cx.update(|window, cx| window.render_frame(cx));
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                assert_eq!(view.editor.read(cx).cursor_position(), Position::new(1, 3));
                view.go_back(window, cx);
                assert_eq!(view.editor.read(cx).cursor_position(), Position::new(0, 0));
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn stub_session_applies_diagnostics_and_goes_back(cx: &mut gpui_kit::TestAppContext) {
        use crate::editor::lsp::transport::{Transport, test_util::stub_server};

        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("main.rs");
        std::fs::write(&file, "fn main() {}\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());

        let (reader, writer) = stub_server();
        let (transport, messages) = Transport::new(reader, writer);
        let (diagnostics_tx, _diagnostics_rx) = async_channel::unbounded();
        let client = Client::handshake(transport, dir.path(), messages, diagnostics_tx).unwrap();
        // `open` canonicalizes (e.g. /var → /private/var on macOS), and the
        // session keeps only the canonical URI: build the stub session from
        // the same path the editor will compute, or the URIs never match.
        let canonical = file.canonicalize().unwrap();
        let uri = file_uri(&canonical).unwrap();
        client.did_open(&uri, "rust", "fn main() {}\n").unwrap();

        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.lsp_trusted = true;
                let key = Manager::key(
                    ServerId::Rust,
                    &view.canonical_root.join("main.rs"),
                    &view.canonical_root,
                    &Default::default(),
                );
                view.language_servers.start(key.clone(), Default::default());
                let slot = view.language_servers.slots.get_mut(&key).unwrap();
                slot.client = Some(client.clone());
                slot.starting = false;
                view.lsp = Some(LspSession {
                    client: Arc::clone(&client),
                    uri: uri.to_string(),
                });
                let providers = LspProviders::new(Arc::clone(&client), uri.clone());
                view.editor.update(cx, |editor, _| {
                    let lsp = editor.lsp_mut();
                    lsp.hover_provider = Some(providers.clone());
                    lsp.definition_provider = Some(providers.clone());
                });
                view.open(&file, None, window, cx).unwrap();
                // The same document keeps its session instead of respawning.
                assert!(view.lsp.is_some());
                // Diagnostics for the current version apply into the editor
                // set. (The open's own buffer fill already pushed version 2,
                // so the version-1 event is stale by design — that is the
                // next assertion's probe.)
                view.apply_diagnostics(
                    &DiagnosticEvent {
                        uri: uri.to_string(),
                        version: Some(client.doc_version(uri.as_str())),
                        diagnostics: vec![lsp_types::Diagnostic {
                            range: lsp_types::Range {
                                start: lsp_types::Position::new(0, 0),
                                end: lsp_types::Position::new(0, 2),
                            },
                            severity: Some(lsp_types::DiagnosticSeverity::ERROR),
                            message: "stub diagnostic".to_owned(),
                            ..Default::default()
                        }],
                    },
                    cx,
                );
                let count = view.editor.update(cx, |editor, _| {
                    editor.diagnostics_mut().map(|set| set.len())
                });
                // Stale diagnostics (older than the current version) are ignored.
                view.apply_diagnostics(
                    &DiagnosticEvent {
                        uri: uri.to_string(),
                        version: Some(0),
                        diagnostics: vec![],
                    },
                    cx,
                );
                assert!(count.is_some_and(|count| count > 0));
                // A recorded jump origin restores the cursor.
                view.jump_back
                    .borrow_mut()
                    .push(gpui_kit::component::input::Position::new(0, 0));
                view.editor.update(cx, |editor, cx| {
                    editor.set_cursor_position(
                        gpui_kit::component::input::Position::new(0, 11),
                        window,
                        cx,
                    );
                });
                view.go_back(window, cx);
                let cursor = view.editor.read(cx).cursor_position();
                assert_eq!(cursor, gpui_kit::component::input::Position::new(0, 0));
                assert!(!view.has_jump_history());
            })
            .unwrap();
    }

    /// Switching files drops jump origins recorded in the previous
    /// document; they would restore meaningless offsets otherwise.
    #[gpui_kit::test]
    fn file_switch_adds_history_without_moving_local_origins(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("a.txt");
        let second = dir.path().join("b.txt");
        std::fs::write(&first, "aaa\n").unwrap();
        std::fs::write(&second, "bbb\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.open(&first, None, window, cx).unwrap();
                view.jump_back
                    .borrow_mut()
                    .push(gpui_kit::component::input::Position::new(0, 1));
                view.open(&second, None, window, cx).unwrap();
                assert!(view.jump_back.borrow().is_empty());
                assert!(view.has_jump_history());
            })
            .unwrap();
    }

    /// A clean buffer follows the disk; a dirty buffer keeps its draft and
    /// reports the conflict until the user explicitly reloads.
    #[gpui_kit::test]
    fn external_change_reloads_clean_buffer_and_conflicts_with_dirty_buffer(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notes.txt");
        std::fs::write(&file, "before\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.open(&file, None, window, cx).unwrap();
            })
            .unwrap();

        std::fs::write(&file, "agent edit\n").unwrap();
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.check_disk(window, cx);
                assert_eq!(view.editor.read(cx).value().as_ref(), "agent edit\n");
                assert!(!view.dirty);
                assert!(!view.conflict);
                assert!(
                    view.disk_notice
                        .as_deref()
                        .is_some_and(|notice| notice.contains("Reloaded")),
                    "expected a reload notice, got {:?}",
                    view.disk_notice
                );
            })
            .unwrap();

        // Type into the loaded document: the buffer becomes dirty through
        // the same change event as real typing. Rendering requires a window
        // step outside the view update.
        test_cx.update(|window, cx| window.input("draft ", cx));
        view.read_with(test_cx, |view, _| assert!(view.dirty));

        std::fs::write(&file, "agent edit 2\n").unwrap();
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.check_disk(window, cx);
                assert!(view.dirty);
                assert!(view.conflict);
                assert!(
                    view.editor.read(cx).value().contains("agent edit"),
                    "the buffer must keep the human draft"
                );

                // The explicit action drops the draft for the disk version.
                view.reload_from_disk(window, cx);
                assert_eq!(view.editor.read(cx).value().as_ref(), "agent edit 2\n");
                assert!(!view.dirty);
                assert!(!view.conflict);
            })
            .unwrap();
    }

    /// When the external writer produces exactly the open draft, the draft
    /// is already on disk and the editor can mark it saved.
    #[gpui_kit::test]
    fn external_write_matching_the_draft_is_adopted(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notes.txt");
        std::fs::write(&file, "before\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.open(&file, None, window, cx).unwrap();
            })
            .unwrap();
        test_cx.update(|window, cx| window.input("draft ", cx));
        view.read_with(test_cx, |view, _| assert!(view.dirty));
        let buffer = view.read_with(test_cx, |view, cx| view.editor.read(cx).value().to_string());
        std::fs::write(&file, &buffer).unwrap();
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.check_disk(window, cx);
                assert!(!view.dirty);
                assert!(!view.conflict);
                assert_eq!(view.saved.as_deref(), Some(buffer.as_str()));
            })
            .unwrap();
    }

    /// A conflict clears itself when the disk returns to the saved content,
    /// without touching the unsaved draft.
    #[gpui_kit::test]
    fn conflict_clears_when_disk_reverts_to_saved_content(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notes.txt");
        std::fs::write(&file, "before\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.open(&file, None, window, cx).unwrap();
            })
            .unwrap();
        test_cx.update(|window, cx| window.input("draft ", cx));
        view.read_with(test_cx, |view, _| assert!(view.dirty));

        std::fs::write(&file, "agent\n").unwrap();
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.check_disk(window, cx);
                assert!(view.conflict);

                std::fs::write(&file, "before\n").unwrap();
                view.check_disk(window, cx);
                assert!(!view.conflict);
                assert!(view.dirty, "the human draft is untouched");
                assert!(view.editor.read(cx).value().contains("draft"));
            })
            .unwrap();
    }

    /// A failed save caused by a concurrent write surfaces the conflict
    /// banner itself, without waiting for a poll tick.
    #[gpui_kit::test]
    fn save_conflict_is_detected_without_a_poll(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notes.txt");
        std::fs::write(&file, "before\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.open(&file, None, window, cx).unwrap();
            })
            .unwrap();
        test_cx.update(|window, cx| window.input("draft ", cx));
        std::fs::write(&file, "agent\n").unwrap();
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                // No check_disk first: the failed save itself must detect.
                view.save(window, cx);
                assert!(view.error.is_some());
                assert!(view.conflict);
                assert!(view.dirty);
                assert!(view.editor.read(cx).value().contains("draft"));
            })
            .unwrap();
    }

    /// Discard means "return to the disk state": after a conflict it must
    /// pick up the external write, not restore the stale snapshot.
    #[gpui_kit::test]
    fn discard_returns_to_disk_after_conflict(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notes.txt");
        std::fs::write(&file, "before\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.open(&file, None, window, cx).unwrap();
            })
            .unwrap();
        test_cx.update(|window, cx| window.input("draft ", cx));
        std::fs::write(&file, "agent\n").unwrap();
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.check_disk(window, cx);
                assert!(view.conflict);

                view.discard(window, cx);
                assert_eq!(view.editor.read(cx).value().as_ref(), "agent\n");
                assert!(!view.dirty);
                assert!(!view.conflict);
            })
            .unwrap();
    }

    /// An edit whose result matches the disk bytes is adopted even when that
    /// disk content was already reported as a conflict.
    #[gpui_kit::test]
    fn editing_the_buffer_to_match_disk_is_adopted(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notes.txt");
        std::fs::write(&file, "before\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.open(&file, None, window, cx).unwrap();
            })
            .unwrap();
        test_cx.update(|window, cx| window.input("draft ", cx));
        std::fs::write(&file, "agent\n").unwrap();
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.check_disk(window, cx);
                assert!(view.conflict);
                // Model a user edit whose result equals the disk bytes.
                view.editor
                    .update(cx, |editor, cx| editor.set_value("agent\n", window, cx));
                view.dirty = true;

                view.check_disk(window, cx);
                assert!(!view.dirty);
                assert!(!view.conflict);
                assert_eq!(view.saved.as_deref(), Some("agent\n"));
            })
            .unwrap();
    }

    /// Reloading when the buffer already shows the disk bytes must still
    /// reconcile the saved/dirty bookkeeping (no `set_value` needed).
    #[gpui_kit::test]
    fn reload_when_buffer_matches_disk_reconciles_bookkeeping(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notes.txt");
        std::fs::write(&file, "before\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.open(&file, None, window, cx).unwrap();
            })
            .unwrap();
        test_cx.update(|window, cx| window.input("draft ", cx));
        std::fs::write(&file, "agent\n").unwrap();
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.check_disk(window, cx);
                assert!(view.conflict);
                // The buffer is edited to the disk bytes, but the change
                // handler's bookkeeping has not run yet.
                view.editor
                    .update(cx, |editor, cx| editor.set_value("agent\n", window, cx));
                view.dirty = true;

                view.reload_from_disk(window, cx);
                assert!(!view.dirty);
                assert!(!view.conflict);
                assert_eq!(view.saved.as_deref(), Some("agent\n"));
            })
            .unwrap();
    }

    /// An unreadable external change must not leave a conflict banner behind
    /// once the buffer has no unsaved changes of its own.
    #[gpui_kit::test]
    fn unreadable_change_clears_conflict_after_discard(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notes.txt");
        std::fs::write(&file, "before\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.open(&file, None, window, cx).unwrap();
            })
            .unwrap();
        test_cx.update(|window, cx| window.input("draft ", cx));
        std::fs::write(&file, b"binary\0bytes").unwrap();
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.check_disk(window, cx);
                assert!(view.conflict);

                // Discard returns to the saved buffer; the binary file still
                // cannot be loaded, but there is no unsaved draft anymore.
                view.discard(window, cx);
                assert!(!view.dirty);
                assert!(!view.conflict);
                assert!(
                    view.disk_notice
                        .as_deref()
                        .is_some_and(|notice| notice.contains("cannot be reloaded")),
                    "expected an unreadable notice, got {:?}",
                    view.disk_notice
                );
            })
            .unwrap();
    }

    /// Deleting the open file preserves the draft and leaves saving blocked;
    /// nothing is silently recreated.
    #[gpui_kit::test]
    fn deleted_file_keeps_the_draft_and_save_fails(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notes.txt");
        std::fs::write(&file, "before\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.open(&file, None, window, cx).unwrap();
            })
            .unwrap();
        test_cx.update(|window, cx| window.input("draft ", cx));
        view.read_with(test_cx, |view, _| assert!(view.dirty));

        std::fs::remove_file(&file).unwrap();
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.check_disk(window, cx);
                assert!(view.dirty);
                assert!(view.editor.read(cx).value().contains("draft"));
                assert!(
                    view.disk_notice
                        .as_deref()
                        .is_some_and(|notice| notice.contains("deleted")),
                    "expected a deletion notice, got {:?}",
                    view.disk_notice
                );

                view.save(window, cx);
                assert!(view.error.is_some());
                assert!(view.dirty);
                assert!(view.editor.read(cx).value().contains("draft"));
            })
            .unwrap();
    }

    /// The background poll performs the same check without manual calls.
    #[gpui_kit::test]
    fn disk_poll_reloads_clean_buffer(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notes.txt");
        std::fs::write(&file, "before\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        view.downgrade()
            .update_in(test_cx, |view, window, cx| {
                view.open(&file, None, window, cx).unwrap();
            })
            .unwrap();
        std::fs::write(&file, "agent\n").unwrap();
        test_cx
            .background_executor
            .advance_clock(DISK_POLL_INTERVAL * 2);
        test_cx.run_until_parked();
        view.read_with(test_cx, |view, cx| {
            assert_eq!(view.editor.read(cx).value().as_ref(), "agent\n");
            assert!(!view.dirty);
        });
    }

    #[gpui_kit::test]
    fn disk_poll_and_activation_reload_new_files_into_tree_and_finder(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let watched = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("existing.rs"), "fn existing() {}\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        test_cx.run_until_parked();
        view.update(test_cx, |view, cx| {
            view.file_changes = project::FileChanges::new(watched.path());
            assert!(view.file_changes.is_watching());
            view.file_changes.take_changed();
            let generation = view.index_generation;
            view.refresh_files_if_changed(cx);
            assert_eq!(
                view.index_generation, generation,
                "idle ticks do not rescan"
            );
        });
        fs::write(dir.path().join("created_by_agent.rs"), "fn agent() {}\n").unwrap();
        view.update(test_cx, |view, _| view.file_changes.mark_changed());
        test_cx
            .background_executor
            .advance_clock(DISK_POLL_INTERVAL);
        test_cx.run_until_parked();
        test_cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(
                window
                    .find("native-tree-file-created_by_agent.rs")
                    .visible()
            );
        });
        view.update_in(test_cx, |view, window, cx| {
            assert!(
                view.files
                    .iter()
                    .any(|file| file.label == "created_by_agent.rs")
            );
            view.open_file_finder(window, cx);
        });
        test_cx.run_until_parked();
        view.read_with(test_cx, |view, _| {
            assert!(
                view.file_matches
                    .iter()
                    .any(|file| file.label == "created_by_agent.rs")
            );
        });
        view.update_in(test_cx, |view, window, cx| {
            view.close_file_finder(window, cx);
        });

        fs::write(
            dir.path().join("created_in_terminal.rs"),
            "fn terminal() {}\n",
        )
        .unwrap();
        view.update_in(test_cx, |view, window, cx| {
            let generation = view.index_generation;
            view.activate(window, cx);
            assert_eq!(
                view.index_generation, generation,
                "idle tab activation must not force a full rescan"
            );
            view.file_changes.mark_changed();
            view.activate(window, cx);
        });
        test_cx.run_until_parked();
        test_cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(
                window
                    .find("native-tree-file-created_in_terminal.rs")
                    .visible()
            );
        });
    }

    #[test]
    fn file_deletion_rejects_non_checkout_files_and_git_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let outside_file = outside.path().join("keep.txt");
        fs::write(&outside_file, "keep").unwrap();
        assert!(remove_checkout_file(&root, &outside_file).is_err());
        assert!(remove_checkout_file(&root, &root).is_err());
        fs::create_dir(root.join("folder")).unwrap();
        assert!(remove_checkout_file(&root, &root.join("folder")).is_err());
        assert!(remove_checkout_file(&root, &root.join("folder/../keep.txt")).is_err());
        for (index, git_name) in [".git", ".GIT", ".git."].into_iter().enumerate() {
            let git_dir = root.join(format!("case-{index}")).join(git_name);
            fs::create_dir_all(&git_dir).unwrap();
            let metadata_file = git_dir.join("config");
            fs::write(&metadata_file, "keep").unwrap();
            assert!(remove_checkout_file(&root, &metadata_file).is_err());
            assert!(metadata_file.is_file());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let link = root.join("link.txt");
            symlink(&outside_file, &link).unwrap();
            assert!(remove_checkout_file(&root, &link).is_err());
            symlink(outside.path(), root.join("linked")).unwrap();
            assert!(remove_checkout_file(&root, &root.join("linked/keep.txt")).is_err());
            let inside = root.join("keep.txt");
            fs::write(&inside, "keep").unwrap();
            symlink(&inside, root.join("inside-link.txt")).unwrap();
            assert!(remove_checkout_file(&root, &root.join("inside-link.txt")).is_err());
            assert!(inside.is_file());
        }
        assert_eq!(fs::read_to_string(outside_file).unwrap(), "keep");
        let target = root.join("delete.bin");
        fs::write(&target, [0, 1, 2]).unwrap();
        remove_checkout_file(&root, &target).unwrap();
        assert!(!target.exists());
    }

    #[gpui_kit::test]
    fn file_deletion_confirmation_preserves_dirty_draft_until_confirmed(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        cx.update(crate::bind_app_keys);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("delete.txt");
        fs::write(&file, "saved\n").unwrap();
        let file = file.canonicalize().unwrap();
        let recovery = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (view, test_cx) = test_editor_with_data(cx, &root, Some(recovery.path().to_owned()));
        test_cx.run_until_parked();
        view.update_in(test_cx, |view, window, cx| {
            view.open(&file, None, window, cx).unwrap();
            view.editor
                .update(cx, |editor, cx| editor.set_value("draft\n", window, cx));
            view.dirty = true;
        });
        test_cx.run_until_parked();
        test_cx.update(|window, cx| {
            window.render_frame(cx);
            window.right_click("native-tree-file-delete.txt", cx);
        });
        test_cx.run_until_parked();
        test_cx.update(|window, cx| {
            window.press("down", cx);
            window.press("down", cx);
            window.press("down", cx);
            window.press("enter", cx);
            window.render_frame(cx);
        });
        test_cx.run_until_parked();
        test_cx.update(|window, cx| {
            assert!(window.find("confirm-delete-file").visible());
            window.click("cancel-delete-file", cx);
        });
        test_cx.run_until_parked();
        view.read_with(test_cx, |view, cx| {
            assert_eq!(view.path.as_ref(), Some(&file));
            assert!(view.dirty);
            assert_eq!(view.editor.read(cx).value().as_ref(), "draft\n");
            assert_eq!(view.draft_snapshot(cx).drafts.len(), 1);
        });
        assert_eq!(fs::read_to_string(&file).unwrap(), "saved\n");
        let stale_write = view.update_in(test_cx, |view, _, cx| {
            view.journal_if_changed(cx).unwrap().write().unwrap();
            let path = view.journal_path.clone().unwrap();
            assert_eq!(drafts::read(&path, &root).len(), 1);
            // Simulate a poll write queued before deletion, but run afterward.
            view.prepare_journal_write(path, view.draft_snapshot(cx))
        });
        view.update_in(test_cx, |view, window, cx| {
            view.open_delete_file_dialog(&file, window, cx);
        });
        test_cx.run_until_parked();
        test_cx.update(|window, cx| window.press("escape", cx));
        test_cx.run_until_parked();
        assert!(file.is_file());
        view.update_in(test_cx, |view, window, cx| {
            assert!(view.dirty);
            view.open_delete_file_dialog(&file, window, cx);
        });
        test_cx.run_until_parked();
        test_cx.update(|window, cx| {
            window.render_frame(cx);
            window.click("confirm-delete-file", cx);
        });
        test_cx.run_until_parked();
        assert!(!file.exists());
        stale_write.write().unwrap();
        view.read_with(test_cx, |view, cx| {
            assert!(view.path.is_none());
            assert!(view.tabs.is_empty());
            assert!(!view.dirty);
            assert!(view.inactive_documents.is_empty());
            assert!(view.files.iter().all(|entry| entry.path != file));
            assert!(view.draft_snapshot(cx).drafts.is_empty());
            assert!(drafts::read(view.journal_path.as_ref().unwrap(), &root).is_empty());
        });
    }

    #[gpui_kit::test]
    fn file_deletion_cleans_inactive_buffers_and_preserves_buffers_on_failure(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("inactive.txt"), "inactive\n").unwrap();
        fs::write(dir.path().join("active.txt"), "active\n").unwrap();
        let inactive = dir.path().join("inactive.txt").canonicalize().unwrap();
        let active = dir.path().join("active.txt").canonicalize().unwrap();
        let recovery = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (view, test_cx) = test_editor_with_data(cx, &root, Some(recovery.path().to_owned()));
        test_cx.run_until_parked();
        view.update_in(test_cx, |view, window, cx| {
            view.open(&inactive, None, window, cx).unwrap();
            view.editor.update(cx, |editor, cx| {
                editor.set_value("inactive draft\n", window, cx)
            });
            view.dirty = true;
        });
        test_cx.run_until_parked();
        view.update_in(test_cx, |view, window, cx| {
            view.open(&active, None, window, cx).unwrap();
            view.editor.update(cx, |editor, cx| {
                editor.set_value("active draft\n", window, cx)
            });
            view.dirty = true;
            view.created_files.insert(inactive.clone());
            view.close_pending = Some(inactive.clone());
            view.forward_locations.push(HistoryLocation {
                path: inactive.clone(),
                position: Position::new(0, 0),
            });
        });
        test_cx.run_until_parked();
        view.update_in(test_cx, |view, window, cx| {
            view.pending_open = Some((inactive.clone(), None));
            view.open_buffer_finder(window, cx);
            view.delete_file(&inactive, window, cx).unwrap();
        });
        test_cx.run_until_parked();
        assert!(!inactive.exists());
        view.read_with(test_cx, |view, cx| {
            assert_eq!(view.path.as_ref(), Some(&active));
            assert_eq!(view.tabs, vec![active.clone()]);
            assert!(view.dirty);
            assert_eq!(view.editor.read(cx).value().as_ref(), "active draft\n");
            assert!(!view.inactive_documents.contains_key(&inactive));
            assert!(!view.created_files.contains(&inactive));
            assert!(view.close_pending.is_none());
            assert!(view.pending_open.is_none());
            assert!(
                view.back_locations
                    .iter()
                    .all(|entry| entry.path != inactive)
            );
            assert!(
                view.forward_locations
                    .iter()
                    .all(|entry| entry.path != inactive)
            );
            assert!(view.files.iter().all(|entry| entry.path != inactive));
            assert!(view.file_matches.iter().all(|entry| entry.path != inactive));
            let drafts = view.draft_snapshot(cx).drafts;
            assert_eq!(drafts.len(), 1);
            assert_eq!(drafts[0].path, active);
            let recovered = drafts::read(view.journal_path.as_ref().unwrap(), &root);
            assert_eq!(recovered.len(), 1);
            assert_eq!(recovered[0].path, active);
        });
        // A stale menu target can become a directory before confirmation.
        fs::remove_file(&active).unwrap();
        fs::create_dir(&active).unwrap();
        view.update_in(test_cx, |view, window, cx| {
            assert!(view.delete_file(&active, window, cx).is_err());
            assert_eq!(view.path.as_ref(), Some(&active));
            assert!(view.dirty);
            assert_eq!(view.editor.read(cx).value().as_ref(), "active draft\n");
        });
        assert!(active.is_dir());
    }

    #[gpui_kit::test]
    fn file_deletion_flushes_recovery_even_when_matching_clean_snapshot_is_queued(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let file = root.join("delete.txt");
        fs::write(&file, "saved\n").unwrap();
        let recovery = tempfile::tempdir().unwrap();
        let (view, test_cx) = test_editor_with_data(cx, &root, Some(recovery.path().to_owned()));
        test_cx.run_until_parked();
        view.update_in(test_cx, |view, window, cx| {
            view.open(&file, None, window, cx).unwrap();
            view.editor
                .update(cx, |editor, cx| editor.set_value("draft\n", window, cx));
            view.dirty = true;
            view.persist_recovery_drafts(cx).unwrap();
            let path = view.journal_path.clone().unwrap();
            assert_eq!(drafts::read(&path, &root).len(), 1);
            view.discard(window, cx);
            let queued_clean_write = view.journal_if_changed(cx).unwrap();
            view.delete_file(&file, window, cx).unwrap();
            assert!(!file.exists());
            assert!(drafts::read(&path, &root).is_empty());
            queued_clean_write.write().unwrap();
            assert!(drafts::read(&path, &root).is_empty());
        });
    }

    #[gpui_kit::test]
    fn sidebar_context_menu_creates_and_opens_new_files(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        cx.update(crate::bind_app_keys);
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join(".git")).unwrap();
        fs::create_dir(dir.path().join("src")).unwrap();
        let existing = dir.path().join("src/existing.rs");
        fs::write(&existing, "fn existing() {}\n").unwrap();
        let (view, test_cx) = test_editor(cx, dir.path());
        test_cx.run_until_parked();
        test_cx.update(|window, cx| {
            window.render_frame(cx);
            window.right_click("native-sidebar", cx);
        });
        test_cx.run_until_parked();
        test_cx.update(|window, cx| {
            window.press("down", cx);
            window.press("enter", cx);
            window.render_frame(cx);
        });
        test_cx.run_until_parked();
        view.read_with(test_cx, |view, cx| {
            assert_eq!(view.new_file_query.read(cx).value().as_ref(), "");
        });
        test_cx.update(|window, cx| {
            window.input("root_note.txt", cx);
            window.press("enter", cx);
            window.render_frame(cx);
        });
        test_cx.run_until_parked();
        let root_note = dir.path().join("root_note.txt").canonicalize().unwrap();
        assert!(root_note.is_file());
        view.read_with(test_cx, |view, _| {
            assert_eq!(view.path.as_ref(), Some(&root_note));
            assert!(view.files.iter().any(|file| file.label == "root_note.txt"));
        });
        test_cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(window.find("native-tree-file-root_note.txt").visible());
            window.right_click("native-tree-dir-src", cx);
        });
        test_cx.run_until_parked();
        test_cx.update(|window, cx| {
            window.press("down", cx);
            window.press("enter", cx);
            window.render_frame(cx);
        });
        test_cx.run_until_parked();
        view.read_with(test_cx, |view, cx| {
            assert_eq!(view.new_file_query.read(cx).value().as_ref(), "src/");
        });
        test_cx.update(|window, cx| {
            window.input("nested/module.rs", cx);
            window.click("confirm-new-file", cx);
            window.render_frame(cx);
        });
        test_cx.run_until_parked();
        let nested_module = dir
            .path()
            .join("src/nested/module.rs")
            .canonicalize()
            .unwrap();
        assert!(nested_module.is_file());
        view.read_with(test_cx, |view, _| {
            assert_eq!(view.path.as_ref(), Some(&nested_module));
            assert!(view.expanded_dirs.contains("src"));
            assert!(view.expanded_dirs.contains("src/nested"));
        });
        test_cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(
                window
                    .find("native-tree-file-src/nested/module.rs")
                    .visible()
            );
            window.right_click("native-tree-file-src/existing.rs", cx);
        });
        test_cx.run_until_parked();
        test_cx.update(|window, cx| {
            window.press("down", cx);
            window.press("enter", cx);
            window.render_frame(cx);
        });
        test_cx.run_until_parked();
        view.read_with(test_cx, |view, cx| {
            assert_eq!(view.new_file_query.read(cx).value().as_ref(), "src/");
        });
        test_cx.update(|window, cx| {
            window.input("sibling.rs", cx);
            window.press("enter", cx);
            window.render_frame(cx);
        });
        test_cx.run_until_parked();
        let sibling = dir.path().join("src/sibling.rs").canonicalize().unwrap();
        assert!(sibling.is_file());
        view.read_with(test_cx, |view, _| {
            assert_eq!(view.path.as_ref(), Some(&sibling));
        });

        test_cx.update(|window, cx| {
            window.click("native-new-file", cx);
            window.render_frame(cx);
        });
        test_cx.run_until_parked();
        test_cx.update(|window, cx| {
            window.input("from_header.txt", cx);
            window.press("enter", cx);
            window.render_frame(cx);
        });
        test_cx.run_until_parked();
        assert!(dir.path().join("from_header.txt").is_file());

        fs::write(dir.path().join(".gitignore"), "*.ignored\n").unwrap();
        view.update_in(test_cx, |view, window, cx| {
            view.create_file("local.ignored", window, cx).unwrap();
        });
        test_cx.run_until_parked();
        test_cx.update(|window, cx| {
            window.render_frame(cx);
            assert!(window.find("native-tree-file-local.ignored").visible());
        });

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let outside = tempfile::tempdir().unwrap();
            symlink(outside.path(), dir.path().join("linked")).unwrap();
            view.update_in(test_cx, |view, window, cx| {
                assert!(view.create_file("linked/escape.txt", window, cx).is_err());
            });
            assert!(!outside.path().join("escape.txt").exists());
        }

        view.update_in(test_cx, |view, window, cx| {
            assert!(view.create_file("", window, cx).is_err());
            assert!(view.create_file("src/", window, cx).is_err());
            assert!(view.create_file("src/existing.rs", window, cx).is_err());
            assert!(view.create_file("../outside.txt", window, cx).is_err());
            assert!(view.create_file("/tmp/outside.txt", window, cx).is_err());
            assert!(view.create_file(".git/config", window, cx).is_err());
            assert!(view.create_file(".GIT/config", window, cx).is_err());
            assert!(view.create_file(".git./config", window, cx).is_err());
        });
        assert_eq!(fs::read_to_string(&existing).unwrap(), "fn existing() {}\n");
    }
}
