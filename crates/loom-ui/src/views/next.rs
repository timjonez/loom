use crate::app::{LoomApp, Tab};
use crate::theme::{Palette, status_color};
use eframe::egui::{self, RichText, Stroke};
use loom_core::models::SessionStatus;

pub fn render_next(app: &mut LoomApp, ui: &mut egui::Ui, p: &Palette) {
    let actionable: Vec<_> = app
        .sessions
        .iter()
        .filter(|s| {
            matches!(
                s.status,
                SessionStatus::NeedsYou | SessionStatus::Ready | SessionStatus::Failed
            )
        })
        .cloned()
        .collect();

    egui::Frame::NONE.inner_margin(24.0).show(ui, |ui| {
        ui.label(
            RichText::new("Action Queue (Needs You & Ready)")
                .size(13.0)
                .color(p.text_muted),
        );
        ui.add_space(12.0);

        if actionable.is_empty() {
            egui::Frame::NONE
                .fill(p.card)
                .stroke(Stroke::new(1.0_f32, p.border))
                .corner_radius(8.0)
                .inner_margin(20.0)
                .show(ui, |ui| {
                    ui.label(
                        RichText::new("No sessions currently need your input or are ready to launch.")
                            .color(p.text_muted),
                    );
                });
            return;
        }

        egui::ScrollArea::vertical().show(ui, |ui| {
            for sess in actionable {
                let is_needs_you = sess.status == SessionStatus::NeedsYou;
                let status_col = status_color(sess.status, p);

                egui::Frame::NONE
                    .fill(p.card)
                    .stroke(Stroke::new(1.0_f32, if is_needs_you { p.border_active } else { p.border }))
                    .corner_radius(8.0)
                    .inner_margin(14.0)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(sess.status.display_label())
                                            .size(11.5)
                                            .color(status_col),
                                    );
                                    ui.label(
                                        RichText::new(format!("{} · {}", sess.harness.as_str(), sess.model))
                                            .size(11.5)
                                            .color(p.text_muted),
                                    );
                                });
                                ui.label(RichText::new(&sess.title).size(14.0).color(p.text));
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let label = if is_needs_you { "Review & Approve" } else { "Launch" };
                                if ui
                                    .add(
                                        egui::Button::new(RichText::new(label).color(p.bg))
                                            .fill(p.accent)
                                            .corner_radius(6.0),
                                    )
                                    .clicked()
                                {
                                    app.select_session(&sess.id);
                                    if is_needs_you {
                                        app.tab = Tab::Chats;
                                    } else {
                                        app.launch_selected_session();
                                    }
                                }
                            });
                        });
                    });
                ui.add_space(8.0);
            }
        });
    });
}
