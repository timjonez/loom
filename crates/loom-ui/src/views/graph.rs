use crate::app::{LoomApp, Tab};
use crate::theme::{Palette, status_color};
use crate::widgets::{
    danger_button, empty_state_card, pill_badge, primary_button, secondary_button, status_pill,
};
use eframe::egui::{self, Color32, CornerRadius, Margin, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use loom_core::dag::{DagLayout, DagLayoutEngine, NODE_H, NODE_W};
use loom_core::models::{EdgeType, Session, SessionStatus};

pub fn render_graph(app: &mut LoomApp, ui: &mut egui::Ui, p: &Palette) {
    let scoped_sessions: Vec<_> = app
        .sessions
        .iter()
        .filter(|sess| {
            app.selected_ticket_id
                .as_ref()
                .map(|tid| &sess.ticket_id == tid)
                .unwrap_or(true)
        })
        .cloned()
        .collect();

    if scoped_sessions.is_empty() {
        let top_pad = ((ui.available_height() - 160.0) * 0.4).max(24.0);
        ui.add_space(top_pad);
        crate::widgets::centered_column(ui, 440.0, |ui| {
            empty_state_card(
                ui,
                "No sessions in this ticket yet",
                "Create a HEAD or THREAD session to start building your agent workflow graph.",
                p,
                |ui| {
                    if primary_button(ui, "+ Create First Session", p).clicked() {
                        app.new_session.open = true;
                    }
                },
            );
        });
        return;
    }

    let layout = DagLayoutEngine::layout(&scoped_sessions, &app.edges).unwrap_or_default();
    let (avail_rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::drag());

    // Pan by dragging the canvas.
    if response.dragged() {
        app.graph_pan += response.drag_delta();
    }

    // Zoom around cursor with scroll wheel.
    let scroll_delta = ui.input(|i| i.smooth_scroll_delta.y);
    if response.hovered() && scroll_delta.abs() > 0.0 {
        let old_zoom = app.graph_zoom;
        let new_zoom = (old_zoom * (1.0 + scroll_delta * 0.0018)).clamp(0.4, 2.0);
        if let Some(pointer) = ui.input(|i| i.pointer.hover_pos()) {
            let rel = pointer - avail_rect.min - app.graph_pan;
            app.graph_pan -= rel * (new_zoom / old_zoom - 1.0);
        }
        app.graph_zoom = new_zoom;
    }

    let painter = ui.painter_at(avail_rect);
    let zoom = app.graph_zoom;
    let origin = avail_rect.min + app.graph_pan;

    // Subtle dot-grid background.
    let step = 24.0 * zoom;
    if step >= 8.0 {
        let ox = app.graph_pan.x.rem_euclid(step);
        let oy = app.graph_pan.y.rem_euclid(step);
        let mut y = avail_rect.top() + oy;
        while y < avail_rect.bottom() {
            let mut x = avail_rect.left() + ox;
            while x < avail_rect.right() {
                painter.circle_filled(Pos2::new(x, y), 1.0, p.dot_grid);
                x += step;
            }
            y += step;
        }
    }

    // Draw Bezier edges + directional arrowheads + port dots.
    for edge in &layout.edges {
        let to_screen = |pt: [f32; 2]| Pos2::new(origin.x + pt[0] * zoom, origin.y + pt[1] * zoom);
        let p0 = to_screen(edge.from);
        let c1 = to_screen(edge.ctrl1);
        let c2 = to_screen(edge.ctrl2);
        let p3 = to_screen(edge.to);
        let color = if edge.active { p.accent } else { p.border };
        let width = if edge.active { 2.0 } else { 1.5_f32 };

        if edge.edge_type == EdgeType::Dependency {
            let segments = 24usize;
            for i in (0..segments).step_by(2) {
                let t0 = i as f32 / segments as f32;
                let t1 = (i + 1) as f32 / segments as f32;
                painter.line_segment(
                    [cubic_pt(p0, c1, c2, p3, t0), cubic_pt(p0, c1, c2, p3, t1)],
                    Stroke::new(width, color),
                );
            }
        } else {
            painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
                [p0, c1, c2, p3],
                false,
                Color32::TRANSPARENT,
                Stroke::new(width, color),
            ));
        }

        // Port dots & subtle downward arrowhead at target
        painter.circle_filled(p0, 2.8 * zoom, color);
        let arrow = 5.0 * zoom;
        painter.line_segment(
            [p3, Pos2::new(p3.x - arrow * 0.7, p3.y - arrow)],
            Stroke::new(width, color),
        );
        painter.line_segment(
            [p3, Pos2::new(p3.x + arrow * 0.7, p3.y - arrow)],
            Stroke::new(width, color),
        );
    }

    // Draw interactive node cards.
    let mut select_sid: Option<String> = None;
    let mut open_chat_sid: Option<String> = None;
    let mut add_child_from: Option<(String, EdgeType)> = None;
    let mut launch_sid: Option<String> = None;
    let mut stop_sid: Option<String> = None;
    let mut delete_sid: Option<String> = None;

    for node in &layout.nodes {
        let sess = &node.session;
        let rect = Rect::from_min_size(
            Pos2::new(origin.x + node.x * zoom, origin.y + node.y * zoom),
            Vec2::new(NODE_W * zoom, NODE_H * zoom),
        );
        if !avail_rect.intersects(rect) {
            continue;
        }

        let is_selected = app.selected_session_id.as_deref() == Some(sess.id.as_str());
        let is_needs_you = sess.status == SessionStatus::NeedsYou;
        let status_col = status_color(sess.status, p);

        let node_resp = ui.interact(rect, egui::Id::new(&sess.id), Sense::click());
        if node_resp.double_clicked() {
            open_chat_sid = Some(sess.id.clone());
        } else if node_resp.clicked() {
            select_sid = Some(sess.id.clone());
        }
        node_resp.context_menu(|ui| {
            if ui.button("Open Chat").clicked() {
                open_chat_sid = Some(sess.id.clone());
                ui.close_menu();
            }
            if sess.status == SessionStatus::Working {
                if ui.button("Stop Session").clicked() {
                    stop_sid = Some(sess.id.clone());
                    ui.close_menu();
                }
            } else if ui.button("Launch Session").clicked() {
                launch_sid = Some(sess.id.clone());
                ui.close_menu();
            }
            ui.separator();
            if ui.button("+ Add Child Thread").clicked() {
                add_child_from = Some((sess.id.clone(), EdgeType::Tree));
                ui.close_menu();
            }
            if ui.button("+ Add Blocked Downstream").clicked() {
                add_child_from = Some((sess.id.clone(), EdgeType::Dependency));
                ui.close_menu();
            }
            ui.separator();
            if ui.button("Delete Node…").clicked() {
                delete_sid = Some(sess.id.clone());
                ui.close_menu();
            }
        });

        let fill = if is_selected || node_resp.hovered() {
            p.card_hover
        } else {
            p.card
        };
        let border = if is_selected {
            Stroke::new(1.8_f32, p.accent)
        } else if is_needs_you {
            Stroke::new(1.5_f32, p.needs_you)
        } else {
            Stroke::new(1.0_f32, p.border)
        };

        // Subtle selection glow
        if is_selected {
            painter.rect_stroke(
                rect.expand(2.5 * zoom),
                CornerRadius::same((12.0 * zoom) as u8),
                Stroke::new(2.0_f32, p.accent_soft),
                egui::StrokeKind::Outside,
            );
        }

        let radius = (10.0 * zoom) as u8;
        painter.rect(
            rect,
            CornerRadius::same(radius),
            fill,
            border,
            egui::StrokeKind::Inside,
        );

        // Left status accent bar
        let bar_rect = Rect::from_min_max(
            Pos2::new(rect.left() + 1.5, rect.top() + 10.0 * zoom),
            Pos2::new(rect.left() + 4.5 * zoom, rect.bottom() - 10.0 * zoom),
        );
        painter.rect_filled(bar_rect, CornerRadius::same(2), status_col);

        let inner = Rect::from_min_max(
            Pos2::new(rect.left() + 12.0 * zoom, rect.top() + 9.0 * zoom),
            Pos2::new(rect.right() - 10.0 * zoom, rect.bottom() - 9.0 * zoom),
        );
        let status_text = if sess.status == SessionStatus::WaitingOnSibling && node.waiting_total > 1
        {
            format!("Waiting {}/{}", node.waiting_done, node.waiting_total)
        } else {
            sess.status.display_label().to_string()
        };
        let host_tag = app
            .hosts
            .iter()
            .find(|h| h.id == sess.host_id)
            .map(|h| h.name.clone())
            .unwrap_or_else(|| "local".into());

        let mut child_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        child_ui.set_clip_rect(inner);

        // Top row: role tag + status dot/label
        child_ui.horizontal(|ui| {
            ui.label(
                RichText::new(sess.node_role.as_str())
                    .size(10.0 * zoom)
                    .strong()
                    .color(p.text_muted),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(&status_text)
                        .size(10.5 * zoom)
                        .strong()
                        .color(status_col),
                );
                let (dot_rect, _) = ui.allocate_exact_size(
                    egui::vec2(6.0 * zoom, 6.0 * zoom),
                    egui::Sense::hover(),
                );
                ui.painter().circle_filled(dot_rect.center(), 2.8 * zoom, status_col);
            });
        });

        child_ui.add_space(4.0 * zoom);
        child_ui.add(
            egui::Label::new(
                RichText::new(&sess.title)
                    .size(13.0 * zoom)
                    .strong()
                    .color(p.text),
            )
            .truncate(),
        );

        child_ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            ui.horizontal(|ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(format!(
                            "{} · {} · {}",
                            sess.harness.as_str(),
                            sess.model,
                            host_tag
                        ))
                        .size(10.5 * zoom)
                        .color(p.text_muted),
                    )
                    .truncate(),
                );
                if node.unblocks_count > 0 {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("unblocks {}", node.unblocks_count))
                                .size(10.0 * zoom)
                                .strong()
                                .color(p.accent),
                        );
                    });
                }
            });
        });
    }

    // Bottom-left floating viewport controls HUD.
    let hud_rect = Rect::from_min_size(
        Pos2::new(avail_rect.left() + 16.0, avail_rect.bottom() - 48.0),
        Vec2::new(280.0, 34.0),
    );
    let mut hud_ui = ui.new_child(egui::UiBuilder::new().max_rect(hud_rect));
    egui::Frame::NONE
        .fill(p.surface)
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(8, 4))
        .show(&mut hud_ui, |ui| {
            ui.horizontal(|ui| {
                if ui.small_button("Fit").on_hover_text("Fit graph to viewport").clicked() {
                    fit_graph_to_rect(app, &layout, avail_rect);
                }
                if ui.small_button("Reset").clicked() {
                    app.graph_pan = Vec2::new(40.0, 32.0);
                    app.graph_zoom = 1.0;
                }
                ui.separator();
                if ui.small_button("-").clicked() {
                    app.graph_zoom = (app.graph_zoom - 0.15).clamp(0.4, 2.0);
                }
                ui.label(
                    RichText::new(format!("{:.0}%", app.graph_zoom * 100.0))
                        .size(11.5)
                        .color(p.text_secondary),
                );
                if ui.small_button("+").clicked() {
                    app.graph_zoom = (app.graph_zoom + 0.15).clamp(0.4, 2.0);
                }
            });
        });

    // Floating right-hand Inspector card for the selected session.
    if let Some(sid) = app.selected_session_id.clone() {
        if let Some(sess) = scoped_sessions.iter().find(|s| s.id == sid).cloned() {
            render_inspector_card(
                app,
                ui,
                avail_rect,
                &sess,
                p,
                &mut open_chat_sid,
                &mut add_child_from,
                &mut launch_sid,
                &mut stop_sid,
                &mut delete_sid,
            );
        }
    }

    if let Some(sid) = select_sid {
        app.select_session(&sid);
    }
    if let Some(sid) = open_chat_sid {
        app.select_session(&sid);
        app.tab = Tab::Chats;
    }
    if let Some((pid, et)) = add_child_from {
        app.new_session.parent_id = Some(pid);
        app.new_session.edge_type = et;
        app.new_session.open = true;
    }
    if let Some(sid) = launch_sid {
        app.select_session(&sid);
        app.launch_selected_session();
    }
    if let Some(sid) = stop_sid {
        app.select_session(&sid);
        app.stop_selected_session();
    }
    if let Some(sid) = delete_sid {
        app.pending_delete_session_id = Some(sid);
    }
}

