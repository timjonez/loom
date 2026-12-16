use crate::app::{LoomApp, Tab, TicketUnitFilter};
use crate::theme::Palette;
use crate::views::board::provider_badge;
use crate::widgets::{centered_column, pill_badge, primary_button, search_bar, secondary_button};
use chrono::DateTime;
use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Sense, Stroke};
use loom_core::models::{Ticket, TicketProvider, UnitStatus};
use loom_tracker::sync::TicketDetails;
use std::collections::BTreeSet;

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
    let mut action: Option<RowAction> = None;
    let mut load_more = false;

    egui::ScrollArea::vertical()
        .id_salt("tracker_list_scroll")
        .show(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(Margin::symmetric(24, 24))
                .show(ui, |ui| {
                    centered_column(ui, 920.0, |ui| {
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
                                        "Click any ticket to view its full description, metadata, and comments.",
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
                                    if secondary_button(ui, "Configure in Settings", p).clicked() {
                                        app.tab = Tab::Settings;
                                    }
                                },
                            );
                        });

                        ui.add_space(16.0);
                        let prev_sig = (
                            app.tracker_search.clone(),
                            app.tracker_provider_filter,
                            app.tracker_project_filter.clone(),
                            app.tracker_status_filter.clone(),
                            app.tracker_priority_filter.clone(),
                            app.tracker_assignee_filter.clone(),
                            app.tracker_label_filter.clone(),
                            app.tracker_open_only,
                            app.tracker_unit_filter,
                        );

                        // Collect distinct facet values from currently synced tickets
                        let mut projects = BTreeSet::new();
                        let mut statuses = BTreeSet::new();
                        let mut assignees = BTreeSet::new();
                        let mut all_labels = BTreeSet::new();
                        for t in &app.tickets {
                            if app
                                .tracker_provider_filter
                                .is_some_and(|pf| t.provider != pf)
                            {
                                continue;
                            }
                            if let Some(proj) = t.project.as_deref().filter(|s| !s.is_empty()) {
                                projects.insert(proj.to_string());
                            }
                            if !t.status.is_empty() {
                                statuses.insert(t.status.clone());
                            }
                            if let Some(a) = t.assignee.as_deref().filter(|s| !s.is_empty()) {
                                assignees.insert(a.to_string());
                            }
                            for lbl in &t.labels {
                                if !lbl.is_empty() {
                                    all_labels.insert(lbl.clone());
                                }
                            }
                        }

                        // Full-width search bar
                        let search_w = ui.available_width();
                        search_bar(
                            ui,
                            &mut app.tracker_search,
                            "Search tickets by key, title, status, project, or assignee…",
                            search_w,
                            p,
                        );

                        // Row 1: Provider pills & Open-only toggle
                        ui.add_space(10.0);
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
                            ui.add_space(6.0);
                            toggle_pill_btn(ui, &mut app.tracker_open_only, "Open only", p);
                        });

                        // Row 2: Faceted dropdown filters
                        ui.add_space(8.0);
                        ui.horizontal_wrapped(|ui| {
                            // Project filter
                            let proj_label = app
                                .tracker_project_filter
                                .as_deref()
                                .unwrap_or("All projects");
                            egui::ComboBox::from_id_salt("tracker_project_filter")
                                .selected_text(format!("Project: {proj_label}"))
                                .width(175.0)
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut app.tracker_project_filter,
                                        None,
                                        "All projects",
                                    );
                                    for proj in &projects {
                                        ui.selectable_value(
                                            &mut app.tracker_project_filter,
                                            Some(proj.clone()),
                                            proj,
                                        );
                                    }
                                });

                            // Status filter
                            let status_label = app
                                .tracker_status_filter
                                .as_deref()
                                .unwrap_or("All statuses");
                            egui::ComboBox::from_id_salt("tracker_status_filter")
                                .selected_text(format!("Status: {status_label}"))
                                .width(165.0)
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut app.tracker_status_filter,
                                        None,
                                        "All statuses",
                                    );
                                    for st in &statuses {
                                        ui.selectable_value(
                                            &mut app.tracker_status_filter,
                                            Some(st.clone()),
                                            st,
                                        );
                                    }
                                });

                            // Priority filter
                            let prio_label = app
                                .tracker_priority_filter
                                .as_deref()
                                .unwrap_or("All priorities");
                            egui::ComboBox::from_id_salt("tracker_priority_filter")
                                .selected_text(format!("Priority: {prio_label}"))
                                .width(155.0)
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut app.tracker_priority_filter,
                                        None,
                                        "All priorities",
                                    );
                                    for pr in ["Urgent", "High", "Medium", "Low", "No priority"] {
                                        ui.selectable_value(
                                            &mut app.tracker_priority_filter,
                                            Some(pr.to_string()),
                                            pr,
                                        );
                                    }
                                });

                            // Assignee filter
                            let assignee_label = app
                                .tracker_assignee_filter
                                .as_deref()
                                .unwrap_or("All assignees");
                            egui::ComboBox::from_id_salt("tracker_assignee_filter")
                                .selected_text(format!("Assignee: {assignee_label}"))
                                .width(175.0)
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut app.tracker_assignee_filter,
                                        None,
                                        "All assignees",
                                    );
                                    ui.selectable_value(
                                        &mut app.tracker_assignee_filter,
                                        Some("Unassigned".to_string()),
                                        "Unassigned",
                                    );
                                    for person in &assignees {
                                        ui.selectable_value(
                                            &mut app.tracker_assignee_filter,
                                            Some(person.clone()),
                                            person,
                                        );
                                    }
                                });

                            // Label filter
                            let label_text = app
                                .tracker_label_filter
                                .as_deref()
                                .unwrap_or("All labels");
                            egui::ComboBox::from_id_salt("tracker_label_filter")
                                .selected_text(format!("Label: {label_text}"))
                                .width(165.0)
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut app.tracker_label_filter,
                                        None,
                                        "All labels",
                                    );
                                    ui.selectable_value(
                                        &mut app.tracker_label_filter,
                                        Some("No labels".to_string()),
                                        "No labels",
                                    );
                                    for lbl in &all_labels {
                                        ui.selectable_value(
                                            &mut app.tracker_label_filter,
                                            Some(lbl.clone()),
                                            lbl,
                                        );
                                    }
                                });

                            // Unit link filter
                            let unit_label = match app.tracker_unit_filter {
                                TicketUnitFilter::All => "All",
                                TicketUnitFilter::HasUnit => "Has unit",
                                TicketUnitFilter::NoUnit => "No unit",
                            };
                            egui::ComboBox::from_id_salt("tracker_unit_filter")
                                .selected_text(format!("Unit: {unit_label}"))
                                .width(120.0)
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        &mut app.tracker_unit_filter,
                                        TicketUnitFilter::All,
                                        "All",
                                    );
                                    ui.selectable_value(
                                        &mut app.tracker_unit_filter,
                                        TicketUnitFilter::HasUnit,
                                        "Has unit",
                                    );
                                    ui.selectable_value(
                                        &mut app.tracker_unit_filter,
                                        TicketUnitFilter::NoUnit,
                                        "No unit",
                                    );
                                });

                            let has_active_filters = !app.tracker_search.trim().is_empty()
                                || app.tracker_provider_filter.is_some()
                                || app.tracker_project_filter.is_some()
                                || app.tracker_status_filter.is_some()
                                || app.tracker_priority_filter.is_some()
                                || app.tracker_assignee_filter.is_some()
                                || app.tracker_label_filter.is_some()
                                || app.tracker_open_only
                                || app.tracker_unit_filter != TicketUnitFilter::All;

                            if has_active_filters
                                && secondary_button(ui, "Clear filters", p).clicked()
                            {
                                app.tracker_search.clear();
                                app.tracker_provider_filter = None;
                                app.tracker_project_filter = None;
                                app.tracker_status_filter = None;
                                app.tracker_priority_filter = None;
                                app.tracker_assignee_filter = None;
                                app.tracker_label_filter = None;
                                app.tracker_open_only = false;
                                app.tracker_unit_filter = TicketUnitFilter::All;
                            }
                        });

                        let cur_sig = (
                            app.tracker_search.clone(),
                            app.tracker_provider_filter,
                            app.tracker_project_filter.clone(),
                            app.tracker_status_filter.clone(),
                            app.tracker_priority_filter.clone(),
                            app.tracker_assignee_filter.clone(),
                            app.tracker_label_filter.clone(),
                            app.tracker_open_only,
                            app.tracker_unit_filter,
                        );
                        if cur_sig != prev_sig {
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
                                if app.tracker_open_only && is_closed_status(&t.status) {
                                    return false;
                                }
                                if let Some(proj) = app.tracker_project_filter.as_deref() {
                                    if t.project.as_deref() != Some(proj) {
                                        return false;
                                    }
                                }
                                if let Some(st) = app.tracker_status_filter.as_deref() {
                                    if t.status != st {
                                        return false;
                                    }
                                }
                                if let Some(pr) = app.tracker_priority_filter.as_deref() {
                                    let matches_prio = if pr == "No priority" {
                                        t.priority.is_none()
                                    } else {
                                        t.priority.as_deref() == Some(pr)
                                    };
                                    if !matches_prio {
                                        return false;
                                    }
                                }
                                if let Some(asg) = app.tracker_assignee_filter.as_deref() {
                                    let matches_asg = if asg == "Unassigned" {
                                        t.assignee.is_none()
                                    } else {
                                        t.assignee.as_deref() == Some(asg)
                                    };
                                    if !matches_asg {
                                        return false;
                                    }
                                }
                                if let Some(lbl) = app.tracker_label_filter.as_deref() {
                                    let matches_lbl = if lbl == "No labels" {
                                        t.labels.is_empty()
                                    } else {
                                        t.labels.iter().any(|l| l == lbl)
                                    };
                                    if !matches_lbl {
                                        return false;
                                    }
                                }
                                match app.tracker_unit_filter {
                                    TicketUnitFilter::All => {}
                                    TicketUnitFilter::HasUnit => {
                                        if app.unit_for_ticket(&t.id).is_none() {
                                            return false;
                                        }
                                    }
                                    TicketUnitFilter::NoUnit => {
                                        if app.unit_for_ticket(&t.id).is_some() {
                                            return false;
                                        }
                                    }
                                }
                                if q.is_empty() {
                                    return true;
                                }
                                t.title.to_lowercase().contains(&q)
                                    || t.external_key.to_lowercase().contains(&q)
                                    || t.status.to_lowercase().contains(&q)
                                    || t.description.to_lowercase().contains(&q)
                                    || t.project
                                        .as_deref()
                                        .is_some_and(|p| p.to_lowercase().contains(&q))
                                    || t.assignee
                                        .as_deref()
                                        .is_some_and(|a| a.to_lowercase().contains(&q))
                                    || t.labels
                                        .iter()
                                        .any(|l| l.to_lowercase().contains(&q))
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
                            let is_selected =
                                app.selected_ticket_id.as_deref() == Some(t.id.as_str());

                            let border_color = if is_selected {
                                p.accent
                            } else if unit.is_some() {
                                p.border_active
                            } else {
                                p.border
                            };
                            let fill_color = if is_selected { p.elevated } else { p.card };

                            let mut btn_rect = egui::Rect::NOTHING;
                            let frame_resp = egui::Frame::NONE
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
                                        ui.vertical(|ui| {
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
                                                if let Some(prio) = t.priority.as_deref() {
                                                    pill_badge(
                                                        ui,
                                                        prio,
                                                        p.needs_you,
                                                        p.needs_you_soft,
                                                    );
                                                }
                                                if let Some(assignee) = t.assignee.as_deref() {
                                                    ui.label(
                                                        RichText::new(assignee)
                                                            .size(11.5)
                                                            .color(p.text_muted),
                                                    );
                                                }
                                                for lbl in t.labels.iter().take(3) {
                                                    pill_badge(
                                                        ui,
                                                        lbl,
                                                        p.text_secondary,
                                                        p.elevated,
                                                    );
                                                }
                                            });
                                            ui.add_space(5.0);
                                            ui.label(
                                                RichText::new(&t.title)
                                                    .size(14.5)
                                                    .strong()
                                                    .color(p.text),
                                            );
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
                                                    let r = secondary_button(ui, lbl, p);
                                                    btn_rect = r.rect;
                                                    if r.clicked() {
                                                        action = Some(RowAction::Open(u.id.clone()));
                                                    }
                                                }
                                                None => {
                                                    let r = primary_button(ui, "Start Unit", p);
                                                    btn_rect = r.rect;
                                                    if r.clicked() {
                                                        action =
                                                            Some(RowAction::Start(t.id.clone()));
                                                    }
                                                }
                                            },
                                        );
                                    });
                                });

                            // Make the entire card except the right-hand action button clickable.
                            let mut click_rect = frame_resp.response.rect;
                            if btn_rect.is_positive() {
                                click_rect.max.x = (btn_rect.min.x - 8.0).max(click_rect.min.x);
                            }
                            if ui
                                .interact(
                                    click_rect,
                                    ui.id().with(("ticket_row_click", &t.id)),
                                    Sense::click(),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                                && action.is_none()
                            {
                                action = Some(RowAction::Select(t.id.clone()));
                            }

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

    if load_more {
        app.tracker_visible_limit += 100;
    }

    match action {
        Some(RowAction::Select(tid)) => app.select_ticket(tid, false),
        Some(RowAction::Start(tid)) => app.open_new_unit(Some(tid)),
        Some(RowAction::Open(uid)) => app.open_unit(&uid, None),
        None => {}
    }
}

