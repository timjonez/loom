use crate::app::{LoomApp, Tab};
use crate::theme::Palette;
use crate::widgets::{
    centered_column, empty_state_card, pill_badge, primary_button, secondary_button, status_pill,
};
use eframe::egui::{self, CornerRadius, Margin, RichText, Stroke};
use loom_core::models::{Session, SessionStatus};

pub fn render_next(app: &mut LoomApp, ui: &mut egui::Ui, p: &Palette) {
    let needs_you: Vec<_> = app
        .sessions
        .iter()
        .filter(|s| s.status == SessionStatus::NeedsYou)
        .cloned()
        .collect();
    let failed: Vec<_> = app
        .sessions
        .iter()
        .filter(|s| s.status == SessionStatus::Failed)
        .cloned()
        .collect();
    let ready: Vec<_> = app
        .sessions
        .iter()
        .filter(|s| s.status == SessionStatus::Ready)
        .cloned()
        .collect();

    egui::ScrollArea::vertical().show(ui, |ui| {
        egui::Frame::NONE
            .inner_margin(Margin::symmetric(24, 24))
            .show(ui, |ui| {
                centered_column(ui, 860.0, |ui| {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(RichText::new("Action Queue").size(20.0).strong().color(p.text));
                            ui.label(
                                RichText::new("Sessions waiting on your approval, recovery, or launch.")
                                    .size(12.5)
                                    .color(p.text_muted),
                            );
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if secondary_button(ui, "View Graph", p).clicked() {
                                app.tab = Tab::Graph;
                            }
                        });
                    });
                    ui.add_space(18.0);

                    if needs_you.is_empty() && failed.is_empty() && ready.is_empty() {
                        empty_state_card(
                            ui,
                            "All caught up",
                            "No sessions currently need your input, recovery, or launch.",
                            p,
                            |ui| {
                                if primary_button(ui, "+ New Session", p).clicked() {
                                    app.new_session.open = true;
                                }
                                if secondary_button(ui, "Open Graph", p).clicked() {
                                    app.tab = Tab::Graph;
                                }
                            },
                        );
                        return;
                    }

                    if !needs_you.is_empty() {
                        section_header(ui, "Needs Your Input", needs_you.len(), p.needs_you, p);
                        for sess in &needs_you {
                            render_action_card(app, ui, sess, p);
                            ui.add_space(8.0);
                        }
                        ui.add_space(12.0);
                    }

                    if !failed.is_empty() {
                        section_header(ui, "Failed — Needs Attention", failed.len(), p.failed, p);
                        for sess in &failed {
                            render_action_card(app, ui, sess, p);
                            ui.add_space(8.0);
                        }
                        ui.add_space(12.0);
                    }

                    if !ready.is_empty() {
                        section_header(ui, "Ready to Launch", ready.len(), p.ready, p);
                        for sess in &ready {
                            render_action_card(app, ui, sess, p);
                            ui.add_space(8.0);
                        }
                    }
                });
            });
    });
}

fn section_header(
    ui: &mut egui::Ui,
    title: &str,
    count: usize,
    accent: egui::Color32,
    p: &Palette,
) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).size(13.0).strong().color(p.text_secondary));
        pill_badge(ui, &count.to_string(), accent, p.elevated);
    });
    ui.add_space(8.0);
}

fn render_action_card(app: &mut LoomApp, ui: &mut egui::Ui, sess: &Session, p: &Palette) {
    let is_needs_you = sess.status == SessionStatus::NeedsYou;
    let is_failed = sess.status == SessionStatus::Failed;
    let border_col = if is_needs_you {
        p.needs_you
    } else if is_failed {
        p.failed
    } else {
        p.border
    };

    let perm = if is_needs_you {
        app.manager.pending_permission(&sess.id)
    } else {
        None
    };

    let host_name = app
        .hosts
        .iter()
        .find(|h| h.id == sess.host_id)
        .map(|h| h.name.clone())
        .unwrap_or_else(|| "local".into());

    egui::Frame::NONE
        .fill(p.card)
        .stroke(Stroke::new(1.0_f32, border_col))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        status_pill(ui, sess.status, None, p);
                        pill_badge(ui, sess.harness.as_str(), p.text_secondary, p.elevated);
                        ui.label(
                            RichText::new(format!("{} · {}", sess.model, host_name))
                                .size(11.5)
                                .color(p.text_muted),
                        );
                    });
                    ui.add_space(6.0);
                    ui.label(RichText::new(&sess.title).size(14.5).strong().color(p.text));
                    if let Some(ref req) = perm {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(format!("Permission ({}) : {}", req.tool_name, req.summary))
                                .size(12.0)
                                .color(p.needs_you),
                        );
                    }
                });

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(req) = perm {
                        if primary_button(ui, "Allow", p).clicked() {
                            app.select_session(&sess.id);
                            app.respond_permission(req.request_id.clone(), true);
                        }
                        if secondary_button(ui, "Deny", p).clicked() {
                            app.select_session(&sess.id);
                            app.respond_permission(req.request_id.clone(), false);
                        }
                        if secondary_button(ui, "Open Chat", p).clicked() {
                            app.select_session(&sess.id);
                            app.tab = Tab::Chats;
                        }
                    } else if is_needs_you {
                        if primary_button(ui, "Review & Approve", p).clicked() {
                            app.select_session(&sess.id);
                            app.tab = Tab::Chats;
                        }
                    } else if is_failed {
                        if primary_button(ui, "Retry", p).clicked() {
                            app.select_session(&sess.id);
                            app.launch_selected_session();
                        }
                        if secondary_button(ui, "Inspect", p).clicked() {
                            app.select_session(&sess.id);
                            app.tab = Tab::Chats;
                        }
                    } else {
                        if primary_button(ui, "Launch", p).clicked() {
                            app.select_session(&sess.id);
                            app.launch_selected_session();
                        }
                        if secondary_button(ui, "Open Chat", p).clicked() {
                            app.select_session(&sess.id);
                            app.tab = Tab::Chats;
                        }
                    }
                });
            });
        });
}
