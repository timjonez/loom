use alacritty_terminal::grid::Dimensions;
use loom_term::{TermIo, TerminalBackend, TerminalMode, TerminalView, format_paste_bytes};
use std::sync::{Arc, Mutex};

/// Runs one headless egui frame and clears the returned texture deltas so
/// `epaint`'s drop guard doesn't panic in tests.
fn run_headless(
    ctx: &egui::Context,
    input: egui::RawInput,
    f: impl FnMut(&mut egui::Ui),
) -> egui::FullOutput {
    let mut out = ctx.run_ui(input, f);
    out.textures_delta.clear();
    out
}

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
        let _ = run_headless(&ctx, input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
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
fn view_refits_after_feeder_resizes_to_a_remote_size() {
    let ctx = egui::Context::default();
    let io = Arc::new(Recorder::default());
    let (mut backend, mut feeder) = TerminalBackend::new(1, ctx.clone(), io.clone(), true);
    wheel_frame(&ctx, &mut backend, false, Vec::new());
    let fitted = *io.sizes.lock().unwrap().last().expect("view sized the terminal");

    // A Rex repaint reports the size the remote had before our resize landed.
    feeder.resize(fitted.0 - 7, fitted.1 - 5);
    wheel_frame(&ctx, &mut backend, false, Vec::new());

    let grid = &backend.last_content().grid;
    assert_eq!((grid.columns() as u16, grid.screen_lines() as u16), fitted);
    assert_eq!(*io.sizes.lock().unwrap().last().unwrap(), fitted);
}

#[test]
fn shift_enter_is_distinct_from_enter() {
    let ctx = egui::Context::default();
    let io = Arc::new(Recorder::default());
    let (mut backend, _feeder) = TerminalBackend::new(1, ctx.clone(), io.clone(), true);
    let enter = |modifiers| egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    };
    wheel_frame(&ctx, &mut backend, true, Vec::new());
    wheel_frame(&ctx, &mut backend, true, vec![enter(egui::Modifiers::SHIFT)]);
    wheel_frame(&ctx, &mut backend, true, vec![enter(egui::Modifiers::NONE)]);
    assert_eq!(io.writes.lock().unwrap().as_slice(), b"\x1b\r\r");
}

