//! A serializable copy of a terminal's visible screen, for clients that draw
//! it themselves (such as the Loom Android app) instead of parsing escape
//! sequences.

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::{TermMode, cell::Flags};
use alacritty_terminal::vte::ansi::{self, NamedColor};
use serde::{Deserialize, Serialize};

pub const STYLE_BOLD: u8 = 1;
pub const STYLE_ITALIC: u8 = 1 << 1;
pub const STYLE_UNDERLINE: u8 = 1 << 2;
pub const STYLE_INVERSE: u8 = 1 << 3;
pub const STYLE_DIM: u8 = 1 << 4;
pub const STYLE_STRIKEOUT: u8 = 1 << 5;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenSnapshot {
    pub cols: usize,
    pub rows: usize,
    /// Default foreground and background as `0xRRGGBB`.
    pub fg: u32,
    pub bg: u32,
    pub cursor: ScreenCursor,
    pub lines: Vec<ScreenLine>,
    /// Sized by a remote viewer rather than the local view.
    #[serde(default)]
    pub remote_sized: bool,
    /// Scrollback history lines available above the visible screen (0 in alt screen).
    #[serde(default)]
    pub history_lines: usize,
    /// True when the program running in the terminal handles scroll events itself
    /// (mouse reporting or alternate-scroll in alternate screen).
    #[serde(default)]
    pub mouse_scroll: bool,
}

/// A slice of scrollback history lines above the visible screen, ordered
/// chronologically (oldest first; the last element is `Line(-1)` when `offset == 0`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScrollbackSlice {
    pub total: usize,
    pub offset: usize,
    pub lines: Vec<ScreenLine>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenCursor {
    pub row: usize,
    pub col: usize,
    pub visible: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ScreenLine {
    pub spans: Vec<ScreenSpan>,
}

/// A run of cells with one style. `fg`/`bg` are `0xRRGGBB`, or `None` for the
/// default colors; `style` is a set of `STYLE_*` bits.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ScreenSpan {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fg: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bg: Option<u32>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub style: u8,
}

fn is_zero(v: &u8) -> bool {
    *v == 0
}

fn rgb_u32(c: ansi::Rgb) -> u32 {
    ((c.r as u32) << 16) | ((c.g as u32) << 8) | c.b as u32
}

fn resolve(color: ansi::Color) -> Option<u32> {
    let index = match color {
        ansi::Color::Named(NamedColor::Foreground | NamedColor::Background) => return None,
        ansi::Color::Spec(rgb) => return Some(rgb_u32(rgb)),
        ansi::Color::Indexed(i) => i as usize,
        ansi::Color::Named(named) => match named as usize {
            i @ 0..=15 => i,
            _ => return None,
        },
    };
    Some(rgb_u32(crate::theme::query_color(index)))
}

fn style_bits(flags: Flags) -> u8 {
    let mut s = 0;
    if flags.contains(Flags::BOLD) {
        s |= STYLE_BOLD;
    }
    if flags.contains(Flags::ITALIC) {
        s |= STYLE_ITALIC;
    }
    if flags.intersects(Flags::ALL_UNDERLINES) {
        s |= STYLE_UNDERLINE;
    }
    if flags.contains(Flags::INVERSE) {
        s |= STYLE_INVERSE;
    }
    if flags.contains(Flags::DIM) {
        s |= STYLE_DIM;
    }
    if flags.contains(Flags::STRIKEOUT) {
        s |= STYLE_STRIKEOUT;
    }
    s
}

