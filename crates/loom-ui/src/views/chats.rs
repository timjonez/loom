use crate::app::LoomApp;
use crate::theme::{Palette, status_color};
use crate::widgets::{
    danger_button, empty_state_card, pill_badge, primary_button, program_chip, secondary_button,
    status_pill,
};
use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke};
use loom_core::models::{Session, SessionStatus};
use loom_term::{ColorPalette, FontSettings, TerminalFont, TerminalTheme, TerminalView};

/// Action triggered from a session card in a workstream's left rail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionListAction {
    Select(String),
    Close(String),
}

/// Session cards for a workstream's left rail. Returns any select or close action.
pub fn render_session_list(
    app: &LoomApp,
    ui: &mut egui::Ui,
    p: &Palette,
    sessions: &[Session],
) -> Option<SessionListAction> {
    let mut action = None;
    egui::ScrollArea::vertical().show(ui, |ui| {
        for sess in sessions {
            let (card_action, _, _) = render_session_card(app, ui, p, sess);
            if card_action.is_some() {
                action = card_action;
            }
            ui.add_space(6.0);
        }
    });
    action
}

pub(crate) fn render_session_card(
    app: &LoomApp,
    ui: &mut egui::Ui,
    p: &Palette,
    sess: &Session,
) -> (Option<SessionListAction>, egui::Rect, egui::Rect) {
    let mut action = None;
    let mut card_rect = egui::Rect::NOTHING;
    let mut close_btn_rect = egui::Rect::NOTHING;

    ui.push_id(&sess.id, |ui| {
        let active = app.selected_session_id.as_deref() == Some(sess.id.as_str());
        let dot_col = status_color(sess.status, p);
        let host = app.host_label(&sess.host_id);
        let program = app.session_program(sess);
        let mut row_close_clicked = false;

        let frame_resp = egui::Frame::NONE
            .fill(if active { p.card_hover } else { p.card })
            .stroke(Stroke::new(
                if active { 1.4 } else { 1.0_f32 },
                if active { p.accent } else { p.border_subtle },
            ))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let close_size = 20.0;
                    let spacing = ui.spacing().item_spacing.x;
                    let text_w =
                        (ui.available_width() - 8.0 - close_size - spacing * 2.0).max(40.0);

                    let (dot_rect, _) =
                        ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                    ui.painter().circle_filled(dot_rect.center(), 4.0, dot_col);
                    ui.vertical(|ui| {
                        ui.set_width(text_w);
                        ui.set_max_width(text_w);
                        ui.add(
                            egui::Label::new(
                                RichText::new(&sess.title)
                                    .size(13.0)
                                    .strong()
                                    .color(p.text),
                            )
                            .truncate(),
                        );
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            if let Some(program) = &program {
                                program_chip(ui, program, p);
                            }
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!(
                                        "{} · {}",
                                        host,
                                        sess.status.display_label()
                                    ))
                                    .size(11.0)
                                    .color(p.text_muted),
                                )
                                .truncate(),
                            );
                        });
                    });
                    let btn_resp = ui
                        .scope(|ui| {
                            ui.spacing_mut().button_padding = egui::vec2(0.0, 0.0);
                            let visuals = ui.visuals_mut();
                            visuals.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
                            visuals.widgets.inactive.bg_fill = Color32::TRANSPARENT;
                            visuals.widgets.inactive.bg_stroke = Stroke::NONE;
                            visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, p.text_muted);
                            visuals.widgets.hovered.weak_bg_fill = p.failed_soft;
                            visuals.widgets.hovered.bg_fill = p.failed_soft;
                            visuals.widgets.hovered.bg_stroke = Stroke::NONE;
                            visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, p.failed);
                            visuals.widgets.active.weak_bg_fill = p.failed_soft;
                            visuals.widgets.active.bg_fill = p.failed_soft;
                            visuals.widgets.active.bg_stroke = Stroke::NONE;
                            visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, p.failed);

                            ui.add(
                                egui::Button::new(RichText::new("×").size(14.0))
                                    .corner_radius(CornerRadius::same(6))
                                    .min_size(egui::vec2(close_size, close_size)),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text("Close session")
                        })
                        .inner;
                    close_btn_rect = btn_resp.rect;
                    if btn_resp.clicked() {
                        row_close_clicked = true;
                    }
                });
            });

        card_rect = frame_resp.response.rect;
        let mut click_rect = card_rect;
        if close_btn_rect.is_positive() {
            click_rect.max.x = (close_btn_rect.min.x - 4.0).max(click_rect.min.x);
        }
        let card_resp = ui
            .interact(
                click_rect,
                ui.id().with("session_row_click"),
                egui::Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);

        if row_close_clicked {
            action = Some(SessionListAction::Close(sess.id.clone()));
        } else if card_resp.clicked() {
            action = Some(SessionListAction::Select(sess.id.clone()));
        }
    });

    (action, card_rect, close_btn_rect)
}

