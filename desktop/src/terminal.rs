use std::{cell::RefCell, rc::Rc, time::Duration};

use devcroft_protocol::v1::{
    TerminalAttachInit, TerminalInput, TerminalResize, terminal_input::Payload as InputPayload,
    terminal_output::Payload as OutputPayload,
};
use libghostty_vt::{
    Terminal as GhosttyVt,
    color::Rgb,
    effect,
    grid_ref::GridRef,
    mode::Mode,
    point::{Coordinate, Point},
    screen::{CellContentTag, CellWide},
    style::{StyleColor, Underline},
};
use nsh_base::{
    TerminalApi, TerminalColor, TerminalCursor, TerminalEmulator, TerminalEmulatorEvent,
    TerminalEmulatorFactory, TerminalEvent, TerminalLine, TerminalModes, TerminalMouseTracking,
    TerminalPalette, TerminalRun, TerminalSize, TerminalStyle, terminal as base_terminal,
};
use nsh_core::{Color, platform::Lifecycle, prelude::*};
use tokio::sync::{mpsc, watch};
use tokio_stream::{StreamExt, wrappers::UnboundedReceiverStream};

/// Host-local `libghostty-vt` adapter implementing NSH's `TerminalEmulator`.
///
/// The desktop owns its own `libghostty-vt` state driven by raw PTY snapshots and byte
/// deltas from `devcroft-host`, keeping scrollback, cursor state, and ANSI styling
/// responsive locally.
pub struct GhosttyEmulator {
    term: GhosttyVt<'static>,
    cell_pixels: Box<dyn Fn() -> (u32, u32)>,
    cols: u16,
    rows: u16,
    cursor_blink: Option<Signal<bool>>,
    cursor_shown: Option<Signal<bool>>,
}

#[derive(Default)]
struct TerminalEvents(Vec<TerminalEmulatorEvent>);

impl effect::OnPtyWrite for TerminalEvents {
    fn on_pty_write(&mut self, _: &GhosttyVt<'_>, data: &[u8]) {
        self.0.push(TerminalEmulatorEvent::Reply(data.to_vec()));
    }
}

impl effect::OnBell for TerminalEvents {
    fn on_bell(&mut self, _: &GhosttyVt<'_>) {
        self.0.push(TerminalEmulatorEvent::Bell);
    }
}

impl effect::OnTitleChanged for TerminalEvents {
    fn on_title_changed(&mut self, term: &GhosttyVt<'_>) {
        if let Ok(title) = term.title() {
            self.0.push(TerminalEmulatorEvent::Title(
                String::from_utf8_lossy(title).into_owned(),
            ));
        }
    }
}

impl GhosttyEmulator {
    pub fn new(
        size: TerminalSize,
        scrollback: usize,
        cell_pixels: impl Fn() -> (u32, u32) + 'static,
    ) -> Result<Self, libghostty_vt::Error> {
        let cols = size.cols.max(1);
        let rows = size.rows.max(1);
        let mut term = GhosttyVt::new(cols, rows)?;
        let (width, height) = cell_pixels();
        term.resize(cols, rows, width, height)?;
        term.set_scrollback_max_lines(Some(scrollback))?;
        term.enable_default_cursor_blink(Some(true))?;
        term.register_effects(TerminalEvents::default())?
            .with_on_pty_write()?
            .with_on_bell()?
            .with_on_title_changed()?;

        Ok(Self {
            cell_pixels: Box::new(cell_pixels),
            term,
            cols,
            rows,
            cursor_blink: None,
            cursor_shown: None,
        })
    }

    fn cursor_blinks(&self) -> bool {
        self.term.is_cursor_visible().unwrap_or(true)
            && self.term.mode(Mode::CURSOR_BLINKING).unwrap_or(true)
    }
}

impl TerminalEmulator for GhosttyEmulator {
    fn feed(&mut self, bytes: &[u8]) {
        self.term.vt_write(bytes);
        if let Some(blink) = self.cursor_blink {
            blink.set(self.cursor_blinks());
        }
    }

    fn resize(&mut self, size: TerminalSize) {
        let cols = size.cols.max(1);
        let rows = size.rows.max(1);
        let (width, height) = (self.cell_pixels)();
        if let Err(error) = self.term.resize(cols, rows, width, height) {
            eprintln!("Could not resize Ghostty: {error}");
            return;
        }
        self.cols = cols;
        self.rows = rows;
    }

    fn line_count(&self) -> usize {
        self.term.total_rows().unwrap_or(self.rows as usize)
    }