fn snapshot_line(grid: &alacritty_terminal::Grid<alacritty_terminal::term::cell::Cell>, line: Line, cols: usize) -> ScreenLine {
    let row = &grid[line];
    let mut spans: Vec<ScreenSpan> = Vec::new();
    for c in 0..cols {
        let cell = &row[Column(c)];
        if cell.flags.contains(Flags::WIDE_CHAR_SPACER)
            || cell.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER)
        {
            continue;
        }
        let ch = if cell.c == '\t' || cell.c == '\0' { ' ' } else { cell.c };
        let fg = resolve(cell.fg);
        let bg = resolve(cell.bg);
        let style = style_bits(cell.flags);
        match spans.last_mut() {
            Some(last) if last.fg == fg && last.bg == bg && last.style == style => {
                last.text.push(ch);
            }
            _ => spans.push(ScreenSpan { text: ch.to_string(), fg, bg, style }),
        }
        if let Some(extra) = cell.zerowidth() {
            spans.last_mut().expect("span").text.extend(extra);
        }
    }
    // Trailing blanks with default colors carry nothing.
    if let Some(last) = spans.last_mut()
        && last.bg.is_none()
        && last.style & (STYLE_INVERSE | STYLE_UNDERLINE | STYLE_STRIKEOUT) == 0
    {
        let trimmed = last.text.trim_end_matches(' ').len();
        last.text.truncate(trimmed);
        if last.text.is_empty() {
            spans.pop();
        }
    }
    ScreenLine { spans }
}

/// Copies the bottom screen (ignoring where the desktop view is scrolled).
pub(crate) fn snapshot<T>(term: &alacritty_terminal::Term<T>) -> ScreenSnapshot {
    let grid = term.grid();
    let cols = grid.columns();
    let rows = grid.screen_lines();
    let mut lines = Vec::with_capacity(rows);
    for r in 0..rows {
        lines.push(snapshot_line(grid, Line(r as i32), cols));
    }
    let mode = *term.mode();
    let alt_screen = mode.contains(TermMode::ALT_SCREEN);
    let history_lines = if alt_screen { 0 } else { grid.history_size() };
    let mouse_scroll = mode.intersects(TermMode::MOUSE_MODE)
        || mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL);
    let point = grid.cursor.point;
    ScreenSnapshot {
        cols,
        rows,
        fg: rgb_u32(crate::theme::query_color(256)),
        bg: rgb_u32(crate::theme::query_color(257)),
        cursor: ScreenCursor {
            row: point.line.0.max(0) as usize,
            col: point.column.0,
            visible: mode.contains(TermMode::SHOW_CURSOR),
        },
        lines,
        remote_sized: false,
        history_lines,
        mouse_scroll,
    }
}

const VT_SGR_MASK: Flags = Flags::BOLD
    .union(Flags::DIM)
    .union(Flags::ITALIC)
    .union(Flags::UNDERLINE)
    .union(Flags::DOUBLE_UNDERLINE)
    .union(Flags::UNDERCURL)
    .union(Flags::DOTTED_UNDERLINE)
    .union(Flags::DASHED_UNDERLINE)
    .union(Flags::INVERSE)
    .union(Flags::HIDDEN)
    .union(Flags::STRIKEOUT);

#[derive(Clone, Copy, PartialEq, Eq)]
struct VtStyle {
    fg: ansi::Color,
    bg: ansi::Color,
    flags: Flags,
}

impl Default for VtStyle {
    fn default() -> Self {
        Self {
            fg: ansi::Color::Named(NamedColor::Foreground),
            bg: ansi::Color::Named(NamedColor::Background),
            flags: Flags::empty(),
        }
    }
}

