//! Settings → Loom Servers: pair and manage remote `loomd` servers connected
//! alongside the local machine.

use crate::app::LoomApp;
use crate::theme::Palette;
use crate::widgets::{
    danger_button, pill_badge, primary_button, secondary_button, settings_section, text_input,
};
use eframe::egui::{self, CornerRadius, Margin, RichText, Stroke};
use loom_client::ConnectionState;

pub fn render_servers_section(app: &mut LoomApp, ui: &mut egui::Ui, p: &Palette) {
    let mut trigger_pair = false;
    let mut remove_id: Option<String> = None;
    let mut assign_profile: Option<(String, String)> = None;
    let profiles = app.profiles.clone();

    settings_section(
        ui,
        "Loom Servers",
        "Connect this desktop to other machines running `loomd`. Their workstreams, sessions, Inbox questions, and terminals merge into one unified Board, Inbox, and Graph (~/.config/loom/servers.json).",
        p,
        |ui| {
            let remote_count = app.servers_cfg.remote.len();
            let connected = app
                .server_statuses
                .iter()
                .filter(|s| !s.is_local && matches!(s.state, ConnectionState::Connected(_)))
                .count();
            if remote_count == 0 {
                pill_badge(ui, "Local only", p.text_muted, p.elevated);
            } else if connected == remote_count {
                pill_badge(
                    ui,
                    &format!("{connected} remote connected"),
                    p.finished,
                    p.finished_soft,
                );
            } else {
                pill_badge(
                    ui,
                    &format!("{connected}/{remote_count} remote connected"),
                    p.accent,
                    p.accent_soft,
                );
            }
        },
        |ui| {
            // Pair a new remote loomd via `loom://pair?...` URI.
            ui.label(
                RichText::new("Pair a remote machine")
                    .size(13.0)
                    .strong()
                    .color(p.text),
            );
            ui.label(
                RichText::new(
                    "Run `loom remote pair` on the other machine and paste its `loom://pair?...` URI below.",
                )
                .size(11.5)
                .color(p.text_muted),
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let input_w = (ui.available_width() - 120.0).max(200.0);
                let resp = text_input(
                    ui,
                    &mut app.add_server_uri,
                    "loom://pair?h=100.64.0.5&p=7520&fp=...&c=ABCD-2345&n=box",
                    input_w,
                    false,
                    p,
                );
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    trigger_pair = true;
                }
                ui.add_enabled_ui(!app.add_server_busy && !app.add_server_uri.trim().is_empty(), |ui| {
                    let label = if app.add_server_busy { "Pairing…" } else { "Pair Server" };
                    if primary_button(ui, label, p).clicked() {
                        trigger_pair = true;
                    }
                });
            });

            if let Some(err) = &app.add_server_error {
                ui.add_space(6.0);
                ui.label(RichText::new(err).size(12.0).color(p.failed));
            }

            if !app.servers_cfg.remote.is_empty() {
                ui.add_space(12.0);
                let entries = app.servers_cfg.remote.clone();
                for entry in &entries {
                    let status = app.server_statuses.iter().find(|s| s.key == entry.id);
                    let pending_remove =
                        app.pending_remove_server_id.as_deref() == Some(entry.id.as_str());

                    egui::Frame::NONE
                        .fill(p.card)
                        .stroke(Stroke::new(1.0_f32, p.border_subtle))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(&entry.name)
                                                .size(13.5)
                                                .strong()
                                                .color(p.text),
                                        );
                                        match status.map(|s| &s.state) {
                                            Some(ConnectionState::Connected(info)) => {
                                                pill_badge(
                                                    ui,
                                                    &format!("connected · v{}", info.loom_version),
                                                    p.finished,
                                                    p.finished_soft,
                                                );
                                            }
                                            Some(ConnectionState::Connecting) => {
                                                pill_badge(ui, "connecting", p.accent, p.accent_soft);
                                            }
                                            Some(ConnectionState::Reconnecting { .. }) => {
                                                pill_badge(
                                                    ui,
                                                    "reconnecting",
                                                    p.needs_you,
                                                    p.needs_you_soft,
                                                );
                                            }
                                            Some(ConnectionState::AuthFailed { .. }) => {
                                                pill_badge(ui, "auth failed", p.failed, p.failed_soft);
                                            }
                                            None => {
                                                pill_badge(ui, "disabled", p.text_muted, p.elevated);
                                            }
                                        }
                                    });
                                    ui.label(
                                        RichText::new(&entry.address)
                                            .size(11.5)
                                            .color(p.text_muted),
                                    );
                                    if let Some(ConnectionState::Reconnecting { last_error } | ConnectionState::AuthFailed { error: last_error }) =
                                        status.map(|s| &s.state)
                                    {
                                        ui.label(
                                            RichText::new(last_error)
                                                .size(11.0)
                                                .color(p.failed),
                                        );
                                    }
                                });

                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if pending_remove {
                                            if danger_button(ui, "Confirm Remove", p).clicked() {
                                                remove_id = Some(entry.id.clone());
                                            }
                                            if secondary_button(ui, "Cancel", p).clicked() {
                                                app.pending_remove_server_id = None;
                                            }
                                        } else if secondary_button(ui, "Remove", p).clicked() {
                                            app.pending_remove_server_id = Some(entry.id.clone());
                                        }

                                        if profiles.len() > 1 {
                                            let current_profile_name = profiles
                                                .iter()
                                                .find(|pr| pr.id == entry.profile_id)
                                                .map(|pr| pr.name.as_str())
                                                .unwrap_or("Default");
                                            egui::ComboBox::from_id_salt(("server_profile", &entry.id))
                                                .selected_text(current_profile_name)
                                                .width(120.0)
                                                .show_ui(ui, |ui| {
                                                    for prof in &profiles {
                                                        let sel = prof.id == entry.profile_id;
                                                        if ui.selectable_label(sel, &prof.name).clicked()
                                                            && !sel
                                                        {
                                                            assign_profile =
                                                                Some((entry.id.clone(), prof.id.clone()));
                                                        }
                                                    }
                                                });
                                        }
                                    },
                                );
                            });
                        });
                    ui.add_space(6.0);
                }
            }
        },
    );

    if trigger_pair {
        app.pair_remote_server();
    }
    if let Some(id) = remove_id {
        app.remove_remote_server(&id);
    }
    if let Some((server_id, profile_id)) = assign_profile {
        app.set_remote_server_profile(&server_id, &profile_id);
    }
}
