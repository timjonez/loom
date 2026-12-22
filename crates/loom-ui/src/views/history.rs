use crate::app::{HISTORY_VISIBLE_LIMIT, HistoryRow, LoomApp};
use crate::keys::LeaderAction;
use crate::theme::Palette;
use crate::widgets::secondary_button;
use chrono::Utc;
use eframe::egui::{self, Color32, CornerRadius, Margin, Pos2, Rect, RichText, Shadow, Stroke};
use loom_core::history::{HistoryAgent, HistorySession};

/// Renders the Session History modal overlay when open.
pub fn render_session_history_modal(app: &mut LoomApp, ctx: &egui::Context, p: &Palette) {
    if !app.session_history.open {
        return;
    }

    let screen = ctx.content_rect();
    let modal_w = (screen.width() - 48.0).clamp(280.0, 620.0);
    let list_h = (screen.height() - 260.0).clamp(180.0, 380.0);

    let (rows, total_matches) = app.filtered_history_rows();
    let available_agents = app.history_available_agents();
    let hosts: Vec<(String, String)> = app
        .hosts
        .iter()
        .map(|h| (h.id.clone(), h.name.clone()))
        .collect();
    let now_ms = Utc::now().timestamp_millis();
    let leader_hint = app.leader_hint(LeaderAction::Close);

    let mut close = false;
    let mut refresh = false;
    let mut clear_filters = false;
    let mut pick: Option<(String, HistorySession)> = None;
    let mut scroll_to_selected = false;

    // Keys belong to whatever has focus: the search box drives the list.
    let search_id = egui::Id::unique("session_history_search_input");
    let search_focused = ctx.memory(|m| m.has_focus(search_id));
    let (up, down, enter) = if search_focused {
        ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
            )
        })
    } else {
        (false, false, false)
    };
    if !rows.is_empty() {
        let max_idx = rows.len() - 1;
        app.session_history.selected = app.session_history.selected.min(max_idx);
        if down {
            app.session_history.selected = (app.session_history.selected + 1).min(max_idx);
            scroll_to_selected = true;
        }
        if up {
            app.session_history.selected = app.session_history.selected.saturating_sub(1);
            scroll_to_selected = true;
        }
        if enter {
            let row = &rows[app.session_history.selected];
            pick = Some((row.host_id.clone(), row.session.clone()));
        }
    } else {
        app.session_history.selected = 0;
    }

    // Dimming backdrop scrim behind the dialog; clicking outside closes it.
    egui::Area::new(egui::Id::unique("session_history_scrim"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (rect, resp) = ui.allocate_exact_size(screen.size(), egui::Sense::click());
            ui.painter().rect_filled(rect, 0.0, p.scrim);
            if resp.clicked() {
                close = true;
            }
        });

    let window_frame = egui::Frame::NONE
        .fill(p.surface)
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(16))
        .shadow(Shadow {
            offset: [0, 12],
            blur: 32,
            spread: 0,
            color: p.shadow,
        });

    egui::Window::new("Session history")
        .order(egui::Order::Foreground)
        .title_bar(false)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .default_width(modal_w)
        .min_width(modal_w)
        .max_width(modal_w)
        .frame(window_frame)
        .show(ctx, |ui| {
            ui.set_width(modal_w);
            ui.set_max_width(modal_w);

            // ── Header ─────────────────────────────────────────────────
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (icon_rect, _) =
                    ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());
                paint_history_icon(ui.painter(), icon_rect, p.accent);
                ui.label(
                    RichText::new("Session history")
                        .size(15.0)
                        .strong()
                        .color(p.text),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let close_btn = ui
                        .add(
                            egui::Button::new(RichText::new("Close").size(11.0).color(p.text_muted))
                                .fill(Color32::TRANSPARENT)
                                .stroke(Stroke::NONE)
                                .corner_radius(CornerRadius::same(5)),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(format!("Close ({})", leader_hint));
                    if close_btn.clicked() {
                        close = true;
                    }
                });
            });

            ui.add_space(10.0);

            // ── Search input ───────────────────────────────────────────
            let has_focus = ui.memory(|m| m.has_focus(search_id));
            let border_color = if has_focus { p.accent } else { p.border };
            let border_w = if has_focus { 1.4_f32 } else { 1.0_f32 };
            let mut clear_query = false;
            let mut query_changed = false;

            egui::Frame::NONE
                .fill(p.card)
                .stroke(Stroke::new(border_w, border_color))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    let inner_w = (modal_w - 20.0 - border_w * 2.0).max(80.0);
                    ui.set_width(inner_w);
                    ui.horizontal(|ui| {
                        let clear_reserve = if app.session_history.query.is_empty() {
                            0.0
                        } else {
                            22.0
                        };
                        let edit_w = (ui.available_width() - clear_reserve).max(40.0);
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut app.session_history.query)
                                .id(search_id)
                                .frame(egui::Frame::NONE)
                                .font(egui::FontId::proportional(13.0))
                                .text_color(p.text)
                                .hint_text(
                                    RichText::new("Search sessions by title or folder")
                                        .size(13.0)
                                        .color(p.text_muted),
                                )
                                .desired_width(edit_w),
                        );
                        if app.session_history.focus_search {
                            app.session_history.focus_search = false;
                            resp.request_focus();
                        }
                        if resp.changed() {
                            query_changed = true;
                        }
                        if !app.session_history.query.is_empty() {
                            let btn = ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("×").size(13.0).color(p.text_muted),
                                    )
                                    .fill(Color32::TRANSPARENT)
                                    .stroke(Stroke::NONE)
                                    .min_size(egui::vec2(18.0, 18.0)),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text("Clear search");
                            if btn.clicked() {
                                clear_query = true;
                            }
                        }
                    });
                });

            if clear_query {
                app.session_history.query.clear();
                app.session_history.selected = 0;
                ui.memory_mut(|m| m.request_focus(search_id));
            } else if query_changed {
                app.session_history.selected = 0;
            }

            ui.add_space(8.0);

            // ── Filter chips + status ──────────────────────────────────
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);

                if filter_chip(
                    ui,
                    "All hosts",
                    app.session_history.host_filter.is_none(),
                    p,
                )
                .clicked()
                {
                    app.session_history.host_filter = None;
                    app.session_history.selected = 0;
                }
                for (host_id, host_name) in &hosts {
                    let active = app.session_history.host_filter.as_deref() == Some(host_id.as_str());
                    if filter_chip(ui, host_name, active, p).clicked() {
                        app.session_history.host_filter = Some(host_id.clone());
                        app.session_history.selected = 0;
                    }
                }

                ui.add_space(4.0);
                if filter_chip(
                    ui,
                    "Archived",
                    app.session_history.archived_only,
                    p,
                )
                .on_hover_text("Show sessions previously archived in Loom")
                .clicked()
                {
                    app.session_history.archived_only = !app.session_history.archived_only;
                    app.session_history.selected = 0;
                }

                if available_agents.len() > 1 {
                    ui.add_space(4.0);
                    for agent in &available_agents {
                        let active = app.session_history.agent_filter == Some(*agent);
                        if filter_chip(ui, agent.short_label(), active, p)
                            .on_hover_text(format!("Filter to {} sessions", agent.display_name()))
                            .clicked()
                        {
                            app.session_history.agent_filter = if active { None } else { Some(*agent) };
                            app.session_history.selected = 0;
                        }
                    }
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let loading_names: Vec<&str> = hosts
                        .iter()
                        .filter(|(id, _)| app.session_history.loading_hosts.contains(id))
                        .map(|(_, name)| name.as_str())
                        .collect();
                    let failed_entries: Vec<(&str, &str)> = hosts
                        .iter()
                        .filter_map(|(id, name)| {
                            app.session_history
                                .failed_hosts
                                .get(id)
                                .map(|err| (name.as_str(), err.as_str()))
                        })
                        .collect();

                    if !loading_names.is_empty() {
                        ui.label(
                            RichText::new(format!("Checking {}…", loading_names.join(", ")))
                                .size(11.0)
                                .color(p.text_muted),
                        );
                        ui.spinner();
                    } else {
                        let refresh_btn = ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Refresh").size(11.0).color(p.text_muted),
                                )
                                .fill(Color32::TRANSPARENT)
                                .stroke(Stroke::NONE),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text("Refresh session history across all hosts");
                        if refresh_btn.clicked() {
                            refresh = true;
                        }

                        if !failed_entries.is_empty() {
                            let names: Vec<&str> = failed_entries.iter().map(|(n, _)| *n).collect();
                            let detail: String = failed_entries
                                .iter()
                                .map(|(n, e)| format!("{n}: {e}"))
                                .collect::<Vec<_>>()
                                .join("\n");
                            ui.label(
                                RichText::new(format!("Could not read {}", names.join(", ")))
                                    .size(11.0)
                                    .color(p.needs_you),
                            )
                            .on_hover_text(detail);
                        } else {
                            let count_text = if total_matches > HISTORY_VISIBLE_LIMIT {
                                format!("{HISTORY_VISIBLE_LIMIT}+ sessions")
                            } else if total_matches == 1 {
                                "1 session".to_string()
                            } else {
                                format!("{total_matches} sessions")
                            };
                            ui.label(RichText::new(count_text).size(11.0).color(p.text_muted));
                        }
                    }
                });
            });

            ui.add_space(8.0);

            // ── Session list ───────────────────────────────────────────
            let any_loading = !app.session_history.loading_hosts.is_empty();
            let any_failed = !app.session_history.failed_hosts.is_empty();
            let has_active_filter = !app.session_history.query.trim().is_empty()
                || app.session_history.host_filter.is_some()
                || app.session_history.agent_filter.is_some()
                || app.session_history.archived_only;

            egui::Frame::NONE
                .fill(p.bg)
                .stroke(Stroke::new(1.0_f32, p.border_subtle))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(4))
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("session_history_list")
                        .min_scrolled_height(list_h)
                        .max_height(list_h)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.set_min_height(list_h);
                            ui.spacing_mut().item_spacing.y = 2.0;

                            if rows.is_empty() {
                                if any_loading {
                                    render_loading_skeletons(ui, p);
                                } else if any_failed && !has_active_filter {
                                    ui.add_space(16.0);
                                    ui.vertical_centered(|ui| {
                                        ui.label(
                                            RichText::new("Could not load session history")
                                                .size(13.0)
                                                .strong()
                                                .color(p.text),
                                        );
                                        ui.add_space(4.0);
                                        for (hid, err) in &app.session_history.failed_hosts {
                                            let hname = app.host_label(hid);
                                            ui.label(
                                                RichText::new(format!("{hname}: {err}"))
                                                    .size(11.5)
                                                    .color(p.text_muted),
                                            );
                                        }
                                        ui.add_space(8.0);
                                        if secondary_button(ui, "Retry", p).clicked() {
                                            refresh = true;
                                        }
                                    });
                                } else {
                                    ui.add_space(16.0);
                                    ui.vertical_centered(|ui| {
                                        let msg = if has_active_filter {
                                            "No sessions match your filters."
                                        } else {
                                            "No past Claude Code, OpenCode, or Antigravity sessions found."
                                        };
                                        ui.label(
                                            RichText::new(msg)
                                                .size(12.5)
                                                .color(p.text_muted),
                                        );
                                        if has_active_filter {
                                            ui.add_space(8.0);
                                            if secondary_button(ui, "Clear filters", p).clicked() {
                                                clear_filters = true;
                                            }
                                        }
                                    });
                                }
                                return;
                            }

                            let selected_idx = app.session_history.selected.min(rows.len() - 1);
                            for (i, row) in rows.iter().enumerate() {
                                let resp = render_history_row(ui, row, i == selected_idx, now_ms, p);
                                if i == selected_idx && scroll_to_selected {
                                    resp.scroll_to_me(None);
                                }
                                if resp.clicked() {
                                    pick = Some((row.host_id.clone(), row.session.clone()));
                                }
                            }
                        });
                });

            ui.add_space(8.0);

            // ── Footer hint ────────────────────────────────────────────
            ui.label(
                RichText::new("Up/Down select · Enter reopens where it ran (or jumps to it if open)")
                    .size(11.0)
                    .color(p.text_muted),
            );
        });

    if clear_filters {
        app.session_history.query.clear();
        app.session_history.host_filter = None;
        app.session_history.agent_filter = None;
        app.session_history.archived_only = false;
        app.session_history.selected = 0;
    }
    if refresh {
        app.refresh_session_history();
    }
    if close {
        app.session_history.open = false;
    }
    if let Some((host_id, entry)) = pick {
        app.reopen_history_session(&host_id, &entry);
    }
}

