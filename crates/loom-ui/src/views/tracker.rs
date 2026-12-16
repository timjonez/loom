use crate::app::{LoomApp, Tab};
use crate::theme::Palette;
use crate::views::board::provider_badge;
use crate::widgets::{centered_column, pill_badge, primary_button, secondary_button};
use chrono::DateTime;
use eframe::egui::{self, CornerRadius, Margin, RichText, Sense, Stroke};
use loom_core::models::{Ticket, TicketProvider, UnitStatus};
use loom_tracker::sync::TicketDetails;

enum RowAction {
    Select(String),
    Start(String),
    Open(String),
}

enum DetailAction {
    Close,
    Refresh(String),
    Start(String),
    Open(String),
    OpenUrl(String),
}

pub fn render_tracker(app: &mut LoomApp, ui: &mut egui::Ui, p: &Palette) {
    if app.selected_ticket_id.is_some()
        && ui.input(|i| i.key_pressed(egui::Key::Escape))
    {
        app.selected_ticket_id = None;
    }

    let mut detail_action: Option<DetailAction> = None;

    if let Some(selected_id) = app.selected_ticket_id.clone() {
        if let Some(ticket) = app.ticket(&selected_id).cloned() {
            let unit = app.unit_for_ticket(&ticket.id).cloned();
            let details = app.ticket_details_cache.get(&ticket.id).cloned();
            let is_loading =
                app.ticket_details_loading.as_deref() == Some(ticket.id.as_str());
            let error_msg = app
                .ticket_details_error
                .as_ref()
                .filter(|(id, _)| id == &ticket.id)
                .map(|(_, e)| e.clone());

            egui::SidePanel::right("ticket_detail_panel")
                .resizable(true)
                .default_width(500.0)
                .min_width(340.0)
                .max_width(780.0)
                .frame(
                    egui::Frame::NONE
                        .fill(p.surface)
                        .stroke(Stroke::new(1.0_f32, p.border_subtle))
                        .inner_margin(Margin::same(20)),
                )
                .show_inside(ui, |ui| {
                    detail_action = render_ticket_detail(
                        ui,
                        p,
                        &ticket,
                        unit.as_ref().map(|u| (u.id.as_str(), u.status)),
                        details.as_ref(),
                        is_loading,
                        error_msg.as_deref(),
                    );
                });
        } else {
            app.selected_ticket_id = None;
        }
    }

    let mut action: Option<RowAction> = None;
    let mut load_more = false;

    egui::CentralPanel::default()
        .frame(egui::Frame::NONE.fill(p.bg))
        .show_inside(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("tracker_list_scroll")
                .show(ui, |ui| {
                    egui::Frame::NONE
                        .inner_margin(Margin::symmetric(24, 24))
                        .show(ui, |ui| {
                            let max_w = if app.selected_ticket_id.is_some() {
                                ui.available_width().max(320.0)
                            } else {
                                920.0
                            };
                            centered_column(ui, max_w, |ui| {
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        ui.label(
                                            RichText::new("Tickets")
                                                .size(20.0)
                                                .strong()
                                                .color(p.text),
                                        );
                                        ui.label(
                                            RichText::new(
                                                "Click any ticket to inspect its full description, metadata, and comments.",
                                            )
                                            .size(12.0)
                                            .color(p.text_muted),
                                        );
                                    });
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if primary_button(ui, "Sync Now", p).clicked() {
                                                app.trigger_tracker_sync();
                                            }
                                            if secondary_button(ui, "Configure in Settings", p)
                                                .clicked()
                                            {
                                                app.tab = Tab::Settings;
                                            }
                                        },
                                    );
                                });

                                ui.add_space(16.0);
                                let prev_search = app.tracker_search.clone();
                                let prev_filter = app.tracker_provider_filter;

                                ui.horizontal(|ui| {
                                    provider_filter_btn(
                                        ui,
                                        &mut app.tracker_provider_filter,
                                        None,
                                        "All",
                                        p,
                                    );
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
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.add(
                                                egui::TextEdit::singleline(&mut app.tracker_search)
                                                    .hint_text("Search key, title, status…")
                                                    .desired_width(240.0),
                                            );
                                        },
                                    );
                                });

                                if app.tracker_search != prev_search
                                    || app.tracker_provider_filter != prev_filter
                                {
                                    app.tracker_visible_limit = 100;
                                }

                                let q = app.tracker_search.trim().to_lowercase();
                                let matched: Vec<&Ticket> = app
                                    .tickets
                                    .iter()
                                    .filter(|t| {
                                        if app
                                            .tracker_provider_filter
                                            .is_some_and(|pf| t.provider != pf)
                                        {
                                            return false;
                                        }
                                        if q.is_empty() {
                                            return true;
                                        }
                                        t.title.to_lowercase().contains(&q)
                                            || t.external_key.to_lowercase().contains(&q)
                                            || t.status.to_lowercase().contains(&q)
                                            || t.description.to_lowercase().contains(&q)
                                    })
                                    .collect();

                                let total_matched = matched.len();
                                let visible_count = total_matched.min(app.tracker_visible_limit);

                                ui.add_space(8.0);
                                ui.label(
                                    RichText::new(format!(
                                        "Showing {visible_count} of {total_matched} tickets ({} total synced)",
                                        app.tickets.len()
                                    ))
                                    .size(11.5)
                                    .color(p.text_muted),
                                );
                                ui.add_space(8.0);

                                if app.tickets.is_empty() {
                                    ui.label(
                                        RichText::new(
                                            "No tickets yet. Configure Linear or Huly in Settings, then Sync Now.",
                                        )
                                        .size(12.5)
                                        .color(p.text_muted),
                                    );
                                } else if matched.is_empty() {
                                    ui.label(
                                        RichText::new("No tickets match your current filter.")
                                            .size(12.5)
                                            .color(p.text_muted),
                                    );
                                }

                                for t in matched.iter().take(visible_count) {
                                    let unit = app.unit_for_ticket(&t.id);
                                    let is_selected = app.selected_ticket_id.as_deref()
                                        == Some(t.id.as_str());

                                    let border_color = if is_selected {
                                        p.accent
                                    } else if unit.is_some() {
                                        p.border_active
                                    } else {
                                        p.border
                                    };
                                    let fill_color = if is_selected { p.elevated } else { p.card };

                                    egui::Frame::NONE
                                        .fill(fill_color)
                                        .stroke(Stroke::new(
                                            if is_selected { 1.5_f32 } else { 1.0_f32 },
                                            border_color,
                                        ))
                                        .corner_radius(CornerRadius::same(10))
                                        .inner_margin(Margin::same(14))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.horizontal(|ui| {
                                                let left_resp = ui.vertical(|ui| {
                                                    ui.horizontal(|ui| {
                                                        provider_badge(ui, Some(t), p);
                                                        ui.label(
                                                            RichText::new(&t.external_key)
                                                                .size(12.0)
                                                                .strong()
                                                                .color(p.text_secondary),
                                                        );
                                                        pill_badge(
                                                            ui,
                                                            &t.status,
                                                            p.finished,
                                                            p.finished_soft,
                                                        );
                                                    });
                                                    ui.add_space(5.0);
                                                    ui.label(
                                                        RichText::new(&t.title)
                                                            .size(14.5)
                                                            .strong()
                                                            .color(p.text),
                                                    );
                                                });
                                                if ui
                                                    .interact(
                                                        left_resp.response.rect,
                                                        ui.id().with(("ticket_row_click", &t.id)),
                                                        Sense::click(),
                                                    )
                                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                                    .clicked()
                                                {
                                                    action = Some(RowAction::Select(t.id.clone()));
                                                }
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        match unit {
                                                            Some(u) => {
                                                                let lbl = if u.status
                                                                    == UnitStatus::Archived
                                                                {
                                                                    "Open Unit (archived)"
                                                                } else {
                                                                    "Open Unit"
                                                                };
                                                                if secondary_button(ui, lbl, p)
                                                                    .clicked()
                                                                {
                                                                    action = Some(RowAction::Open(
                                                                        u.id.clone(),
                                                                    ));
                                                                }
                                                            }
                                                            None => {
                                                                if primary_button(
                                                                    ui,
                                                                    "Start Unit",
                                                                    p,
                                                                )
                                                                .clicked()
                                                                {
                                                                    action = Some(RowAction::Start(
                                                                        t.id.clone(),
                                                                    ));
                                                                }
                                                            }
                                                        }
                                                        if secondary_button(ui, "Details", p)
                                                            .clicked()
                                                        {
                                                            action =
                                                                Some(RowAction::Select(t.id.clone()));
                                                        }
                                                    },
                                                );
                                            });
                                        });

                                    ui.add_space(8.0);
                                }

                                if visible_count < total_matched {
                                    ui.add_space(6.0);
                                    let remaining = total_matched - visible_count;
                                    let step = remaining.min(100);
                                    if secondary_button(
                                        ui,
                                        &format!("Load {step} more ({remaining} remaining)"),
                                        p,
                                    )
                                    .clicked()
                                    {
                                        load_more = true;
                                    }
                                }
                            });
                        });
                });
        });

    if load_more {
        app.tracker_visible_limit += 100;
    }

    match action {
        Some(RowAction::Select(tid)) => app.select_ticket(tid, false),
        Some(RowAction::Start(tid)) => app.open_new_unit(Some(tid)),
        Some(RowAction::Open(uid)) => app.open_unit(&uid, None),
        None => {}
    }

    match detail_action {
        Some(DetailAction::Close) => app.selected_ticket_id = None,
        Some(DetailAction::Refresh(tid)) => app.select_ticket(tid, true),
        Some(DetailAction::Start(tid)) => app.open_new_unit(Some(tid)),
        Some(DetailAction::Open(uid)) => app.open_unit(&uid, None),
        Some(DetailAction::OpenUrl(url)) => {
            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
        }
        None => {}
    }
}