    fn line(&self, index: usize) -> TerminalLine {
        let total = self.line_count();
        if index >= total {
            return TerminalLine::default();
        }
        let cols = self.term.cols().unwrap_or(self.cols);
        let mut cells: Vec<(String, TerminalStyle)> = Vec::with_capacity(cols as usize);
        let mut grapheme_buf = ['\0'; 16];

        for x in 0..cols {
            let Ok(grid_ref) = self
                .term
                .grid_ref(Point::Screen(Coordinate { x, y: index as u32 }))
            else {
                break;
            };
            let Ok(cell) = grid_ref.cell() else {
                continue;
            };
            if let Ok(CellWide::SpacerTail | CellWide::SpacerHead) = cell.wide() {
                continue;
            }

            let vt_style = grid_ref.style().unwrap_or_default();
            let mut style = TerminalStyle::default();
            style.fg = map_style_color(vt_style.fg_color);
            style.bg = match vt_style.bg_color {
                StyleColor::None => match cell.content_tag() {
                    Ok(CellContentTag::BgColorPalette) => cell
                        .bg_color_palette()
                        .ok()
                        .map(|idx| TerminalColor::Indexed(idx.0)),
                    Ok(CellContentTag::BgColorRgb) => cell
                        .bg_rgb_color()
                        .ok()
                        .map(|Rgb { r, g, b }| TerminalColor::Rgb(r, g, b)),
                    _ => None,
                },
                other => map_style_color(other),
            };
            style.bold = vt_style.bold;
            style.dim = vt_style.faint;
            style.italic = vt_style.italic;
            style.underline = vt_style.underline != Underline::None;
            style.strikethrough = vt_style.strikethrough;
            style.inverse = vt_style.inverse;
            style.hidden = vt_style.invisible;

            let text = read_cell_text(&grid_ref, &mut grapheme_buf);
            cells.push((text, style));
        }

        let default_style = TerminalStyle::default();
        let end = cells
            .iter()
            .rposition(|(ch, st)| ch != " " || *st != default_style)
            .map_or(0, |idx| idx + 1);

        let mut runs: Vec<TerminalRun> = Vec::new();
        for (ch, style) in cells.into_iter().take(end) {
            match runs.last_mut() {
                Some(last) if last.style == style => last.text.push_str(&ch),
                _ => runs.push(TerminalRun::new(ch, style)),
            }
        }
        TerminalLine::new(runs)
    }

    fn cursor(&self) -> Option<TerminalCursor> {
        if !self.term.is_cursor_visible().unwrap_or(true)
            || self.cursor_shown.is_some_and(|shown| !shown.get())
        {
            return None;
        }
        Some(self.cursor_position())
    }

    fn cursor_position(&self) -> TerminalCursor {
        let mut cursor = TerminalCursor::default();
        cursor.col = self.term.cursor_x().unwrap_or(0);
        cursor.row = self.term.cursor_y().unwrap_or(0);
        cursor
    }

    fn take_events(&mut self) -> Vec<TerminalEmulatorEvent> {
        std::mem::take(
            &mut self
                .term
                .effect_handler_mut::<TerminalEvents>()
                .expect("registered terminal effects")
                .0,
        )
    }

    fn modes(&self) -> TerminalModes {
        let mut modes = TerminalModes::default();
        modes.application_cursor = self.term.mode(Mode::DECCKM).unwrap_or(false);
        modes.bracketed_paste = self.term.mode(Mode::BRACKETED_PASTE).unwrap_or(false);
        // NSH encodes cell coordinates in SGR format only.
        if self.term.mode(Mode::SGR_MOUSE).unwrap_or(false)
            && !self.term.mode(Mode::SGR_PIXELS_MOUSE).unwrap_or(false)
        {
            modes.mouse_tracking = [
                (Mode::ANY_MOUSE, TerminalMouseTracking::Move),
                (Mode::BUTTON_MOUSE, TerminalMouseTracking::Drag),
                (Mode::NORMAL_MOUSE, TerminalMouseTracking::Press),
            ]
            .into_iter()
            .find_map(|(mode, tracking)| self.term.mode(mode).unwrap_or(false).then_some(tracking));
        }
        modes
    }
}

fn read_cell_text(grid_ref: &GridRef<'_>, buf: &mut [char; 16]) -> String {
    match grid_ref.graphemes(buf) {
        Ok(0) => " ".to_owned(),
        Ok(len) => buf[..len]
            .iter()
            .copied()
            .filter(|&c| c != '\0')
            .collect::<String>()
            .if_empty_space(),
        Err(libghostty_vt::Error::OutOfSpace { required }) => {
            let mut big = vec!['\0'; required];
            match grid_ref.graphemes(&mut big) {
                Ok(len) => big[..len]
                    .iter()
                    .copied()
                    .filter(|&c| c != '\0')
                    .collect::<String>()
                    .if_empty_space(),
                Err(_) => " ".to_owned(),
            }
        }
        Err(_) => " ".to_owned(),
    }
}

trait IfEmptySpace {
    fn if_empty_space(self) -> String;
}

impl IfEmptySpace for String {
    fn if_empty_space(self) -> String {
        if self.is_empty() {
            " ".to_owned()
        } else {
            self
        }
    }
}

fn map_style_color(color: StyleColor) -> Option<TerminalColor> {
    match color {
        StyleColor::None => None,
        StyleColor::Palette(idx) => Some(TerminalColor::Indexed(idx.0)),
        StyleColor::Rgb(Rgb { r, g, b }) => Some(TerminalColor::Rgb(r, g, b)),
    }
}

