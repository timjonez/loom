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
