use crate::app::{LoomApp, Tab};
use crate::theme::Palette;
use crate::widgets::{primary_button, secondary_button};
use eframe::egui::{self, CornerRadius, Pos2, RichText, Stroke};
use loom_core::models::SessionStatus;

pub fn render_topbar(app: &mut LoomApp, ui: &mut egui::Ui, p: &Palette) {
    let needs_you_count = app
        .sessions
        .iter()
        .filter(|s| s.status == SessionStatus::NeedsYou)
        .count();
    let next_count = app
        .sessions
        .iter()
        .filter(|s| {
            matches!(
                s.status,
                SessionStatus::NeedsYou | SessionStatus::Ready | SessionStatus::Failed
            )
        })
        .count();
    let chats_count = app
        .sessions
        .iter()
        .filter(|s| matches!(s.status, SessionStatus::Working | SessionStatus::NeedsYou))
        .count();
    let graph_count = app.sessions.len();

    ui.horizontal_centered(|ui| {
        // Brand mark + wordmark
        let (icon_rect, _) =
            ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::hover());
        paint_loom_mark(ui.painter(), icon_rect, p);
        ui.add_space(4.0);
        ui.label(RichText::new("Loom").size(16.0).strong().color(p.text));
        ui.add_space(12.0);
        ui.separator();
        ui.add_space(8.0);

        // Segmented tab navigation
        egui::Frame::NONE
            .fill(p.bg)
            .stroke(Stroke::new(1.0_f32, p.border_subtle))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(egui::Margin::symmetric(4, 3))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                nav_btn(
                    ui,
                    app,
                    Tab::Next,
                    "Next",
                    Some(next_count),
                    needs_you_count > 0,
                    p,
                );
                nav_btn(ui, app, Tab::Chats, "Chats", Some(chats_count), false, p);
                nav_btn(ui, app, Tab::Graph, "Graph", Some(graph_count), false, p);
                nav_btn(ui, app, Tab::Tracker, "Tracker", None, false, p);
            });

        // Right controls
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if primary_button(ui, "+ Session", p).clicked() {
                app.new_session.open = true;
            }

            if secondary_button(ui, "Hosts", p).clicked() {
                app.show_hosts_modal = !app.show_hosts_modal;
                if app.show_hosts_modal {
                    app.check_rex_hosts();
                }
            }

            let active_ticket_label = app
                .tickets
                .iter()
                .find(|t| Some(&t.id) == app.selected_ticket_id.as_ref())
                .map(|t| format!("{} · {}", t.external_key, t.title))
                .unwrap_or_else(|| "All Tickets".into());

            let ticket_w = (ui.available_width() - 180.0).clamp(160.0, 280.0);
            let mut changed_ticket = false;
            egui::ComboBox::from_id_salt("ticket_selector")
                .selected_text(RichText::new(active_ticket_label).size(12.5).color(p.text))
                .width(ticket_w)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_value(&mut app.selected_ticket_id, None, "All Tickets")
                        .changed()
                    {
                        changed_ticket = true;
                    }
                    ui.separator();
                    for t in &app.tickets {
                        let label = format!("{} · {}", t.external_key, t.title);
                        if ui
                            .selectable_value(
                                &mut app.selected_ticket_id,
                                Some(t.id.clone()),
                                label,
                            )
                            .changed()
                        {
                            changed_ticket = true;
                        }
                    }
                });
            if changed_ticket {
                app.reload();
            }

            let host_label = app
                .hosts
                .iter()
                .find(|h| h.id == app.selected_host_id)
                .map(|h| {
                    h.ssh_uri
                        .as_deref()
                        .map(|u| format!("SSH: {}", u.strip_prefix("ssh://").unwrap_or(u)))
                        .unwrap_or_else(|| "local".into())
                })
                .unwrap_or_else(|| "local".into());

            egui::ComboBox::from_id_salt("host_selector")
                .selected_text(RichText::new(host_label).size(12.5).color(p.text_secondary))
                .width(120.0)
                .show_ui(ui, |ui| {
                    for h in &app.hosts {
                        let lbl = h
                            .ssh_uri
                            .as_deref()
                            .map(|u| format!("SSH: {}", u.strip_prefix("ssh://").unwrap_or(u)))
                            .unwrap_or_else(|| h.name.clone());
                        ui.selectable_value(&mut app.selected_host_id, h.id.clone(), lbl);
                    }
                });
        });
    });
}

fn nav_btn(
    ui: &mut egui::Ui,
    app: &mut LoomApp,
    tab: Tab,
    label: &str,
    badge: Option<usize>,
    urgent: bool,
    p: &Palette,
) {
    let active = app.tab == tab;
    let fill = if active { p.elevated } else { egui::Color32::TRANSPARENT };
    let stroke = if active {
        Stroke::new(1.0_f32, p.border)
    } else {
        Stroke::NONE
    };
    let text_col = if active { p.text } else { p.text_muted };

    let mut job = egui::text::LayoutJob::default();
    job.append(
        label,
        0.0,
        egui::TextFormat {
            font_id: egui::FontId::proportional(12.5),
            color: text_col,
            ..Default::default()
        },
    );
    if let Some(n) = badge.filter(|&n| n > 0) {
        let badge_col = if urgent {
            p.needs_you
        } else if active {
            p.text_secondary
        } else {
            p.text_muted
        };
        job.append(
            &format!("  {n}"),
            0.0,
            egui::TextFormat {
                font_id: egui::FontId::proportional(11.5),
                color: badge_col,
                ..Default::default()
            },
        );
    }

    let btn = egui::Button::new(job)
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(6));
    if ui.add(btn).clicked() {
        app.tab = tab;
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
