use alacritty_terminal::index::{Column, Line, Point as TerminalGridPoint};
use alacritty_terminal::term::cell;
use alacritty_terminal::term::{ClipboardType, TermMode};
use alacritty_terminal::vte::ansi::{Color, NamedColor};
use egui::epaint::RectShape;
use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, CornerRadius, Key};
use egui::Modifiers;
use egui::MouseWheelUnit;
use egui::Shape;
use egui::Widget;
use egui::{Align2, Painter, Pos2, Rect, Response, Stroke, Vec2};
use egui::{Id, PointerButton};

use crate::backend::BackendCommand;
use crate::backend::TerminalBackend;
use crate::backend::{LinkAction, MouseButton, SelectionType};
use crate::bindings::Binding;
use crate::bindings::{BindingAction, BindingsLayout, InputKind};
use crate::font::TerminalFont;
use crate::paste::extract_html_data_image;
use crate::theme::TerminalTheme;
use crate::types::Size;

const EGUI_TERM_WIDGET_ID_PREFIX: &str = "egui_term::instance::";

#[derive(Debug, Clone)]
enum InputAction {
    BackendCall(BackendCommand),
    WriteToClipboard(String),
    RequestPaste(Modifiers),
    Ignore,
}

#[derive(Clone, PartialEq)]
struct RenderCacheKey {
    generation: u64,
    rect: Rect,
    global_bg: Color32,
    default_fg: Color32,
    font_size_bits: u32,
    hover_active: bool,
}

#[derive(Clone, Default)]
pub struct TerminalViewState {
    is_dragged: bool,
    /// The current left-button drag highlights text instead of going to the
    /// program. Holding Shift selects even when the program captures the mouse.
    selecting: bool,
    scroll_pixels: f32,
    current_mouse_position_on_grid: TerminalGridPoint,
    /// Tracks whether `egui::Event::Paste` or `Key::V`/`Key::Paste` press was
    /// observed for the current key press, so we can detect when `egui-winit`
    /// swallowed a paste shortcut because the clipboard held no text (e.g. an image).
    paste_or_v_pressed: bool,
    /// Tracks an in-flight `ViewportCommand::RequestPaste` triggered by a
    /// terminal paste binding (`Ctrl+Shift+V` or `Shift+Insert`). Carries
    /// `(frame_nr, triggering_modifiers)` so the next frame pastes any
    /// resulting `Event::Paste` unconditionally or falls back to
    /// `on_empty_paste` (image paste) if the clipboard held no text.
    pending_paste: Option<(u64, Modifiers)>,
    /// Cached terminal shapes for unchanged frames (avoids rebuilding galleys
    /// and iterating cells on idle/unrelated UI repaints).
    cached_render: Option<(RenderCacheKey, Vec<Shape>)>,
}

/// Formats pasted text for the terminal, wrapping it in bracketed-paste escape
/// sequences when `BRACKETED_PASTE` is enabled.
pub fn format_paste_bytes(text: &str, mode: TermMode) -> Vec<u8> {
    if mode.contains(TermMode::BRACKETED_PASTE) {
        let mut bytes = Vec::with_capacity(text.len() + 12);
        bytes.extend_from_slice(b"\x1b[200~");
        bytes.extend_from_slice(text.as_bytes());
        bytes.extend_from_slice(b"\x1b[201~");
        bytes
    } else {
        text.as_bytes().to_vec()
    }
}

pub struct TerminalView<'a> {
    widget_id: Id,
    has_focus: bool,
    size: Vec2,
    backend: &'a mut TerminalBackend,
    font: TerminalFont,
    theme: TerminalTheme,
    bindings_layout: BindingsLayout,
    empty_paste: Option<&'a mut Option<Modifiers>>,
    paste_image: Option<&'a mut Option<(Vec<u8>, &'static str)>>,
}

impl Widget for TerminalView<'_> {
    fn ui(self, ui: &mut egui::Ui) -> Response {
        let (layout, painter) =
            ui.allocate_painter(self.size, egui::Sense::click());

        let widget_id = self.widget_id;
        let mut state = ui.memory(|m| {
            m.data
                .get_temp::<TerminalViewState>(widget_id)
                .unwrap_or_default()
        });

        self.focus(&layout)
            .resize(&layout)
            .flush_osc52_clipboard(&layout)
            .process_input(&layout, &mut state)
            .show(&mut state, &layout, &painter);

        ui.memory_mut(|m| m.data.insert_temp(widget_id, state));
        layout
    }
}

