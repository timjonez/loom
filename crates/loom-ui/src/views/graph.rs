use crate::app::{GraphNodeDrag, GraphSelection, LoomApp};
use crate::omarchy::mix_color;
use crate::theme::{Palette, status_color};
use crate::trackers;
use crate::widgets::{
    UNSEEN_IDLE_HINT, centered_column, danger_button, empty_state_card, paint_session_dot, pill_badge,
    primary_button, secondary_button, status_pill,
};
use eframe::egui::epaint::CubicBezierShape;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, FontId, Margin, PointerButton, Pos2, Rect,
    RichText, Sense, Shape, Stroke, Vec2,
};
use loom_core::layout::{self, GraphLayout, HUB_H, HUB_W, SAT_H, SAT_W};
use loom_core::models::{Session, SessionStatus, Workstream, WorkstreamLinkKind};
use std::collections::HashMap;

const MIN_ZOOM: f32 = 0.25;
const MAX_ZOOM: f32 = 2.0;
/// Screen distance within which a dragged session snaps into a column.
const SNAP_PX: f32 = 12.0;

#[derive(Default)]
struct Actions {
    select: Option<GraphSelection>,
    open_workstream: Option<(String, Option<String>)>,
    add_session: Option<String>,
    link: Option<(String, Option<String>)>,
    archive: Option<String>,
    launch: Option<String>,
    stop: Option<String>,
    delete: Option<String>,
}

