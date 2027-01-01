//! Messages specific to the Remote Control WebSocket. Requests and responses
//! otherwise reuse the control socket's `{id, method, params}` /
//! `{id, ok, result | error}` shapes; see `docs/remote-protocol.md`.

use loom_core::control::SessionView;
use loom_core::models::{Question, SessionStatus};
use loom_term::snapshot::{ScreenCursor, ScreenLine, ScreenSnapshot};
use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u32 = 2;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelloParams {
    pub token: String,
    #[serde(default)]
    pub protocol: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PairParams {
    pub code: String,
    pub device_name: String,
}

/// Returned by `hello` and `pair`. `token` is only set by `pair`; the client
/// keeps it and sends it in every later `hello`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Welcome {
    pub protocol: u32,
    pub device_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_id: Option<String>,
    pub server_name: String,
    pub loom_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerminalParams {
    pub session_id: String,
}

/// `terminal.resize`: the phone's viewport, in cells.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResizeParams {
    pub session_id: String,
    pub cols: u16,
    pub rows: u16,
}

fn default_scrollback_limit() -> usize {
    200
}

/// `terminal.scrollback`: request a page of scrollback history lines above the
/// visible screen.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScrollbackParams {
    pub session_id: String,
    #[serde(default)]
    pub offset: usize,
    #[serde(default = "default_scrollback_limit")]
    pub limit: usize,
}

/// Maximum number of scrollback lines returned per `terminal.scrollback` call.
pub const MAX_SCROLLBACK_LIMIT: usize = 500;

/// `terminal.scroll`: forward a vertical scroll gesture (positive = up,
/// negative = down) to a program using mouse reporting or alternate scroll.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScrollParams {
    pub session_id: String,
    pub lines: i32,
}

/// The sizes a phone may ask for; anything outside is clamped.
pub const RESIZE_COLS: std::ops::RangeInclusive<u16> = 20..=500;
pub const RESIZE_ROWS: std::ops::RangeInclusive<u16> = 5..=300;

/// Sent without a request: `{"event": "...", "data": {...}}`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventMessage<T> {
    pub event: String,
    pub data: T,
}

pub const EVENT_SESSION_UPDATED: &str = "session.updated";
pub const EVENT_QUESTION_CREATED: &str = "question.created";
pub const EVENT_STATE_CHANGED: &str = "state.changed";
pub const EVENT_TERMINAL_FRAME: &str = "terminal.frame";
pub const EVENT_TERMINAL_STREAM_INIT: &str = "terminal.stream.init";
pub const EVENT_TERMINAL_BYTES: &str = "terminal.bytes";
pub const EVENT_TERMINAL_CLOSED: &str = "terminal.closed";

/// A session changed. `previous_status` is what this connection last saw.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionEvent {
    pub session: SessionView,
    pub previous_status: Option<SessionStatus>,
    pub workstream_title: String,
    pub workstream_muted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuestionEvent {
    pub question: Question,
    pub session_title: String,
    pub workstream_title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameLine {
    pub row: usize,
    #[serde(flatten)]
    pub line: ScreenLine,
}

/// The rows of a session's screen that changed. When `full` is set, every
/// row is included and the client should start over (the size changed, or
/// it's the first frame).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalFrame {
    pub session_id: String,
    pub full: bool,
    pub cols: usize,
    pub rows: usize,
    pub fg: u32,
    pub bg: u32,
    pub cursor: ScreenCursor,
    pub lines: Vec<FrameLine>,
    /// A phone holds the terminal's size (see `terminal.resize`). It goes
    /// back to false when that's released or the desktop takes it back.
    pub remote_sized: bool,
    /// Scrollback history lines available above the visible screen.
    #[serde(default)]
    pub history_lines: usize,
    /// True when the program running in the terminal handles scroll events itself.
    #[serde(default)]
    pub mouse_scroll: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerminalClosed {
    pub session_id: String,
}

/// Initial raw-byte replay sent right after `terminal.stream.subscribe` (and
/// again on resync if a client lags behind the broadcast buffer).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalStreamInit {
    pub session_id: String,
    pub cols: usize,
    pub rows: usize,
    pub remote_sized: bool,
    pub seq: u64,
    pub truncated: bool,
    pub data_b64: String,
}

/// Live raw terminal output chunk pushed after [`TerminalStreamInit`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalBytes {
    pub session_id: String,
    pub seq: u64,
    #[serde(default)]
    pub reset: bool,
    /// When present, the server resized the terminal to `(cols, rows)` right
    /// before emitting `data_b64`. Clients should resize their local emulator
    /// in-band before feeding `data_b64`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cols: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<usize>,
    pub data_b64: String,
}