/// Buffers incomplete trailing UTF-8 bytes across PTY chunks so NSH's string-based
/// `TerminalApi::write` never splits multi-byte codepoints with replacement glyphs.
#[derive(Debug, Default)]
pub struct Utf8CarryBuffer {
    pending: Vec<u8>,
}

impl Utf8CarryBuffer {
    pub fn clear(&mut self) {
        self.pending.clear();
    }

    pub fn push(&mut self, chunk: &[u8]) -> String {
        if chunk.is_empty() && self.pending.is_empty() {
            return String::new();
        }
        self.pending.extend_from_slice(chunk);
        let mut out = String::new();

        loop {
            match std::str::from_utf8(&self.pending) {
                Ok(valid) => {
                    out.push_str(valid);
                    self.pending.clear();
                    break;
                }
                Err(err) => {
                    let valid_up_to = err.valid_up_to();
                    if valid_up_to > 0 {
                        let valid_str = std::str::from_utf8(&self.pending[..valid_up_to])
                            .expect("valid prefix");
                        out.push_str(valid_str);
                    }
                    match err.error_len() {
                        None => {
                            // Incomplete trailing sequence: keep remaining 1..=3 bytes for next chunk.
                            self.pending.drain(..valid_up_to);
                            break;
                        }
                        Some(bad_len) => {
                            out.push('\u{FFFD}');
                            self.pending.drain(..valid_up_to + bad_len);
                            if self.pending.is_empty() {
                                break;
                            }
                        }
                    }
                }
            }
        }
        out
    }
}

/// Tracks Neovim-style `Ctrl+\` (`0x1c`) → `Ctrl+n` (`0x0e`) / `n` escape sequences
/// directly on the terminal's native byte stream so no global keymap bindings ever
/// interfere with `nsh_base::Terminal` key handling (arrows, `Alt`, `Cmd`, `Ctrl+Q`, IME).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct TerminalEscapeState {
    pending: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum TerminalEscapeAction {
    /// Forward raw bytes to the attached PTY.
    Send(Vec<u8>),
    /// Withhold `Ctrl+\` (`0x1c`) while waiting for the next keystroke.
    WaitSecondKey,
    /// Complete `Ctrl+\ Ctrl+n` or `Ctrl+\ n` to exit TERMINAL mode.
    EscapeToNormal,
}

impl TerminalEscapeState {
    pub fn is_pending(&self) -> bool {
        self.pending
    }

    pub fn clear(&mut self) -> bool {
        std::mem::replace(&mut self.pending, false)
    }

    pub fn process(&mut self, enabled: bool, bytes: &[u8]) -> TerminalEscapeAction {
        if !enabled {
            self.pending = false;
            return TerminalEscapeAction::Send(bytes.to_vec());
        }
        if !self.pending {
            if bytes == b"\x1c" {
                self.pending = true;
                return TerminalEscapeAction::WaitSecondKey;
            }
            return TerminalEscapeAction::Send(bytes.to_vec());
        }

        self.pending = false;
        if bytes == b"\x0e" || bytes == b"n" {
            return TerminalEscapeAction::EscapeToNormal;
        }
        let mut out = Vec::with_capacity(1 + bytes.len());
        out.push(0x1c);
        out.extend_from_slice(bytes);
        TerminalEscapeAction::Send(out)
    }
}

/// Props of `GhosttyTerminal`.
#[derive(Clone, Copy, PartialEq, Props)]
pub struct GhosttyTerminalProps {
    /// Host PTY ID to attach over gRPC `AttachTerminal`.
    pub terminal_id: Prop<Option<SharedString>>,
    /// Forward live output to the session command transcript.
    #[prop(default = false)]
    pub report_output: Prop<bool>,
    /// Maximum scrollback lines kept in the local `libghostty-vt` instance.
    #[prop(default = 2000)]
    pub scrollback: Prop<u32>,
    /// Optional workspace theme overrides. Login terminals retain NSH defaults.
    pub palette: Prop<Option<TerminalPalette>>,
    /// Terminal font stack, with the app monospace family as the default.
    pub font_family: Prop<Option<SharedString>>,
    /// Font size in points.
    #[prop(default = Points(13.0))]
    pub font_size: Prop<Points>,
    /// Line height in points.
    #[prop(default = Points(18.0))]
    pub line_height: Prop<Points>,
    /// When true, intercept `Ctrl+\` followed by `Ctrl+n` / `n` on the native byte stream.
    #[prop(default = false)]
    pub neovim_escape: Prop<bool>,
}

/// Events emitted by `GhosttyTerminal`.
#[derive(Debug, Clone, PartialEq, Event)]
pub enum GhosttyTerminalEvent {
    /// Stream attachment status update (`connecting`, `attached`, `detached`, `exited`, or error).
    #[args(status)]
    StatusChange(SharedString),
    /// Live UTF-8 PTY output for command transcripts.
    #[args(text)]
    Output(SharedString),
    /// Host PTY exited with an exit status code.
    #[args(code)]
    Exit(i32),
    /// Emitted when `Ctrl+\` escape prefix state toggles while `neovim_escape` is enabled.
    #[args(pending)]
    EscapePendingChange(bool),
    /// Emitted when `Ctrl+\ Ctrl+n` or `Ctrl+\ n` completes.
    TerminalEscape,
}

