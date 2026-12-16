use crate::app::{LoomApp, Tab};
use crate::theme::Palette;
use eframe::egui::{self, RichText, Stroke};
use loom_core::models::TicketProvider;

pub fn render_tracker(app: &mut LoomApp, ui: &mut egui::Ui, p: &Palette) {
    let mut open_tid: Option<String> = None;

    egui::Frame::NONE.inner_margin(24.0).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(
                    RichText::new("Linear & Self-Hosted Huly Tickets")
                        .size(18.0)
                        .strong()
                        .color(p.text),
                );
                ui.label(
                    RichText::new("Config: ~/.config/loom/trackers.json")
                        .size(11.5)
                        .color(p.text_muted),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new(RichText::new("Sync Linear & Huly").color(p.bg))
                            .fill(p.accent)
                            .corner_radius(6.0),
                    )
                    .clicked()
                {
                    app.trigger_tracker_sync();
                }
                if ui.button("Settings").clicked() {
                    app.show_tracker_settings = !app.show_tracker_settings;
                }
            });
        });

        if app.show_tracker_settings {
            ui.add_space(10.0);
            egui::Frame::NONE
                .fill(p.surface)
                .stroke(Stroke::new(1.0_f32, p.border_active))
                .corner_radius(8.0)
                .inner_margin(14.0)
                .show(ui, |ui| {
                    egui::Grid::new("tracker_cfg_grid")
                        .num_columns(2)
                        .spacing([12.0, 8.0])
                        .show(ui, |ui| {
                            ui.label("Linear API Key");
                            ui.add(egui::TextEdit::singleline(&mut app.linear_key_input).password(true).desired_width(340.0));
                            ui.end_row();

                            ui.label("Huly Base URL");
                            ui.add(egui::TextEdit::singleline(&mut app.huly_url_input).hint_text("https://huly.yourdomain.com").desired_width(340.0));
                            ui.end_row();

                            ui.label("Huly Workspace");
                            ui.add(egui::TextEdit::singleline(&mut app.huly_workspace_input).desired_width(340.0));
                            ui.end_row();

                            ui.label("Huly Token");
                            ui.add(egui::TextEdit::singleline(&mut app.huly_token_input).password(true).desired_width(340.0));
                            ui.end_row();
                        });
                    ui.add_space(8.0);
                    if ui.button("Save Settings").clicked() {
                        app.save_tracker_settings();
                    }
                });
        }

        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut app.new_ticket_key)
                    .hint_text("Key (e.g. ENG-99)")
                    .desired_width(130.0),
            );
            ui.add(
                egui::TextEdit::singleline(&mut app.new_ticket_title)
                    .hint_text("New local ticket / work group title...")
                    .desired_width(360.0),
            );
            if ui.button("+ Add Ticket").clicked() {
                app.create_local_ticket();
            }
        });

        ui.add_space(14.0);

        egui::ScrollArea::vertical().show(ui, |ui| {
            for t in &app.tickets {
                let badge = match t.provider {
                    TicketProvider::Linear => "Linear",
                    TicketProvider::Huly => "Huly",
                    TicketProvider::Local => "Local",
                };
                egui::Frame::NONE
                    .fill(p.card)
                    .stroke(Stroke::new(1.0_f32, p.border))
                    .corner_radius(8.0)
                    .inner_margin(14.0)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(badge).size(11.5).color(p.accent));
                                    ui.label(
                                        RichText::new(&t.external_key)
                                            .size(11.5)
                                            .color(p.text_muted),
                                    );
                                    ui.label(RichText::new(&t.status).size(11.5).color(p.finished));
                                });
                                ui.label(RichText::new(&t.title).size(14.0).color(p.text));
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.button("Open Graph").clicked() {
                                    open_tid = Some(t.id.clone());
                                }
                            });
                        });
                    });
                ui.add_space(8.0);
            }
        });
    });

    if let Some(tid) = open_tid {
        app.selected_ticket_id = Some(tid);
        app.reload();
        app.tab = Tab::Graph;
    }
}