impl<'a> TerminalView<'a> {
    pub fn new(ui: &mut egui::Ui, backend: &'a mut TerminalBackend) -> Self {
        let widget_id = ui.make_persistent_id(format!(
            "{}{}",
            EGUI_TERM_WIDGET_ID_PREFIX, backend.id
        ));

        Self {
            widget_id,
            has_focus: false,
            size: ui.available_size(),
            backend,
            font: TerminalFont::default(),
            theme: TerminalTheme::default(),
            bindings_layout: BindingsLayout::new(),
            empty_paste: None,
            paste_image: None,
        }
    }

    /// Receives the modifiers of a paste shortcut that `egui-winit` swallowed
    /// because the clipboard contained no text (e.g. an image or empty clipboard).
    #[inline]
    pub fn on_empty_paste(mut self, target: &'a mut Option<Modifiers>) -> Self {
        self.empty_paste = Some(target);
        self
    }

    /// Receives decoded `(bytes, ext)` when `egui::Event::Paste` carries an
    /// HTML-wrapped data-URI image (e.g. copied from MS Teams or a browser).
    #[inline]
    pub fn on_paste_image(
        mut self,
        target: &'a mut Option<(Vec<u8>, &'static str)>,
    ) -> Self {
        self.paste_image = Some(target);
        self
    }

    #[inline]
    pub fn set_theme(mut self, theme: TerminalTheme) -> Self {
        self.theme = theme;
        self
    }

    #[inline]
    pub fn set_font(mut self, font: TerminalFont) -> Self {
        self.font = font;
        self
    }

    #[inline]
    pub fn set_focus(mut self, has_focus: bool) -> Self {
        self.has_focus = has_focus;
        self
    }

    #[inline]
    pub fn set_size(mut self, size: Vec2) -> Self {
        self.size = size;
        self
    }

    #[inline]
    pub fn add_bindings(
        mut self,
        bindings: Vec<(Binding<InputKind>, BindingAction)>,
    ) -> Self {
        self.bindings_layout.add_bindings(bindings);
        self
    }

    fn focus(self, layout: &Response) -> Self {
        if self.has_focus || layout.clicked() {
            layout.request_focus();
        }
        if layout.has_focus() {
            // Keep Tab, arrows and Esc for the program instead of egui's
            // focus navigation.
            layout.ctx.memory_mut(|m| {
                m.set_focus_lock_filter(
                    layout.id,
                    egui::EventFilter {
                        tab: true,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: true,
                    },
                )
            });
        }

        self
    }

    fn resize(self, layout: &Response) -> Self {
        self.backend.process_command(BackendCommand::Resize(
            Size::from(layout.rect.size()),
            self.font.font_measure(&layout.ctx),
        ));

        self
    }

    fn flush_osc52_clipboard(self, layout: &Response) -> Self {
        for (ty, text) in self.backend.take_clipboard_stores() {
            match ty {
                ClipboardType::Clipboard => layout.ctx.copy_text(text),
                ClipboardType::Selection => {
                    layout
                        .ctx
                        .send_cmd(egui::OutputCommand::TextSelectionSettled(text));
                },
            }
        }
        self
    }

    fn process_input(
        mut self,
        layout: &Response,
        state: &mut TerminalViewState,
    ) -> Self {
        let has_focus = layout.has_focus();
        let pointer_inside = layout.contains_pointer();
        if !has_focus {
            state.pending_paste = None;
        }
        // Keys need focus, but the wheel scrolls whatever terminal the
        // pointer is over, like any other scrollable area.
        if !has_focus && !pointer_inside {
            return self;
        }
        let mut empty_paste = self.empty_paste.take();
        let mut paste_image = self.paste_image.take();
        let current_frame = layout.ctx.cumulative_frame_nr();

        if let Some(pos) = layout.hover_pos() {
            let content = self.backend.last_content();
            state.current_mouse_position_on_grid =
                TerminalBackend::selection_point(
                    pos.x - layout.rect.min.x,
                    pos.y - layout.rect.min.y,
                    &content.terminal_size,
                    content.grid.display_offset(),
                );
        }

        let modifiers = layout.ctx.input(|i| i.modifiers);
        let events = layout.ctx.input(|i| i.events.clone());
        for event in events {
            let mut input_actions = vec![];

            match event {
                egui::Event::Paste(text) => {
                    if has_focus {
                        state.paste_or_v_pressed = true;
                        state.pending_paste = None;
                        if let Some(out) = paste_image.as_deref_mut()
                            && let Some(img) = extract_html_data_image(&text)
                        {
                            *out = Some(img);
                        } else {
                            input_actions.push(process_paste_event(&text, self.backend));
                        }
                    }
                },
                egui::Event::PasteImage(_) => {
                    if has_focus {
                        state.paste_or_v_pressed = true;
                        let paste_mods = state
                            .pending_paste
                            .take()
                            .map(|(_, m)| m)
                            .unwrap_or(modifiers);
                        if let Some(out) = empty_paste.as_deref_mut() {
                            *out = Some(paste_mods);
                        }
                    }
                },
                egui::Event::Key {
                    key: key @ (Key::V | Key::Paste),
                    pressed: true,
                    modifiers: key_mods,
                    ..
                } => {
                    if has_focus {
                        state.paste_or_v_pressed = true;
                        input_actions.push(process_keyboard_event(
                            egui::Event::Key {
                                key,
                                physical_key: None,
                                pressed: true,
                                repeat: false,
                                modifiers: key_mods,
                            },
                            self.backend,
                            &self.bindings_layout,
                            modifiers,
                        ));
                    }
                },
                egui::Event::Key {
                    key: key @ (Key::V | Key::Paste),
                    pressed: false,
                    modifiers: key_mods,
                    ..
                } => {
                    if has_focus {
                        let seen = std::mem::take(&mut state.paste_or_v_pressed);
                        if !seen && (key_mods.command || key == Key::Paste) {
                            if let Some(out) = empty_paste.as_deref_mut() {
                                *out = Some(key_mods);
                            } else if cfg!(not(any(target_os = "ios", target_os = "macos")))
                                && !key_mods.shift
                            {
                                input_actions.push(InputAction::BackendCall(
                                    BackendCommand::Write(vec![0x16]),
                                ));
                            }
                        }
                    }
                },
                egui::Event::Text(_)
                | egui::Event::Key { .. }
                | egui::Event::Copy
                | egui::Event::Cut => {
                    if has_focus {
                        // Typing here takes the size back from a phone.
                        self.backend.reclaim_size();
                        input_actions.push(process_keyboard_event(
                            event,
                            self.backend,
                            &self.bindings_layout,
                            modifiers,
                        ))
                    }
                },
                egui::Event::MouseWheel { .. }
                | egui::Event::PointerButton { .. }
                | egui::Event::PointerMoved(_)
                    if !pointer_inside => {},
                egui::Event::PointerButton { .. } if !has_focus => {},
                egui::Event::MouseWheel {
                    unit,
                    delta,
                    modifiers,
                    ..
                } => input_actions.push(process_mouse_wheel(
                    state,
                    self.font.font_type().size,
                    unit,
                    delta,
                    modifiers,
                )),
                egui::Event::PointerButton {
                    button,
                    pressed,
                    modifiers,
                    pos,
                    ..
                } => {
                    if pressed {
                        self.backend.reclaim_size();
                    }
                    // A plain click handed to a mouse-capturing program still
                    // drops any old highlight, as in other terminals.
                    if pressed
                        && button == PointerButton::Primary
                        && !modifiers.shift
                        && self
                            .backend
                            .last_content()
                            .terminal_mode
                            .intersects(TermMode::MOUSE_MODE)
                    {
                        input_actions.push(InputAction::BackendCall(
                            BackendCommand::SelectClear,
                        ));
                    }
                    input_actions.push(process_button_click(
                        state,
                        layout,
                        self.backend,
                        &self.bindings_layout,
                        button,
                        pos,
                        &modifiers,
                        pressed,
                    ))
                },
                egui::Event::PointerMoved(pos) => {
                    input_actions = process_mouse_move(
                        state,
                        layout,
                        self.backend,
                        pos,
                        &modifiers,
                    )
                },
                _ => {},
            };

            for action in input_actions {
                match action {
                    InputAction::BackendCall(cmd) => {
                        self.backend.process_command(cmd);
                    },
                    InputAction::WriteToClipboard(data) => {
                        if !data.is_empty() {
                            layout.ctx.copy_text(data);
                        }
                    },
                    InputAction::RequestPaste(paste_mods) => {
                        state.pending_paste = Some((current_frame, paste_mods));
                        layout
                            .ctx
                            .send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                        layout.ctx.request_repaint();
                    },
                    InputAction::Ignore => {},
                }
            }
        }

        if has_focus
            && let Some((req_frame, paste_mods)) = state.pending_paste
            && req_frame < current_frame
        {
            state.pending_paste = None;
            if let Some(out) = empty_paste.as_deref_mut() {
                *out = Some(paste_mods);
            }
        }

        self
    }

    fn show(
        self,
        state: &mut TerminalViewState,
        layout: &Response,
        painter: &Painter,
    ) {
        let content = self.backend.sync();
        let layout_min = layout.rect.min;
        let layout_max = layout.rect.max;
        let cell_height = content.terminal_size.cell_height as f32;
        let cell_width = content.terminal_size.cell_width as f32;
        let global_bg =
            self.theme.get_color(Color::Named(NamedColor::Background));
        let default_fg =
            self.theme.get_color(Color::Named(NamedColor::Foreground));
        let font_id = self.font.font_type();
        let hover_active = content.hovered_hyperlink.as_ref().is_some_and(|r| {
            r.contains(&state.current_mouse_position_on_grid)
        });
        let cache_key = RenderCacheKey {
            generation: content.generation,
            rect: layout.rect,
            global_bg,
            default_fg,
            font_size_bits: font_id.size.to_bits(),
            hover_active,
        };

        if let Some((cached_key, cached_shapes)) = &state.cached_render
            && *cached_key == cache_key
        {
            painter.extend(cached_shapes.clone());
            return;
        }

        let rows = content.grid.rows;
        let cols = content.grid.cols;
        let display_offset = content.grid.display_offset as i32;
        let cursor_point = content.grid.cursor_point;
        let is_app_cursor_mode =
            content.terminal_mode.contains(TermMode::APP_CURSOR);

        let mut shapes = Vec::with_capacity(rows * 2 + 4);
        let mut fg_shapes = Vec::with_capacity(rows * 2);
        shapes.push(Shape::Rect(RectShape::filled(
            Rect::from_min_max(layout_min, layout_max),
            CornerRadius::ZERO,
            global_bg,
        )));

        painter.fonts_mut(|fonts| {
            let glyph_width = fonts.glyph_width(&font_id, 'm');
            let extra_letter_spacing = cell_width - glyph_width;
            let mut ascii_buf = String::with_capacity(cols);

            for r in 0..rows {
                let grid_line = Line(r as i32 - display_offset);
                let y = layout_min.y + (cell_height * r as f32);

                // Coalesced background run on this row.
                let mut bg_run: Option<(f32, f32, Color32)> = None;
                // Coalesced hovered-hyperlink underline run on this row.
                let mut link_run: Option<(f32, f32, Color32)> = None;
                // Contiguous ASCII text run on this row with uniform fg.
                let mut text_run_start_x = 0.0_f32;
                let mut text_run_fg = Color32::TRANSPARENT;
                ascii_buf.clear();

                let flush_text = |fonts: &mut egui::epaint::FontsView<'_>,
                                  buf: &mut String,
                                  start_x: f32,
                                  fg: Color32,
                                  out: &mut Vec<Shape>| {
                    if buf.is_empty() {
                        return;
                    }
                    let mut job = LayoutJob::default();
                    job.append(
                        buf,
                        0.0,
                        TextFormat {
                            font_id: font_id.clone(),
                            color: fg,
                            extra_letter_spacing,
                            ..Default::default()
                        },
                    );
                    let galley = fonts.layout_job(job);
                    out.push(Shape::galley(
                        Pos2::new(start_x, y),
                        galley,
                        Color32::TRANSPARENT,
                    ));
                    buf.clear();
                };

                for c in 0..cols {
                    let cell = content.grid.cell(r, c);
                    let flags = cell.flags;
                    if flags.contains(cell::Flags::WIDE_CHAR_SPACER) {
                        continue;
                    }

                    let point = TerminalGridPoint::new(grid_line, Column(c));
                    let is_wide_char = flags.contains(cell::Flags::WIDE_CHAR);
                    let is_inverse = flags.contains(cell::Flags::INVERSE);
                    let is_dim = flags
                        .intersects(cell::Flags::DIM | cell::Flags::DIM_BOLD);
                    let is_selected = content
                        .selectable_range
                        .is_some_and(|range| range.contains(point));
                    let is_hovered_hyperlink = hover_active
                        && content
                            .hovered_hyperlink
                            .as_ref()
                            .is_some_and(|range| range.contains(&point));

                    let x = layout_min.x + (cell_width * c as f32);
                    let cw = if is_wide_char {
                        cell_width * 2.0
                    } else {
                        cell_width
                    };

                    let mut fg = self.theme.get_color(cell.fg);
                    let mut bg = self.theme.get_color(cell.bg);

                    if is_dim {
                        fg = fg.linear_multiply(0.7);
                    }
                    if is_inverse || is_selected {
                        std::mem::swap(&mut fg, &mut bg);
                    }

                    // Background run coalescing (always painted behind text).
                    if bg != global_bg {
                        match &mut bg_run {
                            Some((rx, rw, rbg))
                                if *rbg == bg
                                    && (*rx + *rw - x).abs() < 0.5 =>
                            {
                                *rw += cw;
                            }
                            other => {
                                if let Some((rx, rw, rbg)) = other.take() {
                                    shapes.push(Shape::Rect(
                                        RectShape::filled(
                                            Rect::from_min_size(
                                                Pos2::new(rx, y),
                                                Vec2::new(
                                                    rw + 1.0,
                                                    cell_height + 1.0,
                                                ),
                                            ),
                                            CornerRadius::ZERO,
                                            rbg,
                                        ),
                                    ));
                                }
                                *other = Some((x, cw, bg));
                            }
                        }
                    } else if let Some((rx, rw, rbg)) = bg_run.take() {
                        shapes.push(Shape::Rect(RectShape::filled(
                            Rect::from_min_size(
                                Pos2::new(rx, y),
                                Vec2::new(rw + 1.0, cell_height + 1.0),
                            ),
                            CornerRadius::ZERO,
                            rbg,
                        )));
                    }

                    // Hovered hyperlink underline coalescing.
                    if is_hovered_hyperlink {
                        match &mut link_run {
                            Some((lx, lw, lfg))
                                if *lfg == fg
                                    && (*lx + *lw - x).abs() < 0.5 =>
                            {
                                *lw += cw;
                            }
                            other => {
                                if let Some((lx, lw, lfg)) = other.take() {
                                    let uy = y + cell_height;
                                    fg_shapes.push(Shape::LineSegment {
                                        points: [
                                            Pos2::new(lx, uy),
                                            Pos2::new(lx + lw, uy),
                                        ],
                                        stroke: Stroke::new(
                                            cell_height * 0.15,
                                            lfg,
                                        ),
                                    });
                                }
                                *other = Some((x, cw, fg));
                            }
                        }
                    } else if let Some((lx, lw, lfg)) = link_run.take() {
                        let uy = y + cell_height;
                        fg_shapes.push(Shape::LineSegment {
                            points: [Pos2::new(lx, uy), Pos2::new(lx + lw, uy)],
                            stroke: Stroke::new(cell_height * 0.15, lfg),
                        });
                    }

                    // Cursor rectangle (painted behind cursor text).
                    let is_cursor = cursor_point == point;
                    if is_cursor {
                        let cursor_color =
                            self.theme.get_color(content.cursor.fg);
                        shapes.push(Shape::Rect(RectShape::filled(
                            Rect::from_min_size(
                                Pos2::new(x, y),
                                Vec2::new(cw, cell_height),
                            ),
                            CornerRadius::default(),
                            cursor_color,
                        )));
                    }

                    // Text rendering: batch contiguous printable ASCII runs
                    // with uniform fg into a single galley; draw non-ASCII /
                    // wide / cursor-inverted cells individually.
                    let ch = cell.c;
                    if ch == ' ' || ch == '\t' || ch == '\0' {
                        flush_text(
                            fonts,
                            &mut ascii_buf,
                            text_run_start_x,
                            text_run_fg,
                            &mut fg_shapes,
                        );
                        continue;
                    }

                    if is_cursor && is_app_cursor_mode {
                        std::mem::swap(&mut fg, &mut bg);
                    }

                    if !is_wide_char && ch.is_ascii_graphic() {
                        if ascii_buf.is_empty() {
                            text_run_start_x = x;
                            text_run_fg = fg;
                        } else if text_run_fg != fg {
                            flush_text(
                                fonts,
                                &mut ascii_buf,
                                text_run_start_x,
                                text_run_fg,
                                &mut fg_shapes,
                            );
                            text_run_start_x = x;
                            text_run_fg = fg;
                        }
                        ascii_buf.push(ch);
                    } else {
                        flush_text(
                            fonts,
                            &mut ascii_buf,
                            text_run_start_x,
                            text_run_fg,
                            &mut fg_shapes,
                        );
                        fg_shapes.push(Shape::text(
                            fonts,
                            Pos2 {
                                x: x + (cw / 2.0),
                                y,
                            },
                            Align2::CENTER_TOP,
                            ch,
                            font_id.clone(),
                            fg,
                        ));
                    }
                }

                flush_text(
                    fonts,
                    &mut ascii_buf,
                    text_run_start_x,
                    text_run_fg,
                    &mut fg_shapes,
                );
                if let Some((rx, rw, rbg)) = bg_run.take() {
                    shapes.push(Shape::Rect(RectShape::filled(
                        Rect::from_min_size(
                            Pos2::new(rx, y),
                            Vec2::new(rw + 1.0, cell_height + 1.0),
                        ),
                        CornerRadius::ZERO,
                        rbg,
                    )));
                }
                if let Some((lx, lw, lfg)) = link_run.take() {
                    let uy = y + cell_height;
                    fg_shapes.push(Shape::LineSegment {
                        points: [Pos2::new(lx, uy), Pos2::new(lx + lw, uy)],
                        stroke: Stroke::new(cell_height * 0.15, lfg),
                    });
                }
            }
        });

        shapes.extend(fg_shapes);
        painter.extend(shapes.clone());
        state.cached_render = Some((cache_key, shapes));
    }
}

