use crate::types::Size;
use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::vte::ansi;
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Direction, Line, Point, Side};
use alacritty_terminal::selection::{
    Selection, SelectionRange, SelectionType as AlacrittySelectionType,
};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::search::{Match, RegexIter, RegexSearch};
use alacritty_terminal::term::{
    self, cell::Cell, test::TermSize, viewport_to_point, ClipboardType, Term,
    TermMode,
};
#[cfg(feature = "ui")]
use egui::Modifiers;
use std::cmp::min;
use std::ops::{Index, RangeInclusive};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Callback invoked whenever new terminal output is fed into the emulator.
pub type RepaintCallback = Arc<dyn Fn() + Send + Sync>;

/// A no-op repaint callback for headless terminals and tests.
pub fn noop_repaint() -> RepaintCallback {
    Arc::new(|| {})
}

pub type TerminalMode = TermMode;

pub type SelectionType = AlacrittySelectionType;

#[derive(Debug, Clone)]
pub enum BackendCommand {
    Write(Vec<u8>),
    Scroll(i32),
    /// Mouse wheel turned by this many lines (positive is up) with the
    /// pointer over this grid point. Goes to the program when it asked for
    /// mouse or alternate-scroll input, and scrolls the scrollback otherwise.
    #[cfg(feature = "ui")]
    MouseWheel(i32, Modifiers, Point),
    Resize(Size, Size),
    SelectStart(SelectionType, f32, f32),
    SelectUpdate(f32, f32),
    /// Drops any highlighted selection.
    SelectClear,
    ProcessLink(LinkAction, Point),
    #[cfg(feature = "ui")]
    MouseReport(MouseButton, Modifiers, Point, bool),
}

#[derive(Debug, Clone)]
pub enum MouseMode {
    Sgr,
    Normal(bool),
}