fn render_ticket_detail(
    ui: &mut egui::Ui,
    p: &Palette,
    ticket: &Ticket,
    unit: Option<(&str, UnitStatus)>,
    details: Option<&TicketDetails>,
    is_loading: bool,
    error_msg: Option<&str>,
) -> Option<DetailAction> {
    let mut act: Option<DetailAction> = None;

    ui.horizontal(|ui| {
        provider_badge(ui, Some(ticket), p);
        ui.label(
            RichText::new(&ticket.external_key)
                .size(13.0)
                .strong()
                .color(p.text_secondary),
        );
        pill_badge(ui, &ticket.status, p.finished, p.finished_soft);
        if let Some(prio) = details.and_then(|d| d.priority.as_deref()) {
            pill_badge(ui, prio, p.needs_you, p.needs_you_soft);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if secondary_button(ui, "×", p).clicked() {
                act = Some(DetailAction::Close);
            }
            if secondary_button(ui, "Refresh", p).clicked() {
                act = Some(DetailAction::Refresh(ticket.id.clone()));
            }
        });
    });

    ui.add_space(10.0);
    ui.add(
        egui::Label::new(
            RichText::new(&ticket.title)
                .size(17.0)
                .strong()
                .color(p.text),
        )
        .wrap()
        .selectable(true),
    );

    ui.add_space(10.0);
    ui.horizontal(|ui| {
        match unit {
            Some((uid, status)) => {
                let lbl = if status == UnitStatus::Archived {
                    "Open Unit (archived)"
                } else {
                    "Open Unit"
                };
                if secondary_button(ui, lbl, p).clicked() {
                    act = Some(DetailAction::Open(uid.to_string()));
                }
            }
            None => {
                if primary_button(ui, "Start Unit", p).clicked() {
                    act = Some(DetailAction::Start(ticket.id.clone()));
                }
            }
        }
        if let Some(url) = &ticket.url {
            if secondary_button(ui, "Open in Browser ↗", p).clicked() {
                act = Some(DetailAction::OpenUrl(url.clone()));
            }
        }
    });

    ui.add_space(12.0);
    ui.separator();
    ui.add_space(10.0);

    egui::ScrollArea::vertical()
        .id_salt("ticket_detail_scroll")
        .show(ui, |ui| {
            // Metadata section
            egui::Grid::new("ticket_meta_grid")
                .num_columns(2)
                .spacing([14.0, 6.0])
                .show(ui, |ui| {
                    if let Some(assignee) = details.and_then(|d| d.assignee.as_deref()) {
                        ui.label(RichText::new("Assignee").size(12.0).color(p.text_muted));
                        ui.label(RichText::new(assignee).size(12.5).color(p.text));
                        ui.end_row();
                    }
                    if let Some(due) = details.and_then(|d| d.due_date) {
                        ui.label(RichText::new("Due Date").size(12.0).color(p.text_muted));
                        ui.label(
                            RichText::new(format_date(due))
                                .size(12.5)
                                .color(p.text),
                        );
                        ui.end_row();
                    }
                    ui.label(RichText::new("Updated").size(12.0).color(p.text_muted));
                    ui.label(
                        RichText::new(format_datetime(ticket.updated_at))
                            .size(12.5)
                            .color(p.text_secondary),
                    );
                    ui.end_row();
                });

            if let Some(labels) = details.map(|d| &d.labels).filter(|l| !l.is_empty()) {
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    for lbl in labels {
                        pill_badge(ui, lbl, p.text_secondary, p.elevated);
                    }
                });
            }

            if is_loading {
                ui.add_space(10.0);
                ui.label(
                    RichText::new("Loading full description, labels, and comments…")
                        .size(12.0)
                        .italics()
                        .color(p.text_muted),
                );
            }

            if let Some(err) = error_msg {
                ui.add_space(10.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!("Failed to load details: {err}"))
                            .size(12.0)
                            .color(p.failed),
                    );
                    if secondary_button(ui, "Retry", p).clicked() {
                        act = Some(DetailAction::Refresh(ticket.id.clone()));
                    }
                });
            }

            // Description section
            ui.add_space(14.0);
            ui.label(
                RichText::new("Description")
                    .size(13.0)
                    .strong()
                    .color(p.text),
            );
            ui.add_space(6.0);

            let desc_text = details
                .map(|d| d.description.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or(ticket.description.as_str());

            egui::Frame::NONE
                .fill(p.card)
                .stroke(Stroke::new(1.0_f32, p.border_subtle))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if desc_text.trim().is_empty() {
                        ui.label(
                            RichText::new(if is_loading {
                                "Loading…"
                            } else {
                                "No description."
                            })
                            .size(12.5)
                            .color(p.text_muted),
                        );
                    } else {
                        ui.add(
                            egui::Label::new(
                                RichText::new(desc_text).size(13.0).color(p.text),
                            )
                            .wrap()
                            .selectable(true),
                        );
                    }
                });

            // Comments section
            let comments = details.map(|d| d.comments.as_slice()).unwrap_or(&[]);
            ui.add_space(16.0);
            ui.label(
                RichText::new(format!("Comments ({})", comments.len()))
                    .size(13.0)
                    .strong()
                    .color(p.text),
            );
            ui.add_space(6.0);

            if comments.is_empty() {
                ui.label(
                    RichText::new(if is_loading {
                        "Loading comments…"
                    } else {
                        "No comments yet."
                    })
                    .size(12.5)
                    .color(p.text_muted),
                );
            } else {
                for c in comments {
                    egui::Frame::NONE
                        .fill(p.card)
                        .stroke(Stroke::new(1.0_f32, p.border_subtle))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(&c.author)
                                        .size(11.5)
                                        .strong()
                                        .color(p.text_secondary),
                                );
                                if let Some(ts) = c.created_at {
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.label(
                                                RichText::new(format_datetime(ts))
                                                    .size(11.0)
                                                    .color(p.text_muted),
                                            );
                                        },
                                    );
                                }
                            });
                            ui.add_space(4.0);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&c.body).size(12.5).color(p.text),
                                )
                                .wrap()
                                .selectable(true),
                            );
                        });
                    ui.add_space(6.0);
                }
            }
        });

    act
}

fn format_datetime(ts_secs: i64) -> String {
    DateTime::from_timestamp(ts_secs, 0)
        .map(|dt| dt.format("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_else(|| ts_secs.to_string())
}

fn format_date(ts_secs: i64) -> String {
    DateTime::from_timestamp(ts_secs, 0)
        .map(|dt| dt.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| ts_secs.to_string())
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
    .stroke(Stroke::new(
        1.0_f32,
        if active { p.accent } else { p.border_subtle },
    ))
    .corner_radius(CornerRadius::same(12));
    if ui.add(btn).clicked() {
        *current = target;
    }
}