/// Ref methods exposed on `<GhosttyTerminal ref={...} />`.
pub struct GhosttyTerminalApi {
    inner_ref: ComponentRef<nsh_base::Terminal>,
    input_tx: Rc<RefCell<Option<mpsc::UnboundedSender<TerminalInput>>>>,
    escape_state: Rc<RefCell<TerminalEscapeState>>,
    cx: Scope<GhosttyTerminalEvent>,
}

#[methods]
impl GhosttyTerminalApi {
    /// Focuses the underlying terminal input sink.
    pub fn focus(&self) {
        if let Some(api) = self.inner_ref.api::<TerminalApi>() {
            api.focus();
        }
    }

    /// Sends raw UTF-8 bytes directly to the attached host PTY.
    pub fn send_text(&self, text: String) -> bool {
        if let Some(tx) = self.input_tx.borrow().as_ref() {
            return tx
                .send(TerminalInput {
                    payload: Some(InputPayload::Data(text.into_bytes())),
                })
                .is_ok();
        }
        false
    }

    /// Flushes any pending withheld `Ctrl+\` (`0x1c`) prefix to the PTY and clears pending state.
    pub fn flush_escape_prefix(&self) -> bool {
        if !self.escape_state.borrow_mut().clear() {
            return false;
        }
        self.cx
            .emit(GhosttyTerminalEvent::EscapePendingChange(false));
        if let Some(tx) = self.input_tx.borrow().as_ref() {
            let _ = tx.send(TerminalInput {
                payload: Some(InputPayload::Data(vec![0x1c])),
            });
        }
        true
    }

    /// Returns the rendered plain text (scrollback + active screen).
    pub fn text(&self) -> String {
        self.inner_ref
            .api::<TerminalApi>()
            .map(|api| api.text())
            .unwrap_or_default()
    }

    /// Resets the local emulator screen.
    pub fn reset(&self) {
        if let Some(api) = self.inner_ref.api::<TerminalApi>() {
            batch(|| api.reset());
        }
    }
}

fn pixel_dimensions(width: f32, height: f32, ratio: f32) -> (u32, u32) {
    let pixels = |points: f32| (points * ratio).round().max(1.) as u32;
    (pixels(width), pixels(height))
}

// The host resizes the PTY before formatting its snapshot. Its absolute cursor
// coordinates are only valid on the grid that NSH has actually laid out.
async fn terminal_attach(
    terminal_id: String,
    mut size: watch::Receiver<Option<(u32, u32)>>,
) -> Option<TerminalAttachInit> {
    let measured = size.wait_for(Option::is_some).await.ok()?;
    let (cols, rows) = (*measured)?;
    Some(TerminalAttachInit {
        terminal_id,
        cols,
        rows,
    })
}