impl From<TermMode> for MouseMode {
    fn from(term_mode: TermMode) -> Self {
        if term_mode.contains(TermMode::SGR_MOUSE) {
            MouseMode::Sgr
        } else if term_mode.contains(TermMode::UTF8_MOUSE) {
            MouseMode::Normal(true)
        } else {
            MouseMode::Normal(false)
        }
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub enum MouseButton {
    LeftButton = 0,
    MiddleButton = 1,
    RightButton = 2,
    LeftMove = 32,
    MiddleMove = 33,
    RightMove = 34,
    NoneMove = 35,
    ScrollUp = 64,
    ScrollDown = 65,
    Other = 99,
}

#[derive(Debug, Clone)]
pub enum LinkAction {
    Clear,
    Hover,
    Open,
}

#[derive(Clone, Copy, Debug)]
pub struct TerminalSize {
    pub cell_width: u16,
    pub cell_height: u16,
    num_cols: u16,
    num_lines: u16,
    layout_size: Size,
}

impl Default for TerminalSize {
    fn default() -> Self {
        Self {
            cell_width: 1,
            cell_height: 1,
            num_cols: 80,
            num_lines: 50,
            layout_size: Size::default(),
        }
    }
}

impl Dimensions for TerminalSize {
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }

    fn screen_lines(&self) -> usize {
        self.num_lines as usize
    }

    fn columns(&self) -> usize {
        self.num_cols as usize
    }

    fn last_column(&self) -> Column {
        Column(self.num_cols as usize - 1)
    }

    fn bottommost_line(&self) -> Line {
        Line(self.num_lines as i32 - 1)
    }
}

impl From<TerminalSize> for WindowSize {
    fn from(size: TerminalSize) -> Self {
        Self {
            num_lines: size.num_lines,
            num_cols: size.num_cols,
            cell_width: size.cell_width,
            cell_height: size.cell_height,
        }
    }
}

/// Where a terminal's input goes and how it is resized. The output side is
/// fed separately through a [`TermFeeder`], so the bytes can come from a
/// local PTY or from a remote stream.
pub trait TermIo: Send + Sync {
    fn write(&self, data: Vec<u8>);
    fn resize(&self, cols: u16, rows: u16, cell_width: u16, cell_height: u16);
}

pub struct TerminalBackend {
    pub id: u64,
    pub url_regex: RegexSearch,
    term: Arc<FairMutex<Term<EventProxy>>>,
    size: TerminalSize,
    io: Arc<dyn TermIo>,
    last_content: RenderableContent,
    dirty: Arc<AtomicU64>,
    synced_gen: u64,
    size_override: Option<SizeOverride>,
    /// When true (for remote byte-stream terminals), `BackendCommand::Resize`
    /// forwards the desired size to `io.resize` without mutating the local
    /// emulator immediately; the local emulator is resized in-band by the
    /// remote stream so in-flight bytes at the old width stay aligned.
    deferred_resize: bool,
    pending_clipboard: Arc<Mutex<Vec<(ClipboardType, String)>>>,
}

/// A size set by a remote viewer, such as a paired phone. While it's held the
/// view's layout doesn't resize the terminal; releasing it restores [restore].
struct SizeOverride {
    owner: u64,
    restore: (u16, u16),
}

/// Feeds a terminal's output into its emulator from any thread.
pub struct TermFeeder {
    term: Arc<FairMutex<Term<EventProxy>>>,
    dirty: Arc<AtomicU64>,
    parser: ansi::Processor,
    on_repaint: RepaintCallback,
}

impl TermFeeder {
    /// Resizes the emulator alone, to match a size set elsewhere, such as a
    /// remote terminal's. The view still resizes it to fit on its next frame.
    pub fn resize(&mut self, cols: u16, rows: u16) {
        if cols > 0 && rows > 0 {
            self.term
                .lock()
                .resize(TermSize::new(cols as usize, rows as usize));
            self.dirty.fetch_add(1, Ordering::Release);
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let mut term = self.term.lock();
        self.parser.advance(&mut *term, bytes);
        drop(term);
        self.dirty.fetch_add(1, Ordering::Release);
        (self.on_repaint)();
    }
}

impl TerminalBackend {
    /// `answer_queries` makes the emulator reply to the program's queries
    /// (cursor position, device attributes). Turn it off when another
    /// terminal upstream, such as Rex's, already answers them.
    pub fn new(
        id: u64,
        on_repaint: RepaintCallback,
        io: Arc<dyn TermIo>,
        answer_queries: bool,
    ) -> (Self, TermFeeder) {
        let config = term::Config {
            scrolling_history: 10_000,
            ..term::Config::default()
        };
        let terminal_size = TerminalSize::default();
        let pending_clipboard = Arc::new(Mutex::new(Vec::new()));
        let event_proxy = EventProxy {
            io: answer_queries.then(|| io.clone()),
            pending_clipboard: pending_clipboard.clone(),
        };
        let mut term = Term::new(config, &terminal_size, event_proxy);
        let mut initial_grid = ViewportGrid::default();
        initial_grid.copy_from(term.grid());
        let initial_content = RenderableContent {
            grid: initial_grid,
            selectable_range: None,
            terminal_mode: *term.mode(),
            terminal_size,
            cursor: term.grid_mut().cursor_cell().clone(),
            hovered_hyperlink: None,
            generation: 1,
        };
        let term = Arc::new(FairMutex::new(term));
        let dirty = Arc::new(AtomicU64::new(1));
        let url_regex = RegexSearch::new(r#"(ipfs:|ipns:|magnet:|mailto:|gemini://|gopher://|https://|http://|news:|file://|git://|ssh:|ftp://)[^\u{0000}-\u{001F}\u{007F}-\u{009F}<>"\s{-}\^⟨⟩`]+"#).unwrap();
        let feeder = TermFeeder {
            term: term.clone(),
            dirty: dirty.clone(),
            parser: ansi::Processor::new(),
            on_repaint,
        };
        (
            Self {
                id,
                url_regex,
                term,
                size: terminal_size,
                io,
                last_content: initial_content,
                dirty,
                synced_gen: 1,
                size_override: None,
                deferred_resize: false,
                pending_clipboard,
            },
            feeder,
        )
    }

    fn mark_dirty(&self) {
        self.dirty.fetch_add(1, Ordering::Release);
    }

    /// Resizes the terminal for a remote viewer identified by `owner`, and
    /// keeps that size until [`Self::release_size_override`] or
    /// [`Self::reclaim_size`]. A later owner takes over the override.
    pub fn set_size_override(&mut self, owner: u64, cols: u16, rows: u16) {
        if cols == 0 || rows == 0 {
            return;
        }
        let mut term = self.term.lock();
        let restore = match &self.size_override {
            Some(o) => o.restore,
            None => (term.columns() as u16, term.screen_lines() as u16),
        };
        self.size_override = Some(SizeOverride { owner, restore });
        self.io.resize(cols, rows, self.size.cell_width, self.size.cell_height);
        term.resize(TermSize::new(cols as usize, rows as usize));
        self.mark_dirty();
    }

    /// Drops `owner`'s override and restores the size from before it.
    /// Returns false when `owner` doesn't hold it.
    pub fn release_size_override(&mut self, owner: u64) -> bool {
        if self.size_override.as_ref().is_none_or(|o| o.owner != owner) {
            return false;
        }
        self.reclaim_size();
        true
    }

    /// Takes the size back from any remote viewer, as when someone opens,
    /// types, or clicks in the local view. Returns true when an override was
    /// active.
    pub fn reclaim_size(&mut self) -> bool {
        let Some(o) = self.size_override.take() else {
            return false;
        };
        let (cols, rows) = o.restore;
        if cols > 0 && rows > 0 {
            self.io.resize(cols, rows, self.size.cell_width, self.size.cell_height);
            self.term.lock().resize(TermSize::new(cols as usize, rows as usize));
            self.mark_dirty();
        }
        true
    }

    /// Invalidates the cached layout size so the next [`BackendCommand::Resize`]
    /// re-emits the current dimensions to [`TermIo`], even if the local layout
    /// hasn't changed (e.g. when a remote `loomd` terminal was resized by a phone).
    pub fn invalidate_size(&mut self) {
        self.size.layout_size = Size::default();
        self.mark_dirty();
    }

    pub fn has_size_override(&self) -> bool {
        self.size_override.is_some()
    }

    /// Enables or disables deferred resize mode (used by remote byte-stream
    /// terminals where the server drives emulator dimensions in-band).
    pub fn set_deferred_resize(&mut self, deferred: bool) {
        self.deferred_resize = deferred;
    }

    /// Current grid dimensions `(cols, rows)`.
    pub fn dimensions(&self) -> (usize, usize) {
        let term = self.term.lock();
        (term.columns(), term.screen_lines())
    }

    /// Serializes the terminal's current grid, up to `max_scrollback` history
    /// lines, cursor, and active modes into a VT escape sequence stream.
    pub fn vt_snapshot(&self, max_scrollback: usize) -> Vec<u8> {
        crate::snapshot::vt_snapshot(&self.term.lock(), max_scrollback)
    }

    /// Up to `max_lines` lines of the screen and scrollback, ending at the
    /// last line that has text.
    pub fn text_tail(&self, max_lines: usize) -> String {
        let term = self.term.lock();
        let grid = term.grid();
        let oldest = -(grid.history_size() as i32);
        let line_text = |line: i32| -> String {
            let row = &grid[Line(line)];
            let text: String = (0..grid.columns()).map(|c| row[Column(c)].c).collect();
            text.trim_end().to_string()
        };
        let mut bottom = grid.screen_lines() as i32 - 1;
        while bottom > oldest && line_text(bottom).is_empty() {
            bottom -= 1;
        }
        let top = (bottom + 1 - max_lines as i32).max(oldest);
        let mut out = String::new();
        for line in top..=bottom {
            out.push_str(&line_text(line));
            out.push('\n');
        }
        out
    }

    /// The visible screen as styled text, for remote viewers.
    pub fn screen_snapshot(&self) -> crate::snapshot::ScreenSnapshot {
        let mut snap = crate::snapshot::snapshot(&self.term.lock());
        snap.remote_sized = self.size_override.is_some();
        snap
    }

    /// A slice of scrollback history above the visible screen, for remote viewers.
    pub fn scrollback_snapshot(
        &self,
        offset: usize,
        limit: usize,
    ) -> crate::snapshot::ScrollbackSlice {
        crate::snapshot::scrollback(&self.term.lock(), offset, limit)
    }

    /// Forwards a remote scroll gesture (positive = up, negative = down) to
    /// the running program when it accepts mouse-wheel or alternate-scroll
    /// input. Normal-screen scrollback is read via [`Self::scrollback_snapshot`]
    /// so remote scrolling never disturbs the desktop's scroll position.
    pub fn remote_scroll(&self, delta: i32) {
        if delta == 0 {
            return;
        }
        let delta = delta.clamp(-50, 50);
        let term = self.term.lock();
        let mode = *term.mode();
        if mode.intersects(TermMode::MOUSE_MODE) {
            let button = if delta > 0 {
                MouseButton::ScrollUp
            } else {
                MouseButton::ScrollDown
            };
            let grid = term.grid();
            let point = Point::new(
                Line((grid.screen_lines() / 2) as i32),
                Column(grid.columns() / 2),
            );
            for _ in 0..delta.unsigned_abs() {
                self.mouse_report(mode, button.clone(), 0, point, true);
            }
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            let line_cmd = if delta > 0 { b'A' } else { b'B' };
            let mut content = Vec::with_capacity(delta.unsigned_abs() as usize * 3);
            for _ in 0..delta.unsigned_abs() {
                content.push(0x1b);
                content.push(b'O');
                content.push(line_cmd);
            }
            self.io.write(content);
        }
    }

    pub fn process_command(&mut self, cmd: BackendCommand) {
        // Fast-path Resize before locking `self.term` on idle frames.
        if let BackendCommand::Resize(layout_size, font_size) = cmd {
            if self.size_override.is_some() {
                return;
            }
            if layout_size == self.size.layout_size
                && font_size.width as u16 == self.size.cell_width
                && font_size.height as u16 == self.size.cell_height
                && self.dirty.load(Ordering::Acquire) == self.synced_gen
                && self.last_content.grid.columns() == self.size.columns()
                && self.last_content.grid.screen_lines() == self.size.screen_lines()
            {
                return;
            }
            let term = self.term.clone();
            let mut term = term.lock();
            self.resize(&mut term, layout_size, font_size);
            return;
        }
        let term = self.term.clone();
        let mut term = term.lock();
        match cmd {
            BackendCommand::Write(input) => {
                self.write(input);
                if term.grid().display_offset() != 0 {
                    term.scroll_display(Scroll::Bottom);
                    self.mark_dirty();
                }
            },
            BackendCommand::Scroll(delta) => {
                self.scroll(&mut term, delta);
                self.mark_dirty();
            },
            #[cfg(feature = "ui")]
            BackendCommand::MouseWheel(delta, modifiers, point) => {
                self.mouse_wheel(&mut term, delta, modifiers, point);
                self.mark_dirty();
            },
            BackendCommand::Resize(..) => unreachable!(),
            BackendCommand::SelectStart(selection_type, x, y) => {
                self.start_selection(&mut term, selection_type, x, y);
                self.mark_dirty();
            },
            BackendCommand::SelectUpdate(x, y) => {
                self.update_selection(&mut term, x, y);
                self.mark_dirty();
            },
            BackendCommand::SelectClear => {
                if term.selection.take().is_some() {
                    self.mark_dirty();
                }
            },
            BackendCommand::ProcessLink(link_action, point) => {
                self.process_link_action(&term, link_action, point);
            },
            #[cfg(feature = "ui")]
            BackendCommand::MouseReport(button, modifiers, point, pressed) => {
                self.process_mouse_report(button, modifiers, point, pressed);
            },
        };
    }

    pub fn selection_point(
        x: f32,
        y: f32,
        terminal_size: &TerminalSize,
        display_offset: usize,
    ) -> Point {
        let col = (x as usize) / (terminal_size.cell_width as usize);
        let col = min(Column(col), Column(terminal_size.num_cols as usize - 1));

        let line = (y as usize) / (terminal_size.cell_height as usize);
        let line = min(line, terminal_size.num_lines as usize - 1);

        viewport_to_point(display_offset, Point::new(line, col))
    }

    pub fn selectable_content(&self) -> String {
        self.term
            .lock()
            .selection_to_string()
            .unwrap_or_default()
    }

    /// Drains any clipboard writes requested by the program via OSC 52.
    pub fn take_clipboard_stores(&self) -> Vec<(ClipboardType, String)> {
        let mut pending = self.pending_clipboard.lock().unwrap();
        std::mem::take(&mut *pending)
    }

    pub fn sync(&mut self) -> &RenderableContent {
        let current_gen = self.dirty.load(Ordering::Acquire);
        if current_gen == self.synced_gen {
            return &self.last_content;
        }
        let term = self.term.clone();
        let mut terminal = term.lock();
        let selectable_range = match &terminal.selection {
            Some(s) => s.to_range(&terminal),
            None => None,
        };

        let cursor = terminal.grid_mut().cursor_cell().clone();
        self.size.num_cols = terminal.columns() as u16;
        self.size.num_lines = terminal.screen_lines() as u16;
        self.last_content.grid.copy_from(terminal.grid());
        self.last_content.selectable_range = selectable_range;
        self.last_content.cursor = cursor;
        self.last_content.terminal_mode = *terminal.mode();
        self.last_content.terminal_size = self.size;
        self.last_content.generation = current_gen;
        self.synced_gen = current_gen;
        self.last_content()
    }

    pub fn last_content(&self) -> &RenderableContent {
        &self.last_content
    }

    fn process_link_action(
        &mut self,
        terminal: &Term<EventProxy>,
        link_action: LinkAction,
        point: Point,
    ) {
        match link_action {
            LinkAction::Hover => {
                let next = self.regex_match_at(
                    terminal,
                    point,
                    &mut self.url_regex.clone(),
                );
                if self.last_content.hovered_hyperlink != next {
                    self.last_content.hovered_hyperlink = next;
                    self.mark_dirty();
                }
            },
            LinkAction::Clear => {
                if self.last_content.hovered_hyperlink.take().is_some() {
                    self.mark_dirty();
                }
            },
            LinkAction::Open => {
                self.open_link(terminal);
            },
        };
    }

    fn open_link(&self, terminal: &Term<EventProxy>) {
        if let Some(range) = &self.last_content.hovered_hyperlink {
            let start = range.start();
            let end = range.end();
            let grid = terminal.grid();

            let mut url = String::from(grid.index(*start).c);
            for indexed in grid.iter_from(*start) {
                url.push(indexed.c);
                if indexed.point == *end {
                    break;
                }
            }

            open::that(url).unwrap_or_else(|_| {
                panic!("link opening is failed");
            })
        }
    }

    #[cfg(feature = "ui")]
    fn process_mouse_report(
        &self,
        button: MouseButton,
        modifiers: Modifiers,
        point: Point,
        pressed: bool,
    ) {
        let mut mods = 0;
        if modifiers.contains(Modifiers::SHIFT) {
            mods += 4;
        }
        if modifiers.contains(Modifiers::ALT) {
            mods += 8;
        }
        if modifiers.contains(Modifiers::COMMAND) {
            mods += 16;
        }

        self.mouse_report(
            self.last_content().terminal_mode,
            button,
            mods,
            point,
            pressed,
        );
    }

    fn mouse_report(
        &self,
        mode: TermMode,
        button: MouseButton,
        mods: u8,
        point: Point,
        pressed: bool,
    ) {
        match MouseMode::from(mode) {
            MouseMode::Sgr => {
                self.sgr_mouse_report(point, button as u8 + mods, pressed)
            },
            MouseMode::Normal(is_utf8) => {
                if pressed {
                    self.normal_mouse_report(
                        point,
                        button as u8 + mods,
                        is_utf8,
                    )
                } else {
                    self.normal_mouse_report(point, 3 + mods, is_utf8)
                }
            },
        }
    }

    fn sgr_mouse_report(&self, point: Point, button: u8, pressed: bool) {
        let c = if pressed { 'M' } else { 'm' };

        let msg = format!(
            "\x1b[<{};{};{}{}",
            button,
            point.column + 1,
            point.line + 1,
            c
        );

        self.io.write(msg.as_bytes().to_vec());
    }

    fn normal_mouse_report(&self, point: Point, button: u8, is_utf8: bool) {
        let Point { line, column } = point;
        let max_point = if is_utf8 { 2015 } else { 223 };

        if line >= max_point || column >= max_point {
            return;
        }

        let mut msg = vec![b'\x1b', b'[', b'M', 32 + button];

        let mouse_pos_encode = |pos: usize| -> Vec<u8> {
            let pos = 32 + 1 + pos;
            let first = 0xC0 + pos / 64;
            let second = 0x80 + (pos & 63);
            vec![first as u8, second as u8]
        };

        if is_utf8 && column >= Column(95) {
            msg.append(&mut mouse_pos_encode(column.0));
        } else {
            msg.push(32 + 1 + column.0 as u8);
        }

        if is_utf8 && line >= 95 {
            msg.append(&mut mouse_pos_encode(line.0 as usize));
        } else {
            msg.push(32 + 1 + line.0 as u8);
        }

        self.io.write(msg);
    }

    fn start_selection(
        &mut self,
        terminal: &mut Term<EventProxy>,
        selection_type: SelectionType,
        x: f32,
        y: f32,
    ) {
        let location = Self::selection_point(
            x,
            y,
            &self.size,
            terminal.grid().display_offset(),
        );
        terminal.selection = Some(Selection::new(
            selection_type,
            location,
            self.selection_side(x),
        ));
    }

    fn update_selection(
        &mut self,
        terminal: &mut Term<EventProxy>,
        x: f32,
        y: f32,
    ) {
        let display_offset = terminal.grid().display_offset();
        if let Some(ref mut selection) = terminal.selection {
            let location =
                Self::selection_point(x, y, &self.size, display_offset);
            selection.update(location, self.selection_side(x));
        }
    }

    fn selection_side(&self, x: f32) -> Side {
        let cell_x = x as usize % self.size.cell_width as usize;
        let half_cell_width = (self.size.cell_width as f32 / 2.0) as usize;

        if cell_x > half_cell_width {
            Side::Right
        } else {
            Side::Left
        }
    }

    fn resize(
        &mut self,
        terminal: &mut Term<EventProxy>,
        layout_size: Size,
        font_size: Size,
    ) {
        if self.size_override.is_some() {
            return;
        }
        // In deferred mode (remote byte-stream terminals), only re-emit when
        // the layout or font changes — don't fight the server's in-band size.
        if layout_size == self.size.layout_size
            && font_size.width as u16 == self.size.cell_width
            && font_size.height as u16 == self.size.cell_height
            && (self.deferred_resize
                || (terminal.columns() == self.size.columns()
                    && terminal.screen_lines() == self.size.screen_lines()))
        {
            return;
        }

        let lines = (layout_size.height / font_size.height.floor()) as u16;
        let cols = (layout_size.width / font_size.width.floor()) as u16;
        if lines > 0 && cols > 0 {
            self.size = TerminalSize {
                layout_size,
                cell_height: font_size.height as u16,
                cell_width: font_size.width as u16,
                num_lines: if self.deferred_resize {
                    terminal.screen_lines() as u16
                } else {
                    lines
                },
                num_cols: if self.deferred_resize {
                    terminal.columns() as u16
                } else {
                    cols
                },
            };

            self.io.resize(
                cols,
                lines,
                self.size.cell_width,
                self.size.cell_height,
            );
            if !self.deferred_resize {
                terminal.resize(TermSize::new(cols as usize, lines as usize));
                self.mark_dirty();
            }
        }
    }

    fn write(&self, input: Vec<u8>) {
        self.io.write(input);
    }

    fn scroll(&mut self, terminal: &mut Term<EventProxy>, delta_value: i32) {
        if delta_value != 0 {
            let scroll = Scroll::Delta(delta_value);
            if terminal
                .mode()
                .contains(TermMode::ALTERNATE_SCROLL | TermMode::ALT_SCREEN)
            {
                let line_cmd = if delta_value > 0 { b'A' } else { b'B' };
                let mut content = vec![];

                for _ in 0..delta_value.abs() {
                    content.push(0x1b);
                    content.push(b'O');
                    content.push(line_cmd);
                }

                self.io.write(content);
            } else {
                terminal.grid_mut().scroll_display(scroll);
            }
        }
    }

    #[cfg(feature = "ui")]
    fn mouse_wheel(
        &mut self,
        terminal: &mut Term<EventProxy>,
        delta: i32,
        modifiers: Modifiers,
        point: Point,
    ) {
        if delta == 0 {
            return;
        }
        let mode = *terminal.mode();
        if mode.intersects(TermMode::MOUSE_MODE) {
            // The program handles the wheel itself, so report each line as a
            // button 64 (up) or 65 (down) press at the pointer's cell.
            let button = if delta > 0 {
                MouseButton::ScrollUp
            } else {
                MouseButton::ScrollDown
            };
            let mut mods = 0;
            if modifiers.shift {
                mods += 4;
            }
            if modifiers.alt {
                mods += 8;
            }
            if modifiers.ctrl {
                mods += 16;
            }
            let offset = terminal.grid().display_offset() as i32;
            let point = Point::new(
                Line((point.line.0 + offset).max(0)),
                point.column,
            );
            for _ in 0..delta.unsigned_abs() {
                self.mouse_report(mode, button.clone(), mods, point, true);
            }
        } else {
            self.scroll(terminal, delta);
        }
    }

    /// Based on alacritty/src/display/hint.rs > regex_match_at
    /// Retrieve the match, if the specified point is inside the content matching the regex.
    fn regex_match_at(
        &self,
        terminal: &Term<EventProxy>,
        point: Point,
        regex: &mut RegexSearch,
    ) -> Option<Match> {
        visible_regex_match_iter(terminal, regex).find(|rm| rm.contains(&point))
    }
}

/// Copied from alacritty/src/display/hint.rs:
/// Iterate over all visible regex matches.
fn visible_regex_match_iter<'a>(
    term: &'a Term<EventProxy>,
    regex: &'a mut RegexSearch,
) -> impl Iterator<Item = Match> + 'a {
    let viewport_start = Line(-(term.grid().display_offset() as i32));
    let viewport_end = viewport_start + term.bottommost_line();
    let mut start =
        term.line_search_left(Point::new(viewport_start, Column(0)));
    let mut end = term.line_search_right(Point::new(viewport_end, Column(0)));
    start.line = start.line.max(viewport_start - 100);
    end.line = end.line.min(viewport_end + 100);

