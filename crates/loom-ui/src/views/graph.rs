use crate::app::{LoomApp, Tab};
use crate::theme::{Palette, status_color};
use eframe::egui::{self, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use loom_core::dag::{DagLayoutEngine, NODE_H, NODE_W};
use loom_core::models::{EdgeType, SessionStatus};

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

    let layout = DagLayoutEngine::layout(&scoped_sessions, &app.edges).unwrap_or_default();
    let (avail_rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::drag());

    // Pan by dragging the canvas, zoom with scroll wheel.
    if response.dragged() {
        app.graph_pan += response.drag_delta();
    }
    let scroll_delta = ui.input(|i| i.smooth_scroll_delta.y);
    if response.hovered() && scroll_delta.abs() > 0.0 {
        app.graph_zoom = (app.graph_zoom + scroll_delta * 0.0015).clamp(0.45, 2.0);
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

    // Draw Bezier edges.
    for edge in &layout.edges {
        let to_screen = |pt: [f32; 2]| Pos2::new(origin.x + pt[0] * zoom, origin.y + pt[1] * zoom);
        let p0 = to_screen(edge.from);
        let c1 = to_screen(edge.ctrl1);
        let c2 = to_screen(edge.ctrl2);
        let p3 = to_screen(edge.to);
        let color = if edge.active { p.accent } else { p.border };
        let width = if edge.active { 2.2 } else { 1.6_f32 };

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
                egui::Color32::TRANSPARENT,
                Stroke::new(width, color),
            ));
        }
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
        let highlight = matches!(sess.status, SessionStatus::Ready | SessionStatus::NeedsYou);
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
            if ui.button("Delete Node").clicked() {
                delete_sid = Some(sess.id.clone());
                ui.close_menu();
            }
        });

        let fill = if is_selected || node_resp.hovered() {
            p.card_hover
        } else {
            p.card
        };
        let border = if is_selected || highlight {
            Stroke::new(1.5_f32, p.border_active)
        } else {
            Stroke::new(1.0_f32, p.border)
        };
        painter.rect(rect, 10.0 * zoom, fill, border, egui::StrokeKind::Inside);

        let inner = rect.shrink(10.0 * zoom);
        let status_text = if sess.status == SessionStatus::WaitingOnSibling && node.waiting_total > 1 {
            format!("Waiting {}/{}", node.waiting_done, node.waiting_total)
        } else {
            sess.status.display_label().to_string()
        };
        let status_col = status_color(sess.status, p);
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
        child_ui.horizontal(|ui| {
            ui.label(RichText::new(sess.node_role.as_str()).size(11.0 * zoom).color(p.text_muted));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(status_text).size(11.0 * zoom).color(status_col));
            });
        });
        child_ui.add_space(4.0 * zoom);
        child_ui.label(RichText::new(&sess.title).size(13.0 * zoom).strong().color(p.text));
        child_ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!(
                        "{} · {} · {} · {}",
                        sess.harness.as_str(),
                        sess.model,
                        sess.mode,
                        host_tag
                    ))
                    .size(10.5 * zoom)
                    .color(p.text_muted),
                );
                if node.unblocks_count > 0 {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("unblocks {}", node.unblocks_count))
                                .size(10.5 * zoom)
                                .color(p.accent),
                        );
                    });
                }
            });
        });
    }

    // Bottom-left Reset View & Selected Node Quick Bar.
    let bar_rect = Rect::from_min_size(
        Pos2::new(avail_rect.left() + 14.0, avail_rect.bottom() - 42.0),
        Vec2::new(avail_rect.width() - 28.0, 32.0),
    );
    let mut bar_ui = ui.new_child(egui::UiBuilder::new().max_rect(bar_rect));
    bar_ui.horizontal(|ui| {
        if ui.button("Reset View").clicked() {
            app.graph_pan = Vec2::new(40.0, 32.0);
            app.graph_zoom = 1.0;
        }
        if let Some(sid) = app.selected_session_id.clone() {
            if let Some(sess) = app.sessions.iter().find(|s| s.id == sid).cloned() {
                ui.separator();
                ui.label(RichText::new(&sess.title).strong().color(p.text));
                if ui.button("Open Chat").clicked() {
                    open_chat_sid = Some(sid.clone());
                }
                if ui.button("+ Child").clicked() {
                    add_child_from = Some((sid.clone(), EdgeType::Tree));
                }
                if ui.button("+ Blocker").clicked() {
                    add_child_from = Some((sid.clone(), EdgeType::Dependency));
                }
                if sess.status == SessionStatus::Working {
                    if ui.button("Stop").clicked() {
                        stop_sid = Some(sid);
                    }
                } else if ui.button("Launch").clicked() {
                    launch_sid = Some(sid);
                }
            }
        }
    });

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
        app.delete_session(&sid);
    }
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