#[allow(clippy::too_many_arguments)]
fn render_inspector_card(
    app: &mut LoomApp,
    ui: &mut egui::Ui,
    avail_rect: Rect,
    sess: &Session,
    p: &Palette,
    open_chat_sid: &mut Option<String>,
    add_child_from: &mut Option<(String, EdgeType)>,
    launch_sid: &mut Option<String>,
    stop_sid: &mut Option<String>,
    delete_sid: &mut Option<String>,
) {
    let card_w = 290.0_f32.min(avail_rect.width() - 32.0);
    if card_w < 200.0 {
        return;
    }
    let insp_rect = Rect::from_min_size(
        Pos2::new(avail_rect.right() - card_w - 16.0, avail_rect.top() + 16.0),
        Vec2::new(card_w, (avail_rect.height() - 32.0).min(380.0)),
    );
    let mut insp_ui = ui.new_child(egui::UiBuilder::new().max_rect(insp_rect));
    egui::Frame::NONE
        .fill(p.surface)
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(14))
        .show(&mut insp_ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                status_pill(ui, sess.status, None, p);
                pill_badge(ui, sess.node_role.as_str(), p.text_secondary, p.elevated);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("×").on_hover_text("Deselect").clicked() {
                        app.selected_session_id = None;
                    }
                });
            });
            ui.add_space(6.0);
            ui.label(RichText::new(&sess.title).size(14.5).strong().color(p.text));
            ui.add_space(6.0);

            let host_name = app
                .hosts
                .iter()
                .find(|h| h.id == sess.host_id)
                .map(|h| h.ssh_uri.clone().unwrap_or_else(|| h.name.clone()))
                .unwrap_or_else(|| "local".into());

            egui::Grid::new("insp_meta")
                .num_columns(2)
                .spacing([10.0, 4.0])
                .show(ui, |ui| {
                    meta_row(ui, "Harness", sess.harness.as_str(), p);
                    meta_row(ui, "Model", &sess.model, p);
                    meta_row(ui, "Transport", sess.transport.as_str(), p);
                    meta_row(ui, "Host", &host_name, p);
                    meta_row(ui, "CWD", &sess.cwd, p);
                    if let Some(wt) = &sess.worktree_path {
                        meta_row(ui, "Worktree", wt, p);
                    }
                });

            ui.add_space(10.0);
            ui.separator();
            ui.add_space(6.0);

            ui.horizontal(|ui| {
                if primary_button(ui, "Open Chat", p).clicked() {
                    *open_chat_sid = Some(sess.id.clone());
                }
                if sess.status == SessionStatus::Working {
                    if secondary_button(ui, "Stop", p).clicked() {
                        *stop_sid = Some(sess.id.clone());
                    }
                } else if secondary_button(ui, "Launch", p).clicked() {
                    *launch_sid = Some(sess.id.clone());
                }
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if secondary_button(ui, "+ Child", p).clicked() {
                    *add_child_from = Some((sess.id.clone(), EdgeType::Tree));
                }
                if secondary_button(ui, "+ Blocker", p).clicked() {
                    *add_child_from = Some((sess.id.clone(), EdgeType::Dependency));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if danger_button(ui, "Delete", p).clicked() {
                        *delete_sid = Some(sess.id.clone());
                    }
                });
            });
        });
}