pub fn render_graph(app: &mut LoomApp, ui: &mut egui::Ui, p: &Palette) {
    let workstreams = app.active_workstreams();
    if workstreams.is_empty() {
        let top_pad = ((ui.available_height() - 160.0) * 0.4).max(24.0);
        ui.add_space(top_pad);
        centered_column(ui, 440.0, |ui| {
            empty_state_card(
                ui,
                "No active workstreams",
                "Each active workstream appears here as a hub with its sessions around it.",
                p,
                |ui| {
                    if primary_button(ui, "+ New Workstream", p).clicked() {
                        app.open_new_workstream(None);
                    }
                },
            );
        });
        return;
    }

    let sessions = app.active_sessions();
    let g = layout::layout_with_positions(
        &workstreams,
        &sessions,
        &app.workstream_links,
        &app.graph_positions,
    );
    let workstream_by_id: HashMap<&str, &Workstream> =
        workstreams.iter().map(|u| (u.id.as_str(), u)).collect();
    let sess_by_id: HashMap<&str, &Session> =
        sessions.iter().map(|s| (s.id.as_str(), s)).collect();

    let (avail_rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
    if !app.graph_fitted {
        fit_graph_to_rect(app, &g, avail_rect);
        app.graph_fitted = true;
    }
    if (response.dragged_by(PointerButton::Primary) || response.dragged_by(PointerButton::Middle))
        && app.graph_node_drag.is_none()
        && app.graph_link_drag.is_none()
    {
        app.graph_pan += response.drag_delta();
    }
    let scroll_delta = ui.input(|i| i.smooth_scroll_delta.y);
    if response.hovered() && scroll_delta.abs() > 0.0 {
        let old_zoom = app.graph_zoom;
        let new_zoom = (old_zoom * (1.0 + scroll_delta * 0.0018)).clamp(MIN_ZOOM, MAX_ZOOM);
        if let Some(pointer) = ui.input(|i| i.pointer.hover_pos()) {
            let rel = pointer - avail_rect.min - app.graph_pan;
            app.graph_pan -= rel * (new_zoom / old_zoom - 1.0);
        }
        app.graph_zoom = new_zoom;
    }

    let mut actions = Actions::default();
    if response.clicked() {
        actions.select = Some(GraphSelection::None);
    }

    let painter = ui.painter_at(avail_rect);
    let zoom = app.graph_zoom;
    let origin = avail_rect.min + app.graph_pan;
    let to_screen = |pt: [f32; 2]| Pos2::new(origin.x + pt[0] * zoom, origin.y + pt[1] * zoom);

    paint_dot_grid(ui.ctx(), &painter, avail_rect, app.graph_pan, zoom, p);

    let hub_world_centers: HashMap<&str, [f32; 2]> = g
        .hubs
        .iter()
        .map(|h| (h.workstream_id.as_str(), h.center))
        .collect();
    let hub_centers: HashMap<&str, Pos2> = g
        .hubs
        .iter()
        .map(|h| (h.workstream_id.as_str(), to_screen(h.center)))
        .collect();
    let hub_half = Vec2::new(HUB_W, HUB_H) * 0.5 * zoom;
    let sat_half = Vec2::new(SAT_W, SAT_H) * 0.5 * zoom;

    // Connectors from each hub to its sessions.
    for &[a, b] in &g.connectors {
        painter.line_segment([to_screen(a), to_screen(b)], Stroke::new(1.0_f32, p.border));
    }

    // Workstream links: related = dashed, blocks = solid with arrowhead.
    for l in &g.links {
        let [p0, c1, c2, p3] = layout::link_route(l.from, l.to).map(to_screen);
        let curve = CubicBezierShape::from_points_stroke(
            [p0, c1, c2, p3],
            false,
            Color32::TRANSPARENT,
            Stroke::NONE,
        )
        .flatten(Some(0.5));
        match l.kind {
            WorkstreamLinkKind::Related => {
                painter.extend(Shape::dashed_line(
                    &curve,
                    Stroke::new(1.6_f32, p.text_muted),
                    8.0 * zoom,
                    6.0 * zoom,
                ));
            }
            WorkstreamLinkKind::Blocks => {
                let stroke = Stroke::new(2.2_f32, p.failed);
                painter.add(Shape::line(curve, stroke));
                arrowhead(&painter, c2, p3, 10.0 * zoom.max(0.6), p.failed);
            }
        }
    }

    // Satellites (sessions). Freely draggable; they snap into line with their
    // siblings' columns unless Alt is held.
    let shift_held = ui.input(|i| i.modifiers.shift);
    let alt_held = ui.input(|i| i.modifiers.alt);
    let primary_down = ui.input(|i| i.pointer.primary_down());
    let mut snap_guide: Option<(Pos2, Pos2)> = None;
    for sat in &g.satellites {
        let Some(sess) = sess_by_id.get(sat.session_id.as_str()) else {
            continue;
        };
        let rect = Rect::from_center_size(to_screen(sat.center), sat_half * 2.0);
        let dragging_this = app.graph_node_drag == Some(GraphNodeDrag::Session(sess.id.clone()));
        if !avail_rect.intersects(rect) && !dragging_this {
            continue;
        }
        let resp = ui.interact(
            rect,
            egui::Id::unique(("graph_sat", &sess.id)),
            Sense::click_and_drag(),
        );
        let hc_world = hub_world_centers
            .get(sess.workstream_id.as_str())
            .copied()
            .unwrap_or(sat.center);
        if resp.drag_started_by(PointerButton::Primary) {
            app.graph_node_drag = Some(GraphNodeDrag::Session(sess.id.clone()));
            app.graph_drag_raw = Some([sat.center[0] - hc_world[0], sat.center[1] - hc_world[1]]);
        }
        let dragging_this = app.graph_node_drag == Some(GraphNodeDrag::Session(sess.id.clone()));
        if dragging_this
            && resp.dragged_by(PointerButton::Primary)
            && let Some(raw) = app.graph_drag_raw.as_mut()
        {
            let delta = resp.drag_delta() / zoom;
            raw[0] += delta.x;
            raw[1] += delta.y;
            let raw = *raw;
            let siblings: Vec<layout::Sibling> = g
                .satellites
                .iter()
                .filter(|o| o.workstream_id == sess.workstream_id && o.session_id != sess.id)
                .map(|o| layout::Sibling {
                    offset: [o.center[0] - hc_world[0], o.center[1] - hc_world[1]],
                    pinned: app.graph_positions.satellites.contains_key(&o.session_id),
                })
                .collect();
            let snap = if alt_held {
                layout::Snap { offset: raw, guide: None }
            } else {
                layout::snap_satellite(raw, &siblings, SNAP_PX / zoom)
            };
            snap_guide = snap.guide.map(|(a, b)| {
                let at = |o: [f32; 2]| to_screen([hc_world[0] + o[0], hc_world[1] + o[1]]);
                (at(a), at(b))
            });
            app.graph_positions.satellites.insert(sess.id.clone(), snap.offset);
            if delta != Vec2::ZERO {
                ui.ctx().request_repaint();
            }
        }
        if dragging_this && (resp.drag_stopped() || !primary_down) {
            app.save_satellite_offset(&sess.id);
            app.graph_node_drag = None;
            app.graph_drag_raw = None;
        }
        if dragging_this {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        } else if resp.hovered() && app.graph_link_drag.is_none() {
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
        }
        if resp.clicked() {
            actions.open_workstream = Some((sess.workstream_id.clone(), Some(sess.id.clone())));
        }
        let unseen = app.is_unseen_idle(&sess.id);
        let has_question = app.has_pending_question(&sess.id);
        let resp = match (has_question, unseen) {
            (true, true) => resp.on_hover_text(format!(
                "This session's agent is waiting on your answer\n{UNSEEN_IDLE_HINT}"
            )),
            (true, false) => resp.on_hover_text("This session's agent is waiting on your answer"),
            (false, true) => resp.on_hover_text(UNSEEN_IDLE_HINT),
            (false, false) => resp,
        };
        resp.context_menu(|ui| session_menu(ui, sess, &mut actions));
        let selected = app.graph_selection == GraphSelection::Session(sess.id.clone());
        paint_satellite(
            &painter,
            rect,
            sess,
            selected || dragging_this,
            resp.hovered(),
            unseen,
            has_question,
            zoom,
            p,
        );
    }

    if let Some((a, b)) = snap_guide {
        painter.extend(Shape::dashed_line(
            &[a, b],
            Stroke::new(1.5_f32, p.accent),
            5.0,
            4.0,
        ));
    }

    // Hubs (workstreams). Dragging moves the workstream (and its sessions);
    // Shift+drag links to another workstream.
    let mut hub_rects: Vec<(String, Rect)> = Vec::with_capacity(g.hubs.len());
    for hub in &g.hubs {
        let Some(workstream) = workstream_by_id.get(hub.workstream_id.as_str()) else {
            continue;
        };
        let rect = Rect::from_center_size(to_screen(hub.center), hub_half * 2.0);
        hub_rects.push((workstream.id.clone(), rect));
        let dragging_this =
            app.graph_node_drag == Some(GraphNodeDrag::Workstream(workstream.id.clone()));
        if !avail_rect.intersects(rect) && !dragging_this {
            continue;
        }
        let resp = ui.interact(
            rect,
            egui::Id::unique(("graph_hub", &workstream.id)),
            Sense::click_and_drag(),
        );
        if resp.drag_started_by(PointerButton::Primary) {
            if shift_held {
                app.graph_link_drag = Some(workstream.id.clone());
            } else {
                app.graph_node_drag = Some(GraphNodeDrag::Workstream(workstream.id.clone()));
            }
        }
        let dragging_this =
            app.graph_node_drag == Some(GraphNodeDrag::Workstream(workstream.id.clone()));
        if dragging_this && resp.dragged_by(PointerButton::Primary) {
            let delta = resp.drag_delta() / zoom;
            if delta != Vec2::ZERO {
                let entry = app
                    .graph_positions
                    .hubs
                    .entry(workstream.id.clone())
                    .or_insert(hub.center);
                entry[0] += delta.x;
                entry[1] += delta.y;
                ui.ctx().request_repaint();
            }
        }
        if dragging_this && (resp.drag_stopped() || !primary_down) {
            app.save_hub_position(&workstream.id);
            app.graph_node_drag = None;
        }
        if app.graph_link_drag.is_some() {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        } else if dragging_this {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        } else if resp.hovered() {
            ui.ctx().set_cursor_icon(if shift_held {
                CursorIcon::Crosshair
            } else {
                CursorIcon::Grab
            });
        }
        if resp.clicked() {
            actions.open_workstream = Some((workstream.id.clone(), None));
        }
        resp.context_menu(|ui| workstream_menu(ui, workstream, &mut actions));
        let selected = app.graph_selection == GraphSelection::Workstream(workstream.id.clone());
        paint_hub(
            app,
            &painter,
            rect,
            workstream,
            &sessions,
            selected || dragging_this,
            resp.hovered(),
            zoom,
            p,
        );
    }

    if !primary_down
        && let Some(drag) = app.graph_node_drag.take()
    {
        app.graph_drag_raw = None;
        match drag {
            GraphNodeDrag::Workstream(wid) => app.save_hub_position(&wid),
            GraphNodeDrag::Session(sid) => app.save_satellite_offset(&sid),
        }
    }

    if let Some(from) = app.graph_link_drag.clone() {
        let pointer = ui.input(|i| i.pointer.interact_pos());
        let still_down = ui.input(|i| i.pointer.primary_down());
        let target = pointer.and_then(|pt| {
            hub_rects
                .iter()
                .find(|(id, r)| *id != from && r.contains(pt))
                .map(|(id, _)| id.clone())
        });
        if still_down {
            if let (Some(&start), Some(pt)) = (hub_centers.get(from.as_str()), pointer) {
                let end = target
                    .as_ref()
                    .and_then(|t| hub_centers.get(t.as_str()).copied())
                    .unwrap_or(pt);
                painter.extend(Shape::dashed_line(
                    &[rect_edge(start, end, hub_half), end],
                    Stroke::new(2.0_f32, p.accent),
                    6.0,
                    4.0,
                ));
            }
        } else {
            app.graph_link_drag = None;
            if let Some(t) = target {
                actions.link = Some((from, Some(t)));
            }
        }
    }

    render_hud(app, ui, avail_rect, &g, p);
    render_inspector(app, ui, avail_rect, &sessions, p, &mut actions);
    apply_actions(app, actions);
}

fn apply_actions(app: &mut LoomApp, a: Actions) {
    if let Some(sel) = a.select {
        if let GraphSelection::Session(sid) = &sel {
            app.select_session(sid);
        }
        app.graph_selection = sel;
    }
    if let Some((uid, sid)) = a.open_workstream {
        app.open_workstream(&uid, sid.as_deref());
    }
    if let Some(uid) = a.add_session {
        app.open_add_session(&uid);
    }
    if let Some((uid, target)) = a.link {
        app.open_link_form(&uid, target);
    }
    if let Some(uid) = a.archive {
        app.open_archive(&uid);
    }
    if let Some(sid) = a.launch {
        app.launch_session(&sid);
    }
    if let Some(sid) = a.stop {
        app.stop_session(&sid);
    }
    if let Some(sid) = a.delete {
        app.pending_delete_session_id = Some(sid);
    }
}

fn workstream_menu(ui: &mut egui::Ui, workstream: &Workstream, a: &mut Actions) {
    if ui.button("Open Workstream").clicked() {
        a.open_workstream = Some((workstream.id.clone(), None));
        ui.close();
    }
    if ui.button("+ Add Session").clicked() {
        a.add_session = Some(workstream.id.clone());
        ui.close();
    }
    if ui.button("Link to Workstream…").clicked() {
        a.link = Some((workstream.id.clone(), None));
        ui.close();
    }
    ui.separator();
    if ui.button("Archive…").clicked() {
        a.archive = Some(workstream.id.clone());
        ui.close();
    }
}

fn is_running(s: &Session) -> bool {
    s.status.is_running()
}

fn session_menu(ui: &mut egui::Ui, sess: &Session, a: &mut Actions) {
    if ui.button("Open in Workstream").clicked() {
        a.open_workstream = Some((sess.workstream_id.clone(), Some(sess.id.clone())));
        ui.close();
    }
    if is_running(sess) {
        if ui.button("Stop Session").clicked() {
            a.stop = Some(sess.id.clone());
            ui.close();
        }
    } else {
        if ui.button("Launch Session").clicked() {
            a.launch = Some(sess.id.clone());
            ui.close();
        }
        ui.separator();
        if ui.button("Delete Session…").clicked() {
            a.delete = Some(sess.id.clone());
            ui.close();
        }
    }
}

#[derive(Clone)]
struct DotGridTile {
    step_px: usize,
    texture: egui::TextureHandle,
}

fn paint_dot_grid(
    ctx: &egui::Context,
    painter: &egui::Painter,
    rect: Rect,
    pan: Vec2,
    zoom: f32,
    p: &Palette,
) {
    let step = 24.0 * zoom;
    if step < 8.0 {
        return;
    }
    let step_px = (step.round() as usize).clamp(8, 64);
    let cache_id = egui::Id::NULL.with("loom_graph_dot_grid_tile");

    let cached = ctx.memory(|m| {
        m.data
            .get_temp::<DotGridTile>(cache_id)
            .filter(|tile| tile.step_px == step_px)
            .map(|tile| tile.texture)
    });
    let texture = match cached {
        Some(tex) => tex,
        None => {
            let mut pixels = vec![Color32::TRANSPARENT; step_px * step_px];
            // A 2x2 dot (or 1x1 when zoomed far out) centered at the tile origin.
            let dot_size = if step_px >= 16 { 2 } else { 1 };
            for dy in 0..dot_size {
                for dx in 0..dot_size {
                    pixels[dy * step_px + dx] = Color32::WHITE;
                }
            }
            let image = egui::ColorImage::new([step_px, step_px], pixels);
            let options = egui::TextureOptions {
                magnification: egui::TextureFilter::Nearest,
                minification: egui::TextureFilter::Nearest,
                wrap_mode: egui::TextureWrapMode::Repeat,
                mipmap_mode: None,
            };
            let texture = ctx.load_texture(format!("loom_dot_grid_{step_px}"), image, options);
            ctx.memory_mut(|m| {
                m.data.insert_temp(
                    cache_id,
                    DotGridTile {
                        step_px,
                        texture: texture.clone(),
                    },
                );
            });
            texture
        }
    };

    let u0 = -pan.x / step;
    let v0 = -pan.y / step;
    let u1 = (rect.width() - pan.x) / step;
    let v1 = (rect.height() - pan.y) / step;

    let mut mesh = egui::Mesh::with_texture(texture.id());
    mesh.add_rect_with_uv(
        rect,
        Rect::from_min_max(Pos2::new(u0, v0), Pos2::new(u1, v1)),
        p.dot_grid,
    );
    painter.add(Shape::mesh(mesh));
}

/// Point where the ray from `center` toward `toward` exits a box of `half` size.
fn rect_edge(center: Pos2, toward: Pos2, half: Vec2) -> Pos2 {
    let d = toward - center;
    if d.length_sq() < 1e-6 {
        return center;
    }
    let tx = if d.x.abs() > 1e-6 { half.x / d.x.abs() } else { f32::INFINITY };
    let ty = if d.y.abs() > 1e-6 { half.y / d.y.abs() } else { f32::INFINITY };
    center + d * tx.min(ty).min(1.0)
}

fn arrowhead(painter: &egui::Painter, from: Pos2, tip: Pos2, size: f32, color: Color32) {
    let dir = (tip - from).normalized();
    if !dir.x.is_finite() {
        return;
    }
    let perp = Vec2::new(-dir.y, dir.x);
    let base = tip - dir * size;
    painter.add(Shape::convex_polygon(
        vec![tip, base + perp * size * 0.55, base - perp * size * 0.55],
        color,
        Stroke::NONE,
    ));
}

/// Single-line text clipped to `max_w` with a trailing ellipsis.
fn text_elided(
    painter: &egui::Painter,
    pos: Pos2,
    anchor: Align2,
    text: impl Into<String>,
    font: FontId,
    color: Color32,
    max_w: f32,
) {
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font, color);
    job.wrap = egui::text::TextWrapping {
        max_width: max_w.max(1.0),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    let galley = painter.layout_job(job);
    let rect = anchor.anchor_size(pos, galley.size());
    painter.galley(rect.min, galley, color);
}

#[allow(clippy::too_many_arguments)]
fn paint_satellite(
    painter: &egui::Painter,
    rect: Rect,
    sess: &Session,
    selected: bool,
    hovered: bool,
    unseen: bool,
    has_question: bool,
    zoom: f32,
    p: &Palette,
) {
    let status_col = status_color(sess.status, p);
    let base_fill = if selected || hovered { p.card_hover } else { p.card };
    let fill_tint = match (p.is_light, selected || hovered) {
        (true, true) => 0.16,
        (true, false) => 0.10,
        (false, true) => 0.22,
        (false, false) => 0.15,
    };
    let fill = mix_color(base_fill, status_col, fill_tint);
    let border = if selected {
        Stroke::new(1.8_f32, p.accent)
    } else if has_question || sess.status == SessionStatus::NeedsYou {
        Stroke::new(1.5_f32, p.needs_you)
    } else if hovered {
        Stroke::new(1.4_f32, mix_color(p.border, status_col, 0.85))
    } else {
        Stroke::new(1.2_f32, mix_color(p.border, status_col, 0.60))
    };
    painter.rect(
        rect,
        CornerRadius::same((8.0 * zoom) as u8),
        fill,
        border,
        egui::StrokeKind::Inside,
    );
    painter.rect_filled(
        Rect::from_min_max(
            Pos2::new(rect.left() + 1.5, rect.top() + 6.0 * zoom),
            Pos2::new(rect.left() + 4.8 * zoom, rect.bottom() - 6.0 * zoom),
        ),
        CornerRadius::same(2),
        status_col,
    );
    if zoom < 0.4 {
        return;
    }
    let clip = painter.with_clip_rect(rect.shrink(4.0));
    let x = rect.left() + 12.0 * zoom;
    let dot_r = 3.5 * zoom;
    let dot_center = Pos2::new(x + dot_r, rect.top() + 14.5 * zoom);
    paint_session_dot(&clip, dot_center, dot_r, status_col, unseen);
    let title_x = x + dot_r * 2.0 + 6.0 * zoom;
    let max_w = rect.right() - title_x - 8.0 * zoom;
    text_elided(
        &clip,
        Pos2::new(title_x, rect.top() + 8.0 * zoom),
        Align2::LEFT_TOP,
        &sess.title,
        FontId::proportional(12.0 * zoom),
        p.text,
        max_w,
    );
    let status_max_w = if has_question {
        let galley = clip.layout_no_wrap(
            "Question".into(),
            FontId::proportional(9.5 * zoom),
            p.needs_you,
        );
        let pad_x = 6.0 * zoom;
        let pad_y = 1.5 * zoom;
        let pill_size = Vec2::new(galley.size().x + pad_x * 2.0, galley.size().y + pad_y * 2.0);
        let pill_rect = Rect::from_min_size(
            Pos2::new(
                rect.right() - 8.0 * zoom - pill_size.x,
                rect.top() + 28.0 * zoom + (12.0 * zoom - pill_size.y) * 0.5,
            ),
            pill_size,
        );
        clip.rect_filled(
            pill_rect,
            CornerRadius::same((pill_size.y * 0.5) as u8),
            p.needs_you_soft,
        );
        clip.galley(
            pill_rect.center() - galley.size() * 0.5,
            galley,
            Color32::PLACEHOLDER,
        );
        (max_w - pill_size.x - 6.0 * zoom).max(0.0)
    } else {
        max_w
    };
    text_elided(
        &clip,
        Pos2::new(title_x, rect.top() + 28.0 * zoom),
        Align2::LEFT_TOP,
        sess.status.display_label(),
        FontId::proportional(10.5 * zoom),
        status_col,
        status_max_w,
    );
}

#[allow(clippy::too_many_arguments)]
fn paint_hub(
    app: &LoomApp,
    painter: &egui::Painter,
    rect: Rect,
    workstream: &Workstream,
    sessions: &[Session],
    selected: bool,
    hovered: bool,
    zoom: f32,
    p: &Palette,
) {
    let ticket = app.ticket_for_workstream(workstream);
    let own: Vec<&Session> = sessions.iter().filter(|s| s.workstream_id == workstream.id).collect();
    let needs_you = own
        .iter()
        .filter(|s| s.status == SessionStatus::NeedsYou || app.has_pending_question(&s.id))
        .count();
    let blocked = !app.blocked_by(&workstream.id).is_empty();

    let fill = if selected || hovered { p.card_hover } else { p.elevated };
    let border = if selected {
        Stroke::new(2.0_f32, p.accent)
    } else if needs_you > 0 {
        Stroke::new(1.6_f32, p.needs_you)
    } else {
        Stroke::new(1.2_f32, p.border_active.gamma_multiply(0.5))
    };
    if selected {
        painter.rect_stroke(
            rect.expand(3.0 * zoom),
            CornerRadius::same((14.0 * zoom) as u8),
            Stroke::new(2.0_f32, p.accent_soft),
            egui::StrokeKind::Outside,
        );
    }
    painter.rect(
        rect,
        CornerRadius::same((12.0 * zoom) as u8),
        fill,
        border,
        egui::StrokeKind::Inside,
    );
    if zoom < 0.35 {
        return;
    }

    let clip = painter.with_clip_rect(rect.shrink(4.0));
    let x = rect.left() + 14.0 * zoom;
    let (kind_label, kind_col) = match ticket {
        Some(t) => (
            format!(
                "{} {}",
                trackers::registry().name(&t.provider).to_uppercase(),
                t.external_key
            ),
            trackers::provider_colors(&t.provider, p).0,
        ),
        None => ("ONE-OFF".to_string(), p.ready),
    };
    let max_w = rect.right() - x - 12.0 * zoom;
    text_elided(
        &clip,
        Pos2::new(x, rect.top() + 10.0 * zoom),
        Align2::LEFT_TOP,
        kind_label,
        FontId::proportional(10.5 * zoom),
        kind_col,
        max_w * 0.55,
    );
    let badge = if needs_you > 0 {
        Some((format!("{needs_you} needs you"), p.needs_you))
    } else if blocked {
        Some(("Blocked".to_string(), p.failed))
    } else {
        None
    };
    if let Some((text, col)) = badge {
        text_elided(
            &clip,
            Pos2::new(rect.right() - 12.0 * zoom, rect.top() + 10.0 * zoom),
            Align2::RIGHT_TOP,
            text,
            FontId::proportional(10.5 * zoom),
            col,
            max_w * 0.42,
        );
    }
    text_elided(
        &clip,
        Pos2::new(x, rect.top() + 30.0 * zoom),
        Align2::LEFT_TOP,
        &workstream.title,
        FontId::proportional(14.5 * zoom),
        p.text,
        max_w,
    );
    text_elided(
        &clip,
        Pos2::new(x, rect.top() + 56.0 * zoom),
        Align2::LEFT_TOP,
        format!(
            "{} session{} · {}",
            own.len(),
            if own.len() == 1 { "" } else { "s" },
            app.host_label(&workstream.default_host_id)
        ),
        FontId::proportional(11.0 * zoom),
        p.text_muted,
        max_w,
    );
}

fn render_hud(app: &mut LoomApp, ui: &mut egui::Ui, avail_rect: Rect, g: &GraphLayout, p: &Palette) {
    let hud_w = 600.0_f32.min((avail_rect.width() - 32.0).max(200.0));
    let hud_rect = Rect::from_min_size(
        Pos2::new(avail_rect.left() + 16.0, avail_rect.bottom() - 48.0),
        Vec2::new(hud_w, 34.0),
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
                    fit_graph_to_rect(app, g, avail_rect);
                }
                if !app.graph_positions.is_empty()
                    && ui
                        .small_button("Reset")
                        .on_hover_text("Reset custom node positions to auto-layout")
                        .clicked()
                {
                    app.reset_graph_positions();
                }
                ui.separator();
                if ui.small_button("-").clicked() {
                    app.graph_zoom = (app.graph_zoom - 0.15).clamp(MIN_ZOOM, MAX_ZOOM);
                }
                ui.label(
                    RichText::new(format!("{:.0}%", app.graph_zoom * 100.0))
                        .size(11.5)
                        .color(p.text_secondary),
                );
                if ui.small_button("+").clicked() {
                    app.graph_zoom = (app.graph_zoom + 0.15).clamp(MIN_ZOOM, MAX_ZOOM);
                }
                ui.separator();
                ui.label(
                    RichText::new("Drag to arrange · Alt to skip snapping · Shift+drag workstream to link")
                        .size(11.0)
                        .color(p.text_muted),
                );
            });
        });
}

