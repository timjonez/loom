use crate::app::{LoomApp, Tab};
use crate::theme::Palette;
use eframe::egui::{self, RichText, Stroke};
use loom_core::models::SessionStatus;

pub fn render_topbar(app: &mut LoomApp, ui: &mut egui::Ui, p: &Palette) {
    let next_count = app
        .sessions
        .iter()
        .filter(|s| matches!(s.status, SessionStatus::NeedsYou | SessionStatus::Ready))
        .count();
    let chats_count = app
        .sessions
        .iter()
        .filter(|s| matches!(s.status, SessionStatus::Working | SessionStatus::NeedsYou))
        .count();
    let graph_count = app.sessions.len();

    ui.horizontal_centered(|ui| {
        let title = match app.tab {
            Tab::Next => "Next",
            Tab::Chats => "Chats",
            Tab::Graph => "Graph",
            Tab::Tracker => "Tracker",
        };
        ui.label(RichText::new(title).size(18.0).strong().color(p.text));
        ui.add_space(20.0);

        nav_btn(ui, app, Tab::Next, "Next", Some(next_count), p);
        nav_btn(ui, app, Tab::Chats, "Chats", Some(chats_count), p);
        nav_btn(ui, app, Tab::Graph, "Graph", Some(graph_count), p);
        nav_btn(ui, app, Tab::Tracker, "Tracker", None, p);

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add(
                    egui::Button::new(RichText::new("+ Session").color(p.bg))
                        .fill(p.accent)
                        .corner_radius(6.0),
                )
                .clicked()
            {
                app.new_session.open = true;
            }

            if ui.button("Hosts").clicked() {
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

            let mut changed_ticket = false;
            egui::ComboBox::from_id_salt("ticket_selector")
                .selected_text(RichText::new(active_ticket_label).color(p.text))
                .width(300.0)
                .show_ui(ui, |ui| {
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
                        .unwrap_or_else(|| "Host: local".into())
                })
                .unwrap_or_else(|| "Host: local".into());

            egui::ComboBox::from_id_salt("host_selector")
                .selected_text(RichText::new(host_label).color(p.text_muted))
                .width(150.0)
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

    let rect = ui.max_rect();
    ui.painter().line_segment(
        [
            egui::pos2(rect.left() - 16.0, rect.bottom() + 8.0),
            egui::pos2(rect.right() + 16.0, rect.bottom() + 8.0),
        ],
        Stroke::new(1.0_f32, p.border),
    );
}

fn nav_btn(
    ui: &mut egui::Ui,
    app: &mut LoomApp,
    tab: Tab,
    label: &str,
    badge: Option<usize>,
    p: &Palette,
) {
    let active = app.tab == tab;
    let fill = if active { p.accent_soft } else { p.surface };
    let stroke = Stroke::new(1.0_f32, if active { p.accent } else { p.border });
    let text = match badge {
        Some(n) => format!("{n}  {label}"),
        None => label.to_string(),
    };
    let btn = egui::Button::new(RichText::new(text).color(if active { p.text } else { p.text_muted }))
        .fill(fill)
        .stroke(stroke)
        .corner_radius(14.0);
    if ui.add(btn).clicked() {
        app.tab = tab;
    }
}