#[cfg(not(target_os = "macos"))]
#[test]
fn every_key_reaches_the_program() {
    let ctx = egui::Context::default();
    let io = Arc::new(Recorder::default());
    let (mut backend, _feeder) = TerminalBackend::new(1, ctx.clone(), io.clone(), true);
    let key = |key, modifiers| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    };
    let ctrl_alt = egui::Modifiers::CTRL | egui::Modifiers::ALT;
    let cases: Vec<(egui::Modifiers, Vec<egui::Event>, &[u8])> = vec![
        (egui::Modifiers::NONE, vec![key(egui::Key::Escape, egui::Modifiers::NONE)], b"\x1b"),
        (egui::Modifiers::NONE, vec![key(egui::Key::F11, egui::Modifiers::NONE)], b"\x1b[23~"),
        (egui::Modifiers::CTRL, vec![key(egui::Key::Space, egui::Modifiers::CTRL)], b"\x00"),
        // The input layer delivers Ctrl+X as Cut, with no key event.
        (egui::Modifiers::CTRL, vec![egui::Event::Cut], b"\x18"),
        (
            egui::Modifiers::ALT,
            vec![key(egui::Key::X, egui::Modifiers::ALT), egui::Event::Text("x".into())],
            b"\x1bx",
        ),
        (
            egui::Modifiers::ALT | egui::Modifiers::SHIFT,
            vec![
                key(egui::Key::X, egui::Modifiers::ALT | egui::Modifiers::SHIFT),
                egui::Event::Text("X".into()),
            ],
            b"\x1bX",
        ),
        (egui::Modifiers::ALT, vec![key(egui::Key::Enter, egui::Modifiers::ALT)], b"\x1b\r"),
        (ctrl_alt, vec![key(egui::Key::A, ctrl_alt)], b"\x1b\x01"),
        // Alt combinations with their own sequence keep it.
        (egui::Modifiers::ALT, vec![key(egui::Key::ArrowLeft, egui::Modifiers::ALT)], b"\x1b[1;3D"),
    ];
    for (modifiers, events, expected) in cases {
        io.writes.lock().unwrap().clear();
        let mut frame_events = vec![egui::Event::ModifiersChanged(modifiers)];
        frame_events.extend(events.iter().cloned());
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))),
            events: frame_events,
            ..Default::default()
        };
        let _ = run_headless(&ctx, input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let view = TerminalView::new(ui, &mut backend).set_focus(true);
                ui.add(view);
            });
        });
        assert_eq!(io.writes.lock().unwrap().as_slice(), expected, "{events:?}");
    }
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
        let mut frame_events = vec![egui::Event::ModifiersChanged(modifiers)];
        frame_events.extend(events);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))),
            events: frame_events,
            ..Default::default()
        };
        let _ = run_headless(&ctx, input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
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
    let _ = run_headless(ctx, input, |ui| {
        egui::CentralPanel::default().show(ui, |ui| {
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
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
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

#[test]
fn answers_background_color_queries_with_the_active_theme() {
    loom_term::set_query_theme(loom_term::TerminalTheme::new(Box::new(
        loom_term::ColorPalette {
            background: "#fafbfd".into(),
            foreground: "#1c202a".into(),
            ..loom_term::ColorPalette::default()
        },
    )));
    let ctx = egui::Context::default();
    let io = Arc::new(Recorder::default());
    let (_backend, mut feeder) = TerminalBackend::new(1, ctx, io.clone(), true);
    feeder.feed(b"\x1b]11;?\x07\x1b]10;?\x1b\\");
    let reply = String::from_utf8(io.writes.lock().unwrap().clone()).unwrap();
    assert_eq!(
        reply,
        "\x1b]11;rgb:fafa/fbfb/fdfd\x07\x1b]10;rgb:1c1c/2020/2a2a\x1b\\"
    );

    // Without query answering (Rex answers upstream), nothing is written.
    let quiet = Arc::new(Recorder::default());
    let (_backend, mut feeder) = TerminalBackend::new(2, egui::Context::default(), quiet.clone(), false);
    feeder.feed(b"\x1b]11;?\x07");
    assert!(quiet.writes.lock().unwrap().is_empty());
}

/// Runs one focused frame with `modifiers` held for the whole frame.
fn mouse_frame(
    ctx: &egui::Context,
    backend: &mut TerminalBackend,
    modifiers: egui::Modifiers,
    events: Vec<egui::Event>,
) {
    let mut frame_events = vec![egui::Event::ModifiersChanged(modifiers)];
    frame_events.extend(events);
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))),
        events: frame_events,
        ..Default::default()
    };
    let _ = run_headless(ctx, input, |ui| {
        egui::CentralPanel::default().show(ui, |ui| {
            let view = TerminalView::new(ui, backend).set_focus(true);
            ui.add(view);
        });
    });
    backend.sync();
}

fn button(pos: egui::Pos2, pressed: bool, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers,
    }
}

/// Drags the left button from `from` to `to` over three frames.
fn drag(
    ctx: &egui::Context,
    backend: &mut TerminalBackend,
    modifiers: egui::Modifiers,
    from: egui::Pos2,
    to: egui::Pos2,
) {
    mouse_frame(ctx, backend, modifiers, vec![
        egui::Event::PointerMoved(from),
        button(from, true, modifiers),
    ]);
    mouse_frame(ctx, backend, modifiers, vec![egui::Event::PointerMoved(to)]);
    mouse_frame(ctx, backend, modifiers, vec![button(to, false, modifiers)]);
}

/// A terminal showing "hello world" on its first line, with `modes` fed after.
fn terminal_with_text(modes: &[u8]) -> (egui::Context, TerminalBackend, Arc<Recorder>) {
    let ctx = egui::Context::default();
    let io = Arc::new(Recorder::default());
    let (mut backend, mut feeder) = TerminalBackend::new(1, ctx.clone(), io.clone(), true);
    mouse_frame(&ctx, &mut backend, egui::Modifiers::NONE, Vec::new());
    feeder.feed(modes);
    feeder.feed(b"hello world");
    mouse_frame(&ctx, &mut backend, egui::Modifiers::NONE, Vec::new());
    io.writes.lock().unwrap().clear();
    (ctx, backend, io)
}

#[test]
fn dragging_highlights_text_in_a_plain_shell() {
    let (ctx, mut backend, io) = terminal_with_text(b"");
    drag(&ctx, &mut backend, egui::Modifiers::NONE, egui::pos2(9.0, 12.0), egui::pos2(400.0, 12.0));
    assert!(backend.last_content().selectable_range.is_some());
    assert!(backend.selectable_content().starts_with("hello world"), "{:?}", backend.selectable_content());
    assert!(io.writes.lock().unwrap().is_empty(), "nothing is sent to the shell");
}