fn render_inspector(
    app: &mut LoomApp,
    ui: &mut egui::Ui,
    avail_rect: Rect,
    sessions: &[Session],
    p: &Palette,
    a: &mut Actions,
) {
    let card_w = 300.0_f32.min(avail_rect.width() - 32.0);
    if card_w < 200.0 {
        return;
    }
    let content = match &app.graph_selection {
        GraphSelection::None => return,
        GraphSelection::Workstream(uid) => match app.workstream(uid).cloned() {
            Some(u) => Ok(u),
            None => return,
        },
        GraphSelection::Session(sid) => match sessions.iter().find(|s| &s.id == sid).cloned() {
            Some(s) => Err(s),
            None => return,
        },
    };
    let insp_rect = Rect::from_min_size(
        Pos2::new(avail_rect.right() - card_w - 16.0, avail_rect.top() + 16.0),
        Vec2::new(card_w, (avail_rect.height() - 32.0).min(400.0)),
    );
    let mut insp_ui = ui.new_child(egui::UiBuilder::new().max_rect(insp_rect));
    egui::Frame::NONE
        .fill(p.surface)
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(14))
        .show(&mut insp_ui, |ui| {
            ui.set_width(ui.available_width());
            match content {
                Ok(workstream) => workstream_inspector(app, ui, &workstream, sessions, p, a),
                Err(sess) => session_inspector(app, ui, &sess, p, a),
            }
        });
}

