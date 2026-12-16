use crate::app::LoomApp;
use crate::theme::{Palette, status_color};
use crate::widgets::{
    danger_button, empty_state_card, pill_badge, primary_button, secondary_button, status_pill,
};
use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke};
use loom_core::models::{MessageRole, Session, SessionStatus, TransportKind};

/// Session cards for a unit's left rail. Returns the clicked session id.
pub fn render_session_list(
    app: &LoomApp,
    ui: &mut egui::Ui,
    p: &Palette,
    sessions: &[Session],
) -> Option<String> {
    let mut clicked = None;
    egui::ScrollArea::vertical().show(ui, |ui| {
        for sess in sessions {
            let active = app.selected_session_id.as_deref() == Some(sess.id.as_str());
            let dot_col = status_color(sess.status, p);
            let host = app.host_label(&sess.host_id);
            let resp = egui::Frame::NONE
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
                        let (dot_rect, _) =
                            ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                        ui.painter().circle_filled(dot_rect.center(), 4.0, dot_col);
                        ui.vertical(|ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&sess.title).size(13.0).strong().color(p.text),
                                )
                                .truncate(),
                            );
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!(
                                        "{} · {} · {} · {}",
                                        sess.harness.as_str(),
                                        sess.model,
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
                })
                .response
                .interact(egui::Sense::click());
            if resp.clicked() {
                clicked = Some(sess.id.clone());
            }
            ui.add_space(6.0);
        }
    });
    clicked
}

