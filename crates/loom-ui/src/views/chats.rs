use crate::app::LoomApp;
use crate::keys::LeaderAction;
use crate::omarchy::mix_color;
use crate::theme::{Palette, status_color};
use crate::views::question::{QuestionCardPlacement, apply_question_actions, render_question_card};
use crate::widgets::{
    UNSEEN_IDLE_HINT, danger_button, empty_state_card, paint_unseen_bubble, pill_badge,
    primary_button, program_chip, secondary_button, status_pill,
};
use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke};
use loom_core::models::{Session, SessionStatus};
use loom_term::{FontSettings, TerminalFont, TerminalView};

/// Action triggered from a workstream's session rail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionListAction {
    Select(String),
    /// Hide a session the user is done with (reversible).
    Archive(String),
    /// Bring an archived session back into the rail.
    Restore(String),
    /// Show or hide the archived-sessions section.
    ToggleArchived,
    Rename(String),
    ToggleMute(String),
}

/// What restoring an archived session will do, for hover text.
pub(crate) fn restore_hint(sess: &Session) -> String {
    match &sess.agent_session {
        Some(a) => format!("Restore and resume its {} session", a.agent.display_name()),
        None => "Restore and open a terminal".into(),
    }
}

/// Session cards for a workstream's left rail: visible sessions first, then a
/// collapsible "Archived" section. Returns any action the user triggered.
pub fn render_session_list(
    app: &LoomApp,
    ui: &mut egui::Ui,
    p: &Palette,
    visible: &[Session],
    archived: &[Session],
) -> Option<SessionListAction> {
    let mut action = None;
    egui::ScrollArea::vertical().show(ui, |ui| {
        if visible.is_empty() && !archived.is_empty() {
            ui.label(
                RichText::new("All sessions are archived.")
                    .size(11.5)
                    .color(p.text_muted),
            );
            ui.add_space(6.0);
        }
        for sess in visible {
            let (card_action, _, _) = render_session_card(app, ui, p, sess);
            if card_action.is_some() {
                action = card_action;
            }
            ui.add_space(6.0);
        }
        if archived.is_empty() {
            return;
        }
        ui.add_space(4.0);
        if render_archived_toggle(app, ui, p, archived.len()).clicked() {
            action = Some(SessionListAction::ToggleArchived);
        }
        if app.show_archived_sessions {
            ui.add_space(6.0);
            for sess in archived {
                let (card_action, _, _) = render_session_card(app, ui, p, sess);
                if card_action.is_some() {
                    action = card_action;
                }
                ui.add_space(6.0);
            }
        }
    });
    action
}

/// The "⏵ Archived (N)" disclosure row at the bottom of the session rail.
pub(crate) fn render_archived_toggle(
    app: &LoomApp,
    ui: &mut egui::Ui,
    p: &Palette,
    count: usize,
) -> egui::Response {
    let open = app.show_archived_sessions;
    let arrow = if open { "⏷" } else { "⏵" };
    ui.add(
        egui::Label::new(
            RichText::new(format!("{arrow} Archived ({count})"))
                .size(11.5)
                .color(p.text_muted),
        )
        .sense(egui::Sense::click()),
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand)
    .on_hover_text(if open {
        "Hide archived sessions"
    } else {
        "Show archived sessions"
    })
}