/// Writes clipboard text to the program. Sending `^V` instead would make the
/// program read the clipboard itself, which fails on remote hosts.
fn process_paste_event(text: &str, backend: &TerminalBackend) -> InputAction {
    InputAction::BackendCall(BackendCommand::Write(format_paste_bytes(
        text,
        backend.last_content().terminal_mode,
    )))
}

fn process_keyboard_event(
    event: egui::Event,
    backend: &TerminalBackend,
    bindings_layout: &BindingsLayout,
    modifiers: Modifiers,
) -> InputAction {
    match event {
        egui::Event::Text(text) => {
            process_text_event(&text, modifiers, backend, bindings_layout)
        },
        egui::Event::Paste(text) => {
            process_paste_event(&text, backend)
        },
        egui::Event::Copy => {
            #[cfg(not(any(target_os = "ios", target_os = "macos")))]
            if modifiers.contains(Modifiers::COMMAND | Modifiers::SHIFT) {
                let content = backend.selectable_content();
                InputAction::WriteToClipboard(content)
            } else {
                // Hotfix - Send ^C when there's not selection on view.
                InputAction::BackendCall(BackendCommand::Write([0x3].to_vec()))
            }
            #[cfg(any(target_os = "ios", target_os = "macos"))]
            {
                let content = backend.selectable_content();
                InputAction::WriteToClipboard(content)
            }
        },
        // The input layer turns Ctrl+X into Cut and drops the key, so send
        // the ^X it would have been.
        egui::Event::Cut => {
            #[cfg(not(any(target_os = "ios", target_os = "macos")))]
            {
                InputAction::BackendCall(BackendCommand::Write([0x18].to_vec()))
            }
            #[cfg(any(target_os = "ios", target_os = "macos"))]
            {
                InputAction::Ignore
            }
        },
        egui::Event::Key {
            key,
            pressed,
            modifiers,
            ..
        } => process_keyboard_key(
            backend,
            bindings_layout,
            key,
            modifiers,
            pressed,
        ),
        _ => InputAction::Ignore,
    }
}

