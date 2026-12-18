use loom_term::{TermIo, TerminalBackend, TerminalView};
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

/// Runs one frame of a terminal view filling an 800x600 screen.
fn wheel_frame(
    ctx: &egui::Context,
    backend: &mut TerminalBackend,
    focus: bool,
    events: Vec<egui::Event>,
) {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))),
        events,
        ..Default::default()
    };
    let _ = ctx.run(input, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let view = TerminalView::new(ui, backend).set_focus(focus);
            ui.add(view);
        });
    });
}

fn wheel_up(lines: f32) -> Vec<egui::Event> {
    vec![
        egui::Event::PointerMoved(egui::pos2(200.0, 200.0)),
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, lines),
            modifiers: egui::Modifiers::NONE,
        },
    ]
}

#[test]
fn wheel_scrolls_scrollback_without_focus() {
    let ctx = egui::Context::default();
    let io = Arc::new(Recorder::default());
    let (mut backend, mut feeder) = TerminalBackend::new(1, ctx.clone(), io.clone(), true);
    wheel_frame(&ctx, &mut backend, false, Vec::new());
    for i in 0..200 {
        feeder.feed(format!("line {i}\r\n").as_bytes());
    }
    wheel_frame(&ctx, &mut backend, false, Vec::new());
    assert_eq!(backend.last_content().grid.display_offset(), 0);

    wheel_frame(&ctx, &mut backend, false, wheel_up(3.0));
    wheel_frame(&ctx, &mut backend, false, Vec::new());
    assert_eq!(backend.last_content().grid.display_offset(), 3);
    assert!(io.writes.lock().unwrap().is_empty(), "nothing is sent to the program");
}

#[test]
fn wheel_is_reported_to_programs_that_capture_the_mouse() {
    let ctx = egui::Context::default();
    let io = Arc::new(Recorder::default());
    let (mut backend, mut feeder) = TerminalBackend::new(1, ctx.clone(), io.clone(), true);
    wheel_frame(&ctx, &mut backend, true, Vec::new());
    // Alt screen, button-event mouse tracking, SGR encoding: what TUIs like
    // Claude Code and opencode turn on.
    feeder.feed(b"\x1b[?1049h\x1b[?1002h\x1b[?1006h");
    wheel_frame(&ctx, &mut backend, true, Vec::new());

    wheel_frame(&ctx, &mut backend, true, wheel_up(2.0));
    let writes = String::from_utf8(io.writes.lock().unwrap().clone()).unwrap();
    assert!(writes.starts_with("\x1b[<64;"), "{writes:?}");
    assert_eq!(writes.matches("\x1b[<64;").count(), 2, "{writes:?}");
    assert!(writes.ends_with('M'), "{writes:?}");
}

#[test]
fn wheel_sends_arrows_on_alt_screen_without_mouse_capture() {
    let ctx = egui::Context::default();
    let io = Arc::new(Recorder::default());
    let (mut backend, mut feeder) = TerminalBackend::new(1, ctx.clone(), io.clone(), true);
    wheel_frame(&ctx, &mut backend, true, Vec::new());
    feeder.feed(b"\x1b[?1049h");
    wheel_frame(&ctx, &mut backend, true, Vec::new());

    wheel_frame(&ctx, &mut backend, true, wheel_up(2.0));
    assert_eq!(io.writes.lock().unwrap().as_slice(), b"\x1bOA\x1bOA");
}