#[test]
fn shift_drag_highlights_text_when_the_program_captures_the_mouse() {
    // Alt screen, button-event tracking, SGR: what Claude Code and opencode use.
    let (ctx, mut backend, io) = terminal_with_text(b"\x1b[?1049h\x1b[?1002h\x1b[?1006h");
    drag(&ctx, &mut backend, egui::Modifiers::SHIFT, egui::pos2(9.0, 12.0), egui::pos2(400.0, 12.0));
    assert!(backend.selectable_content().starts_with("hello world"), "{:?}", backend.selectable_content());
    assert!(io.writes.lock().unwrap().is_empty(), "the program does not see a shift-drag");
}

#[test]
fn plain_drag_is_reported_to_programs_that_capture_the_mouse() {
    let (ctx, mut backend, io) = terminal_with_text(b"\x1b[?1049h\x1b[?1002h\x1b[?1006h");
    drag(&ctx, &mut backend, egui::Modifiers::NONE, egui::pos2(9.0, 12.0), egui::pos2(400.0, 12.0));
    assert!(backend.last_content().selectable_range.is_none());
    let writes = String::from_utf8(io.writes.lock().unwrap().clone()).unwrap();
    assert!(writes.starts_with("\x1b[<0;1;1M"), "press: {writes:?}");
    assert!(writes.contains("\x1b[<32;"), "drag motion: {writes:?}");
    assert!(writes.ends_with('m'), "release: {writes:?}");
}

#[test]
fn plain_click_clears_a_highlight_when_the_program_captures_the_mouse() {
    let (ctx, mut backend, _io) = terminal_with_text(b"\x1b[?1049h\x1b[?1002h\x1b[?1006h");
    drag(&ctx, &mut backend, egui::Modifiers::SHIFT, egui::pos2(9.0, 12.0), egui::pos2(400.0, 12.0));
    assert!(backend.last_content().selectable_range.is_some());
    let at = egui::pos2(50.0, 12.0);
    mouse_frame(&ctx, &mut backend, egui::Modifiers::NONE, vec![
        egui::Event::PointerMoved(at),
        button(at, true, egui::Modifiers::NONE),
    ]);
    assert!(backend.last_content().selectable_range.is_none());
}

#[test]
fn copy_shortcut_puts_the_highlight_on_the_clipboard() {
    let (ctx, mut backend, io) = terminal_with_text(b"\x1b[?1049h\x1b[?1002h\x1b[?1006h");
    drag(&ctx, &mut backend, egui::Modifiers::SHIFT, egui::pos2(9.0, 12.0), egui::pos2(400.0, 12.0));
    let mods = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))),
        events: vec![egui::Event::ModifiersChanged(mods), egui::Event::Copy],
        ..Default::default()
    };
    let out = run_headless(&ctx, input, |ui| {
        egui::CentralPanel::default().show(ui, |ui| {
            let view = TerminalView::new(ui, &mut backend).set_focus(true);
            ui.add(view);
        });
    });
    let copied = out.platform_output.commands.iter().find_map(|c| match c {
        egui::OutputCommand::CopyText(t) => Some(t.clone()),
        _ => None,
    });
    assert!(copied.as_deref().is_some_and(|t| t.starts_with("hello world")), "{copied:?}");
    assert!(io.writes.lock().unwrap().is_empty(), "copy does not send ^C");
}

#[cfg(not(target_os = "macos"))]
fn ctrl_c_frame(ctx: &egui::Context, backend: &mut TerminalBackend) -> Option<String> {
    // egui-winit turns Ctrl+C into `Event::Copy` and drops the key.
    let mods = egui::Modifiers::CTRL | egui::Modifiers::COMMAND;
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))),
        events: vec![egui::Event::ModifiersChanged(mods), egui::Event::Copy],
        ..Default::default()
    };
    let out = run_headless(ctx, input, |ui| {
        egui::CentralPanel::default().show(ui, |ui| {
            let view = TerminalView::new(ui, backend).set_focus(true);
            ui.add(view);
        });
    });
    out.platform_output.commands.iter().find_map(|c| match c {
        egui::OutputCommand::CopyText(t) => Some(t.clone()),
        _ => None,
    })
}