/// One session card. Visible sessions get an archive (×) button; archived ones
/// are dimmed and get a restore (↺) button instead. Returns the action plus the
/// card and button rects (for layout tests).
pub(crate) fn render_session_card(
    app: &LoomApp,
    ui: &mut egui::Ui,
    p: &Palette,
    sess: &Session,
) -> (Option<SessionListAction>, egui::Rect, egui::Rect) {
    let mut action = None;
    let mut card_rect = egui::Rect::NOTHING;
    let mut btn_rect = egui::Rect::NOTHING;
    let is_archived = sess.is_archived();

    ui.push_id(&sess.id, |ui| {
        let active = app.selected_session_id.as_deref() == Some(sess.id.as_str());
        let dot_col = status_color(sess.status, p);
        let host = app.host_label(&sess.host_id);
        let program = app.session_program(sess).filter(|_| !is_archived);
        let has_question = !is_archived && app.has_pending_question(&sess.id);
        let mut btn_clicked = false;
        let restore = restore_hint(sess);
        let (btn_label, btn_hint, hover_fg, hover_bg) = if is_archived {
            ("↺", restore.as_str(), p.accent, p.accent_soft)
        } else if sess.status.is_running() {
            ("×", "Archive session (stops it)", p.text, p.card_hover)
        } else {
            ("×", "Archive session", p.text, p.card_hover)
        };

        let base_fill = if active { p.card_hover } else { p.card };
        let card_fill = if is_archived {
            base_fill
        } else {
            let tint = match (p.is_light, active) {
                (true, true) => 0.14,
                (true, false) => 0.08,
                (false, true) => 0.18,
                (false, false) => 0.12,
            };
            mix_color(base_fill, dot_col, tint)
        };
        let card_border = if active {
            Stroke::new(1.4_f32, p.accent)
        } else if is_archived {
            Stroke::new(1.0_f32, p.border_subtle)
        } else {
            Stroke::new(1.1_f32, mix_color(p.border_subtle, dot_col, 0.50))
        };

        let frame_resp = egui::Frame::NONE
            .fill(card_fill)
            .stroke(card_border)
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let btn_size = 20.0;
                    let spacing = ui.spacing().item_spacing.x;
                    let text_w =
                        (ui.available_width() - 8.0 - btn_size - spacing * 2.0).max(40.0);

                    ui.scope(|ui| {
                        if is_archived && !active {
                            ui.set_opacity(0.6);
                        }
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
                            let mut status = if is_archived {
                                format!("{} · Archived", host)
                            } else {
                                format!("{} · {}", host, sess.status.display_label())
                            };
                            if sess.muted {
                                status.push_str(" · Muted");
                            }
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                if has_question {
                                    ui.scope(|ui| {
                                        pill_badge(ui, "Question", p.needs_you, p.needs_you_soft)
                                    })
                                    .response
                                    .on_hover_text("This session's agent is waiting on your answer");
                                }
                                if let Some(program) = &program {
                                    program_chip(ui, program, p);
                                }
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(status).size(11.0).color(p.text_muted),
                                    )
                                    .truncate(),
                                );
                            });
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
                            for w in [&mut visuals.widgets.hovered, &mut visuals.widgets.active] {
                                w.weak_bg_fill = hover_bg;
                                w.bg_fill = hover_bg;
                                w.bg_stroke = Stroke::new(1.0_f32, p.border);
                                w.fg_stroke = Stroke::new(1.0_f32, hover_fg);
                            }

                            ui.add(
                                egui::Button::new(RichText::new(btn_label).size(14.0))
                                    .corner_radius(CornerRadius::same(6))
                                    .min_size(egui::vec2(btn_size, btn_size)),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text(btn_hint)
                        })
                        .inner;
                    btn_rect = btn_resp.rect;
                    if btn_resp.clicked() {
                        btn_clicked = true;
                    }
                });
            });

        card_rect = frame_resp.response.rect;
        let unseen = !is_archived && app.is_unseen_idle(&sess.id);
        if unseen {
            paint_unseen_bubble(ui.painter(), card_rect, None, card_fill, p);
        }
        let mut click_rect = card_rect;
        if btn_rect.is_positive() {
            click_rect.max.x = (btn_rect.min.x - 4.0).max(click_rect.min.x);
        }
        let mut card_resp = ui
            .interact(
                click_rect,
                ui.scope_id().with("session_row_click"),
                egui::Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if unseen {
            card_resp = card_resp.on_hover_text(UNSEEN_IDLE_HINT);
        }

        if btn_clicked {
            action = Some(if is_archived {
                SessionListAction::Restore(sess.id.clone())
            } else {
                SessionListAction::Archive(sess.id.clone())
            });
        } else if card_resp.clicked() {
            action = Some(SessionListAction::Select(sess.id.clone()));
        }
        card_resp.context_menu(|ui| {
            if ui.button("Rename…").clicked() {
                action = Some(SessionListAction::Rename(sess.id.clone()));
                ui.close();
            }
            let mute = if sess.muted { "Unmute Notifications" } else { "Mute Notifications" };
            if ui.button(mute).clicked() {
                action = Some(SessionListAction::ToggleMute(sess.id.clone()));
                ui.close();
            }
            ui.separator();
            let (label, act) = if is_archived {
                ("Restore", SessionListAction::Restore(sess.id.clone()))
            } else {
                ("Archive", SessionListAction::Archive(sess.id.clone()))
            };
            if ui.button(label).clicked() {
                action = Some(act);
                ui.close();
            }
        });
    });

    (action, card_rect, btn_rect)
}