/// The frame that takes a client from `prev` to `next`, or `None` when
/// nothing changed.
pub fn diff_frame(
    session_id: &str,
    prev: Option<&ScreenSnapshot>,
    next: &ScreenSnapshot,
) -> Option<TerminalFrame> {
    let full = prev.is_none_or(|p| {
        p.cols != next.cols
            || p.rows != next.rows
            || p.fg != next.fg
            || p.bg != next.bg
            || p.remote_sized != next.remote_sized
    });
    let lines: Vec<FrameLine> = next
        .lines
        .iter()
        .enumerate()
        .filter(|(i, line)| full || prev.and_then(|p| p.lines.get(*i)) != Some(*line))
        .map(|(row, line)| FrameLine { row, line: line.clone() })
        .collect();
    if !full
        && lines.is_empty()
        && prev.is_some_and(|p| {
            p.cursor == next.cursor
                && p.history_lines == next.history_lines
                && p.mouse_scroll == next.mouse_scroll
        })
    {
        return None;
    }
    Some(TerminalFrame {
        session_id: session_id.to_string(),
        full,
        cols: next.cols,
        rows: next.rows,
        fg: next.fg,
        bg: next.bg,
        cursor: next.cursor,
        lines,
        remote_sized: next.remote_sized,
        history_lines: next.history_lines,
        mouse_scroll: next.mouse_scroll,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use loom_term::snapshot::ScreenSpan;

    fn snap(rows: &[&str], cursor_col: usize) -> ScreenSnapshot {
        ScreenSnapshot {
            cols: 10,
            rows: rows.len(),
            fg: 0xffffff,
            bg: 0,
            cursor: ScreenCursor { row: 0, col: cursor_col, visible: true },
            lines: rows
                .iter()
                .map(|t| ScreenLine {
                    spans: vec![ScreenSpan { text: t.to_string(), fg: None, bg: None, style: 0 }],
                })
                .collect(),
            remote_sized: false,
            history_lines: 0,
            mouse_scroll: false,
        }
    }

    #[test]
    fn first_frame_is_full() {
        let f = diff_frame("s", None, &snap(&["a", "b"], 0)).unwrap();
        assert!(f.full);
        assert_eq!(f.lines.len(), 2);
    }

    #[test]
    fn later_frames_carry_only_changed_rows() {
        let a = snap(&["a", "b", "c"], 0);
        let b = snap(&["a", "B", "c"], 0);
        let f = diff_frame("s", Some(&a), &b).unwrap();
        assert!(!f.full);
        assert_eq!(f.lines.len(), 1);
        assert_eq!(f.lines[0].row, 1);
        assert!(diff_frame("s", Some(&b), &b).is_none());
    }

    #[test]
    fn a_change_of_owner_sends_a_full_frame() {
        let a = snap(&["a"], 0);
        let mut b = a.clone();
        b.remote_sized = true;
        let f = diff_frame("s", Some(&a), &b).unwrap();
        assert!(f.full);
        assert!(f.remote_sized);
    }

    #[test]
    fn cursor_moves_alone_still_send_a_frame() {
        let f = diff_frame("s", Some(&snap(&["a"], 0)), &snap(&["a"], 1)).unwrap();
        assert!(f.lines.is_empty());
        assert_eq!(f.cursor.col, 1);
    }

    #[test]
    fn resize_sends_a_full_frame() {
        let f = diff_frame("s", Some(&snap(&["a"], 0)), &snap(&["a", "b"], 0)).unwrap();
        assert!(f.full);
        assert_eq!(f.lines.len(), 2);
    }

    #[test]
    fn frame_lines_flatten_spans() {
        let f = diff_frame("s", None, &snap(&["hi"], 0)).unwrap();
        let json = serde_json::to_value(&f.lines[0]).unwrap();
        assert_eq!(json, serde_json::json!({"row": 0, "spans": [{"text": "hi"}]}));
    }

    #[test]
    fn history_or_mouse_scroll_change_emits_delta_frame() {
        let a = snap(&["a"], 0);
        let mut b = a.clone();
        b.history_lines = 12;
        let f = diff_frame("s", Some(&a), &b).unwrap();
        assert!(!f.full);
        assert!(f.lines.is_empty());
        assert_eq!(f.history_lines, 12);

        let mut c = b.clone();
        c.mouse_scroll = true;
        let f2 = diff_frame("s", Some(&b), &c).unwrap();
        assert!(!f2.full);
        assert!(f2.mouse_scroll);
    }
}
