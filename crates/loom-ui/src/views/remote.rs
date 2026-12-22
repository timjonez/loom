//! Settings → Remote Control: turn the gateway on, pair phones by QR code and
//! manage paired devices.

use crate::app::LoomApp;
use crate::theme::Palette;
use crate::widgets::{
    danger_button, pill_badge, primary_button, qr_code, secondary_button, settings_section,
    text_input,
};
use chrono::{TimeZone, Utc};
use eframe::egui::{self, CornerRadius, Margin, RichText, Stroke};
use loom_remote::RemoteStatus;
use std::time::Duration;

/// Below this width the QR code sits above its instructions.
const STACK_WIDTH: f32 = 620.0;
const QR_SIZE: f32 = 196.0;

enum Action {
    SetEnabled(bool),
    Apply,
    Pair,
    CancelPair,
    AskRevoke(String),
    CancelRevoke,
    Revoke(String),
}

pub fn render_remote_section(app: &mut LoomApp, ui: &mut egui::Ui, p: &Palette) {
    let Some(remote) = app.remote.clone() else { return };
    let status = remote.status();
    let mut actions: Vec<Action> = Vec::new();

    settings_section(
        ui,
        "Remote Control",
        "Drive Loom from the Loom Android app over Tailscale or your LAN. Paired phones see every active workstream, session and Inbox question, and can type into sessions (~/.config/loom/remote.json).",
        p,
        |ui| status_pill(ui, &status, p),
        |ui| {
            let mut enabled = status.enabled;
            if ui.checkbox(&mut enabled, "Enable Remote Control").changed() {
                actions.push(Action::SetEnabled(enabled));
            }
            if !status.enabled {
                return;
            }
            ui.add_space(10.0);
            address_row(app, ui, &status, p, &mut actions);
            ui.add_space(8.0);
            listening_line(ui, &status, p);
            if let Some(err) = &app.remote_form.error {
                ui.add_space(6.0);
                ui.label(RichText::new(err).size(12.0).color(p.failed));
            }

            ui.add_space(14.0);
            pairing_block(app, ui, &status, p, &mut actions);
            ui.add_space(14.0);
            devices_block(app, ui, &status, p, &mut actions);
            ui.add_space(10.0);
            ui.label(
                RichText::new(
                    "Anyone holding a paired phone can type into your sessions. Remove phones you no longer use.",
                )
                .size(11.5)
                .color(p.text_muted),
            );
        },
    );

    for action in actions {
        match action {
            Action::SetEnabled(on) => app.remote_set_enabled(on),
            Action::Apply => app.remote_apply_address(),
            Action::Pair => app.remote_begin_pairing(),
            Action::CancelPair => app.remote_cancel_pairing(),
            Action::AskRevoke(id) => app.remote_form.pending_revoke_id = Some(id),
            Action::CancelRevoke => app.remote_form.pending_revoke_id = None,
            Action::Revoke(id) => app.remote_revoke(&id),
        }
    }
}

fn status_pill(ui: &mut egui::Ui, status: &RemoteStatus, p: &Palette) {
    let n = status.connections.len();
    if !status.enabled {
        pill_badge(ui, "Off", p.text_muted, p.elevated);
    } else if !status.listening {
        pill_badge(ui, "Not running", p.failed, p.failed_soft);
    } else if n > 0 {
        let label = if n == 1 { "1 phone connected".to_string() } else { format!("{n} phones connected") };
        pill_badge(ui, &label, p.finished, p.finished_soft);
    } else {
        pill_badge(ui, "Listening", p.accent, p.accent_soft);
    }
}