    RegexIter::new(start, end, Direction::Right, term, regex)
        .skip_while(move |rm| rm.end().line < viewport_start)
        .take_while(move |rm| rm.start().line <= viewport_end)
}

/// Snapshot of only the visible viewport rows of the terminal grid (no
/// 10,000-line scrollback clone per frame).
#[derive(Default)]
pub struct ViewportGrid {
    pub cols: usize,
    pub rows: usize,
    pub display_offset: usize,
    pub cursor_point: Point,
    /// Row-major visible cells (`rows * cols`), where visual row `r`
    /// corresponds to grid `Line(r as i32 - display_offset as i32)`.
    pub cells: Vec<Cell>,
}

impl ViewportGrid {
    pub fn columns(&self) -> usize {
        self.cols
    }

    pub fn screen_lines(&self) -> usize {
        self.rows
    }

    pub fn display_offset(&self) -> usize {
        self.display_offset
    }

    pub fn cell(&self, row: usize, col: usize) -> &Cell {
        &self.cells[row * self.cols + col]
    }

    fn copy_from(&mut self, grid: &alacritty_terminal::Grid<Cell>) {
        self.cols = grid.columns();
        self.rows = grid.screen_lines();
        self.display_offset = grid.display_offset();
        self.cursor_point = grid.cursor.point;
        let total = self.rows * self.cols;
        self.cells.clear();
        if self.cells.capacity() < total {
            self.cells.reserve(total - self.cells.capacity());
        }
        let offset = self.display_offset as i32;
        for r in 0..self.rows {
            let row = &grid[Line(r as i32 - offset)];
            for c in 0..self.cols {
                self.cells.push(row[Column(c)].clone());
            }
        }
    }
}

pub struct RenderableContent {
    pub grid: ViewportGrid,
    pub hovered_hyperlink: Option<RangeInclusive<Point>>,
    pub selectable_range: Option<SelectionRange>,
    pub cursor: Cell,
    pub terminal_mode: TermMode,
    pub terminal_size: TerminalSize,
    pub generation: u64,
}

impl Default for RenderableContent {
    fn default() -> Self {
        Self {
            grid: ViewportGrid::default(),
            hovered_hyperlink: None,
            selectable_range: None,
            cursor: Cell::default(),
            terminal_mode: TermMode::empty(),
            terminal_size: TerminalSize::default(),
            generation: 0,
        }
    }
}

#[derive(Clone)]
pub struct EventProxy {
    io: Option<Arc<dyn TermIo>>,
    pending_clipboard: Arc<Mutex<Vec<(ClipboardType, String)>>>,
}

impl EventListener for EventProxy {
    fn send_event(&self, event: Event) {
        match event {
            // OSC 52 clipboard store: always honor, even when an upstream
            // terminal answers queries (answer_queries == false).
            Event::ClipboardStore(ty, text) => {
                self.pending_clipboard.lock().unwrap().push((ty, text));
            },
            Event::PtyWrite(text) => {
                if let Some(io) = &self.io {
                    io.write(text.into_bytes());
                }
            },
            // OSC 4/10/11/12 queries: reply with the active theme's color so
            // programs pick a light or dark look that matches the terminal.
            Event::ColorRequest(index, format) => {
                if let Some(io) = &self.io {
                    io.write(
                        format(crate::theme::query_color(index)).into_bytes(),
                    );
                }
            },
            _ => {},
        }
    }
}

#[cfg(test)]
mod size_override_tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct RecordingIo(Mutex<Vec<(u16, u16)>>);