fn filter_chip(ui: &mut egui::Ui, label: &str, active: bool, p: &Palette) -> egui::Response {
    ui.add(
        egui::Button::new(
            RichText::new(label)
                .size(11.5)
                .color(if active { p.text } else { p.text_muted }),
        )
        .fill(if active { p.accent_soft } else { Color32::TRANSPARENT })
        .stroke(Stroke::new(
            1.0_f32,
            if active { p.accent } else { p.border },
        ))
        .corner_radius(CornerRadius::same(6))
        .min_size(egui::vec2(0.0, 24.0)),
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn render_loading_skeletons(ui: &mut egui::Ui, p: &Palette) {
    ui.add_space(4.0);
    for _ in 0..5 {
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 48.0), egui::Sense::hover());
        let painter = ui.painter_at(rect);
        let icon_rect = Rect::from_center_size(
            Pos2::new(rect.left() + 20.0, rect.center().y),
            egui::vec2(16.0, 16.0),
        );
        painter.rect_filled(icon_rect, 4.0, p.elevated);
        let title_rect = Rect::from_min_size(
            Pos2::new(rect.left() + 40.0, rect.top() + 10.0),
            egui::vec2((rect.width() * 0.45).min(240.0), 11.0),
        );
        painter.rect_filled(title_rect, 4.0, p.elevated);
        let sub_rect = Rect::from_min_size(
            Pos2::new(rect.left() + 40.0, rect.top() + 27.0),
            egui::vec2((rect.width() * 0.35).min(180.0), 9.0),
        );
        painter.rect_filled(sub_rect, 4.0, p.card);
    }
}

