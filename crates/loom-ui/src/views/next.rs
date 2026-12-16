use crate::app::LoomApp;
use crate::theme::Palette;
use crate::widgets::{
    centered_column, empty_state_card, pill_badge, primary_button, secondary_button, status_pill,
};
use eframe::egui::{self, CornerRadius, Margin, RichText, Stroke};
use loom_core::models::{Session, SessionStatus};

/// Cross-unit inbox: sessions in active units that need approval, recovery or launch.
pub fn render_next(app: &mut LoomApp, ui: &mut egui::Ui, p: &Palette) {
    let active = app.active_sessions();
    let by_status = |st: SessionStatus| -> Vec<Session> {
        active.iter().filter(|s| s.status == st).cloned().collect()
    };
    let needs_you = by_status(SessionStatus::NeedsYou);
    let failed = by_status(SessionStatus::Failed);
    let ready = by_status(SessionStatus::Ready);

    egui::ScrollArea::vertical().show(ui, |ui| {
        egui::Frame::NONE
            .inner_margin(Margin::symmetric(24, 24))
            .show(ui, |ui| {
                centered_column(ui, 860.0, |ui| {
                    ui.label(RichText::new("Inbox").size(20.0).strong().color(p.text));
                    ui.label(
                        RichText::new("Sessions across all active units waiting on your approval, recovery, or launch.")
                            .size(12.5)
                            .color(p.text_muted),
                    );
                    ui.add_space(18.0);

                    if needs_you.is_empty() && failed.is_empty() && ready.is_empty() {
                        empty_state_card(
                            ui,
                            "All caught up",
                            "No sessions currently need your input, recovery, or launch.",
                            p,
                            |ui| {
                                if primary_button(ui, "+ New Unit", p).clicked() {
                                    app.open_new_unit(None);
                                }
                            },
                        );
                        return;
                    }

                    for (title, list, accent) in [
                        ("Needs Your Input", &needs_you, p.needs_you),
                        ("Failed — Needs Attention", &failed, p.failed),
                        ("Ready to Launch", &ready, p.ready),
                    ] {
                        if list.is_empty() {
                            continue;
                        }
                        section_header(ui, title, list.len(), accent, p);
                        for sess in list {
                            render_action_card(app, ui, sess, p);
                            ui.add_space(8.0);
                        }
                        ui.add_space(12.0);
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
    let host_name = app.host_label(&sess.host_id);
    let unit_label = app
        .unit(&sess.unit_id)
        .map(|u| app.unit_label(u))
        .unwrap_or_default();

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
                    ui.label(RichText::new(&unit_label).size(11.5).color(p.text_muted));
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
                            app.respond_permission(&sess.id, req.request_id.clone(), true);
                        }
                        if secondary_button(ui, "Deny", p).clicked() {
                            app.respond_permission(&sess.id, req.request_id.clone(), false);
                        }
                    } else if is_failed {
                        if primary_button(ui, "Retry", p).clicked() {
                            app.launch_session(&sess.id);
                        }
                    } else if !is_needs_you && primary_button(ui, "Launch", p).clicked() {
                        app.launch_session(&sess.id);
                    }
                    let open_label = if is_needs_you { "Review" } else { "Open" };
                    if secondary_button(ui, open_label, p).clicked() {
                        app.open_unit(&sess.unit_id, Some(&sess.id));
                    }
                });
            });
        });
}