/// Alt sends ESC before the key, as xterm and most Linux terminals do. On
/// macOS, Option types characters (ø, å) instead.
fn alt_is_meta(modifiers: Modifiers) -> bool {
    cfg!(not(any(target_os = "ios", target_os = "macos"))) && modifiers.alt
}

fn process_text_event(
    text: &str,
    modifiers: Modifiers,
    backend: &TerminalBackend,
    bindings_layout: &BindingsLayout,
) -> InputAction {
    // The key event already sent this one.
    if let Some(key) = Key::from_name(text)
        && key_bytes(
            bindings_layout,
            key,
            modifiers,
            backend.last_content().terminal_mode,
        )
        .is_some()
    {
        return InputAction::Ignore;
    }
    let mut bytes = Vec::with_capacity(text.len() + 1);
    if alt_is_meta(modifiers) {
        bytes.push(0x1b);
    }
    bytes.extend_from_slice(text.as_bytes());
    InputAction::BackendCall(BackendCommand::Write(bytes))
}

/// What a key sends, if it has a binding. An Alt combination without its own
/// binding sends ESC and then the key without Alt.
fn key_bytes(
    bindings_layout: &BindingsLayout,
    key: Key,
    modifiers: Modifiers,
    terminal_mode: TermMode,
) -> Option<Vec<u8>> {
    let encode = |action: BindingAction| match action {
        BindingAction::Char(c) => {
            let mut buf = [0, 0, 0, 0];
            Some(c.encode_utf8(&mut buf).as_bytes().to_vec())
        },
        BindingAction::Esc(seq) => Some(seq.into_bytes()),
        _ => None,
    };
    let lookup = |modifiers| {
        bindings_layout.get_action(
            InputKind::KeyCode(key),
            modifiers,
            terminal_mode,
        )
    };
    encode(lookup(modifiers)).or_else(|| {
        if !alt_is_meta(modifiers) {
            return None;
        }
        let mut bytes = encode(lookup(Modifiers {
            alt: false,
            ..modifiers
        }))?;
        bytes.insert(0, 0x1b);
        Some(bytes)
    })
}