/// The session's pending agent questions, answerable in place above its
/// terminal. Capped in height so the terminal stays usable.
fn render_session_questions(app: &mut LoomApp, ui: &mut egui::Ui, p: &Palette, sid: &str) {
    let questions = app.session_questions(sid);
    if questions.is_empty() {
        return;
    }
    let max_height = (ui.available_height() * 0.5).max(160.0);
    let mut actions = Vec::new();
    ui.scope(|ui| {
        // A solid bar, so it's obvious when the answer buttons are scrolled out of view.
        ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
        egui::ScrollArea::vertical()
            .id_salt(("session_questions", sid))
            .max_height(max_height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (i, q) in questions.iter().enumerate() {
                    if i > 0 {
                        ui.add_space(8.0);
                    }
                    if let Some(act) =
                        render_question_card(app, ui, q, QuestionCardPlacement::InSession, p)
                    {
                        actions.push(act);
                    }
                }
            });
    });
    ui.add_space(10.0);
    apply_question_actions(app, actions);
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
                        let title = ui
                            .add(
                                egui::Label::new(
                                    RichText::new(&sess.title).size(17.5).strong().color(p.text),
                                )
                                .sense(egui::Sense::click()),
                            )
                            .on_hover_text("Double-click to rename");
                        if title.double_clicked() {
                            app.open_rename_session(&sess.id);
                        }
                        status_pill(ui, sess.status, None, p);
                        if sess.is_archived() {
                            pill_badge(ui, "archived", p.text_muted, p.surface);
                        }
                        if sess.muted {
                            pill_badge(ui, "muted", p.text_muted, p.surface);
                        }
                    });
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        pill_badge(ui, &host_name, p.text_muted, p.surface);
                        match &terminal {
                            Some(t) if t.is_persistent() => pill_badge(ui, "rex", p.ready, p.ready_soft),
                            Some(_) => pill_badge(ui, "ends with Loom", p.text_muted, p.surface),
                            None => {}
                        }
                        if terminal
                            .as_ref()
                            .is_some_and(|t| t.backend.lock().expect("terminal backend").has_size_override())
                        {
                            ui.scope(|ui| pill_badge(ui, "sized for phone", p.accent, p.accent_soft))
                                .response
                                .on_hover_text("A paired phone set this terminal's size. Type or click in it to take it back.");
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
                        ("Exit Fullscreen", "Back to the workstream view")
                    } else {
                        ("Fullscreen", "Fill the window with this session")
                    };
                    let keys = app.leader_hint(LeaderAction::ToggleFullscreen);
                    if secondary_button(ui, label, p)
                        .on_hover_text(format!("{hint} ({keys})"))
                        .clicked()
                    {
                        app.toggle_session_fullscreen();
                    }
                    let (label, hint) = if sess.muted {
                        ("Unmute", "Turn desktop notifications for this session back on")
                    } else {
                        ("Mute", "Turn off desktop notifications for this session")
                    };
                    if secondary_button(ui, label, p).on_hover_text(hint).clicked() {
                        app.toggle_session_muted(&sess.id);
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
                        if sess.is_archived() {
                            if primary_button(ui, "Restore", p)
                                .on_hover_text(restore_hint(sess))
                                .clicked()
                            {
                                app.restore_session(&sess.id);
                            }
                        } else if primary_button(ui, "Launch", p).clicked() {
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

            render_session_questions(app, ui, p, &sess.id);

            match terminal {
                Some(term) => {
                    let mut empty_paste_mods: Option<egui::Modifiers> = None;
                    let mut pasted_image: Option<(Vec<u8>, &'static str)> = None;
                    let mode = {
                        let mut backend = term.backend.lock().expect("terminal backend");
                        let size = ui.available_size();
                        egui::Frame::NONE
                            .stroke(Stroke::new(1.0_f32, p.border))
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::same(6))
                            .fill(p.term_bg)
                            .show(ui, |ui| {
                                let view = TerminalView::new(ui, &mut backend)
                                    .set_size(size - egui::vec2(14.0, 14.0))
                                    .set_theme(app.terminal_theme())
                                    .set_font(TerminalFont::new(FontSettings {
                                        font_type: egui::FontId::monospace(13.0),
                                    }))
                                    .set_focus(app.focus_terminal)
                                    .on_empty_paste(&mut empty_paste_mods)
                                    .on_paste_image(&mut pasted_image);
                                if ui.add(view).has_focus() {
                                    app.terminal_focused = true;
                                }
                            });
                        backend.last_content().terminal_mode
                    };
                    app.focus_terminal = false;
                    if let Some((bytes, ext)) = pasted_image {
                        app.paste_image_bytes(&sess.id, mode, bytes, ext, ui.ctx().clone());
                    } else if let Some(mods) = empty_paste_mods {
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