fn close_button(ui: &mut egui::Ui, a: &mut Actions) {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if ui.small_button("×").on_hover_text("Deselect").clicked() {
            a.select = Some(GraphSelection::None);
        }
    });
}

fn workstream_inspector(
    app: &LoomApp,
    ui: &mut egui::Ui,
    workstream: &Workstream,
    sessions: &[Session],
    p: &Palette,
    a: &mut Actions,
) {
    let ticket = app.ticket_for_workstream(workstream);
    ui.horizontal(|ui| {
        crate::views::board::provider_badge(ui, ticket, p);
        if let Some(t) = ticket {
            pill_badge(ui, &t.status, p.finished, p.finished_soft);
        }
        close_button(ui, a);
    });
    ui.add_space(6.0);
    ui.label(RichText::new(app.workstream_label(workstream)).size(14.5).strong().color(p.text));
    ui.add_space(6.0);
    let own: Vec<&Session> = sessions.iter().filter(|s| s.workstream_id == workstream.id).collect();
    egui::Grid::new("insp_workstream_meta")
        .num_columns(2)
        .spacing([10.0, 4.0])
        .show(ui, |ui| {
            meta_row(ui, "Host", &app.host_label(&workstream.default_host_id), p);
            meta_row(ui, "Directory", &workstream.default_cwd, p);
            meta_row(ui, "Sessions", &own.len().to_string(), p);
        });
    for b in app.blocked_by(&workstream.id) {
        ui.add_space(4.0);
        pill_badge(ui, &format!("Blocked by {}", app.workstream_label(&b)), p.failed, p.failed_soft);
    }
    ui.add_space(10.0);
    ui.separator();
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if primary_button(ui, "Open", p).clicked() {
            a.open_workstream = Some((workstream.id.clone(), None));
        }
        if secondary_button(ui, "+ Session", p).clicked() {
            a.add_session = Some(workstream.id.clone());
        }
        if secondary_button(ui, "Link…", p).clicked() {
            a.link = Some((workstream.id.clone(), None));
        }
    });
    ui.add_space(6.0);
    if danger_button(ui, "Archive…", p).clicked() {
        a.archive = Some(workstream.id.clone());
    }
}