/// Native `libghostty-vt` terminal surface backed by a bidirectional gRPC `AttachTerminal` stream.
#[component(methods = GhosttyTerminalApi)]
pub fn GhosttyTerminal(
    props: GhosttyTerminalProps,
    cx: Scope<GhosttyTerminalEvent>,
) -> impl IntoElement {
    let cursor_blink = signal(true);
    let cursor_shown = signal(true);
    // Match nsh_base::Terminal's ten-glyph measurement and scaled row height.
    let cell_pixels = computed(move || {
        let family = props
            .font_family
            .get()
            .or_else(|| nsh_base::theme().font_mono.clone())
            .unwrap_or_else(|| "monospace".into());
        let family = nsh_core::css_font_families(&family);
        let scale = nsh_core::element::font_scale();
        let font = format!(
            "{}px {}",
            props.font_size.get().0 * scale,
            if family.is_empty() {
                "monospace"
            } else {
                &family
            }
        );
        let width = nsh_core::element::measure_text(&font, "0000000000").0 / 10.;
        pixel_dimensions(
            width,
            props.line_height.get().0 * scale,
            nsh_core::element::pixel_ratio(),
        )
    });
    provide_context(TerminalEmulatorFactory::new(move |size, scrollback| {
        let mut emulator =
            match GhosttyEmulator::new(size, scrollback, move || cell_pixels.get_untracked()) {
                Ok(emulator) => emulator,
                Err(error) => {
                    eprintln!("Could not initialize Ghostty, using NSH terminal: {error}");
                    return Box::new(nsh_base::VtEmulator::new(size, scrollback));
                }
            };
        emulator.cursor_blink = Some(cursor_blink);
        emulator.cursor_shown = Some(cursor_shown);
        Box::new(emulator)
    }));

    let surface = element_ref();
    let focused = signal(false);
    let input_revision = signal(0u64);
    let escape_state: Rc<RefCell<TerminalEscapeState>> = Rc::default();
    surface.on_focus_in(move || focused.set(true));
    {
        let escape_state = Rc::clone(&escape_state);
        surface.on_focus_out(move || {
            focused.set(false);
            if escape_state.borrow_mut().clear() {
                cx.emit(GhosttyTerminalEvent::EscapePendingChange(false));
            }
        });
    }
    {
        let escape_state = Rc::clone(&escape_state);
        effect(move || {
            if !props.neovim_escape.get() && escape_state.borrow_mut().clear() {
                cx.emit(GhosttyTerminalEvent::EscapePendingChange(false));
            }
        });
    }
    effect(move || {
        input_revision.get();
        cursor_shown.set(true);
        if focused.get()
            && cursor_blink.get()
            && lifecycle() == Lifecycle::Active
            && !reduce_motion()
        {
            let task = set_interval(Duration::from_millis(530), move || {
                cursor_shown.update(|shown| *shown = !*shown);
            });
            cleanup(move || task.cancel());
        }
    });

    let inner_ref = component_ref::<nsh_base::Terminal>();
    let input_tx: Rc<RefCell<Option<mpsc::UnboundedSender<TerminalInput>>>> = Rc::default();
    let stream_task: Rc<RefCell<Option<Spawned<()>>>> = Rc::default();
    let (size_tx, size_rx) = watch::channel(None);

    cx.methods(GhosttyTerminalApi {
        inner_ref,
        input_tx: Rc::clone(&input_tx),
        escape_state: Rc::clone(&escape_state),
        cx,
    });

    let dispatch_input = {
        let input_tx = Rc::clone(&input_tx);
        let escape_state = Rc::clone(&escape_state);
        Rc::new(move |bytes: &[u8]| {
            input_revision.update(|revision| *revision += 1);
            let enabled = props.neovim_escape.get();
            let was_pending = escape_state.borrow().is_pending();
            let action = escape_state.borrow_mut().process(enabled, bytes);
            let now_pending = escape_state.borrow().is_pending();
            if was_pending != now_pending {
                cx.emit(GhosttyTerminalEvent::EscapePendingChange(now_pending));
            }
            match action {
                TerminalEscapeAction::WaitSecondKey => {}
                TerminalEscapeAction::EscapeToNormal => {
                    cx.emit(GhosttyTerminalEvent::TerminalEscape);
                }
                TerminalEscapeAction::Send(out) => {
                    if let Some(tx) = input_tx.borrow().as_ref() {
                        let _ = tx.send(TerminalInput {
                            payload: Some(InputPayload::Data(out)),
                        });
                    }
                }
            }
        })
    };

    // nsh_base::Terminal binds Ctrl+A..Ctrl+Z but does not bind Ctrl+\ (0x1c).
    // Bind only Ctrl+\ as a focus-scoped view key so all native terminal bindings
    // (arrows, Ctrl+Q, Cmd+Left, Alt+Left, etc.) stay untouched on base_terminal().
    {
        let dispatch_input = Rc::clone(&dispatch_input);
        effect(move || {
            if !focused.get() {
                return;
            }
            let dispatch_input = Rc::clone(&dispatch_input);
            on_key_with(
                "ctrl+\\",
                KeyOptions {
                    when: nsh_core::keymap::When::Always,
                    repeat: false,
                    for_focus: true,
                    ..Default::default()
                },
                move |_| {
                    dispatch_input(b"\x1c");
                },
            );
        });
    }

    {
        let input_tx = Rc::clone(&input_tx);
        let stream_task = Rc::clone(&stream_task);
        let escape_state = Rc::clone(&escape_state);
        effect(move || {
            let tid = props.terminal_id.get();
            if let Some(prev) = stream_task.borrow_mut().take() {
                prev.cancel();
            }
            *input_tx.borrow_mut() = None;

            let escape_state = Rc::clone(&escape_state);
            let reset = move || {
                if escape_state.borrow_mut().clear() {
                    cx.emit(GhosttyTerminalEvent::EscapePendingChange(false));
                }
                untracked(|| {
                    if let Some(api) = inner_ref.api::<TerminalApi>() {
                        batch(|| {
                            api.clear_input();
                            api.reset();
                        });
                    }
                });
            };
            reset();
            let Some(terminal_id) = tid.map(|s| s.to_string()).filter(|s| !s.is_empty()) else {
                cx.emit(GhosttyTerminalEvent::StatusChange("detached".into()));
                return;
            };

            cx.emit(GhosttyTerminalEvent::StatusChange("connecting".into()));
            let (tx, rx) = mpsc::unbounded_channel();
            *input_tx.borrow_mut() = Some(tx);

            let size_rx = size_rx.clone();
            let input_tx_task = Rc::clone(&input_tx);
            let spawned = spawn(async move {
                // Wait for the child ref before opening the stream. The snapshot
                // and every subsequent delta then have the same mounted sink.
                let api = loop {
                    if let Some(api) = inner_ref.api::<TerminalApi>() {
                        break api;
                    }
                    next_frame().await;
                };
                let Some(init) = terminal_attach(terminal_id, size_rx).await else {
                    return;
                };
                let open_res = background(async move {
                    let Some((client, generation)) =
                        crate::bridge::connect_existing_async().await?
                    else {
                        return Ok(None);
                    };
                    let mut svc = client.terminal_service();
                    // Keystrokes can already be queued while waiting for layout.
                    let attach = TerminalInput {
                        payload: Some(InputPayload::Attach(init)),
                    };
                    let input = tokio_stream::once(attach).chain(UnboundedReceiverStream::new(rx));
                    let response = match svc.attach_terminal(input).await {
                        Ok(response) => response,
                        Err(status) => {
                            if status.code() == tonic::Code::Unavailable {
                                crate::bridge::invalidate_cached_client_if_generation(generation);
                            }
                            return Err(format!(
                                "attach terminal: {}",
                                crate::bridge::rpc_error(status)
                            ));
                        }
                    };
                    Ok::<_, String>(Some((response.into_inner(), generation)))
                })
                .await;

                let (mut stream, generation) = match open_res {
                    Ok(Ok(Some(stream))) => stream,
                    Ok(Ok(None)) => {
                        *input_tx_task.borrow_mut() = None;
                        cx.emit(GhosttyTerminalEvent::StatusChange("host offline".into()));
                        return;
                    }
                    Ok(Err(err)) => {
                        *input_tx_task.borrow_mut() = None;
                        cx.emit(GhosttyTerminalEvent::StatusChange(
                            format!("error: {err}").into(),
                        ));
                        return;
                    }
                    Err(join_err) => {
                        *input_tx_task.borrow_mut() = None;
                        cx.emit(GhosttyTerminalEvent::StatusChange(
                            format!("error: {join_err}").into(),
                        ));
                        return;
                    }
                };

                let mut utf8 = Utf8CarryBuffer::default();
                let mut pending_text = String::new();
                let flush_pending = |pending: &mut String| {
                    if pending.is_empty() {
                        return;
                    }
                    let text = std::mem::take(pending);
                    if props.report_output.get() {
                        cx.emit(GhosttyTerminalEvent::Output(text.clone().into()));
                    }
                    batch(|| api.write(text));
                };
                loop {
                    let frame = if pending_text.is_empty() {
                        stream.next().await
                    } else {
                        tokio::select! {
                            biased;
                            next = stream.next() => next,
                            _ = tokio::time::sleep(std::time::Duration::from_millis(8)) => {
                                flush_pending(&mut pending_text);
                                continue;
                            }
                        }
                    };
                    let Some(frame) = frame else {
                        flush_pending(&mut pending_text);
                        crate::bridge::invalidate_cached_client_if_generation(generation);
                        reset();
                        cx.emit(GhosttyTerminalEvent::StatusChange("detached".into()));
                        break;
                    };
                    match frame {
                        Ok(out) => match out.payload {
                            Some(OutputPayload::Snapshot(snap)) => {
                                pending_text.clear();
                                utf8.clear();
                                batch(|| {
                                    api.reset();
                                    api.write_bytes(&snap.vt_bytes);
                                });
                                cx.emit(GhosttyTerminalEvent::StatusChange("attached".into()));
                            }
                            Some(OutputPayload::Data(bytes)) => {
                                let text = utf8.push(&bytes);
                                if !text.is_empty() {
                                    pending_text.push_str(&text);
                                    if pending_text.len() >= 64 * 1024 {
                                        flush_pending(&mut pending_text);
                                    }
                                }
                            }
                            Some(OutputPayload::Exit(exit)) => {
                                flush_pending(&mut pending_text);
                                cx.emit(GhosttyTerminalEvent::StatusChange("exited".into()));
                                cx.emit(GhosttyTerminalEvent::Exit(exit.exit_code));
                                break;
                            }
                            None => {}
                        },
                        Err(status) => {
                            crate::bridge::invalidate_cached_client_if_generation(generation);
                            flush_pending(&mut pending_text);
                            reset();
                            cx.emit(GhosttyTerminalEvent::StatusChange(
                                format!("stream error: {}", crate::bridge::rpc_error(status))
                                    .into(),
                            ));
                            break;
                        }
                    }
                }
                *input_tx_task.borrow_mut() = None;
            });
            *stream_task.borrow_mut() = Some(spawned);
        });
    }
    {
        let stream_task = Rc::clone(&stream_task);
        let input_tx = Rc::clone(&input_tx);
        cleanup(move || {
            if let Some(prev) = stream_task.borrow_mut().take() {
                prev.cancel();
            }
            *input_tx.borrow_mut() = None;
        });
    }

    let on_data_dispatch = Rc::clone(&dispatch_input);
    let resize_input_tx = Rc::clone(&input_tx);
    view()
        .element_ref(&surface)
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .h_full()
        .child(
            base_terminal()
                .component_ref(&inner_ref)
                .app_class("flex-1 min-h-0 size-full")
                .scrollback(move || props.scrollback.get())
                .palette(move || props.palette.get())
                .font_family(move || props.font_family.get())
                .font_size(move || props.font_size.get())
                .line_height(move || props.line_height.get())
                .cursor_style(move |style| {
                    let cursor = props
                        .palette
                        .get()
                        .and_then(|p| p.ansi)
                        .map(|ansi| ansi.0[6]);
                    style
                        .w(px(2.0))
                        .bg(cursor.unwrap_or_else(|| Color::rgba(219, 228, 240, 255).into()))
                })
                .on_data(move |data: &SharedString| {
                    on_data_dispatch(data.as_bytes());
                })
                .on_resize(move |evt: &TerminalEvent| {
                    if let TerminalEvent::Resize(cols, rows) = evt {
                        // The first layout supplies Attach itself.
                        if size_tx.send_replace(Some((*cols, *rows))).is_none() {
                            return;
                        }
                        if let Some(tx) = resize_input_tx.borrow().as_ref() {
                            let _ = tx.send(TerminalInput {
                                payload: Some(InputPayload::Resize(TerminalResize {
                                    cols: *cols,
                                    rows: *rows,
                                })),
                            });
                        }
                    }
                }),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reattach_waits_for_layout_and_restores_the_live_line_after_scrollback() {
        use futures_util::FutureExt;
        use libghostty_vt::fmt::{Extras, Format, Formatter};

        let (layout, size) = watch::channel(None);
        let mut attach = std::pin::pin!(terminal_attach("shell".into(), size.clone()));
        assert!(attach.as_mut().now_or_never().is_none());
        layout.send_replace(Some((160, 50)));
        let init = attach.await.unwrap();
        assert_eq!((init.cols, init.rows), (160, 50));

        // Mirror the host's resize and VT snapshot on reopening a busy terminal.
        let mut host = GhosttyVt::new(160, 50).unwrap();
        for _ in 0..90 {
            host.vt_write(b"build output\r\n");
        }
        host.vt_write(b"building 4s");
        host.resize(init.cols as u16, init.rows as u16, 8, 16)
            .unwrap();
        let mut formatter = Formatter::new(&host).unwrap();
        formatter
            .set_format(Format::Vt)
            .unwrap()
            .set_extras(Extras::MODES | Extras::CURSOR | Extras::STYLE)
            .unwrap();
        let mut desktop =
            GhosttyEmulator::new(TerminalSize::new(160, 50), 2000, || (8, 16)).unwrap();
        desktop.feed(&formatter.format_alloc(None).unwrap());
        assert_eq!(desktop.cursor_position().row, 49);
        desktop.feed(b" done");
        assert_eq!(
            desktop.line(desktop.line_count() - 1).text(),
            "building 4s done"
        );

        // Switching tabs on an already mounted surface uses the latest layout.
        layout.send_replace(Some((120, 36)));
        let next = terminal_attach("next".into(), size).await.unwrap();
        assert_eq!((next.cols, next.rows), (120, 36));
    }

    #[test]
    fn reset_clears_scrollback_modes_and_escape_prefix() {
        let mut emu = GhosttyEmulator::new(TerminalSize::new(12, 2), 50, || (9, 18)).unwrap();
        emu.feed(b"old\r\noutput\r\nmore\x1b[?2004h");
        let mut state = TerminalEscapeState::default();
        state.process(true, b"\x1c");
        assert!(state.clear());
        emu.feed(b"\x1bc");
        assert!((0..emu.line_count()).all(|i| emu.line(i).text().is_empty()));
        assert!(!emu.modes().bracketed_paste);
        assert_eq!(
            state.process(true, b"n"),
            TerminalEscapeAction::Send(b"n".to_vec())
        );
    }

    #[test]
    fn cell_pixels_follow_font_metrics_and_display_scale() {
        assert_eq!(pixel_dimensions(7.75, 18., 2.), (16, 36));
        assert_eq!(pixel_dimensions(0., 0., 1.), (1, 1));
    }

    #[test]
    fn ghostty_emulator_preserves_text_sgr_styles_and_scrollback() {
        let mut emu = GhosttyEmulator::new(TerminalSize::new(20, 3), 50, || (9, 18)).unwrap();
        emu.feed(b"\x1b[1;31merr\x1b[0m\r\nline2\r\nline3\r\nline4");

        let count = emu.line_count();
        assert!(
            count >= 4,
            "expected scrollback + 3 screen rows, got {count}"
        );
        assert_eq!(emu.line(0).text(), "err");
        assert!(emu.line(0).runs[0].style.bold);
        assert_eq!(
            emu.line(0).runs[0].style.fg,
            Some(TerminalColor::Indexed(1))
        );
        assert_eq!(emu.line(count - 1).text(), "line4");
    }

    #[test]
    fn ghostty_emulator_tracks_cursor_visibility_modes_and_events() {
        let mut emu = GhosttyEmulator::new(TerminalSize::new(30, 5), 20, || (9, 18)).unwrap();
        emu.feed(b"\x1b]2;Next Term\x07\x07\x1b[?1h\x1b[?2004hhi");
        let events = emu.take_events();
        assert!(events.contains(&TerminalEmulatorEvent::Bell));
        assert!(events.contains(&TerminalEmulatorEvent::Title("Next Term".into())));

        let modes = emu.modes();
        assert!(modes.application_cursor);
        assert!(modes.bracketed_paste);
        assert_eq!(emu.cursor().map(|c| c.col), Some(2));
        assert!(emu.cursor_blinks());

        emu.feed(b"\x1b[6 q");
        assert!(!emu.cursor_blinks());
        assert!(emu.cursor().is_some());
        emu.feed(b"\x1b[0 q");
        assert!(emu.cursor_blinks());

        emu.feed(b"\x1b[?25l");
        assert!(emu.cursor().is_none());
        assert!(!emu.cursor_blinks());
        assert_eq!(emu.cursor_position().col, 2);

        emu.resize(TerminalSize::new(15, 4));
        assert_eq!(emu.line(0).text(), "hi");
    }

    #[test]
    fn mouse_tracking_requires_sgr_and_follows_the_programs_requested_events() {
        let mut emu = GhosttyEmulator::new(TerminalSize::new(30, 5), 20, || (9, 18)).unwrap();
        emu.feed(b"\x1b[?1000h");
        assert_eq!(emu.modes().mouse_tracking, None);
        emu.feed(b"\x1b[?1006h");
        assert_eq!(
            emu.modes().mouse_tracking,
            Some(TerminalMouseTracking::Press)
        );
        emu.feed(b"\x1b[?1002h");
        assert_eq!(
            emu.modes().mouse_tracking,
            Some(TerminalMouseTracking::Drag)
        );
        emu.feed(b"\x1b[?1003h");
        assert_eq!(
            emu.modes().mouse_tracking,
            Some(TerminalMouseTracking::Move)
        );
        emu.feed(b"\x1b[?1000;1002;1003l");
        assert_eq!(emu.modes().mouse_tracking, None);
        emu.feed(b"\x1b[?1002h\x1b[?1016h");
        assert_eq!(emu.modes().mouse_tracking, None);
        emu.feed(b"\x1b[?1016l\x1b[?1006l");
        assert_eq!(emu.modes().mouse_tracking, None);
    }

    #[test]
    fn utf8_carry_buffer_reassembles_split_codepoints_without_replacement() {
        let mut buf = Utf8CarryBuffer::default();
        // '🚀' is F0 9F 9A 80 in UTF-8.
        let p1 = buf.push(b"ok \xF0\x9F");
        assert_eq!(p1, "ok ");
        let p2 = buf.push(b"\x9A\x80!");
        assert_eq!(p2, "🚀!");
    }

    #[test]
    fn terminal_escape_state_handles_neovim_chord_and_preserves_native_sequences() {
        let mut state = TerminalEscapeState::default();

        // Disabled passes Ctrl+\ straight through.
        assert_eq!(
            state.process(false, b"\x1c"),
            TerminalEscapeAction::Send(b"\x1c".to_vec())
        );
        assert!(!state.is_pending());

        // Normal native sequences (arrows, Ctrl+Q, Cmd+Left/Ctrl+A, Alt+x) pass untouched.
        assert_eq!(
            state.process(true, b"\x1b[D"),
            TerminalEscapeAction::Send(b"\x1b[D".to_vec())
        );

        // Ctrl+\ followed by Ctrl+n or n exits TERMINAL mode.
        assert_eq!(
            state.process(true, b"\x1c"),
            TerminalEscapeAction::WaitSecondKey
        );
        assert!(state.is_pending());
        assert_eq!(
            state.process(true, b"\x0e"),
            TerminalEscapeAction::EscapeToNormal
        );
        assert!(!state.is_pending());

        assert_eq!(
            state.process(true, b"\x1c"),
            TerminalEscapeAction::WaitSecondKey
        );
        assert_eq!(
            state.process(true, b"n"),
            TerminalEscapeAction::EscapeToNormal
        );
        assert!(!state.is_pending());

        // Ctrl+\ followed by non-matching key flushes \x1c + exact native bytes and clears pending.
        for second in [
            b"\x1b[D".as_slice(),    // Left arrow
            b"\x1b[1;2D".as_slice(), // Shift+Left
            b"\x11".as_slice(),      // Ctrl+Q
            b"\x01".as_slice(),      // Cmd+Left -> Ctrl+A
            b"\x1bx".as_slice(),     // Alt+x
            b":".as_slice(),         // Shift+;
            b"\x1c".as_slice(),      // Ctrl+\ Ctrl+\
        ] {
            assert_eq!(
                state.process(true, b"\x1c"),
                TerminalEscapeAction::WaitSecondKey
            );
            let mut expected = vec![0x1c];
            expected.extend_from_slice(second);
            assert_eq!(
                state.process(true, second),
                TerminalEscapeAction::Send(expected)
            );
            assert!(!state.is_pending());
            // Subsequent 'n' goes to PTY normally and does not escape.
            assert_eq!(
                state.process(true, b"n"),
                TerminalEscapeAction::Send(b"n".to_vec())
            );
        }
    }
}
