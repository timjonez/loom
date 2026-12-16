use crate::app::LoomApp;
use crate::theme::{Palette, status_color};
use eframe::egui::{self, RichText, Stroke};
use loom_core::models::{MessageRole, SessionStatus, TransportKind};

pub fn render_chats(app: &mut LoomApp, ui: &mut egui::Ui, p: &Palette) {
    let mut select_sid: Option<String> = None;

    egui::SidePanel::left("chats_rail")
        .exact_width(280.0)
        .frame(egui::Frame::NONE.fill(p.surface).inner_margin(12.0))
        .show_inside(ui, |ui| {
            ui.label(RichText::new("Sessions").size(12.0).color(p.text_muted));
            ui.add_space(8.0);
            egui::ScrollArea::vertical().show(ui, |ui| {
                for sess in &app.sessions {
                    let active = app.selected_session_id.as_deref() == Some(sess.id.as_str());
                    let dot_col = status_color(sess.status, p);
                    let resp = egui::Frame::NONE
                        .fill(if active { p.card_hover } else { p.card })
                        .stroke(Stroke::new(1.0_f32, if active { p.border_active } else { p.border }))
                        .corner_radius(6.0)
                        .inner_margin(10.0)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let (dot_rect, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                                ui.painter().circle_filled(dot_rect.center(), 4.0, dot_col);
                                ui.vertical(|ui| {
                                    ui.label(RichText::new(&sess.title).size(13.0).color(p.text));
                                    ui.label(
                                        RichText::new(format!(
                                            "{} · {}",
                                            sess.harness.as_str(),
                                            sess.status.display_label()
                                        ))
                                        .size(11.0)
                                        .color(p.text_muted),
                                    );
                                });
                            });
                        })
                        .response
                        .interact(egui::Sense::click());
                    if resp.clicked() {
                        select_sid = Some(sess.id.clone());
                    }
                    ui.add_space(6.0);
                }
            });
        });

    if let Some(sid) = select_sid {
        app.select_session(&sid);
    }

    let Some(sess) = app
        .sessions
        .iter()
        .find(|x| Some(&x.id) == app.selected_session_id.as_ref())
        .cloned()
    else {
        ui.centered_and_justified(|ui| {
            ui.label(
                RichText::new("Select a session from the rail or Graph.")
                    .size(14.0)
                    .color(p.text_muted),
            );
        });
        return;
    };

    let host_name = app
        .hosts
        .iter()
        .find(|h| h.id == sess.host_id)
        .map(|h| h.ssh_uri.clone().unwrap_or_else(|| h.name.clone()))
        .unwrap_or_else(|| "local".into());

    egui::Frame::NONE
        .inner_margin(16.0)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(&sess.title).size(17.0).strong().color(p.text));
                    ui.label(
                        RichText::new(format!(
                            "{} · {} · {} · host: {} · cwd: {}",
                            sess.harness.as_str(),
                            sess.model,
                            sess.transport.as_str(),
                            host_name,
                            sess.cwd
                        ))
                        .size(11.5)
                        .color(p.text_muted),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if sess.status == SessionStatus::Working {
                        if ui.button("Stop").clicked() {
                            app.stop_selected_session();
                        }
                    } else if ui
                        .add(
                            egui::Button::new(RichText::new("Launch").color(p.bg))
                                .fill(p.accent)
                                .corner_radius(6.0),
                        )
                        .clicked()
                    {
                        app.launch_selected_session();
                    }
                    if sess.status == SessionStatus::Finished && ui.button("Post Summary").clicked() {
                        app.post_summary_to_tracker(&sess.id);
                    }
                });
            });

            ui.separator();

            // Inline permission banner when session is in NeedsYou.
            if let Some(perm) = app.manager.pending_permission(&sess.id) {
                egui::Frame::NONE
                    .fill(p.accent_soft)
                    .stroke(Stroke::new(1.0_f32, p.border_active))
                    .corner_radius(8.0)
                    .inner_margin(12.0)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new(format!("Needs you · {}", perm.tool_name))
                                        .strong()
                                        .color(p.accent),
                                );
                                ui.label(RichText::new(&perm.summary).size(12.0).color(p.text));
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui
                                    .add(egui::Button::new(RichText::new("Allow").color(p.bg)).fill(p.accent))
                                    .clicked()
                                {
                                    app.respond_permission(perm.request_id.clone(), true);
                                }
                                if ui.button("Deny").clicked() {
                                    app.respond_permission(perm.request_id.clone(), false);
                                }
                            });
                        });
                    });
                ui.add_space(8.0);
            }

            // Message stream or live Rex PTY output.
            let composer_h = 46.0;
            egui::ScrollArea::vertical()
                .max_height((ui.available_height() - composer_h - 12.0).max(120.0))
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
                            .fill(p.surface)
                            .stroke(Stroke::new(1.0_f32, p.border))
                            .corner_radius(6.0)
                            .inner_margin(12.0)
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(RichText::new(display).monospace().size(12.0).color(p.text));
                            });
                    } else if app.active_messages.is_empty() {
                        ui.label(
                            RichText::new("No messages yet. Click Launch or send a prompt below.")
                                .color(p.text_muted),
                        );
                    } else {
                        for m in &app.active_messages {
                            let role_label = match m.role {
                                MessageRole::User => "You",
                                MessageRole::Assistant => "Agent",
                                MessageRole::Tool => "Tool",
                                MessageRole::Permission => "Permission Required",
                                MessageRole::System => "System",
                            };
                            let body_text = serde_json::from_str::<serde_json::Value>(&m.content_json)
                                .ok()
                                .and_then(|v| v.get("text").and_then(|t| t.as_str()).map(str::to_string))
                                .unwrap_or_else(|| m.content_json.clone());
                            egui::Frame::NONE
                                .fill(p.card)
                                .stroke(Stroke::new(1.0_f32, p.border))
                                .corner_radius(8.0)
                                .inner_margin(10.0)
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.label(RichText::new(role_label).size(11.0).color(p.accent));
                                    ui.label(RichText::new(body_text).size(13.0).color(p.text));
                                });
                            ui.add_space(6.0);
                        }
                    }
                });

            ui.add_space(8.0);
            if sess.transport == TransportKind::RexPty {
                ui.horizontal(|ui| {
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
            ui.horizontal(|ui| {
                let edit = egui::TextEdit::singleline(&mut app.composer_text)
                    .hint_text("Send prompt to session...")
                    .desired_width(ui.available_width() - 80.0);
                let resp = ui.add(edit);
                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if enter
                    || ui
                        .add(
                            egui::Button::new(RichText::new("Send").color(p.bg))
                                .fill(p.accent)
                                .corner_radius(6.0),
                        )
                        .clicked()
                {
                    app.send_composer_message();
                }
            });
        });
}