    impl TermIo for RecordingIo {
        fn write(&self, _data: Vec<u8>) {}
        fn resize(&self, cols: u16, rows: u16, _w: u16, _h: u16) {
            self.0.lock().unwrap().push((cols, rows));
        }
    }

    fn backend() -> (TerminalBackend, TermFeeder, Arc<RecordingIo>) {
        let io = Arc::new(RecordingIo::default());
        let (b, f) = TerminalBackend::new(1, noop_repaint(), io.clone(), false);
        (b, f, io)
    }

    fn grid(b: &TerminalBackend) -> (usize, usize) {
        let s = b.screen_snapshot();
        (s.cols, s.rows)
    }

    #[test]
    fn a_remote_size_holds_until_its_owner_releases_it() {
        let (mut b, mut feeder, io) = backend();
        feeder.resize(120, 40);

        b.set_size_override(7, 50, 20);
        assert_eq!(grid(&b), (50, 20));
        assert!(b.screen_snapshot().remote_sized);
        assert_eq!(io.0.lock().unwrap().last(), Some(&(50, 20)));

        // The local view's layout doesn't win while the phone holds the size.
        b.process_command(BackendCommand::Resize(Size::new(800.0, 600.0), Size::new(8.0, 16.0)));
        assert_eq!(grid(&b), (50, 20));

        assert!(!b.release_size_override(8), "only the owner releases it");
        assert!(b.release_size_override(7));
        assert_eq!(grid(&b), (120, 40));
        assert!(!b.screen_snapshot().remote_sized);
        assert_eq!(io.0.lock().unwrap().last(), Some(&(120, 40)));
    }

