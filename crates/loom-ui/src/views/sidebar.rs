use crate::app::{LoomApp, Tab};
use crate::theme::{Palette, ThemeMode};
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
    let active_workstreams = app.active_workstreams();
    let workstream_count = active_workstreams.len();

    let mut open_workstream: Option<String> = None;

    ui.vertical(|ui| {
        // ── Brand & Primary Action ─────────────────────────────────────
        ui.horizontal(|ui| {
            let (icon_rect, _) =
                ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::hover());
            paint_loom_mark(ui.painter(), icon_rect, p);
            ui.add_space(4.0);
            ui.label(RichText::new("Loom").size(16.0).strong().color(p.text));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if primary_button(ui, "+ Workstream", p)
                    .on_hover_text("New workstream of work (Ctrl+N)")
                    .clicked()
                {
                    app.open_new_workstream(None);
                }
            });
        });

        ui.add_space(14.0);

        // ── Primary Navigation ─────────────────────────────────────────
        nav_row(ui, app, Tab::Board, "Board", Some(workstream_count), false, p);
        ui.add_space(4.0);
        nav_row(ui, app, Tab::Graph, "Graph", None, false, p);
        ui.add_space(4.0);
        nav_row(
            ui,
            app,
            Tab::Inbox,
            "Inbox",
            Some(inbox_count),
            needs_you_count > 0,
            p,
        );
        ui.add_space(4.0);
        nav_row(ui, app, Tab::Tracker, "Tracker", None, false, p);

        ui.add_space(16.0);
        ui.label(
            RichText::new("Active Workstreams")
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
                if active_workstreams.is_empty() {
                    ui.label(
                        RichText::new("No active workstreams yet")
                            .size(12.0)
                            .color(p.text_muted),
                    );
                }
                for u in &active_workstreams {
                    let is_open = app.open_workstream_id.as_deref() == Some(u.id.as_str());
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
                        open_workstream = Some(u.id.clone());
                    }
                    ui.add_space(5.0);
                }
            });

        // ── Bottom Pinned Settings + Quick Theme Switcher ──────────────
        ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
            let mut cycle_theme = false;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let toggle_w = 34.0;
                let settings_w = (ui.available_width() - toggle_w - 6.0).max(80.0);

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
                .min_size(egui::vec2(settings_w, 34.0));
                if ui.add(btn).clicked() {
                    app.tab = Tab::Settings;
                }

                let mode = app.active_theme_mode();
                let (rect, resp) =
                    ui.allocate_exact_size(egui::vec2(toggle_w, 34.0), egui::Sense::click());
                let fill = if resp.hovered() { p.card_hover } else { p.card };
                let border = if resp.hovered() {
                    p.accent
                } else {
                    p.border_subtle
                };
                ui.painter().rect(
                    rect,
                    CornerRadius::same(8),
                    fill,
                    Stroke::new(1.0_f32, border),
                    egui::StrokeKind::Inside,
                );
                paint_theme_mode_icon(ui.painter(), rect, mode, fill, p);
                let hint = format!(
                    "Theme: {} ({})\nClick to switch theme",
                    mode.label(),
                    app.theme.display_name
                );
                if resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(hint)
                    .clicked()
                {
                    cycle_theme = true;
                }
            });
            if cycle_theme {
                app.cycle_theme_mode();
            }
        });
    });

    if let Some(uid) = open_workstream {
        app.open_workstream(&uid, None);
    }
}

fn nav_row(
    ui: &mut egui::Ui,
    app: &mut LoomApp,
    tab: Tab,
    label: &str,
    badge: Option<usize>,
    urgent: bool,
    p: &Palette,
) {
    let active = app.tab == tab;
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
        app.close_workstream();
    }
}

fn paint_theme_mode_icon(
    painter: &egui::Painter,
    rect: egui::Rect,
    mode: ThemeMode,
    bg_fill: egui::Color32,
    p: &Palette,
) {
    let c = rect.center();
    match mode {
        ThemeMode::Light => {
            // Crisp sun icon
            let col = p.needs_you;
            painter.circle_filled(c, 3.6, col);
            for i in 0..8 {
                let angle = (i as f32) * std::f32::consts::FRAC_PI_4;
                let dir = egui::vec2(angle.cos(), angle.sin());
                painter.line_segment([c + dir * 5.4, c + dir * 7.6], Stroke::new(1.3_f32, col));
            }
        }
        ThemeMode::Dark => {
            // Crisp crescent moon icon
            let col = p.text_secondary;
            painter.circle_filled(c, 6.2, col);
            painter.circle_filled(c + egui::vec2(2.8, -2.0), 5.2, bg_fill);
        }
        ThemeMode::Omarchy => {
            // Crisp Omarchy diamond mark with inner core
            let r = 6.8;
            let pts = vec![
                Pos2::new(c.x, c.y - r),
                Pos2::new(c.x + r, c.y),
                Pos2::new(c.x, c.y + r),
                Pos2::new(c.x - r, c.y),
            ];
            painter.add(egui::Shape::convex_polygon(
                pts,
                p.accent_soft,
                Stroke::new(1.5_f32, p.accent),
            ));
            painter.circle_filled(c, 2.2, p.accent);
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
