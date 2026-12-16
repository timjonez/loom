use crate::app::{LoomApp, Tab};
use crate::theme::Palette;
use crate::widgets::primary_button;
use eframe::egui::{self, CornerRadius, Margin, Pos2, RichText, Stroke};
use loom_core::models::SessionStatus;

pub fn render_sidebar(app: &mut LoomApp, ui: &mut egui::Ui, p: &Palette) {
    let active_sessions = app.active_sessions();
    let needs_you_count = active_sessions
        .iter()
        .filter(|s| s.status == SessionStatus::NeedsYou)
        .count();
    let inbox_count = active_sessions
        .iter()
        .filter(|s| {
            matches!(
                s.status,
                SessionStatus::NeedsYou
                    | SessionStatus::Idle
                    | SessionStatus::Ready
                    | SessionStatus::Failed
            )
        })
        .count();
    let active_units = app.active_units();
    let unit_count = active_units.len();

    let mut open_unit: Option<String> = None;

    ui.vertical(|ui| {
        // ── Brand & Primary Action ─────────────────────────────────────
        ui.horizontal(|ui| {
            let (icon_rect, _) =
                ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::hover());
            paint_loom_mark(ui.painter(), icon_rect, p);
            ui.add_space(4.0);
            ui.label(RichText::new("Loom").size(16.0).strong().color(p.text));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if primary_button(ui, "+ Unit", p)
                    .on_hover_text("New unit of work (Ctrl+N)")
                    .clicked()
                {
                    app.open_new_unit(None);
                }
            });
        });

        ui.add_space(14.0);

        // ── Primary Navigation ─────────────────────────────────────────
        nav_row(
            ui,
            app,
            Tab::Board,
            "Board",
            Some(unit_count),
            false,
            true,
            p,
        );
        ui.add_space(4.0);
        nav_row(ui, app, Tab::Graph, "Graph", None, false, false, p);
        ui.add_space(4.0);
        nav_row(
            ui,
            app,
            Tab::Inbox,
            "Inbox",
            Some(inbox_count),
            needs_you_count > 0,
            false,
            p,
        );
        ui.add_space(4.0);
        nav_row(ui, app, Tab::Tracker, "Tracker", None, false, false, p);

        ui.add_space(16.0);
        ui.label(
            RichText::new("Active Units")
                .size(11.5)
                .strong()
                .color(p.text_muted),
        );
        ui.add_space(6.0);

        // Reserve space at bottom for Settings button
        let list_h = (ui.available_height() - 48.0).max(80.0);
        egui::ScrollArea::vertical()
            .max_height(list_h)
            .show(ui, |ui| {
                if active_units.is_empty() {
                    ui.label(
                        RichText::new("No active units yet")
                            .size(12.0)
                            .color(p.text_muted),
                    );
                }
                for u in &active_units {
                    let is_open =
                        app.tab == Tab::Board && app.open_unit_id.as_deref() == Some(u.id.as_str());
                    let ticket_key = u
                        .ticket_id
                        .as_deref()
                        .and_then(|tid| app.ticket(tid))
                        .map(|t| t.external_key.as_str());

                    let resp = egui::Frame::NONE
                        .fill(if is_open { p.card_hover } else { p.card })
                        .stroke(Stroke::new(
                            if is_open { 1.4 } else { 1.0_f32 },
                            if is_open { p.accent } else { p.border_subtle },
                        ))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(10, 7))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            if let Some(key) = ticket_key {
                                ui.label(
                                    RichText::new(key)
                                        .size(10.5)
                                        .strong()
                                        .color(if is_open { p.accent } else { p.text_secondary }),
                                );
                            }
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&u.title).size(12.0).color(p.text),
                                )
                                .truncate(),
                            );
                        })
                        .response
                        .interact(egui::Sense::click());
                    if resp.clicked() {
                        open_unit = Some(u.id.clone());
                    }
                    ui.add_space(5.0);
                }
            });

        // ── Bottom Pinned Settings ─────────────────────────────────────
        ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
            let settings_active = app.tab == Tab::Settings;
            let btn = egui::Button::new(
                RichText::new("Settings")
                    .size(12.5)
                    .strong()
                    .color(if settings_active {
                        p.text
                    } else {
                        p.text_secondary
                    }),
            )
            .fill(if settings_active { p.elevated } else { p.card })
            .stroke(Stroke::new(
                1.0_f32,
                if settings_active {
                    p.accent
                } else {
                    p.border_subtle
                },
            ))
            .corner_radius(CornerRadius::same(8))
            .min_size(egui::vec2(ui.available_width(), 34.0));
            if ui.add(btn).clicked() {
                app.tab = Tab::Settings;
            }
        });
    });

    if let Some(uid) = open_unit {
        app.open_unit_id = Some(uid);
        app.tab = Tab::Board;
    }
}

#[allow(clippy::too_many_arguments)]
fn nav_row(
    ui: &mut egui::Ui,
    app: &mut LoomApp,
    tab: Tab,
    label: &str,
    badge: Option<usize>,
    urgent: bool,
    clear_open_unit: bool,
    p: &Palette,
) {
    let active = app.tab == tab && (!clear_open_unit || app.open_unit_id.is_none());
    let resp = egui::Frame::NONE
        .fill(if active { p.elevated } else { p.card })
        .stroke(Stroke::new(
            if active { 1.4 } else { 1.0_f32 },
            if active { p.accent } else { p.border_subtle },
        ))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(label)
                        .size(12.5)
                        .strong()
                        .color(if active { p.text } else { p.text_secondary }),
                );
                if let Some(n) = badge.filter(|&n| n > 0) {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let badge_col = if urgent {
                            p.needs_you
                        } else if active {
                            p.text_secondary
                        } else {
                            p.text_muted
                        };
                        ui.label(
                            RichText::new(format!("{n}"))
                                .size(11.5)
                                .strong()
                                .color(badge_col),
                        );
                    });
                }
            });
        })
        .response
        .interact(egui::Sense::click());
    if resp.clicked() {
        app.tab = tab;
        if clear_open_unit {
            app.open_unit_id = None;
        }
    }
}

fn paint_loom_mark(painter: &egui::Painter, rect: egui::Rect, p: &Palette) {
    let c = rect.center();
    let top = Pos2::new(c.x, rect.top() + 3.5);
    let left = Pos2::new(rect.left() + 3.5, rect.bottom() - 3.5);
    let right = Pos2::new(rect.right() - 3.5, rect.bottom() - 3.5);
    painter.line_segment([top, left], Stroke::new(1.5_f32, p.text_muted));
    painter.line_segment([top, right], Stroke::new(1.5_f32, p.text_muted));
    painter.circle_filled(top, 3.0, p.accent);
    painter.circle_filled(left, 2.5, p.ready);
    painter.circle_filled(right, 2.5, p.working);
}