fn process_keyboard_key(
    backend: &TerminalBackend,
    bindings_layout: &BindingsLayout,
    key: Key,
    modifiers: Modifiers,
    pressed: bool,
) -> InputAction {
    if !pressed {
        return InputAction::Ignore;
    }
    let terminal_mode = backend.last_content().terminal_mode;
    match bindings_layout.get_action(
        InputKind::KeyCode(key),
        modifiers,
        terminal_mode,
    ) {
        BindingAction::Copy => {
            InputAction::WriteToClipboard(backend.selectable_content())
        },
        BindingAction::Paste => InputAction::RequestPaste(modifiers),
        _ => match key_bytes(bindings_layout, key, modifiers, terminal_mode) {
            Some(bytes) => {
                InputAction::BackendCall(BackendCommand::Write(bytes))
            },
            None => InputAction::Ignore,
        },
    }
}

fn process_mouse_wheel(
    state: &mut TerminalViewState,
    font_size: f32,
    unit: MouseWheelUnit,
    delta: Vec2,
    modifiers: Modifiers,
) -> InputAction {
    let lines = match unit {
        MouseWheelUnit::Line => {
            (delta.y.signum() * delta.y.abs().ceil()) as i32
        },
        MouseWheelUnit::Point => {
            state.scroll_pixels -= delta.y;
            let lines = (state.scroll_pixels / font_size).trunc();
            state.scroll_pixels %= font_size;
            -lines as i32
        },
        MouseWheelUnit::Page => 0,
    };
    if lines == 0 {
        return InputAction::Ignore;
    }
    InputAction::BackendCall(BackendCommand::MouseWheel(
        lines,
        modifiers,
        state.current_mouse_position_on_grid,
    ))
}

