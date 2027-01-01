use loom_term::snapshot::{STYLE_BOLD, STYLE_INVERSE};
use loom_term::{TermIo, TerminalBackend};
use std::sync::{Arc, Mutex};

struct RecordingIo(Mutex<Vec<u8>>);

impl RecordingIo {
    fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new(Vec::new())))
    }

    fn take(&self) -> Vec<u8> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

impl TermIo for RecordingIo {
    fn write(&self, data: Vec<u8>) {
        self.0.lock().unwrap().extend_from_slice(&data);
    }
    fn resize(&self, _cols: u16, _rows: u16, _w: u16, _h: u16) {}
}

fn backend() -> (TerminalBackend, loom_term::TermFeeder, Arc<RecordingIo>) {
    let io = RecordingIo::new();
    let (b, f) = TerminalBackend::new(1, loom_term::noop_repaint(), io.clone(), false);
    (b, f, io)
}

#[test]
fn snapshot_groups_cells_into_styled_spans() {
    let (backend, mut feeder, _) = backend();
    feeder.resize(20, 4);
    feeder.feed(b"plain \x1b[1;38;2;255;0;0mred\x1b[0m\r\n\x1b[7minv\x1b[0m");

    let snap = backend.screen_snapshot();
    assert_eq!((snap.cols, snap.rows), (20, 4));
    assert_eq!(snap.history_lines, 0);
    assert!(!snap.mouse_scroll);

    let first = &snap.lines[0].spans;
    assert_eq!(first.len(), 2, "{first:?}");
    assert_eq!(first[0].text, "plain ");
    assert_eq!(first[0].fg, None);
    assert_eq!(first[1].text, "red");
    assert_eq!(first[1].fg, Some(0xff0000));
    assert_eq!(first[1].style, STYLE_BOLD);

    let second = &snap.lines[1].spans;
    assert_eq!(second[0].text, "inv");
    assert_eq!(second[0].style, STYLE_INVERSE);

    assert!(snap.lines[2].spans.is_empty(), "blank rows carry no spans");
    assert_eq!(snap.cursor.row, 1);
    assert_eq!(snap.cursor.col, 3);
    assert!(snap.cursor.visible);
}