/// Header and the harness's own TUI for one session.
pub fn render_chat_pane(app: &mut LoomApp, ui: &mut egui::Ui, p: &Palette, sess: &Session) {
    let host_name = app
        .host(&sess.host_id)
        .map(|h| h.ssh_uri.clone().unwrap_or_else(|| h.name.clone()))
        .unwrap_or_else(|| "local".into());
    let has_ticket = app
        .workstream(&sess.workstream_id)
        .is_some_and(|u| u.ticket_id.is_some());
    let running = sess.status.is_running();
    let terminal = app.manager.terminal(&sess.id);
    let attached = terminal.as_ref().is_some_and(|t| t.is_attached());

    egui::Frame::NONE
        .inner_margin(Margin::same(18))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&sess.title).size(17.5).strong().color(p.text));
                        status_pill(ui, sess.status, None, p);
                    });
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        pill_badge(ui, &host_name, p.text_muted, p.surface);
                        match &terminal {
                            Some(t) if t.is_persistent() => pill_badge(ui, "rex", p.ready, p.ready_soft),
                            Some(_) => pill_badge(ui, "ends with Loom", p.text_muted, p.surface),
                            None => {}
                        }
                        if sess.worktree_path.is_some() {
                            pill_badge(ui, "worktree", p.ready, p.ready_soft);
                        }
                        let dir = sess.worktree_path.as_deref().unwrap_or(&sess.cwd);
                        ui.label(RichText::new(dir).size(11.5).color(p.text_muted));
                    });
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (label, hint) = if app.session_fullscreen {
                        ("Exit Fullscreen", "Back to the workstream view (F11)")
                    } else {
                        ("Fullscreen", "Fill the window with this session (F11)")
                    };
                    if secondary_button(ui, label, p).on_hover_text(hint).clicked() {
                        app.toggle_session_fullscreen();
                    }
                    if running {
                        if secondary_button(ui, "Stop", p).clicked() {
                            app.stop_session(&sess.id);
                        }
                        if !attached
                            && sess.rex_session_id.is_some()
                            && secondary_button(ui, "Reattach", p).clicked()
                        {
                            app.reattach_session(&sess.id);
                        }
                    } else {
                        if danger_button(ui, "Delete", p).clicked() {
                            app.pending_delete_session_id = Some(sess.id.clone());
                        }
                        if primary_button(ui, "Launch", p).clicked() {
                            app.launch_session(&sess.id);
                        }
                    }
                    if has_ticket
                        && !running
                        && sess.status != SessionStatus::Ready
                        && secondary_button(ui, "Post Summary", p).clicked()
                    {
                        app.post_summary_to_tracker(&sess.id);
                    }
                });
            });

            ui.add_space(10.0);

            match terminal {
                Some(term) => {
                    let mut empty_paste_mods: Option<egui::Modifiers> = None;
                    let mode = {
                        let mut backend = term.backend.lock().expect("terminal backend");
                        let size = ui.available_size();
                        egui::Frame::NONE
                            .stroke(Stroke::new(1.0_f32, p.border))
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::same(6))
                            .fill(Color32::from_rgb(TERM_BG.0, TERM_BG.1, TERM_BG.2))
                            .show(ui, |ui| {
                                let view = TerminalView::new(ui, &mut backend)
                                    .set_size(size - egui::vec2(14.0, 14.0))
                                    .set_theme(terminal_theme())
                                    .set_font(TerminalFont::new(FontSettings {
                                        font_type: egui::FontId::monospace(13.0),
                                    }))
                                    .set_focus(app.focus_terminal)
                                    .on_empty_paste(&mut empty_paste_mods);
                                ui.add(view);
                            });
                        backend.last_content().terminal_mode
                    };
                    app.focus_terminal = false;
                    if let Some(mods) = empty_paste_mods {
                        app.paste_clipboard_image(&sess.id, mode, mods, ui.ctx().clone());
                    }
                    let dropped = ui.ctx().input(|i| i.raw.dropped_files.clone());
                    if !dropped.is_empty() {
                        app.drop_files_into_session(&sess.id, mode, dropped, ui.ctx().clone());
                    }
                }
                None if running => {
                    ui.add_space(24.0);
                    empty_state_card(
                        ui,
                        "Connecting…",
                        "Attaching to the session's terminal.",
                        p,
                        |_| {},
                    );
                }
                None => {
                    ui.add_space(24.0);
                    empty_state_card(
                        ui,
                        "Not running",
                        "Launch the session to open a terminal.",
                        p,
                        |ui| {
                            if primary_button(ui, "Launch Terminal", p).clicked() {
                                app.launch_session(&sess.id);
                            }
                        },
                    );
                }
            }
        });
}

const TERM_BG: (u8, u8, u8) = (10, 11, 14);

fn terminal_theme() -> TerminalTheme {
    TerminalTheme::new(Box::new(ColorPalette {
        background: format!("#{:02x}{:02x}{:02x}", TERM_BG.0, TERM_BG.1, TERM_BG.2),
        foreground: "#e6e9ef".into(),
        black: format!("#{:02x}{:02x}{:02x}", TERM_BG.0, TERM_BG.1, TERM_BG.2),
        ..ColorPalette::default()
    }))
}