fn address_row(
    app: &mut LoomApp,
    ui: &mut egui::Ui,
    status: &RemoteStatus,
    p: &Palette,
    actions: &mut Vec<Action>,
) {
    let form = &mut app.remote_form;
    let selected = if form.bind_input.trim().is_empty() {
        "Automatic (Tailscale first)".to_string()
    } else if form.bind_input.trim() == "0.0.0.0" {
        "All interfaces (0.0.0.0)".to_string()
    } else {
        form.bind_input.clone()
    };
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Listen on").size(12.5).color(p.text_secondary));
        egui::ComboBox::from_id_salt("remote_bind_picker")
            .selected_text(selected)
            .width(260.0)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(form.bind_input.trim().is_empty(), "Automatic (Tailscale first)")
                    .clicked()
                {
                    form.bind_input.clear();
                }
                for c in &status.candidates {
                    let ip = c.ip.to_string();
                    let label = format!("{ip}  ·  {} ({})", c.kind.label(), c.interface);
                    if ui.selectable_label(form.bind_input.trim() == ip, label).clicked() {
                        form.bind_input = ip;
                    }
                }
                if ui
                    .selectable_label(form.bind_input.trim() == "0.0.0.0", "All interfaces (0.0.0.0)")
                    .on_hover_text("Reachable from any network this machine is on. Prefer a Tailscale address.")
                    .clicked()
                {
                    form.bind_input = "0.0.0.0".into();
                }
            });
        ui.add_space(8.0);
        ui.label(RichText::new("Port").size(12.5).color(p.text_secondary));
        text_input(ui, &mut form.port_input, "7520", 70.0, false, p);
        ui.add_space(4.0);
        if secondary_button(ui, "Apply", p)
            .on_hover_text("Save the address and port, and restart Remote Control")
            .clicked()
        {
            actions.push(Action::Apply);
        }
    });
}

fn listening_line(ui: &mut egui::Ui, status: &RemoteStatus, p: &Palette) {
    match (&status.address, &status.fingerprint) {
        (Some(addr), Some(fp)) => {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Listening on").size(12.0).color(p.text_muted));
                ui.label(RichText::new(addr).monospace().size(12.0).color(p.text));
                ui.label(RichText::new("·  certificate").size(12.0).color(p.text_muted));
                ui.label(
                    RichText::new(format!("{}…{}", &fp[..8], &fp[fp.len() - 8..]))
                        .monospace()
                        .size(12.0)
                        .color(p.text_secondary),
                )
                .on_hover_text(format!("SHA-256 {fp}"));
            });
        }
        _ => {
            if let Some(err) = &status.error {
                ui.label(RichText::new(err).size(12.0).color(p.failed));
            }
        }
    }
}

fn pairing_block(
    app: &mut LoomApp,
    ui: &mut egui::Ui,
    status: &RemoteStatus,
    p: &Palette,
    actions: &mut Vec<Action>,
) {
    let Some((info, qr)) = &app.remote_form.pairing else {
        ui.horizontal(|ui| {
            let resp = ui.add_enabled_ui(status.listening, |ui| primary_button(ui, "Pair a phone", p));
            if resp.inner.clicked() {
                actions.push(Action::Pair);
            }
            ui.label(
                RichText::new("Shows a QR code for the Loom app to scan. Each code works once, for 5 minutes.")
                    .size(12.0)
                    .color(p.text_muted),
            );
        });
        return;
    };

    let remaining = info.expires_at - Utc::now().timestamp();
    ui.ctx().request_repaint_after(Duration::from_secs(1));
    egui::Frame::NONE
        .fill(p.card)
        .stroke(Stroke::new(1.0_f32, p.border_subtle))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let instructions = |ui: &mut egui::Ui, actions: &mut Vec<Action>| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("Pair a phone").size(14.0).strong().color(p.text));
                    ui.add_space(6.0);
                    for (n, step) in [
                        "Open the Loom app on your phone. It must be on the same tailnet or network.",
                        "Tap Pair with Loom and scan this code.",
                        "Or tap Enter manually and type the address and code below.",
                    ]
                    .iter()
                    .enumerate()
                    {
                        ui.label(RichText::new(format!("{}. {step}", n + 1)).size(12.5).color(p.text_secondary));
                    }
                    ui.add_space(8.0);
                    if let Some(addr) = &status.address {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Address").size(12.0).color(p.text_muted));
                            ui.label(RichText::new(addr).monospace().size(13.0).color(p.text));
                        });
                    }
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Code").size(12.0).color(p.text_muted));
                        let code = format!("{}-{}", &info.code[..4], &info.code[4..]);
                        ui.label(RichText::new(code).monospace().size(16.0).strong().color(p.accent));
                    });
                    ui.add_space(6.0);
                    if remaining > 0 {
                        ui.label(
                            RichText::new(format!("Expires in {}:{:02}", remaining / 60, remaining % 60))
                                .size(12.0)
                                .color(p.text_muted),
                        );
                    } else {
                        ui.label(RichText::new("This code has expired.").size(12.0).color(p.failed));
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if remaining <= 0 && primary_button(ui, "New code", p).clicked() {
                            actions.push(Action::Pair);
                        }
                        if secondary_button(ui, "Cancel", p).clicked() {
                            actions.push(Action::CancelPair);
                        }
                    });
                });
            };
            if ui.available_width() < STACK_WIDTH {
                ui.vertical_centered(|ui| {
                    qr_code(ui, qr, QR_SIZE).on_hover_text("Scan with the Loom app");
                });
                ui.add_space(10.0);
                instructions(ui, actions);
            } else {
                ui.horizontal_top(|ui| {
                    qr_code(ui, qr, QR_SIZE).on_hover_text("Scan with the Loom app");
                    ui.add_space(18.0);
                    instructions(ui, actions);
                });
            }
        });
}

