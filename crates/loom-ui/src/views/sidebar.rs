use crate::app::{LoomApp, Tab};
use crate::keys::LeaderAction;
use crate::theme::{Palette, ThemeMode};
use crate::views::history::paint_history_icon;
use crate::widgets::{paint_unseen_bubble, primary_button, unseen_idle_summary};
use eframe::egui::{self, CornerRadius, Margin, Pos2, RichText, Stroke};
use loom_core::models::SessionStatus;

pub fn render_sidebar(app: &mut LoomApp, ui: &mut egui::Ui, p: &Palette) {
    let active_sessions = app.active_sessions();
    let question_session_ids: std::collections::HashSet<&str> = app
        .pending_questions
        .iter()
        .map(|q| q.session_id.as_str())
        .collect();
    let needs_you_only = active_sessions
        .iter()
        .filter(|s| {
            s.status == SessionStatus::NeedsYou && !question_session_ids.contains(s.id.as_str())
        })
        .count();
    let inbox_count = app.pending_questions.len() + needs_you_only;
    let needs_you_count = inbox_count;
    let active_workstreams = app.active_workstreams();
    let workstream_count = active_workstreams.len();

    let mut open_workstream: Option<String> = None;

    ui.vertical(|ui| {
        // ── Brand & Primary Action ─────────────────────────────────────
        ui.horizontal(|ui| {
            let (icon_rect, _) =
                ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::hover());
            paint_loom_mark(ui.painter(), icon_rect, p);
            ui.add_space(5.0);
            ui.label(RichText::new("Loom").size(16.0).strong().color(p.text));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let keys = app.leader_hint(LeaderAction::NewWorkstream);
                if primary_button(ui, "+ Workstream", p)
                    .on_hover_text(format!("New workstream of work ({keys})"))
                    .clicked()
                {
                    app.open_new_workstream(None);
                }
            });
        });

        ui.add_space(10.0);

        // ── Profile Switcher ───────────────────────────────────────────
        render_profile_switcher(ui, app, p);

        ui.add_space(12.0);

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
        ui.add_space(4.0);
        history_nav_row(ui, app, p);

        ui.add_space(16.0);
        ui.label(
            RichText::new("Active Workstreams")
                .size(11.5)
                .strong()
                .color(p.text_muted),
        );
        ui.add_space(6.0);

        // Reserve space at bottom for Settings button
        let remote_on = app.remote.as_ref().is_some_and(|r| r.settings().enabled);
        let bottom_h = if remote_on { 72.0 } else { 48.0 };
        let list_h = (ui.available_height() - bottom_h).max(80.0);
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

                    let unseen = app.unseen_idle_count(&u.id);
                    let fill = if is_open { p.card_hover } else { p.card };
                    let frame = egui::Frame::NONE
                        .fill(fill)
                        .stroke(Stroke::new(
                            if is_open { 1.4 } else { 1.0_f32 },
                            if is_open { p.accent } else { p.border_subtle },
                        ))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(10, 7))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            if unseen > 0 {
                                ui.set_max_width(ui.available_width() - 22.0);
                            }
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
                        });
                    let mut resp = frame.response.interact(egui::Sense::click());
                    if unseen > 0 {
                        paint_unseen_bubble(ui.painter(), resp.rect, Some(unseen), fill, p);
                        resp = resp.on_hover_text(unseen_idle_summary(unseen));
                    }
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
            remote_indicator(ui, app, p);
        });
    });

    if let Some(uid) = open_workstream {
        app.open_workstream(&uid, None);
    }
}

