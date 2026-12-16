use crate::app::LoomApp;
use crate::theme::Palette;
use crate::views::board::provider_badge;
use crate::widgets::{centered_column, pill_badge, primary_button, secondary_button};
use eframe::egui::{self, CornerRadius, Margin, RichText, Stroke};
use loom_core::models::{TicketProvider, UnitStatus};

enum RowAction {
    Start(String),
    Open(String),
}

pub fn render_tracker(app: &mut LoomApp, ui: &mut egui::Ui, p: &Palette) {
    let mut action: Option<RowAction> = None;

    egui::ScrollArea::vertical().show(ui, |ui| {
        egui::Frame::NONE
            .inner_margin(Margin::symmetric(24, 24))
            .show(ui, |ui| {
                centered_column(ui, 920.0, |ui| {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(RichText::new("Tickets").size(20.0).strong().color(p.text));
                            ui.label(
                                RichText::new("Synced in the background from Linear and self-hosted Huly (~/.config/loom/trackers.json)")
                                    .size(12.0)
                                    .color(p.text_muted),
                            );
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if primary_button(ui, "Sync Now", p).clicked() {
                                app.trigger_tracker_sync();
                            }
                            let settings_lbl = if app.show_tracker_settings {
                                "Hide Settings"
                            } else {
                                "Settings"
                            };
                            if secondary_button(ui, settings_lbl, p).clicked() {
                                app.show_tracker_settings = !app.show_tracker_settings;
                            }
                        });
                    });

                    if app.show_tracker_settings {
                        ui.add_space(12.0);
                        render_settings(app, ui, p);
                    }

                    ui.add_space(16.0);
                    ui.horizontal(|ui| {
                        provider_filter_btn(ui, &mut app.tracker_provider_filter, None, "All", p);
                        provider_filter_btn(
                            ui,
                            &mut app.tracker_provider_filter,
                            Some(TicketProvider::Linear),
                            "Linear",
                            p,
                        );
                        provider_filter_btn(
                            ui,
                            &mut app.tracker_provider_filter,
                            Some(TicketProvider::Huly),
                            "Huly",
                            p,
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut app.tracker_search)
                                    .hint_text("Search tickets…")
                                    .desired_width(220.0),
                            );
                        });
                    });
                    ui.add_space(12.0);

                    if app.tickets.is_empty() {
                        ui.label(
                            RichText::new("No tickets yet. Configure Linear or Huly in Settings, then Sync Now.")
                                .size(12.5)
                                .color(p.text_muted),
                        );
                    }

                    let q = app.tracker_search.trim().to_lowercase();
                    for t in &app.tickets {
                        if app.tracker_provider_filter.is_some_and(|pf| t.provider != pf) {
                            continue;
                        }
                        if !q.is_empty()
                            && !t.title.to_lowercase().contains(&q)
                            && !t.external_key.to_lowercase().contains(&q)
                        {
                            continue;
                        }
                        let unit = app.unit_for_ticket(&t.id);

                        egui::Frame::NONE
                            .fill(p.card)
                            .stroke(Stroke::new(
                                1.0_f32,
                                if unit.is_some() { p.border_active } else { p.border },
                            ))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::same(14))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        ui.horizontal(|ui| {
                                            provider_badge(ui, Some(t), p);
                                            ui.label(
                                                RichText::new(&t.external_key)
                                                    .size(12.0)
                                                    .strong()
                                                    .color(p.text_secondary),
                                            );
                                            pill_badge(ui, &t.status, p.finished, p.finished_soft);
                                        });
                                        ui.add_space(5.0);
                                        ui.label(RichText::new(&t.title).size(14.5).strong().color(p.text));
                                    });
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| match unit {
                                            Some(u) => {
                                                let lbl = if u.status == UnitStatus::Archived {
                                                    "Open Unit (archived)"
                                                } else {
                                                    "Open Unit"
                                                };
                                                if secondary_button(ui, lbl, p).clicked() {
                                                    action = Some(RowAction::Open(u.id.clone()));
                                                }
                                            }
                                            None => {
                                                if primary_button(ui, "Start Unit", p).clicked() {
                                                    action = Some(RowAction::Start(t.id.clone()));
                                                }
                                            }
                                        },
                                    );
                                });
                            });
                        ui.add_space(8.0);
                    }
                });
            });
    });

    match action {
        Some(RowAction::Start(tid)) => app.open_new_unit(Some(tid)),
        Some(RowAction::Open(uid)) => app.open_unit(&uid, None),
        None => {}
    }
}

fn render_settings(app: &mut LoomApp, ui: &mut egui::Ui, p: &Palette) {
    egui::Frame::NONE
        .fill(p.surface)
        .stroke(Stroke::new(1.0_f32, p.border_active))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.label(RichText::new("Tracker Settings").size(13.5).strong().color(p.text));
            ui.add_space(8.0);
            egui::Grid::new("tracker_cfg_grid")
                .num_columns(2)
                .spacing([14.0, 8.0])
                .show(ui, |ui| {
                    ui.label("Linear API Key");
                    ui.add(
                        egui::TextEdit::singleline(&mut app.linear_key_input)
                            .password(true)
                            .desired_width(360.0),
                    );
                    ui.end_row();

                    ui.label("Huly Base URL");
                    ui.add(
                        egui::TextEdit::singleline(&mut app.huly_url_input)
                            .hint_text("https://huly.yourdomain.com")
                            .desired_width(360.0),
                    );
                    ui.end_row();

                    ui.label("Huly Workspace");
                    ui.add(egui::TextEdit::singleline(&mut app.huly_workspace_input).desired_width(360.0));
                    ui.end_row();

                    ui.label("Huly Token");
                    ui.add(
                        egui::TextEdit::singleline(&mut app.huly_token_input)
                            .password(true)
                            .desired_width(360.0),
                    );
                    ui.end_row();

                    ui.label("Sync every (min)");
                    ui.add(
                        egui::TextEdit::singleline(&mut app.sync_interval_input)
                            .hint_text("10 (0 disables background sync)")
                            .desired_width(360.0),
                    );
                    ui.end_row();
                });
            ui.add_space(10.0);
            if primary_button(ui, "Save Settings", p).clicked() {
                app.save_tracker_settings();
            }
        });
}

fn provider_filter_btn(
    ui: &mut egui::Ui,
    current: &mut Option<TicketProvider>,
    target: Option<TicketProvider>,
    label: &str,
    p: &Palette,
) {
    let active = *current == target;
    let btn = egui::Button::new(
        RichText::new(label)
            .size(12.0)
            .color(if active { p.text } else { p.text_muted }),
    )
    .fill(if active { p.elevated } else { p.surface })
    .stroke(Stroke::new(1.0_f32, if active { p.accent } else { p.border_subtle }))
    .corner_radius(CornerRadius::same(12));
    if ui.add(btn).clicked() {
        *current = target;
    }
}
