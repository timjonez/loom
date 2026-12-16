use crate::app::{LoomApp, Tab};
use crate::theme::Palette;
use crate::widgets::{centered_column, pill_badge, primary_button, secondary_button};
use eframe::egui::{self, CornerRadius, Margin, RichText, Stroke};
use loom_core::models::TicketProvider;

pub fn render_tracker(app: &mut LoomApp, ui: &mut egui::Ui, p: &Palette) {
    let mut open_tid: Option<String> = None;

    egui::ScrollArea::vertical().show(ui, |ui| {
        egui::Frame::NONE
            .inner_margin(Margin::symmetric(24, 24))
            .show(ui, |ui| {
                centered_column(ui, 920.0, |ui| {
                    // Header
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(
                                RichText::new("Tickets & Trackers")
                                    .size(20.0)
                                    .strong()
                                    .color(p.text),
                            );
                            ui.label(
                                RichText::new("Linear GraphQL, self-hosted Huly, and local work groups (~/.config/loom/trackers.json)")
                                    .size(12.0)
                                    .color(p.text_muted),
                            );
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if primary_button(ui, "Sync Linear & Huly", p).clicked() {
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
                        egui::Frame::NONE
                            .fill(p.surface)
                            .stroke(Stroke::new(1.0_f32, p.border_active))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::same(16))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new("Tracker Credentials")
                                        .size(13.5)
                                        .strong()
                                        .color(p.text),
                                );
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
                                        ui.add(
                                            egui::TextEdit::singleline(&mut app.huly_workspace_input)
                                                .desired_width(360.0),
                                        );
                                        ui.end_row();

                                        ui.label("Huly Token");
                                        ui.add(
                                            egui::TextEdit::singleline(&mut app.huly_token_input)
                                                .password(true)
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

                    ui.add_space(16.0);

                    // New local ticket bar
                    egui::Frame::NONE
                        .fill(p.surface)
                        .stroke(Stroke::new(1.0_f32, p.border_subtle))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::same(10))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut app.new_ticket_key)
                                        .hint_text("Key (e.g. ENG-99)")
                                        .desired_width(130.0),
                                );
                                ui.add(
                                    egui::TextEdit::singleline(&mut app.new_ticket_title)
                                        .hint_text("New local ticket / work group title…")
                                        .desired_width((ui.available_width() - 120.0).max(180.0)),
                                );
                                if secondary_button(ui, "+ Add Ticket", p).clicked() {
                                    app.create_local_ticket();
                                }
                            });
                        });

                    ui.add_space(12.0);

                    // Provider filter + search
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
                        provider_filter_btn(
                            ui,
                            &mut app.tracker_provider_filter,
                            Some(TicketProvider::Local),
                            "Local",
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

                    let q = app.tracker_search.trim().to_lowercase();
                    for t in &app.tickets {
                        if let Some(pf) = app.tracker_provider_filter {
                            if t.provider != pf {
                                continue;
                            }
                        }
                        if !q.is_empty()
                            && !t.title.to_lowercase().contains(&q)
                            && !t.external_key.to_lowercase().contains(&q)
                        {
                            continue;
                        }

                        let (badge, badge_col, badge_bg) = match t.provider {
                            TicketProvider::Linear => ("Linear", p.working, p.working_soft),
                            TicketProvider::Huly => ("Huly", p.accent, p.accent_soft),
                            TicketProvider::Local => ("Local", p.ready, p.ready_soft),
                        };
                        let is_selected = app.selected_ticket_id.as_deref() == Some(t.id.as_str());

                        egui::Frame::NONE
                            .fill(p.card)
                            .stroke(Stroke::new(
                                1.0_f32,
                                if is_selected { p.accent } else { p.border },
                            ))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::same(14))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        ui.horizontal(|ui| {
                                            pill_badge(ui, badge, badge_col, badge_bg);
                                            ui.label(
                                                RichText::new(&t.external_key)
                                                    .size(12.0)
                                                    .strong()
                                                    .color(p.text_secondary),
                                            );
                                            pill_badge(ui, &t.status, p.finished, p.finished_soft);
                                        });
                                        ui.add_space(5.0);
                                        ui.label(
                                            RichText::new(&t.title).size(14.5).strong().color(p.text),
                                        );
                                    });
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if secondary_button(ui, "Open Graph", p).clicked() {
                                                open_tid = Some(t.id.clone());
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

    if let Some(tid) = open_tid {
        app.selected_ticket_id = Some(tid);
        app.reload();
        app.tab = Tab::Graph;
    }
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
