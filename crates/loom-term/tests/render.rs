use loom_term::{TermIo, TerminalBackend, TerminalMode, TerminalView, format_paste_bytes};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Recorder {
    writes: Mutex<Vec<u8>>,
    sizes: Mutex<Vec<(u16, u16)>>,
}

impl TermIo for Recorder {
    fn write(&self, data: Vec<u8>) {
        self.writes.lock().unwrap().extend(data);
    }
    fn resize(&self, cols: u16, rows: u16, _w: u16, _h: u16) {
        self.sizes.lock().unwrap().push((cols, rows));
    }
}

#[test]
fn renders_fed_output_and_forwards_typing_and_size() {
    let ctx = egui::Context::default();
    let io = Arc::new(Recorder::default());
    let (mut backend, mut feeder) = TerminalBackend::new(1, ctx.clone(), io.clone(), true);
    feeder.feed(b"\x1b[31mhello\x1b[0m world\r\nsecond line");
    assert!(backend.text_tail(5).contains("hello world\nsecond line"));

    let frame = |events: Vec<egui::Event>, backend: &mut TerminalBackend| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))),
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let view = TerminalView::new(ui, backend).set_focus(true);
                ui.add(view);
            });
        });
    };
    frame(Vec::new(), &mut backend);
    frame(vec![egui::Event::Text("ls".into())], &mut backend);

    assert_eq!(io.writes.lock().unwrap().as_slice(), b"ls");
    let sizes = io.sizes.lock().unwrap();
    assert!(!sizes.is_empty(), "the view resizes the terminal to fit");
    assert!(sizes.iter().all(|&(c, r)| c > 10 && r > 5), "{sizes:?}");
}

#[test]
fn format_paste_bytes_respects_bracketed_paste() {
    assert_eq!(
        format_paste_bytes("/tmp/a.png", TerminalMode::empty()),
        b"/tmp/a.png"
    );
    assert_eq!(
        format_paste_bytes("/tmp/a.png", TerminalMode::BRACKETED_PASTE),
        b"\x1b[200~/tmp/a.png\x1b[201~"
    );
}

#[test]
fn detects_swallowed_paste_shortcut_on_v_release() {
    let ctx = egui::Context::default();
    let io = Arc::new(Recorder::default());
    let (mut backend, _feeder) = TerminalBackend::new(1, ctx.clone(), io.clone(), true);

    let mut run_frame = |events: Vec<egui::Event>, modifiers: egui::Modifiers| {
        let mut empty_paste = None;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))),
            modifiers,
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let view = TerminalView::new(ui, &mut backend)
                    .set_focus(true)
                    .on_empty_paste(&mut empty_paste);
                ui.add(view);
            });
        });
        empty_paste
    };

    // Focus the terminal first.
    assert!(run_frame(Vec::new(), egui::Modifiers::NONE).is_none());

    // Normal V press + release does NOT trigger empty_paste.
    assert!(
        run_frame(
            vec![
                egui::Event::Key {
                    key: egui::Key::V,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::Key {
                    key: egui::Key::V,
                    physical_key: None,
                    pressed: false,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            egui::Modifiers::NONE,
        )
        .is_none()
    );

    // Event::Paste followed by V release does NOT trigger empty_paste.
    assert!(
        run_frame(
            vec![
                egui::Event::Paste("hello".into()),
                egui::Event::Key {
                    key: egui::Key::V,
                    physical_key: None,
                    pressed: false,
                    repeat: false,
                    modifiers: egui::Modifiers::COMMAND,
                },
            ],
            egui::Modifiers::COMMAND,
        )
        .is_none()
    );

    // V release with COMMAND and no preceding Paste or V press DOES trigger empty_paste.
    let mods = run_frame(
        vec![egui::Event::Key {
            key: egui::Key::V,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        }],
        egui::Modifiers::COMMAND,
    );
    assert_eq!(mods, Some(egui::Modifiers::COMMAND));
}