fn render_history_row(
    ui: &mut egui::Ui,
    row: &HistoryRow,
    selected: bool,
    now_ms: i64,
    p: &Palette,
) -> egui::Response {
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 48.0), egui::Sense::click());
    let hovered = resp.hovered();
    let painter = ui.painter_at(rect);

    if selected {
        painter.rect_filled(rect, 7.0, p.elevated);
        let bar = Rect::from_min_size(
            Pos2::new(rect.left() + 2.0, rect.top() + 8.0),
            egui::vec2(2.5, rect.height() - 16.0),
        );
        painter.rect_filled(bar, 1.5, p.accent);
    } else if hovered {
        painter.rect_filled(rect, 7.0, p.card_hover);
    }

    // Agent glyph on the left
    let icon_rect = Rect::from_center_size(
        Pos2::new(rect.left() + 22.0, rect.center().y),
        egui::vec2(16.0, 16.0),
    );
    paint_agent_icon(&painter, icon_rect, row.session.agent, p);

    // Right-aligned relative timestamp
    let age = row.session.relative_time(now_ms);
    let age_galley =
        painter.layout_no_wrap(age, egui::FontId::proportional(11.0), p.text_muted);
    let age_x = rect.right() - age_galley.size().x - 10.0;
    let age_pos = Pos2::new(age_x, rect.center().y - age_galley.size().y / 2.0);
    painter.galley(age_pos, age_galley, p.text_muted);

    // Middle text area (strictly clipped before the timestamp)
    let text_left = rect.left() + 42.0;
    let text_right = (age_x - 12.0).max(text_left + 40.0);

    // Optional inline badge ("open" or "archived")
    let badge_spec: Option<(&str, Color32, Color32)> = if row.open_session_id.is_some() {
        Some(("open", p.working, p.working_soft))
    } else if row.archived_in_loom {
        Some(("archived", p.text_muted, p.elevated))
    } else {
        None
    };
    let badge_reserve = badge_spec.map_or(0.0, |(lbl, _, _)| lbl.len() as f32 * 6.5 + 18.0);
    let title_max_w = (text_right - text_left - badge_reserve).max(40.0);

    let title_color = if selected { p.text } else { p.text };
    let title_galley = painter.layout_no_wrap(
        row.session.title.clone(),
        egui::FontId::new(13.0, egui::FontFamily::Proportional),
        title_color,
    );
    let title_clip = Rect::from_min_max(
        Pos2::new(text_left, rect.top() + 5.0),
        Pos2::new(text_left + title_max_w, rect.top() + 25.0),
    );
    let title_w = title_galley.size().x.min(title_max_w);
    ui.painter_at(title_clip).galley(
        Pos2::new(text_left, rect.top() + 7.0),
        title_galley,
        title_color,
    );

    if let Some((badge_text, fg, bg)) = badge_spec {
        let bg_galley =
            painter.layout_no_wrap(badge_text.to_string(), egui::FontId::proportional(10.0), fg);
        let badge_w = bg_galley.size().x + 10.0;
        let badge_x = (text_left + title_w + 7.0).min(text_right - badge_w);
        if badge_x > text_left + 20.0 {
            let badge_rect = Rect::from_min_size(
                Pos2::new(badge_x, rect.top() + 8.0),
                egui::vec2(badge_w, 15.0),
            );
            painter.rect_filled(badge_rect, 4.0, bg);
            painter.galley(badge_rect.center() - bg_galley.size() / 2.0, bg_galley, fg);
        }
    }

    // Subtitle line: host · ~/short/dir [· workstream]
    let mut sub = format!("{} · {}", row.host_name, row.session.short_dir());
    if let Some(ws) = &row.workstream_title {
        sub.push_str(&format!(" · {ws}"));
    }
    let sub_clip = Rect::from_min_max(
        Pos2::new(text_left, rect.top() + 24.0),
        Pos2::new(text_right, rect.bottom() - 4.0),
    );
    let sub_galley =
        painter.layout_no_wrap(sub, egui::FontId::proportional(11.0), p.text_muted);
    ui.painter_at(sub_clip).galley(
        Pos2::new(text_left, rect.top() + 26.0),
        sub_galley,
        p.text_muted,
    );

    let tooltip = format!(
        "{} · {}\n{}\n{}",
        row.session.agent.display_name(),
        row.host_name,
        row.session.title,
        row.session.dir
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tooltip)
}