#[cfg(not(target_os = "macos"))]
#[test]
fn ctrl_c_copies_a_highlight_instead_of_interrupting() {
    let (ctx, mut backend, io) = terminal_with_text(b"\x1b[?1049h\x1b[?1002h\x1b[?1006h");
    drag(&ctx, &mut backend, egui::Modifiers::SHIFT, egui::pos2(9.0, 12.0), egui::pos2(400.0, 12.0));
    let copied = ctrl_c_frame(&ctx, &mut backend);
    assert_eq!(copied.as_deref(), Some("hello world"));
    assert!(io.writes.lock().unwrap().is_empty(), "Ctrl+C with a highlight must not send ^C");
    assert!(backend.last_content().selectable_range.is_none(), "copy drops the highlight");

    let copied = ctrl_c_frame(&ctx, &mut backend);
    assert!(copied.is_none());
    assert_eq!(io.writes.lock().unwrap().as_slice(), b"\x03", "the next Ctrl+C interrupts");
}

#[cfg(not(target_os = "macos"))]
#[test]
fn ctrl_c_without_a_highlight_sends_ctrl_c() {
    let (ctx, mut backend, io) = terminal_with_text(b"");
    let copied = ctrl_c_frame(&ctx, &mut backend);
    assert!(copied.is_none());
    assert_eq!(io.writes.lock().unwrap().as_slice(), b"\x03");
}

#[cfg(not(target_os = "macos"))]
#[test]
fn copy_key_bindings_put_highlight_on_clipboard() {
    let cases = [
        (egui::Key::C, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT),
        (egui::Key::Insert, egui::Modifiers::COMMAND),
    ];
    for (key, mods) in cases {
        let (ctx, mut backend, io) = terminal_with_text(b"\x1b[?1049h\x1b[?1002h\x1b[?1006h");
        drag(
            &ctx,
            &mut backend,
            egui::Modifiers::SHIFT,
            egui::pos2(9.0, 12.0),
            egui::pos2(400.0, 12.0),
        );
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))),
            events: vec![
                egui::Event::ModifiersChanged(mods),
                egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: mods,
                },
            ],
            ..Default::default()
        };
        let out = run_headless(&ctx, input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let view = TerminalView::new(ui, &mut backend).set_focus(true);
                ui.add(view);
            });
        });
        let copied = out.platform_output.commands.iter().find_map(|c| match c {
            egui::OutputCommand::CopyText(t) => Some(t.clone()),
            _ => None,
        });
        assert!(
            copied.as_deref().is_some_and(|t| t.starts_with("hello world")),
            "{key:?} + {mods:?}: {copied:?}"
        );
        assert!(io.writes.lock().unwrap().is_empty(), "{key:?} + {mods:?} does not write to pty");
    }
}

#[cfg(not(target_os = "macos"))]
#[test]
fn paste_key_bindings_request_and_write_clipboard_text() {
    let cases = [
        (egui::Key::V, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT),
        (egui::Key::Insert, egui::Modifiers::SHIFT),
    ];
    for (key, mods) in cases {
        // Enable bracketed paste mode so we verify paste formatting too.
        let (ctx, mut backend, io) = terminal_with_text(b"\x1b[?2004h");
        let press_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))),
            events: vec![
                egui::Event::ModifiersChanged(mods),
                egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: mods,
                },
            ],
            ..Default::default()
        };
        let out = run_headless(&ctx, press_input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let view = TerminalView::new(ui, &mut backend).set_focus(true);
                ui.add(view);
            });
        });
        let requested = out.viewport_output.values().any(|v| {
            v.commands
                .iter()
                .any(|c| matches!(c, egui::ViewportCommand::RequestPaste))
        });
        assert!(requested, "{key:?} + {mods:?} should request clipboard paste");

        // Next frame: eframe delivers Event::Paste even if modifiers were released.
        let paste_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))),
            events: vec![
                egui::Event::ModifiersChanged(egui::Modifiers::NONE),
                egui::Event::Paste("remote text".into()),
            ],
            ..Default::default()
        };
        let _ = run_headless(&ctx, paste_input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let view = TerminalView::new(ui, &mut backend).set_focus(true);
                ui.add(view);
            });
        });
        assert_eq!(
            io.writes.lock().unwrap().as_slice(),
            b"\x1b[200~remote text\x1b[201~",
            "{key:?} + {mods:?} should paste text instead of ^V"
        );
    }
}