fn devices_block(
    app: &mut LoomApp,
    ui: &mut egui::Ui,
    status: &RemoteStatus,
    p: &Palette,
    actions: &mut Vec<Action>,
) {
    ui.label(RichText::new("Paired phones").size(13.0).strong().color(p.text));
    ui.add_space(6.0);
    if app.remote_form.devices.is_empty() {
        ui.label(
            RichText::new("No phones yet. Pair one to control Loom from anywhere on your tailnet.")
                .size(12.0)
                .color(p.text_muted),
        );
        return;
    }
    for d in &app.remote_form.devices {
        let connected = status.connections.iter().any(|c| c.device_id == d.id);
        let confirming = app.remote_form.pending_revoke_id.as_deref() == Some(d.id.as_str());
        egui::Frame::NONE
            .fill(p.card)
            .stroke(Stroke::new(1.0_f32, p.border_subtle))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&d.name).size(13.5).strong().color(p.text));
                        let seen = match (d.last_seen_at, &d.last_ip) {
                            (Some(t), Some(ip)) => format!("Last seen {} from {ip}", when(t)),
                            (Some(t), None) => format!("Last seen {}", when(t)),
                            _ => "Never connected".to_string(),
                        };
                        ui.label(
                            RichText::new(format!("{seen}  ·  paired {}", when(d.created_at)))
                                .size(11.5)
                                .color(p.text_muted),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if confirming {
                            if danger_button(ui, "Remove", p).clicked() {
                                actions.push(Action::Revoke(d.id.clone()));
                            }
                            if secondary_button(ui, "Cancel", p).clicked() {
                                actions.push(Action::CancelRevoke);
                            }
                            ui.label(RichText::new("Remove this phone?").size(12.0).color(p.text_secondary));
                        } else {
                            if secondary_button(ui, "Remove", p)
                                .on_hover_text("Forget this phone and disconnect it")
                                .clicked()
                            {
                                actions.push(Action::AskRevoke(d.id.clone()));
                            }
                            if connected {
                                pill_badge(ui, "Connected", p.finished, p.finished_soft);
                            }
                        }
                    });
                });
            });
        ui.add_space(6.0);
    }
}

fn when(ts: i64) -> String {
    match chrono::Local.timestamp_opt(ts, 0).single() {
        Some(t) => t.format("%b %-d, %H:%M").to_string(),
        None => "unknown".into(),
    }
}