#[allow(clippy::too_many_arguments)]
fn process_button_click(
    state: &mut TerminalViewState,
    layout: &Response,
    backend: &TerminalBackend,
    bindings_layout: &BindingsLayout,
    button: PointerButton,
    position: Pos2,
    modifiers: &Modifiers,
    pressed: bool,
) -> InputAction {
    match button {
        PointerButton::Primary => process_left_button(
            state,
            layout,
            backend,
            bindings_layout,
            position,
            modifiers,
            pressed,
        ),
        _ => InputAction::Ignore,
    }
}

fn process_left_button(
    state: &mut TerminalViewState,
    layout: &Response,
    backend: &TerminalBackend,
    bindings_layout: &BindingsLayout,
    position: Pos2,
    modifiers: &Modifiers,
    pressed: bool,
) -> InputAction {
    let terminal_mode = backend.last_content().terminal_mode;
    // Like other terminals: when the program captures the mouse, clicks and
    // drags go to it, and Shift bypasses the capture to highlight text.
    let captured = terminal_mode.intersects(TermMode::MOUSE_MODE);
    if pressed {
        if captured && !modifiers.shift {
            state.is_dragged = true;
            state.selecting = false;
            return InputAction::BackendCall(BackendCommand::MouseReport(
                MouseButton::LeftButton,
                *modifiers,
                state.current_mouse_position_on_grid,
                true,
            ));
        }
        process_left_button_pressed(state, layout, position)
    } else if captured && !state.selecting {
        state.is_dragged = false;
        InputAction::BackendCall(BackendCommand::MouseReport(
            MouseButton::LeftButton,
            *modifiers,
            state.current_mouse_position_on_grid,
            false,
        ))
    } else {
        process_left_button_released(
            state,
            layout,
            backend,
            bindings_layout,
            position,
            modifiers,
        )
    }
}