#[cfg(not(target_os = "macos"))]
#[test]
fn paste_key_binding_falls_back_to_empty_paste_when_clipboard_has_no_text() {
    let (ctx, mut backend, io) = terminal_with_text(b"");
    let mods = egui::Modifiers::SHIFT;
    let press_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))),
        events: vec![
            egui::Event::ModifiersChanged(mods),
            egui::Event::Key {
                key: egui::Key::Insert,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: mods,
            },
        ],
        ..Default::default()
    };
    let mut empty_paste = None;
    let _ = run_headless(&ctx, press_input, |ui| {
        egui::CentralPanel::default().show(ui, |ui| {
            let view = TerminalView::new(ui, &mut backend)
                .set_focus(true)
                .on_empty_paste(&mut empty_paste);
            ui.add(view);
        });
    });
    assert!(empty_paste.is_none(), "not fired on the requesting frame");

    // Next frame: RequestPaste yielded neither Paste nor PasteImage (e.g. Wayland image).
    let empty_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))),
        ..Default::default()
    };
    let _ = run_headless(&ctx, empty_input, |ui| {
        egui::CentralPanel::default().show(ui, |ui| {
            let view = TerminalView::new(ui, &mut backend)
                .set_focus(true)
                .on_empty_paste(&mut empty_paste);
            ui.add(view);
        });
    });
    assert_eq!(empty_paste, Some(mods), "hands off to image paste on next frame");
    assert!(io.writes.lock().unwrap().is_empty(), "does not send ^V");
}

#[test]
fn ctrl_v_pastes_clipboard_text_instead_of_sending_ctrl_v() {
    // egui-winit turns Ctrl+V into `Event::Paste` carrying the clipboard
    // text. Sending ^V instead made the program read the clipboard itself,
    // which fails on remote hosts.
    let (ctx, mut backend, io) = terminal_with_text(b"\x1b[?2004h");
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))),
        events: vec![
            egui::Event::ModifiersChanged(egui::Modifiers::COMMAND),
            egui::Event::Paste("hello".into()),
        ],
        ..Default::default()
    };
    let _ = run_headless(&ctx, input, |ui| {
        egui::CentralPanel::default().show(ui, |ui| {
            let view = TerminalView::new(ui, &mut backend).set_focus(true);
            ui.add(view);
        });
    });
    assert_eq!(io.writes.lock().unwrap().as_slice(), b"\x1b[200~hello\x1b[201~");
}

#[test]
fn html_data_uri_image_paste_routes_to_image_callback_instead_of_pty() {
    let html = "<html><head></head><body><img src=\"data:image/png;base64,\
        iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==\" \
        alt=\"\"></body></html>";
    let (ctx, mut backend, io) = terminal_with_text(b"\x1b[?2004h");
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))),
        events: vec![
            egui::Event::ModifiersChanged(egui::Modifiers::COMMAND),
            egui::Event::Paste(html.into()),
        ],
        ..Default::default()
    };
    let mut empty_paste = None;
    let mut pasted_image = None;
    let _ = run_headless(&ctx, input, |ui| {
        egui::CentralPanel::default().show(ui, |ui| {
            let view = TerminalView::new(ui, &mut backend)
                .set_focus(true)
                .on_empty_paste(&mut empty_paste)
                .on_paste_image(&mut pasted_image);
            ui.add(view);
        });
    });

    assert!(
        io.writes.lock().unwrap().is_empty(),
        "raw HTML data-URI image must not be written to PTY"
    );
    assert!(empty_paste.is_none(), "should not also trigger empty_paste");
    let (bytes, ext) = pasted_image.expect("should decode image from HTML paste");
    assert_eq!(ext, "png");
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
}

#[test]
fn html_with_visible_text_still_pastes_as_text() {
    let html = "<html><body>caption <img src=\"data:image/png;base64,\
        iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==\">\
        </body></html>";
    let (ctx, mut backend, io) = terminal_with_text(b"\x1b[?2004h");
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))),
        events: vec![egui::Event::Paste(html.into())],
        ..Default::default()
    };
    let mut pasted_image = None;
    let _ = run_headless(&ctx, input, |ui| {
        egui::CentralPanel::default().show(ui, |ui| {
            let view = TerminalView::new(ui, &mut backend)
                .set_focus(true)
                .on_paste_image(&mut pasted_image);
            ui.add(view);
        });
    });

    assert!(pasted_image.is_none());
    let expected = format!("\x1b[200~{html}\x1b[201~");
    assert_eq!(io.writes.lock().unwrap().as_slice(), expected.as_bytes());
}