/// Vector clock-arrow history icon (used in both the sidebar button and modal header).
pub fn paint_history_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let c = rect.center();
    let r = (rect.width().min(rect.height()) * 0.42).max(4.0);
    let stroke = Stroke::new(1.5_f32, color);

    // Counter-clockwise arc (~300 degrees starting from upper-left)
    let segments = 18;
    let start_deg = -140.0_f32;
    let sweep_deg = 290.0_f32;
    let mut pts = Vec::with_capacity(segments + 1);
    for i in 0..=segments {
        let a = (start_deg + sweep_deg * (i as f32 / segments as f32)).to_radians();
        pts.push(Pos2::new(c.x + r * a.cos(), c.y + r * a.sin()));
    }
    painter.add(egui::Shape::line(pts, stroke));

    // Small arrowhead at the start of the arc (upper-left)
    let a0 = start_deg.to_radians();
    let tip = Pos2::new(c.x + r * a0.cos(), c.y + r * a0.sin());
    painter.line_segment([tip, tip + egui::vec2(0.0, -3.5)], stroke);
    painter.line_segment([tip, tip + egui::vec2(3.5, 0.2)], stroke);

    // Clock hands
    painter.line_segment([c, c + egui::vec2(0.0, -r * 0.55)], stroke);
    painter.line_segment([c, c + egui::vec2(r * 0.42, r * 0.22)], stroke);
}