fn process_left_button_pressed(
    state: &mut TerminalViewState,
    layout: &Response,
    position: Pos2,
) -> InputAction {
    state.is_dragged = true;
    state.selecting = true;
    InputAction::BackendCall(build_start_select_command(layout, position))
}

fn process_left_button_released(
    state: &mut TerminalViewState,
    layout: &Response,
    backend: &TerminalBackend,
    bindings_layout: &BindingsLayout,
    position: Pos2,
    modifiers: &Modifiers,
) -> InputAction {
    state.is_dragged = false;
    state.selecting = false;
    if layout.double_clicked() || layout.triple_clicked() {
        InputAction::BackendCall(build_start_select_command(layout, position))
    } else {
        let terminal_content = backend.last_content();
        let binding_action = bindings_layout.get_action(
            InputKind::Mouse(PointerButton::Primary),
            *modifiers,
            terminal_content.terminal_mode,
        );

        if binding_action == BindingAction::LinkOpen {
            InputAction::BackendCall(BackendCommand::ProcessLink(
                LinkAction::Open,
                state.current_mouse_position_on_grid,
            ))
        } else {
            InputAction::Ignore
        }
    }
}

fn build_start_select_command(
    layout: &Response,
    cursor_position: Pos2,
) -> BackendCommand {
    let selection_type = if layout.double_clicked() {
        SelectionType::Semantic
    } else if layout.triple_clicked() {
        SelectionType::Lines
    } else {
        SelectionType::Simple
    };

    BackendCommand::SelectStart(
        selection_type,
        cursor_position.x - layout.rect.min.x,
        cursor_position.y - layout.rect.min.y,
    )
}

