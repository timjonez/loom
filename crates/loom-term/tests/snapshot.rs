use loom_term::snapshot::{STYLE_BOLD, STYLE_INVERSE};
use loom_term::{TermIo, TerminalBackend};
use std::sync::Arc;

struct NullIo;

impl TermIo for NullIo {
    fn write(&self, _data: Vec<u8>) {}
    fn resize(&self, _cols: u16, _rows: u16, _w: u16, _h: u16) {}
}

fn backend() -> (TerminalBackend, loom_term::TermFeeder) {
    TerminalBackend::new(1, loom_term::noop_repaint(), Arc::new(NullIo), false)
}

#[test]
fn snapshot_groups_cells_into_styled_spans() {
    let (backend, mut feeder) = backend();
    feeder.resize(20, 4);
    feeder.feed(b"plain \x1b[1;38;2;255;0;0mred\x1b[0m\r\n\x1b[7minv\x1b[0m");

    let snap = backend.screen_snapshot();
    assert_eq!((snap.cols, snap.rows), (20, 4));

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
    let (backend, mut feeder) = backend();
    feeder.resize(10, 2);
    feeder.feed(b"hi");
    let json = serde_json::to_string(&backend.screen_snapshot()).unwrap();
    assert!(json.contains(r#"{"text":"hi"}"#), "{json}");
}
