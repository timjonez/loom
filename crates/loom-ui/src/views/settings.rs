use crate::app::LoomApp;
use crate::theme::{Palette, ThemeMode};
use crate::widgets::{
    centered_column, danger_button, pill_badge, primary_button, secondary_button, text_input,
};
use eframe::egui::{self, CornerRadius, Margin, RichText, Stroke};
use loom_core::models::{Host, HostKind};
use loom_tracker::sync::TrackerChoice;

pub fn render_settings(app: &mut LoomApp, ui: &mut egui::Ui, p: &Palette) {
    let hosts = app.hosts.clone();
    let rex_map = app.rex_status.lock().expect("rex map").clone();
    let mut check_rex = false;
    let mut install_target: Option<Host> = None;
    let mut confirm_remove_host: Option<String> = None;

    egui::ScrollArea::vertical().show(ui, |ui| {
        egui::Frame::NONE
            .inner_margin(Margin::symmetric(24, 24))
            .show(ui, |ui| {
                centered_column(ui, 920.0, |ui| {
                    ui.label(
                        RichText::new("Settings")
                            .size(20.0)
                            .strong()
                            .color(p.text),
                    );
                    ui.label(
                        RichText::new(
                            "Manage appearance, SSH hosts, Rex servers, and issue tracker credentials in one place.",
                        )
                        .size(12.5)
                        .color(p.text_muted),
                    );

                    ui.add_space(18.0);

                    // ── Section 1: Appearance ──────────────────────────────────────
                    render_appearance_section(app, ui, p);

                    ui.add_space(16.0);

                    // ── Section 2: Hosts & SSH Connections ─────────────────────────
                    egui::Frame::NONE
                        .fill(p.surface)
                        .stroke(Stroke::new(1.0_f32, p.border_subtle))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::same(18))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.label(
                                        RichText::new("Hosts & SSH Connections")
                                            .size(15.0)
                                            .strong()
                                            .color(p.text),
                                    );
                                    ui.label(
                                        RichText::new(
                                            "Only hosts you explicitly add appear here (your ~/.ssh/config is not bulk-imported).",
                                        )
                                        .size(12.0)
                                        .color(p.text_muted),
                                    );
                                });
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if secondary_button(ui, "Check Rex", p).clicked() {
                                            check_rex = true;
                                        }
                                    },
                                );
                            });

                            ui.add_space(12.0);

                            for h in &hosts {
                                let pending_remove =
                                    app.pending_remove_host_id.as_deref() == Some(h.id.as_str());
                                let uri = h.ssh_uri.as_deref().unwrap_or("local");

                                egui::Frame::NONE
                                    .fill(p.card)
                                    .stroke(Stroke::new(1.0_f32, p.border_subtle))
                                    .corner_radius(CornerRadius::same(8))
                                    .inner_margin(Margin::same(12))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            ui.vertical(|ui| {
                                                ui.label(
                                                    RichText::new(&h.name)
                                                        .size(13.5)
                                                        .strong()
                                                        .color(p.text),
                                                );
                                                let meta = match &h.default_repo_root {
                                                    Some(root) if !root.is_empty() => {
                                                        format!("{uri}  ·  {root}")
                                                    }
                                                    _ => uri.to_string(),
                                                };
                                                ui.label(
                                                    RichText::new(meta)
                                                        .size(11.5)
                                                        .color(p.text_muted),
                                                );
                                            });

                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    if h.kind == HostKind::Ssh {
                                                        if pending_remove {
                                                            if danger_button(ui, "Confirm", p)
                                                                .clicked()
                                                            {
                                                                confirm_remove_host =
                                                                    Some(h.id.clone());
                                                            }
                                                            if secondary_button(ui, "Cancel", p)
                                                                .clicked()
                                                            {
                                                                app.pending_remove_host_id = None;
                                                            }
                                                        } else if secondary_button(
                                                            ui,
                                                            "Remove",
                                                            p,
                                                        )
                                                        .clicked()
                                                        {
                                                            app.pending_remove_host_id =
                                                                Some(h.id.clone());
                                                        }

                                                        if secondary_button(ui, "Install Rex", p)
                                                            .clicked()
                                                        {
                                                            install_target = Some(h.clone());
                                                        }
                                                    }

                                                    match rex_map.get(&h.id) {
                                                        Some(true) => pill_badge(
                                                            ui,
                                                            "rex ready",
                                                            p.finished,
                                                            p.finished_soft,
                                                        ),
                                                        Some(false) => pill_badge(
                                                            ui,
                                                            "rex missing",
                                                            p.needs_you,
                                                            p.needs_you_soft,
                                                        ),
                                                        None => pill_badge(
                                                            ui,
                                                            "unchecked",
                                                            p.text_muted,
                                                            p.elevated,
                                                        ),
                                                    }
                                                },
                                            );
                                        });
                                    });
                                ui.add_space(6.0);
                            }

                            ui.add_space(8.0);
                            ui.separator();
                            ui.add_space(10.0);

                            ui.label(
                                RichText::new("Add SSH Host")
                                    .size(13.0)
                                    .strong()
                                    .color(p.text),
                            );
                            ui.add_space(6.0);

                            egui::Grid::new("add_ssh_host_grid")
                                .num_columns(2)
                                .spacing([14.0, 8.0])
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new("Name / Alias")
                                            .size(12.5)
                                            .color(p.text_secondary),
                                    );
                                    text_input(
                                        ui,
                                        &mut app.new_host_name,
                                        "e.g. devbox",
                                        340.0,
                                        false,
                                        p,
                                    );
                                    ui.end_row();

                                    ui.label(
                                        RichText::new("SSH Target")
                                            .size(12.5)
                                            .color(p.text_secondary),
                                    );
                                    text_input(
                                        ui,
                                        &mut app.new_host_uri,
                                        "user@host or ssh://user@host",
                                        340.0,
                                        false,
                                        p,
                                    );
                                    ui.end_row();

                                    ui.label(
                                        RichText::new("Repo Root (optional)")
                                            .size(12.5)
                                            .color(p.text_secondary),
                                    );
                                    text_input(
                                        ui,
                                        &mut app.new_host_repo_root,
                                        "/home/tim/Projects",
                                        340.0,
                                        false,
                                        p,
                                    );
                                    ui.end_row();
                                });

                            if let Some(err) = &app.ssh_host_error {
                                ui.add_space(6.0);
                                ui.label(RichText::new(err).size(12.0).color(p.failed));
                            }

                            ui.add_space(10.0);
                            if primary_button(ui, "+ Add SSH Host", p).clicked() {
                                app.add_ssh_host();
                            }
                        });

                    ui.add_space(16.0);

                    // ── Section 3: Issue Tracker ───────────────────────────────────
                    egui::Frame::NONE
                        .fill(p.surface)
                        .stroke(Stroke::new(1.0_f32, p.border_subtle))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::same(18))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new("Issue Tracker")
                                    .size(15.0)
                                    .strong()
                                    .color(p.text),
                            );
                            ui.label(
                                RichText::new(
                                    "Connect one issue tracker at a time (~/.config/loom/trackers.json).",
                                )
                                .size(12.0)
                                .color(p.text_muted),
                            );
                            ui.add_space(12.0);

                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("Platform")
                                        .size(12.5)
                                        .color(p.text_secondary),
                                );
                                ui.add_space(8.0);
                                for (choice, label) in [
                                    (TrackerChoice::None, "None"),
                                    (TrackerChoice::Linear, "Linear"),
                                    (TrackerChoice::Huly, "Self-hosted Huly"),
                                ] {
                                    let active = app.active_tracker == choice;
                                    let btn = egui::Button::new(
                                        RichText::new(label)
                                            .size(12.0)
                                            .color(if active { p.text } else { p.text_muted }),
                                    )
                                    .fill(if active { p.elevated } else { p.card })
                                    .stroke(Stroke::new(
                                        1.0_f32,
                                        if active { p.accent } else { p.border_subtle },
                                    ))
                                    .corner_radius(CornerRadius::same(12));
                                    if ui.add(btn).clicked() {
                                        app.active_tracker = choice;
                                    }
                                }
                            });

                            ui.add_space(12.0);

                            match app.active_tracker {
                                TrackerChoice::None => {
                                    ui.label(
                                        RichText::new(
                                            "Ticket syncing is disabled. Select Linear or Self-hosted Huly above to connect.",
                                        )
                                        .size(12.0)
                                        .color(p.text_muted),
                                    );
                                }
                                TrackerChoice::Linear => {
                                    egui::Grid::new("tracker_cfg_linear_grid")
                                        .num_columns(2)
                                        .spacing([14.0, 8.0])
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new("Linear API Key")
                                                    .size(12.5)
                                                    .color(p.text_secondary),
                                            );
                                            text_input(
                                                ui,
                                                &mut app.linear_key_input,
                                                "lin_api_…",
                                                360.0,
                                                true,
                                                p,
                                            );
                                            ui.end_row();

                                            ui.label(
                                                RichText::new("Sync Interval (min)")
                                                    .size(12.5)
                                                    .color(p.text_secondary),
                                            );
                                            text_input(
                                                ui,
                                                &mut app.sync_interval_input,
                                                "10",
                                                100.0,
                                                false,
                                                p,
                                            );
                                            ui.end_row();
                                        });
                                }
                                TrackerChoice::Huly => {
                                    egui::Grid::new("tracker_cfg_huly_grid")
                                        .num_columns(2)
                                        .spacing([14.0, 8.0])
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new("Huly Base URL")
                                                    .size(12.5)
                                                    .color(p.text_secondary),
                                            );
                                            text_input(
                                                ui,
                                                &mut app.huly_url_input,
                                                "https://huly.yourdomain.com",
                                                360.0,
                                                false,
                                                p,
                                            );
                                            ui.end_row();

                                            ui.label(
                                                RichText::new("Huly Workspace")
                                                    .size(12.5)
                                                    .color(p.text_secondary),
                                            );
                                            text_input(
                                                ui,
                                                &mut app.huly_workspace_input,
                                                "workspace-slug",
                                                360.0,
                                                false,
                                                p,
                                            );
                                            ui.end_row();

                                            ui.label(
                                                RichText::new("Huly Token")
                                                    .size(12.5)
                                                    .color(p.text_secondary),
                                            );
                                            text_input(
                                                ui,
                                                &mut app.huly_token_input,
                                                "Bearer API token",
                                                360.0,
                                                true,
                                                p,
                                            );
                                            ui.end_row();

                                            ui.label(
                                                RichText::new("Sync Interval (min)")
                                                    .size(12.5)
                                                    .color(p.text_secondary),
                                            );
                                            text_input(
                                                ui,
                                                &mut app.sync_interval_input,
                                                "10",
                                                100.0,
                                                false,
                                                p,
                                            );
                                            ui.end_row();
                                        });
                                }
                            }

                            ui.add_space(12.0);
                            ui.horizontal(|ui| {
                                if primary_button(ui, "Save Tracker Settings", p).clicked() {
                                    app.save_tracker_settings();
                                }
                                if app.active_tracker != TrackerChoice::None
                                    && secondary_button(ui, "Sync Now", p).clicked()
                                {
                                    app.save_tracker_settings();
                                    app.trigger_tracker_sync();
                                }
                            });
                        });
                });
            });
    });

    if check_rex {
        app.check_rex_hosts();
    }
    if let Some(h) = install_target {
        app.install_rex_on_host(h);
    }
    if let Some(hid) = confirm_remove_host {
        app.remove_ssh_host(&hid);
    }
}