pub fn render_ticket_detail_modal(app: &mut LoomApp, ctx: &egui::Context, p: &Palette) {
    let Some(selected_id) = app.selected_ticket_id.clone() else {
        return;
    };
    let Some(ticket) = app.ticket(&selected_id).cloned() else {
        app.selected_ticket_id = None;
        return;
    };

    let has_sub_modal = app.has_sub_modal() || app.open_unit_id.is_some();
    if !has_sub_modal && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.selected_ticket_id = None;
        return;
    }

    let unit = app.unit_for_ticket(&ticket.id).cloned();
    let details = app.ticket_details_cache.get(&ticket.id).cloned();
    let is_loading = app.ticket_details_loading.as_deref() == Some(ticket.id.as_str());
    let error_msg = app
        .ticket_details_error
        .as_ref()
        .filter(|(id, _)| id == &ticket.id)
        .map(|(_, e)| e.clone());

    let screen = ctx.screen_rect();
    let margin_x = (screen.width() * 0.08).clamp(24.0, 96.0);
    let margin_y = (screen.height() * 0.07).clamp(24.0, 64.0);
    let modal_w = (screen.width() - margin_x * 2.0).clamp(360.0, 820.0);
    let modal_h = (screen.height() - margin_y * 2.0).clamp(300.0, 760.0);
    let modal_rect = egui::Rect::from_center_size(screen.center(), egui::vec2(modal_w, modal_h));

    let mut detail_action: Option<DetailAction> = None;

    egui::Area::new(egui::Id::new("ticket_detail_overlay"))
        .order(egui::Order::Middle)
        .fixed_pos(screen.min)
        .constrain(false)
        .interactable(!has_sub_modal)
        .show(ctx, |ui| {
            let backdrop_resp = ui.allocate_rect(screen, Sense::click());
            ui.painter()
                .rect_filled(screen, 0.0, Color32::from_black_alpha(165));

            if !has_sub_modal
                && backdrop_resp.clicked()
                && backdrop_resp
                    .interact_pointer_pos()
                    .is_some_and(|pos| !modal_rect.contains(pos))
            {
                detail_action = Some(DetailAction::Close);
            }

            ui.scope_builder(egui::UiBuilder::new().max_rect(modal_rect), |ui| {
                egui::Frame::NONE
                    .fill(p.surface)
                    .stroke(Stroke::new(1.2_f32, p.border))
                    .corner_radius(CornerRadius::same(12))
                    .shadow(egui::Shadow {
                        offset: [0, 12],
                        blur: 32,
                        spread: 0,
                        color: Color32::from_black_alpha(120),
                    })
                    .inner_margin(Margin::same(22))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.set_height(ui.available_height());
                        if let Some(act) = render_ticket_detail(
                            ui,
                            p,
                            &ticket,
                            unit.as_ref().map(|u| (u.id.as_str(), u.status)),
                            details.as_ref(),
                            is_loading,
                            error_msg.as_deref(),
                        ) {
                            detail_action = Some(act);
                        }
                    });
            });
        });

    match detail_action {
        Some(DetailAction::Close) => app.selected_ticket_id = None,
        Some(DetailAction::Refresh(tid)) => app.select_ticket(tid, true),
        Some(DetailAction::Start(tid)) => {
            app.selected_ticket_id = None;
            app.open_new_unit(Some(tid));
        }
        Some(DetailAction::Open(uid)) => {
            app.selected_ticket_id = None;
            app.open_unit(&uid, None);
        }
        Some(DetailAction::OpenUrl(url)) => {
            ctx.open_url(egui::OpenUrl::new_tab(url));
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
        let prio = details
            .and_then(|d| d.priority.as_deref())
            .or(ticket.priority.as_deref());
        if let Some(prio) = prio {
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
                .size(18.0)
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
                    if let Some(proj) = ticket.project.as_deref() {
                        ui.label(RichText::new("Project").size(12.0).color(p.text_muted));
                        ui.label(RichText::new(proj).size(12.5).color(p.text));
                        ui.end_row();
                    }
                    let assignee = details
                        .and_then(|d| d.assignee.as_deref())
                        .or(ticket.assignee.as_deref());
                    if let Some(assignee) = assignee {
                        ui.label(RichText::new("Assignee").size(12.0).color(p.text_muted));
                        ui.label(RichText::new(assignee).size(12.5).color(p.text));
                        ui.end_row();
                    }
                    if let Some(due) = details.and_then(|d| d.due_date) {
                        ui.label(RichText::new("Due Date").size(12.0).color(p.text_muted));
                        ui.label(RichText::new(format_date(due)).size(12.5).color(p.text));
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

            let labels = details
                .map(|d| d.labels.as_slice())
                .filter(|l| !l.is_empty())
                .unwrap_or(ticket.labels.as_slice());
            if !labels.is_empty() {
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

fn is_closed_status(status: &str) -> bool {
    matches!(
        status.trim().to_ascii_lowercase().as_str(),
        "done" | "canceled" | "cancelled" | "completed" | "closed" | "duplicate"
    )
}

fn toggle_pill_btn(ui: &mut egui::Ui, value: &mut bool, label: &str, p: &Palette) {
    let active = *value;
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
        *value = !*value;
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
    .stroke(Stroke::new(
        1.0_f32,
        if active { p.accent } else { p.border_subtle },
    ))
    .corner_radius(CornerRadius::same(12));
    if ui.add(btn).clicked() {
        *current = target;
    }
}