fn session_inspector(app: &LoomApp, ui: &mut egui::Ui, sess: &Session, p: &Palette, a: &mut Actions) {
    ui.horizontal(|ui| {
        status_pill(ui, sess.status, None, p);
        close_button(ui, a);
    });
    ui.add_space(6.0);
    ui.label(RichText::new(&sess.title).size(14.5).strong().color(p.text));
    if let Some(u) = app.workstream(&sess.workstream_id) {
        ui.label(RichText::new(app.workstream_label(u)).size(11.5).color(p.text_muted));
    }
    ui.add_space(6.0);
    let host = app
        .host(&sess.host_id)
        .map(|h| h.ssh_uri.clone().unwrap_or_else(|| h.name.clone()))
        .unwrap_or_else(|| "local".into());
    egui::Grid::new("insp_sess_meta")
        .num_columns(2)
        .spacing([10.0, 4.0])
        .show(ui, |ui| {
            meta_row(ui, "Host", &host, p);
            meta_row(ui, "CWD", &sess.cwd, p);
            if let Some(wt) = &sess.worktree_path {
                meta_row(ui, "Worktree", wt, p);
            }
        });
    ui.add_space(10.0);
    ui.separator();
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if primary_button(ui, "Open Terminal", p).clicked() {
            a.open_workstream = Some((sess.workstream_id.clone(), Some(sess.id.clone())));
        }
        if is_running(sess) {
            if secondary_button(ui, "Stop", p).clicked() {
                a.stop = Some(sess.id.clone());
            }
        } else {
            if secondary_button(ui, "Launch", p).clicked() {
                a.launch = Some(sess.id.clone());
            }
            if danger_button(ui, "Delete", p).clicked() {
                a.delete = Some(sess.id.clone());
            }
        }
    });
}