fn render_appearance_section(app: &mut LoomApp, ui: &mut egui::Ui, p: &Palette) {
    let active_mode = app.active_theme_mode();
    let mut picked_mode: Option<ThemeMode> = None;
    let mut picked_omarchy_override: Option<Option<String>> = None;
    let mut refresh_omarchy = false;

    egui::Frame::NONE
        .fill(p.surface)
        .stroke(Stroke::new(1.0_f32, p.border_subtle))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(18))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new("Appearance")
                            .size(15.0)
                            .strong()
                            .color(p.text),
                    );
                    ui.label(
                        RichText::new(
                            "Switch between Dark, Light, or your Omarchy desktop theme (~/.config/loom/theme.json).",
                        )
                        .size(12.0)
                        .color(p.text_muted),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let polarity = if p.is_light { "Light" } else { "Dark" };
                    pill_badge(
                        ui,
                        &format!("{} · {polarity}", app.theme.display_name),
                        p.accent,
                        p.accent_soft,
                    );
                });
            });

            ui.add_space(12.0);

            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Theme")
                        .size(12.5)
                        .color(p.text_secondary),
                );
                ui.add_space(8.0);
                for mode in [ThemeMode::Omarchy, ThemeMode::Dark, ThemeMode::Light] {
                    let active = active_mode == mode;
                    let btn = egui::Button::new(
                        RichText::new(mode.label())
                            .size(12.0)
                            .color(if active { p.text } else { p.text_muted }),
                    )
                    .fill(if active { p.elevated } else { p.card })
                    .stroke(Stroke::new(
                        1.0_f32,
                        if active { p.accent } else { p.border_subtle },
                    ))
                    .corner_radius(CornerRadius::same(12));
                    if ui.add(btn).clicked() {
                        picked_mode = Some(mode);
                    }
                }
            });

            ui.add_space(12.0);

            // Live swatch preview of the active palette
            egui::Frame::NONE
                .fill(p.card)
                .stroke(Stroke::new(1.0_f32, p.border_subtle))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(12, 9))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let swatches = [
                            ("Canvas", p.bg),
                            ("Surface", p.surface),
                            ("Card", p.card),
                            ("Accent", p.accent),
                            ("Working", p.working),
                            ("Finished", p.finished),
                            ("Needs You", p.needs_you),
                            ("Failed", p.failed),
                            ("Idle", p.idle),
                        ];
                        for (name, color) in swatches {
                            let (rect, resp) =
                                ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
                            ui.painter().circle_filled(rect.center(), 6.0, color);
                            ui.painter().circle_stroke(
                                rect.center(),
                                6.0,
                                Stroke::new(1.0_f32, p.border),
                            );
                            resp.on_hover_text(name);
                        }
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(format!(
                                "Active palette: {} (UI + embedded terminals)",
                                app.theme.display_name
                            ))
                            .size(11.5)
                            .color(p.text_muted),
                        );
                    });
                });

            if active_mode == ThemeMode::Omarchy {
                ui.add_space(12.0);
                let system_theme = app.system_omarchy_theme.as_ref();
                let follow_label = match system_theme {
                    Some((name, is_light)) => format!(
                        "Follow System ({name} · {})",
                        if *is_light { "light" } else { "dark" }
                    ),
                    None => "Follow System (no Omarchy theme detected)".to_string(),
                };
                let current_override = app.theme_settings.omarchy_theme.clone();
                let selected_label = match current_override.as_deref() {
                    None => follow_label.clone(),
                    Some(slug) => app
                        .omarchy_themes
                        .iter()
                        .find(|t| t.slug == slug)
                        .map(|t| {
                            format!(
                                "{} ({})",
                                t.display_name,
                                if t.is_light { "light" } else { "dark" }
                            )
                        })
                        .unwrap_or_else(|| slug.to_string()),
                };

                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Omarchy Theme")
                            .size(12.5)
                            .color(p.text_secondary),
                    );
                    ui.add_space(6.0);
                    egui::ComboBox::from_id_salt("omarchy_theme_picker")
                        .selected_text(selected_label)
                        .width(300.0)
                        .show_ui(ui, |ui| {
                            egui::ScrollArea::vertical()
                                .max_height(260.0)
                                .show(ui, |ui| {
                                    if ui
                                        .selectable_label(current_override.is_none(), &follow_label)
                                        .clicked()
                                    {
                                        picked_omarchy_override = Some(None);
                                    }
                                    if !app.omarchy_themes.is_empty() {
                                        ui.separator();
                                        for info in &app.omarchy_themes {
                                            let is_sel =
                                                current_override.as_deref() == Some(info.slug.as_str());
                                            let row_label = format!(
                                                "{} ({})",
                                                info.display_name,
                                                if info.is_light { "light" } else { "dark" }
                                            );
                                            if ui.selectable_label(is_sel, row_label).clicked() {
                                                picked_omarchy_override =
                                                    Some(Some(info.slug.clone()));
                                            }
                                        }
                                    }
                                });
                        });
                    if secondary_button(ui, "Refresh", p)
                        .on_hover_text("Re-read Omarchy themes from disk")
                        .clicked()
                    {
                        refresh_omarchy = true;
                    }
                });

                ui.add_space(6.0);
                let note = match (&current_override, system_theme) {
                    (None, Some(_)) => {
                        "Automatically updates when you switch your Omarchy desktop theme."
                    }
                    (None, None) => {
                        "No active Omarchy theme found — falling back to Loom Dark until one is detected."
                    }
                    (Some(_), _) => {
                        "Pinned to a specific Omarchy theme. Choose Follow System above to track desktop theme changes automatically."
                    }
                };
                ui.label(RichText::new(note).size(11.5).color(p.text_muted));
            }
        });

    if let Some(mode) = picked_mode {
        app.set_theme_mode(mode);
    }
    if let Some(override_slug) = picked_omarchy_override {
        app.set_omarchy_theme_override(override_slug);
    }
    if refresh_omarchy {
        app.refresh_omarchy_theme();
    }
}