fn process_mouse_move(
    state: &mut TerminalViewState,
    layout: &Response,
    backend: &TerminalBackend,
    position: Pos2,
    modifiers: &Modifiers,
) -> Vec<InputAction> {
    let terminal_content = backend.last_content();
    let cursor_x = position.x - layout.rect.min.x;
    let cursor_y = position.y - layout.rect.min.y;
    state.current_mouse_position_on_grid = TerminalBackend::selection_point(
        cursor_x,
        cursor_y,
        &terminal_content.terminal_size,
        terminal_content.grid.display_offset(),
    );

    let mut actions = vec![];
    // Handle command or selection update based on terminal mode and modifiers
    if state.is_dragged {
        if state.selecting {
            actions.push(InputAction::BackendCall(
                BackendCommand::SelectUpdate(cursor_x, cursor_y),
            ));
        } else if terminal_content
            .terminal_mode
            .intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION)
        {
            // Button-event (1002) and any-event (1003) tracking both want
            // drags reported; plain click tracking (1000) does not.
            actions.push(InputAction::BackendCall(BackendCommand::MouseReport(
                MouseButton::LeftMove,
                *modifiers,
                state.current_mouse_position_on_grid,
                true,
            )));
        }
    }

    // Handle link hover if applicable
    if modifiers.command_only() {
        actions.push(InputAction::BackendCall(BackendCommand::ProcessLink(
            LinkAction::Hover,
            state.current_mouse_position_on_grid,
        )));
    }

    actions
}