/// Header, permission banner, transcript/PTY output and composer for one session.
pub fn render_chat_pane(app: &mut LoomApp, ui: &mut egui::Ui, p: &Palette, sess: &Session) {
    let host_name = app
        .host(&sess.host_id)
        .map(|h| h.ssh_uri.clone().unwrap_or_else(|| h.name.clone()))
        .unwrap_or_else(|| "local".into());
    let has_ticket = app
        .unit(&sess.unit_id)
        .is_some_and(|u| u.ticket_id.is_some());
    let running = matches!(sess.status, SessionStatus::Working | SessionStatus::NeedsYou);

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
                        pill_badge(ui, sess.harness.as_str(), p.text_secondary, p.elevated);
                        pill_badge(ui, &sess.model, p.text_secondary, p.elevated);
                        pill_badge(ui, sess.transport.as_str(), p.text_muted, p.surface);
                        pill_badge(ui, &host_name, p.text_muted, p.surface);
                        if sess.worktree_path.is_some() {
                            pill_badge(ui, "worktree", p.ready, p.ready_soft);
                        }
                        let dir = sess.worktree_path.as_deref().unwrap_or(&sess.cwd);
                        ui.label(RichText::new(dir).size(11.5).color(p.text_muted));
                    });
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if running {
                        if secondary_button(ui, "Stop", p).clicked() {
                            app.stop_session(&sess.id);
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
                        && sess.status == SessionStatus::Finished
                        && secondary_button(ui, "Post Summary", p).clicked()
                    {
                        app.post_summary_to_tracker(&sess.id);
                    }
                });
            });

            ui.add_space(8.0);
            ui.separator();
            ui.add_space(8.0);

            if let Some(perm) = app.manager.pending_permission(&sess.id) {
                egui::Frame::NONE
                    .fill(p.needs_you_soft)
                    .stroke(Stroke::new(1.2_f32, p.needs_you))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(14))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new(format!("Permission Required · {}", perm.tool_name))
                                        .size(13.0)
                                        .strong()
                                        .color(p.needs_you),
                                );
                                ui.label(RichText::new(&perm.summary).size(12.5).color(p.text));
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if primary_button(ui, "Allow", p).clicked() {
                                    app.respond_permission(&sess.id, perm.request_id.clone(), true);
                                }
                                if secondary_button(ui, "Deny", p).clicked() {
                                    app.respond_permission(&sess.id, perm.request_id.clone(), false);
                                }
                            });
                        });
                    });
                ui.add_space(10.0);
            }

            let pty_chips_h = if sess.transport == TransportKind::RexPty {
                28.0
            } else {
                0.0
            };
            let composer_h = 74.0 + pty_chips_h;
            egui::ScrollArea::vertical()
                .max_height((ui.available_height() - composer_h - 12.0).max(140.0))
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    if sess.transport == TransportKind::RexPty {
                        let pty_txt = app.manager.pty_output(&sess.id);
                        let display = if pty_txt.is_empty() {
                            "Rex PTY ready. Click Launch to attach and stream terminal output."
                                .to_string()
                        } else {
                            pty_txt
                        };
                        egui::Frame::NONE
                            .fill(Color32::from_rgb(10, 11, 14))
                            .stroke(Stroke::new(1.0_f32, p.border))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::same(14))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(
                                    RichText::new(display)
                                        .monospace()
                                        .size(12.0)
                                        .color(p.text_secondary),
                                );
                            });
                    } else if app.active_messages.is_empty() {
                        ui.add_space(24.0);
                        empty_state_card(
                            ui,
                            "No messages yet",
                            "Launch the session or send a prompt below to start conversing with the agent.",
                            p,
                            |ui| {
                                if !running && primary_button(ui, "Launch Session", p).clicked() {
                                    app.launch_session(&sess.id);
                                }
                            },
                        );
                    } else {
                        for m in &app.active_messages {
                            render_message(ui, p, m.role, &m.content_json);
                            ui.add_space(8.0);
                        }
                    }
                });

            ui.add_space(8.0);
            if sess.transport == TransportKind::RexPty {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("PTY Quick Keys:").size(11.0).color(p.text_muted));
                    if ui.small_button("Ctrl+C").clicked() {
                        app.send_pty_raw(vec![0x03]);
                    }
                    if ui.small_button("y + Enter").clicked() {
                        app.send_pty_raw(b"y\n".to_vec());
                    }
                    if ui.small_button("n + Enter").clicked() {
                        app.send_pty_raw(b"n\n".to_vec());
                    }
                });
                ui.add_space(4.0);
            }

            egui::Frame::NONE
                .fill(p.surface)
                .stroke(Stroke::new(1.0_f32, p.border))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::same(10))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let send_shortcut =
                            ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift);
                        let edit = egui::TextEdit::multiline(&mut app.composer_text)
                            .hint_text("Send prompt to session… (Enter to send, Shift+Enter for newline)")
                            .desired_rows(2)
                            .desired_width((ui.available_width() - 88.0).max(120.0));
                        let resp = ui.add(edit);
                        let should_send = (resp.has_focus() && send_shortcut)
                            || primary_button(ui, "Send", p).clicked();
                        if should_send {
                            app.send_composer_message();
                        }
                    });
                });
        });
}

fn render_message(ui: &mut egui::Ui, p: &Palette, role: MessageRole, content_json: &str) {
    let (role_label, role_col, card_fill, card_border) = match role {
        MessageRole::User => (
            "You",
            p.accent,
            Color32::from_rgb(28, 25, 24),
            Color32::from_rgba_unmultiplied(245, 126, 46, 90),
        ),
        MessageRole::Assistant => ("Agent", p.ready, p.card, p.border),
        MessageRole::Tool => ("Tool", p.working, p.surface, p.border_subtle),
        MessageRole::Permission => ("Permission", p.needs_you, p.needs_you_soft, p.needs_you),
        MessageRole::System => ("System", p.text_muted, p.surface, p.border_subtle),
    };
    let body_text = serde_json::from_str::<serde_json::Value>(content_json)
        .ok()
        .and_then(|v| v.get("text").and_then(|t| t.as_str()).map(str::to_string))
        .unwrap_or_else(|| content_json.to_string());

    egui::Frame::NONE
        .fill(card_fill)
        .stroke(Stroke::new(1.0_f32, card_border))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(role_label).size(11.0).strong().color(role_col));
            ui.add_space(3.0);
            let text = if role == MessageRole::Tool {
                RichText::new(body_text)
                    .monospace()
                    .size(12.0)
                    .color(p.text_secondary)
            } else {
                RichText::new(body_text).size(13.0).color(p.text)
            };
            ui.label(text);
        });
}