    #[test]
    fn a_new_owner_keeps_the_original_size_to_restore() {
        let (mut b, mut feeder, _io) = backend();
        feeder.resize(120, 40);
        b.set_size_override(1, 50, 20);
        b.set_size_override(2, 60, 25);
        assert!(!b.release_size_override(1));
        b.reclaim_size();
        assert_eq!(grid(&b), (120, 40));
        assert!(!b.has_size_override());
    }

    #[test]
    fn the_local_view_resizes_again_after_reclaiming() {
        let (mut b, mut feeder, _io) = backend();
        feeder.resize(120, 40);
        b.set_size_override(1, 50, 20);
        assert!(b.reclaim_size());
        assert!(!b.reclaim_size(), "second reclaim is a no-op");
        b.process_command(BackendCommand::Resize(Size::new(800.0, 640.0), Size::new(8.0, 16.0)));
        assert_eq!(grid(&b), (100, 40));
    }

    #[test]
    fn invalidate_size_reemits_resize_for_unchanged_layout() {
        let (mut b, _feeder, io) = backend();
        let layout = Size::new(800.0, 640.0);
        let font = Size::new(8.0, 16.0);

        b.process_command(BackendCommand::Resize(layout, font));
        assert_eq!(io.0.lock().unwrap().as_slice(), &[(100, 40)]);

        // Same layout is normally a no-op.
        b.process_command(BackendCommand::Resize(layout, font));
        assert_eq!(io.0.lock().unwrap().len(), 1);

        // After invalidating, the same layout re-emits the resize to TermIo.
        b.invalidate_size();
        b.process_command(BackendCommand::Resize(layout, font));
        assert_eq!(io.0.lock().unwrap().as_slice(), &[(100, 40), (100, 40)]);
    }

    #[test]
    fn deferred_resize_forwards_to_io_without_mutating_local_grid() {
        let (mut b, mut feeder, io) = backend();
        b.set_deferred_resize(true);
        feeder.resize(60, 20);

        let layout = Size::new(800.0, 640.0);
        let font = Size::new(8.0, 16.0);
        b.process_command(BackendCommand::Resize(layout, font));

        // Requested (100, 40) from server, but local grid stays at (60, 20)
        // until the server's in-band resize arrives via feeder.
        assert_eq!(io.0.lock().unwrap().as_slice(), &[(100, 40)]);
        assert_eq!(grid(&b), (60, 20));

        // Subsequent frames with the same layout do not re-emit duplicate
        // resize RPCs even though local grid is still (60, 20).
        b.process_command(BackendCommand::Resize(layout, font));
        assert_eq!(io.0.lock().unwrap().len(), 1);

        // Once the server sends the in-band resize, feeder updates the grid.
        feeder.resize(100, 40);
        assert_eq!(grid(&b), (100, 40));
    }
}