fn push_sgr(out: &mut Vec<u8>, style: VtStyle) {
    use std::io::Write;
    if style == VtStyle::default() {
        out.extend_from_slice(b"\x1b[0m");
        return;
    }
    out.extend_from_slice(b"\x1b[0");
    if style.flags.contains(Flags::BOLD) {
        out.extend_from_slice(b";1");
    }
    if style.flags.contains(Flags::DIM) {
        out.extend_from_slice(b";2");
    }
    if style.flags.contains(Flags::ITALIC) {
        out.extend_from_slice(b";3");
    }
    if style.flags.contains(Flags::DOUBLE_UNDERLINE) {
        out.extend_from_slice(b";4:2");
    } else if style.flags.contains(Flags::UNDERCURL) {
        out.extend_from_slice(b";4:3");
    } else if style.flags.contains(Flags::DOTTED_UNDERLINE) {
        out.extend_from_slice(b";4:4");
    } else if style.flags.contains(Flags::DASHED_UNDERLINE) {
        out.extend_from_slice(b";4:5");
    } else if style.flags.contains(Flags::UNDERLINE) {
        out.extend_from_slice(b";4");
    }
    if style.flags.contains(Flags::INVERSE) {
        out.extend_from_slice(b";7");
    }
    if style.flags.contains(Flags::HIDDEN) {
        out.extend_from_slice(b";8");
    }
    if style.flags.contains(Flags::STRIKEOUT) {
        out.extend_from_slice(b";9");
    }
    match style.fg {
        ansi::Color::Named(NamedColor::Foreground) => {}
        ansi::Color::Named(n) => match n as u8 {
            i @ 0..=7 => {
                let _ = write!(out, ";{}", 30 + i);
            }
            i @ 8..=15 => {
                let _ = write!(out, ";{}", 90 + (i - 8));
            }
            _ => {}
        },
        ansi::Color::Indexed(i) => {
            let _ = write!(out, ";38;5;{i}");
        }
        ansi::Color::Spec(rgb) => {
            let _ = write!(out, ";38;2;{};{};{}", rgb.r, rgb.g, rgb.b);
        }
    }
    match style.bg {
        ansi::Color::Named(NamedColor::Background) => {}
        ansi::Color::Named(n) => match n as u8 {
            i @ 0..=7 => {
                let _ = write!(out, ";{}", 40 + i);
            }
            i @ 8..=15 => {
                let _ = write!(out, ";{}", 100 + (i - 8));
            }
            _ => {}
        },
        ansi::Color::Indexed(i) => {
            let _ = write!(out, ";48;5;{i}");
        }
        ansi::Color::Spec(rgb) => {
            let _ = write!(out, ";48;2;{};{};{}", rgb.r, rgb.g, rgb.b);
        }
    }
    out.push(b'm');
}

fn is_blank_cell(cell: &alacritty_terminal::term::cell::Cell) -> bool {
    (cell.c == ' ' || cell.c == '\0' || cell.c == '\t')
        && cell.zerowidth().is_none()
        && cell.bg == ansi::Color::Named(NamedColor::Background)
        && !cell
            .flags
            .intersects(Flags::INVERSE | Flags::ALL_UNDERLINES | Flags::STRIKEOUT)
}