fn meta_row(ui: &mut egui::Ui, key: &str, val: &str, p: &Palette) {
    ui.label(RichText::new(key).size(11.5).color(p.text_muted));
    ui.add(egui::Label::new(RichText::new(val).size(11.5).color(p.text_secondary)).truncate());
    ui.end_row();
}

fn fit_graph_to_rect(app: &mut LoomApp, layout: &DagLayout, avail_rect: Rect) {
    if layout.nodes.is_empty() {
        return;
    }
    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::MIN;
    let mut max_y = f32::MIN;
    for n in &layout.nodes {
        min_x = min_x.min(n.x);
        min_y = min_y.min(n.y);
        max_x = max_x.max(n.x + NODE_W);
        max_y = max_y.max(n.y + NODE_H);
    }
    let gw = (max_x - min_x).max(1.0);
    let gh = (max_y - min_y).max(1.0);
    let pad = 48.0;
    let zx = (avail_rect.width() - pad * 2.0) / gw;
    let zy = (avail_rect.height() - pad * 2.0) / gh;
    let zoom = zx.min(zy).clamp(0.45, 1.25);
    app.graph_zoom = zoom;
    app.graph_pan = Vec2::new(
        (avail_rect.width() - gw * zoom) * 0.5 - min_x * zoom,
        (avail_rect.height() - gh * zoom) * 0.5 - min_y * zoom,
    );
}

fn cubic_pt(p0: Pos2, c1: Pos2, c2: Pos2, p3: Pos2, t: f32) -> Pos2 {
    let u = 1.0 - t;
    let tt = t * t;
    let uu = u * u;
    let uuu = uu * u;
    let ttt = tt * t;
    Pos2::new(
        uuu * p0.x + 3.0 * uu * t * c1.x + 3.0 * u * tt * c2.x + ttt * p3.x,
        uuu * p0.y + 3.0 * uu * t * c1.y + 3.0 * u * tt * c2.y + ttt * p3.y,
    )
}