/// Crisp vector badge identifying the agent harness for a history row.
fn paint_agent_icon(painter: &egui::Painter, rect: Rect, agent: HistoryAgent, p: &Palette) {
    let c = rect.center();
    match agent {
        HistoryAgent::Claude => {
            // Warm Claude terracotta/amber spark
            let col = Color32::from_rgb(217, 119, 87);
            let r = 5.8_f32;
            let stroke = Stroke::new(1.6_f32, col);
            for i in 0..4 {
                let a = (i as f32) * std::f32::consts::FRAC_PI_4;
                let d = egui::vec2(a.cos(), a.sin()) * r;
                painter.line_segment([c - d, c + d], stroke);
            }
            painter.circle_filled(c, 2.0, col);
        }
        HistoryAgent::OpenCode => {
            // OpenCode iconic nested square mark
            let col = p.text;
            let outer = Rect::from_center_size(c, egui::vec2(12.5, 13.5));
            painter.rect_stroke(outer, 2.0, Stroke::new(1.7_f32, col), egui::StrokeKind::Inside);
            let inner = Rect::from_center_size(
                c + egui::vec2(0.0, 1.0),
                egui::vec2(5.5, 6.0),
            );
            painter.rect_filled(inner, 1.0, p.text_muted);
        }
        HistoryAgent::Antigravity => {
            // Antigravity diamond mark
            let col = p.working;
            let r = 6.2_f32;
            let pts = vec![
                Pos2::new(c.x, c.y - r),
                Pos2::new(c.x + r, c.y),
                Pos2::new(c.x, c.y + r),
                Pos2::new(c.x - r, c.y),
            ];
            painter.add(egui::Shape::convex_polygon(
                pts,
                p.working_soft,
                Stroke::new(1.5_f32, col),
            ));
            painter.circle_filled(c, 1.8, col);
        }
    }
}