/// Serializes the terminal's current grid (plus up to `max_scrollback` history
/// lines on the primary screen), cursor, and active modes into a clean VT
/// escape stream that reproduces the exact state after a full reset (`RIS`) at
/// the same `(cols, rows)`.
pub(crate) fn vt_snapshot<T>(term: &alacritty_terminal::Term<T>, max_scrollback: usize) -> Vec<u8> {
    use std::io::Write;

    let grid = term.grid();
    let cols = grid.columns();
    let rows = grid.screen_lines();
    if cols == 0 || rows == 0 {
        return Vec::new();
    }

    let mode = *term.mode();
    let alt_screen = mode.contains(TermMode::ALT_SCREEN);
    let history = if alt_screen {
        0
    } else {
        grid.history_size().min(max_scrollback)
    };

    let mut out = Vec::with_capacity((history + rows) * cols.min(128));
    if alt_screen {
        out.extend_from_slice(b"\x1b[?1049h");
    }

    let first_line = -(history as i32);
    let last_line = rows as i32 - 1;
    let default_style = VtStyle::default();
    let mut cur_style = default_style;
    let mut utf8_buf = [0u8; 4];

    for line_idx in first_line..=last_line {
        let row = &grid[Line(line_idx)];
        let is_last = line_idx == last_line;
        let wrapped = !is_last && row[Column(cols - 1)].flags.contains(Flags::WRAPLINE);

        let end_col = if wrapped {
            cols
        } else {
            let mut end = cols;
            while end > 0 && is_blank_cell(&row[Column(end - 1)]) {
                end -= 1;
            }
            end
        };

        for c in 0..end_col {
            let cell = &row[Column(c)];
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER)
                || cell.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            let style = VtStyle {
                fg: cell.fg,
                bg: cell.bg,
                flags: cell.flags & VT_SGR_MASK,
            };
            if style != cur_style {
                push_sgr(&mut out, style);
                cur_style = style;
            }
            let ch = if cell.c == '\0' || cell.c == '\t' {
                ' '
            } else {
                cell.c
            };
            out.extend_from_slice(ch.encode_utf8(&mut utf8_buf).as_bytes());
            if let Some(extra) = cell.zerowidth() {
                for &zw in extra {
                    out.extend_from_slice(zw.encode_utf8(&mut utf8_buf).as_bytes());
                }
            }
        }

        if !is_last && !wrapped {
            // Reset SGR before newline so BCE doesn't paint the next row with
            // the previous cell's background color.
            if cur_style != default_style {
                out.extend_from_slice(b"\x1b[0m");
                cur_style = default_style;
            }
            out.extend_from_slice(b"\r\n");
        }
    }

    if cur_style != default_style {
        out.extend_from_slice(b"\x1b[0m");
    }

    let cursor = grid.cursor.point;
    let _ = write!(out, "\x1b[{};{}H", cursor.line.0.max(0) + 1, cursor.column.0 + 1);

    if !mode.contains(TermMode::SHOW_CURSOR) {
        out.extend_from_slice(b"\x1b[?25l");
    }
    if !mode.contains(TermMode::LINE_WRAP) {
        out.extend_from_slice(b"\x1b[?7l");
    }
    if !mode.contains(TermMode::ALTERNATE_SCROLL) {
        out.extend_from_slice(b"\x1b[?1007l");
    }
    if mode.contains(TermMode::APP_CURSOR) {
        out.extend_from_slice(b"\x1b[?1h");
    }
    if mode.contains(TermMode::APP_KEYPAD) {
        out.extend_from_slice(b"\x1b=");
    }
    if mode.contains(TermMode::BRACKETED_PASTE) {
        out.extend_from_slice(b"\x1b[?2004h");
    }
    if mode.contains(TermMode::FOCUS_IN_OUT) {
        out.extend_from_slice(b"\x1b[?1004h");
    }
    if mode.contains(TermMode::MOUSE_REPORT_CLICK) {
        out.extend_from_slice(b"\x1b[?1000h");
    }
    if mode.contains(TermMode::MOUSE_DRAG) {
        out.extend_from_slice(b"\x1b[?1002h");
    }
    if mode.contains(TermMode::MOUSE_MOTION) {
        out.extend_from_slice(b"\x1b[?1003h");
    }
    if mode.contains(TermMode::UTF8_MOUSE) {
        out.extend_from_slice(b"\x1b[?1005h");
    }
    if mode.contains(TermMode::SGR_MOUSE) {
        out.extend_from_slice(b"\x1b[?1006h");
    }

    let mut kitty_flags: u8 = 0;
    if mode.contains(TermMode::DISAMBIGUATE_ESC_CODES) {
        kitty_flags |= 1;
    }
    if mode.contains(TermMode::REPORT_EVENT_TYPES) {
        kitty_flags |= 2;
    }
    if mode.contains(TermMode::REPORT_ALTERNATE_KEYS) {
        kitty_flags |= 4;
    }
    if mode.contains(TermMode::REPORT_ALL_KEYS_AS_ESC) {
        kitty_flags |= 8;
    }
    if mode.contains(TermMode::REPORT_ASSOCIATED_TEXT) {
        kitty_flags |= 16;
    }
    if kitty_flags != 0 {
        let _ = write!(out, "\x1b[>{kitty_flags}u");
    }

    out
}

/// Copies up to `limit` lines of scrollback history starting `offset` lines
/// above the visible screen (`offset = 0` ends at `Line(-1)`). Returned in
/// chronological order (oldest first).
pub(crate) fn scrollback<T>(
    term: &alacritty_terminal::Term<T>,
    offset: usize,
    limit: usize,
) -> ScrollbackSlice {
    if term.mode().contains(TermMode::ALT_SCREEN) {
        return ScrollbackSlice { total: 0, offset: 0, lines: Vec::new() };
    }
    let grid = term.grid();
    let cols = grid.columns();
    let total = grid.history_size();
    let offset = offset.min(total);
    let count = limit.min(total - offset);
    let mut lines = Vec::with_capacity(count);
    if count > 0 {
        let oldest = -((offset + count) as i32);
        let newest = -((offset + 1) as i32);
        for line in oldest..=newest {
            lines.push(snapshot_line(grid, Line(line), cols));
        }
    }
    ScrollbackSlice { total, offset, lines }
}