#[cfg(not(target_os = "macos"))]
#[test]
fn ctrl_shift_c_with_real_winit_modifiers_copies_instead_of_sending_ctrl_c() {
    // On Linux and Windows, egui-winit sets BOTH `ctrl` and `command` when Ctrl is held.
    let mods = egui::Modifiers::CTRL | egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
    let (ctx, mut backend, io) = terminal_with_text(b"\x1b[?1049h\x1b[?1002h\x1b[?1006h");
    drag(
        &ctx,
        &mut backend,
        egui::Modifiers::SHIFT,
        egui::pos2(9.0, 12.0),
        egui::pos2(400.0, 12.0),
    );
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))),
        events: vec![
            egui::Event::ModifiersChanged(mods),
            egui::Event::Key {
                key: egui::Key::C,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: mods,
            },
        ],
        ..Default::default()
    };
    let out = run_headless(&ctx, input, |ui| {
        egui::CentralPanel::default().show(ui, |ui| {
            let view = TerminalView::new(ui, &mut backend).set_focus(true);
            ui.add(view);
        });
    });
    let copied = out.platform_output.commands.iter().find_map(|c| match c {
        egui::OutputCommand::CopyText(t) => Some(t.clone()),
        _ => None,
    });
    assert_eq!(copied.as_deref(), Some("hello world"));
    assert!(io.writes.lock().unwrap().is_empty(), "Ctrl+Shift+C must not send ^C");
}

#[cfg(not(target_os = "macos"))]
#[test]
fn ctrl_shift_v_with_real_winit_modifiers_requests_paste_instead_of_sending_ctrl_v() {
    let mods = egui::Modifiers::CTRL | egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
    let (ctx, mut backend, io) = terminal_with_text(b"\x1b[?2004h");
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))),
        events: vec![
            egui::Event::ModifiersChanged(mods),
            egui::Event::Key {
                key: egui::Key::V,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: mods,
            },
        ],
        ..Default::default()
    };
    let out = run_headless(&ctx, input, |ui| {
        egui::CentralPanel::default().show(ui, |ui| {
            let view = TerminalView::new(ui, &mut backend).set_focus(true);
            ui.add(view);
        });
    });
    let requested = out.viewport_output.values().any(|v| {
        v.commands
            .iter()
            .any(|c| matches!(c, egui::ViewportCommand::RequestPaste))
    });
    assert!(requested, "Ctrl+Shift+V must request clipboard paste");
    assert!(io.writes.lock().unwrap().is_empty(), "Ctrl+Shift+V must not send ^V");
}

#[test]
fn osc52_copies_to_clipboard_regardless_of_answer_queries() {
    for answer_queries in [true, false] {
        let ctx = egui::Context::default();
        let io = Arc::new(Recorder::default());
        let (mut backend, mut feeder) =
            TerminalBackend::new(1, ctx.clone(), io.clone(), answer_queries);
        // "copied via osc52" base64-encoded is "Y29waWVkIHZpYSBvc2M1Mg=="
        feeder.feed(b"\x1b]52;c;Y29waWVkIHZpYSBvc2M1Mg==\x07");
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            ..Default::default()
        };
        let out = run_headless(&ctx, input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                let view = TerminalView::new(ui, &mut backend);
                ui.add(view);
            });
        });
        let copied = out.platform_output.commands.iter().find_map(|c| match c {
            egui::OutputCommand::CopyText(t) => Some(t.clone()),
            _ => None,
        });
        assert_eq!(
            copied.as_deref(),
            Some("copied via osc52"),
            "answer_queries={answer_queries}"
        );
    }
}

#[test]
fn multiline_selection_preserves_newlines_and_trims_trailing_cells() {
    let ctx = egui::Context::default();
    let io = Arc::new(Recorder::default());
    let (mut backend, mut feeder) = TerminalBackend::new(1, ctx.clone(), io.clone(), true);
    mouse_frame(&ctx, &mut backend, egui::Modifiers::NONE, Vec::new());
    feeder.feed(b"first line\r\nsecond line");
    mouse_frame(&ctx, &mut backend, egui::Modifiers::NONE, Vec::new());
    drag(
        &ctx,
        &mut backend,
        egui::Modifiers::NONE,
        egui::pos2(9.0, 12.0),
        egui::pos2(400.0, 32.0),
    );
    assert_eq!(backend.selectable_content(), "first line\nsecond line");
}