fn render_profile_switcher(ui: &mut egui::Ui, app: &mut LoomApp, p: &Palette) {
    let profiles = app.profiles.clone();
    let active_id = app.active_profile_id.clone();
    let active_name = app.active_profile_name().to_string();
    let mut picked_profile: Option<String> = None;
    let mut open_settings = false;

    egui::Frame::NONE
        .fill(p.card)
        .stroke(Stroke::new(1.0_f32, p.border_subtle))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(8, 5))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Profile")
                        .size(11.0)
                        .color(p.text_muted),
                );
                let combo_w = (ui.available_width() - 4.0).max(90.0);
                egui::ComboBox::from_id_salt("sidebar_profile_switcher")
                    .selected_text(RichText::new(&active_name).size(12.0).strong().color(p.text))
                    .width(combo_w)
                    .show_ui(ui, |ui| {
                        for prof in &profiles {
                            let is_active = prof.id == active_id;
                            let count = app
                                .profile_workstream_counts
                                .get(&prof.id)
                                .copied()
                                .unwrap_or(0);
                            let label = if count > 0 {
                                format!("{} ({count})", prof.name)
                            } else {
                                prof.name.clone()
                            };
                            if ui.selectable_label(is_active, label).clicked() && !is_active {
                                picked_profile = Some(prof.id.clone());
                            }
                        }
                        ui.separator();
                        if ui
                            .selectable_label(false, RichText::new("Manage profiles…").color(p.accent))
                            .clicked()
                        {
                            open_settings = true;
                        }
                    });
            });
        });

    if let Some(pid) = picked_profile {
        app.select_profile(&pid);
    }
    if open_settings {
        app.tab = Tab::Settings;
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

/// A line above Settings while Remote Control is on, like Claude Code's
/// `/rc` indicator. Opens Settings when clicked.
fn remote_indicator(ui: &mut egui::Ui, app: &mut LoomApp, p: &Palette) {
    let Some(remote) = &app.remote else { return };
    if !remote.settings().enabled {
        return;
    }
    let status = remote.status();
    let n = status.connections.len();
    let (dot, text) = if !status.listening {
        (p.failed, "Remote Control stopped".to_string())
    } else if n == 0 {
        (p.accent, "Remote Control on".to_string())
    } else if n == 1 {
        (p.finished, format!("Remote · {}", status.connections[0].device_name))
    } else {
        (p.finished, format!("Remote · {n} phones"))
    };
    let resp = ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let (r, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
            ui.painter().circle_filled(r.center(), 3.5, dot);
            ui.add(egui::Label::new(RichText::new(text).size(11.5).color(p.text_secondary)).truncate());
        })
        .response
        .interact(egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(status.address.map_or_else(
            || status.error.unwrap_or_else(|| "Remote Control".into()),
            |a| format!("Listening on {a}"),
        ));
    if resp.clicked() {
        app.tab = Tab::Settings;
    }
    ui.add_space(4.0);
}

fn history_nav_row(ui: &mut egui::Ui, app: &mut LoomApp, p: &Palette) {
    let active = app.session_history.open;
    let keys = app.leader_hint(LeaderAction::SessionHistory);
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
                ui.spacing_mut().item_spacing.x = 7.0;
                let (icon_rect, _) =
                    ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
                paint_history_icon(
                    ui.painter(),
                    icon_rect,
                    if active { p.accent } else { p.text_secondary },
                );
                ui.label(
                    RichText::new("History")
                        .size(12.5)
                        .strong()
                        .color(if active { p.text } else { p.text_secondary }),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(&keys).size(10.5).color(p.text_muted));
                });
            });
        })
        .response
        .interact(egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(format!(
            "Search and reopen past Claude Code, OpenCode, and Antigravity sessions ({keys})"
        ));
    if resp.clicked() {
        app.open_session_history();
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
    // 45° interwoven Loom crest matching assets/logo/loom-mark.svg.
    // Uses true gap-splitting around each strand's single under-crossing so it
    // renders cleanly over any background across Dark, Light, and Omarchy themes.
    let c = rect.center();
    let s = rect.width().min(rect.height()) / 22.0;

    let inv_sqrt2 = std::f32::consts::FRAC_1_SQRT_2;
    // Local SVG axes rotated +45°:
    //   x_dir: down-right (\), along weft strands
    //   y_dir: down-left  (/), along warp strands
    let x_dir = egui::vec2(inv_sqrt2, inv_sqrt2);
    let y_dir = egui::vec2(-inv_sqrt2, inv_sqrt2);
    let pt = |lx: f32, ly: f32| c + x_dir * (lx * s) + y_dir * (ly * s);

    // Proportions mirror assets/logo/loom-mark.svg (bar_w=53, len=286, offset=45.5, cut=10.5)
    let off = 2.65_f32;
    let half_len = 8.15_f32;
    let w = 2.85_f32 * s;
    let r = w * 0.5;
    let gap = 2.25_f32; // half-width of the cutout where a strand ducks under another

    let paint_bar = |p0: Pos2, p1: Pos2, round_p0: bool, round_p1: bool, color: egui::Color32| {
        let dir = (p1 - p0).normalized();
        let perp = egui::vec2(-dir.y, dir.x) * r;
        let a = if round_p0 { p0 + dir * r } else { p0 };
        let b = if round_p1 { p1 - dir * r } else { p1 };
        if (b - a).dot(dir) > 0.0 {
            painter.add(egui::Shape::convex_polygon(
                vec![a + perp, b + perp, b - perp, a - perp],
                color,
                Stroke::NONE,
            ));
        }
        if round_p0 {
            painter.circle_filled(a, r, color);
        }
        if round_p1 {
            painter.circle_filled(b, r, color);
        }
    };

    let warp_col = p.text;
    let weft_col = p.accent;

    // Warp 1 (upper-left /): OVER H1 (-off), UNDER H2 (+off)
    paint_bar(pt(-off, -half_len), pt(-off, off - gap), true, false, warp_col);
    paint_bar(pt(-off, off + gap), pt(-off, half_len), false, true, warp_col);

    // Warp 2 (lower-right /): UNDER H1 (-off), OVER H2 (+off)
    paint_bar(pt(off, -half_len), pt(off, -off - gap), true, false, warp_col);
    paint_bar(pt(off, -off + gap), pt(off, half_len), false, true, warp_col);

    // Weft 1 (upper-right \): UNDER V1 (-off), OVER V2 (+off)
    paint_bar(pt(-half_len, -off), pt(-off - gap, -off), true, false, weft_col);
    paint_bar(pt(-off + gap, -off), pt(half_len, -off), false, true, weft_col);

    // Weft 2 (lower-left \): OVER V1 (-off), UNDER V2 (+off)
    paint_bar(pt(-half_len, off), pt(off - gap, off), true, false, weft_col);
    paint_bar(pt(off + gap, off), pt(half_len, off), false, true, weft_col);
}