fn meta_row(ui: &mut egui::Ui, key: &str, val: &str, p: &Palette) {
    ui.label(RichText::new(key).size(11.5).color(p.text_muted));
    ui.add(egui::Label::new(RichText::new(val).size(11.5).color(p.text_secondary)).truncate());
    ui.end_row();
}

fn fit_graph_to_rect(app: &mut LoomApp, g: &GraphLayout, avail_rect: Rect) {
    let mut min = Pos2::new(f32::MAX, f32::MAX);
    let mut max = Pos2::new(f32::MIN, f32::MIN);
    let mut grow = |c: [f32; 2], w: f32, h: f32| {
        min.x = min.x.min(c[0] - w * 0.5);
        min.y = min.y.min(c[1] - h * 0.5);
        max.x = max.x.max(c[0] + w * 0.5);
        max.y = max.y.max(c[1] + h * 0.5);
    };
    for h in &g.hubs {
        grow(h.center, HUB_W, HUB_H);
    }
    for s in &g.satellites {
        grow(s.center, SAT_W, SAT_H);
    }
    if min.x > max.x {
        return;
    }
    let gw = (max.x - min.x).max(1.0);
    let gh = (max.y - min.y).max(1.0);
    let pad = 48.0;
    let zx = (avail_rect.width() - pad * 2.0) / gw;
    let zy = (avail_rect.height() - pad * 2.0) / gh;
    let zoom = zx.min(zy).clamp(MIN_ZOOM, 1.25);
    app.graph_zoom = zoom;
    app.graph_pan = Vec2::new(
        (avail_rect.width() - gw * zoom) * 0.5 - min.x * zoom,
        (avail_rect.height() - gh * zoom) * 0.5 - min.y * zoom,
    );
}
