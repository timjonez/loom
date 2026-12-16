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