#[test]
fn snapshot_serializes_compactly() {
    let (backend, mut feeder, _) = backend();
    feeder.resize(10, 2);
    feeder.feed(b"hi");
    let json = serde_json::to_string(&backend.screen_snapshot()).unwrap();
    assert!(json.contains(r#"{"text":"hi"}"#), "{json}");
}

#[test]
fn vt_snapshot_roundtrips_screen_scrollback_styles_and_modes() {
    let (mut src, mut src_feeder, _) = backend();
    src_feeder.resize(40, 6);

    // Emit scrollback, styles, colors, wrapped lines, then resize and emit more.
    for i in 0..10 {
        src_feeder.feed(format!("history line {i}\r\n").as_bytes());
    }
    src_feeder.feed(
        b"\x1b[1;38;2;255;128;0mbold orange\x1b[0m \x1b[48;5;24;37mbg256\x1b[0m\r\n",
    );
    // Long line that wraps across 40 cols.
    src_feeder.feed(b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ\r\n");
    src_feeder.feed(b"\x1b[7minverse\x1b[0m\x1b[?2004h\x1b[?1006h\x1b[?25l");

    // Resize mid-session (simulating phone/fullscreen resize) and draw at new width.
    src_feeder.resize(50, 8);
    src_feeder.feed(b"\x1b[2;5Hafter resize");

    let vt = src.vt_snapshot(500);
    let (cols, rows) = src.dimensions();

    let (mut dst, mut dst_feeder, _) = backend();
    dst_feeder.resize(cols as u16, rows as u16);
    dst_feeder.feed(b"\x1bc");
    dst_feeder.feed(&vt);

    assert_eq!(dst.screen_snapshot(), src.screen_snapshot());
    assert_eq!(dst.text_tail(500), src.text_tail(500));
    assert_eq!(
        dst.sync().terminal_mode,
        src.sync().terminal_mode,
        "terminal modes should roundtrip"
    );
}

#[test]
fn vt_snapshot_roundtrips_alt_screen_tui() {
    let (mut src, mut src_feeder, _) = backend();
    src_feeder.resize(30, 5);
    src_feeder.feed(b"primary line\r\n");
    src_feeder.feed(b"\x1b[?1049h\x1b[2J\x1b[1;1H\x1b[32mTUI Header\x1b[0m");
    src_feeder.feed(b"\x1b[5;1HStatus bar\x1b[3;10H\x1b[?1002h\x1b[?1006h");

    let vt = src.vt_snapshot(500);
    let (cols, rows) = src.dimensions();

    let (mut dst, mut dst_feeder, _) = backend();
    dst_feeder.resize(cols as u16, rows as u16);
    dst_feeder.feed(b"\x1bc");
    dst_feeder.feed(&vt);

    assert_eq!(dst.screen_snapshot(), src.screen_snapshot());
    assert_eq!(dst.sync().terminal_mode, src.sync().terminal_mode);
}

fn line_text(line: &loom_term::snapshot::ScreenLine) -> String {
    line.spans.iter().map(|s| s.text.as_str()).collect()
}

#[test]
fn scrollback_snapshot_pages_chronologically() {
    let (backend, mut feeder, _) = backend();
    feeder.resize(20, 3);
    for i in 0..10 {
        feeder.feed(format!("line {i}\r\n").as_bytes());
    }

    let snap = backend.screen_snapshot();
    assert!(snap.history_lines >= 7, "expected scrollback, got {}", snap.history_lines);

    // First page: 3 most recent scrollback lines, oldest first.
    let page1 = backend.scrollback_snapshot(0, 3);
    assert_eq!(page1.total, snap.history_lines);
    assert_eq!(page1.offset, 0);
    assert_eq!(page1.lines.len(), 3);

    // Second page: next 3 older lines.
    let page2 = backend.scrollback_snapshot(3, 3);
    assert_eq!(page2.offset, 3);
    assert_eq!(page2.lines.len(), 3);

    let combined: Vec<String> = page2
        .lines
        .iter()
        .chain(page1.lines.iter())
        .map(line_text)
        .collect();
    // Should be strictly increasing line numbers immediately preceding visible row 0.
    let first_visible = line_text(&snap.lines[0]);
    let expected_last_history = format!(
        "line {}",
        first_visible.strip_prefix("line ").unwrap().parse::<usize>().unwrap() - 1
    );
    assert_eq!(combined.last().unwrap(), &expected_last_history, "{combined:?}");
    assert_eq!(combined[0], "line 2");
    assert_eq!(combined[5], "line 7");
}

#[test]
fn remote_scroll_forwards_sgr_mouse_wheel_and_alt_scroll() {
    let (backend, mut feeder, io) = backend();
    feeder.resize(20, 10);

    // Enable SGR mouse reporting (DECSET 1000 + 1006).
    feeder.feed(b"\x1b[?1000h\x1b[?1006h");
    assert!(backend.screen_snapshot().mouse_scroll);

    backend.remote_scroll(2);
    let up = String::from_utf8(io.take()).unwrap();
    assert_eq!(up, "\x1b[<64;11;6M\x1b[<64;11;6M");

    backend.remote_scroll(-1);
    let down = String::from_utf8(io.take()).unwrap();
    assert_eq!(down, "\x1b[<65;11;6M");

    // Disable mouse reporting, enter alt screen (alternate scroll is on by default in alacritty).
    feeder.feed(b"\x1b[?1000l\x1b[?1006l\x1b[?1049h");
    let snap = backend.screen_snapshot();
    assert_eq!(snap.history_lines, 0);
    assert!(snap.mouse_scroll);
    assert!(backend.scrollback_snapshot(0, 10).lines.is_empty());

    backend.remote_scroll(2);
    assert_eq!(io.take(), b"\x1bOA\x1bOA");
    backend.remote_scroll(-1);
    assert_eq!(io.take(), b"\x1bOB");
}
