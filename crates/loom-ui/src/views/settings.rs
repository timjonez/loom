use crate::app::LoomApp;
use crate::keys::{Chord, LeaderAction};
use crate::theme::{Palette, ThemeMode};
use crate::trackers;
use crate::widgets::{
    centered_column, danger_button, pill_badge, primary_button, secondary_button, text_input,
};
use eframe::egui::{self, CornerRadius, Margin, RichText, Stroke};
use loom_core::models::{DEFAULT_PROFILE_ID, Host, HostKind};

pub fn render_settings(app: &mut LoomApp, ui: &mut egui::Ui, p: &Palette) {
    let hosts = app.hosts.clone();
    let rex_map = app.rex_status.lock().expect("rex map").clone();
    let mut check_rex = false;
    let mut open_add_host = false;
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
                            "Manage appearance, notifications, Remote Control, keyboard, SSH hosts, Rex servers, and issue tracker credentials in one place.",
                        )
                        .size(12.5)
                        .color(p.text_muted),
                    );

                    ui.add_space(18.0);

                    // ── Section 0: Profiles ────────────────────────────────────────
                    render_profiles_section(app, ui, p);

                    ui.add_space(16.0);

                    // ── Section 1: Appearance ──────────────────────────────────────
                    render_appearance_section(app, ui, p);

                    ui.add_space(16.0);

                    render_notifications_section(app, ui, p);

                    ui.add_space(16.0);

                    crate::views::servers::render_servers_section(app, ui, p);

                    ui.add_space(16.0);

                    crate::views::remote::render_remote_section(app, ui, p);

                    ui.add_space(16.0);

                    render_keyboard_section(app, ui, p);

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
                                        if primary_button(ui, "+ Add SSH Host", p).clicked() {
                                            open_add_host = true;
                                        }
                                        if secondary_button(ui, "Check Rex", p).clicked() {
                                            check_rex = true;
                                        }
                                    },
                                );
                            });

                            ui.add_space(12.0);

                            for (idx, h) in hosts.iter().enumerate() {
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
                                if idx + 1 < hosts.len() {
                                    ui.add_space(6.0);
                                }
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
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("Issue Tracker")
                                        .size(15.0)
                                        .strong()
                                        .color(p.text),
                                );
                                pill_badge(
                                    ui,
                                    &format!("Profile: {}", app.active_profile_name()),
                                    p.accent,
                                    p.accent_soft,
                                );
                            });
                            ui.label(
                                RichText::new(
                                    "Connect one issue tracker per profile (~/.config/loom/trackers.json).",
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
                                let mut choices: Vec<(Option<&'static str>, &'static str)> =
                                    vec![(None, "None")];
                                choices.extend(
                                    trackers::registry()
                                        .plugins()
                                        .iter()
                                        .map(|plugin| (Some(plugin.id()), plugin.settings_label())),
                                );
                                for (choice, label) in choices {
                                    let active = app.active_tracker.as_deref() == choice;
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
                                        app.active_tracker = choice.map(str::to_string);
                                    }
                                }
                            });

                            ui.add_space(12.0);

                            match app
                                .active_tracker
                                .as_deref()
                                .and_then(|id| trackers::registry().get(id))
                            {
                                None => {
                                    ui.label(
                                        RichText::new(
                                            "Ticket syncing is disabled. Select a platform above to connect.",
                                        )
                                        .size(12.0)
                                        .color(p.text_muted),
                                    );
                                }
                                Some(plugin) => {
                                    let inputs = app
                                        .tracker_inputs
                                        .entry(plugin.id().to_string())
                                        .or_default();
                                    egui::Grid::new(("tracker_cfg_grid", plugin.id()))
                                        .num_columns(2)
                                        .spacing([14.0, 8.0])
                                        .show(ui, |ui| {
                                            for field in plugin.config_fields() {
                                                ui.label(
                                                    RichText::new(field.label)
                                                        .size(12.5)
                                                        .color(p.text_secondary),
                                                );
                                                text_input(
                                                    ui,
                                                    inputs.entry(field.key.to_string()).or_default(),
                                                    field.placeholder,
                                                    360.0,
                                                    field.secret,
                                                    p,
                                                );
                                                ui.end_row();
                                            }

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
                                if app.active_tracker.is_some()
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

    if open_add_host {
        app.open_add_host();
    }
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

fn render_notifications_section(app: &mut LoomApp, ui: &mut egui::Ui, p: &Palette) {
    let mut changed = false;
    let mut play_test_ding = false;
    egui::Frame::NONE
        .fill(p.surface)
        .stroke(Stroke::new(1.0_f32, p.border_subtle))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(18))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Notifications").size(15.0).strong().color(p.text));
            ui.label(
                RichText::new(
                    "Desktop notifications and sounds when a session changes state. Click a notification to open its session (~/.config/loom/notifications.json).",
                )
                .size(12.0)
                .color(p.text_muted),
            );
            ui.add_space(12.0);

            let s = &mut app.notification_settings;
            changed |= ui.checkbox(&mut s.enabled, "Show desktop notifications").changed();
            ui.add_enabled_ui(s.enabled, |ui| {
                ui.indent("notification_kinds", |ui| {
                    changed |= ui
                        .checkbox(&mut s.needs_you, "A session needs you (a permission prompt or error)")
                        .changed();
                    changed |= ui
                        .checkbox(&mut s.idle, "A session is ready for its next prompt")
                        .changed();
                    changed |= ui
                        .checkbox(&mut s.ended, "A session's terminal exits on its own")
                        .changed();
                    changed |= ui
                        .checkbox(
                            &mut s.skip_visible,
                            "Skip the session I'm looking at while Loom has focus",
                        )
                        .changed();
                });
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                changed |= ui
                    .checkbox(
                        &mut s.question_sound,
                        "Play a ding when a session asks a question",
                    )
                    .changed();
                ui.add_space(4.0);
                if secondary_button(ui, "Test", p)
                    .on_hover_text("Preview the question ding sound")
                    .clicked()
                {
                    play_test_ding = true;
                }
            });
            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    "To silence one session or workstream, use Mute in the session header or Mute Notifications on a workstream card.",
                )
                .size(11.5)
                .color(p.text_muted),
            );
        });
    if changed {
        app.save_notification_settings();
    }
    if play_test_ding {
        app.play_question_ding();
    }
}

fn render_keyboard_section(app: &mut LoomApp, ui: &mut egui::Ui, p: &Palette) {
    let leader = app.key_settings.leader;
    egui::Frame::NONE
        .fill(p.surface)
        .stroke(Stroke::new(1.0_f32, p.border_subtle))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(18))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Keyboard").size(15.0).strong().color(p.text));
            ui.label(
                RichText::new(
                    "Every key goes to the open session. To reach Loom, press the leader, then one key (~/.config/loom/keys.json).",
                )
                .size(12.0)
                .color(p.text_muted),
            );
            ui.add_space(12.0);

            ui.horizontal(|ui| {
                ui.label(RichText::new("Leader").size(12.5).color(p.text_secondary));
                ui.add_space(8.0);
                if app.leader.recording {
                    pill_badge(ui, "Press the new leader…", p.needs_you, p.needs_you_soft);
                    ui.label(RichText::new("Esc cancels").size(11.5).color(p.text_muted));
                } else {
                    pill_badge(ui, &leader.to_string(), p.accent, p.accent_soft);
                    if secondary_button(ui, "Change", p).clicked() {
                        app.leader.recording = true;
                        app.leader.record_error = None;
                    }
                    if leader != Chord::default()
                        && secondary_button(ui, "Reset", p)
                            .on_hover_text(format!("Back to {}", Chord::default()))
                            .clicked()
                    {
                        app.set_leader(Chord::default());
                    }
                }
            });
            if let Some(err) = &app.leader.record_error {
                ui.add_space(4.0);
                ui.label(RichText::new(err).size(12.0).color(p.failed));
            }

            ui.add_space(10.0);
            egui::Grid::new("leader_actions_grid")
                .num_columns(2)
                .spacing([14.0, 4.0])
                .show(ui, |ui| {
                    let mut row = |keys: String, what: &str| {
                        ui.label(RichText::new(keys).monospace().size(12.0).color(p.text));
                        ui.label(RichText::new(what).size(12.0).color(p.text_muted));
                        ui.end_row();
                    };
                    for (_, action, what) in LeaderAction::ALL {
                        row(action.keys_with(&leader), what);
                    }
                    row(format!("{leader} {leader}"), "send the leader itself to the session");
                    row(format!("{leader} Esc"), "cancel");
                });
        });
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
                ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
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

fn render_profiles_section(app: &mut LoomApp, ui: &mut egui::Ui, p: &Palette) {
    let profiles = app.profiles.clone();
    let active_id = app.active_profile_id.clone();
    let mut create_clicked = false;
    let mut switch_to: Option<String> = None;
    let mut start_rename: Option<(String, String)> = None;
    let mut commit_rename: Option<(String, String)> = None;
    let mut cancel_rename = false;
    let mut confirm_delete: Option<String> = None;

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
                        RichText::new("Profiles")
                            .size(15.0)
                            .strong()
                            .color(p.text),
                    );
                    ui.label(
                        RichText::new(
                            "Keep Work and Personal setups separate. Each profile has its own workstreams, tickets, issue tracker credentials, and assigned remote servers.",
                        )
                        .size(12.0)
                        .color(p.text_muted),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    pill_badge(
                        ui,
                        &format!("Active: {}", app.active_profile_name()),
                        p.accent,
                        p.accent_soft,
                    );
                });
            });

            ui.add_space(12.0);

            // Create new profile row
            ui.horizontal(|ui| {
                let input_w = (ui.available_width() - 135.0).clamp(160.0, 320.0);
                let resp = text_input(
                    ui,
                    &mut app.new_profile_name,
                    "New profile name (e.g. Work, Personal)",
                    input_w,
                    false,
                    p,
                );
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    create_clicked = true;
                }
                ui.add_enabled_ui(!app.new_profile_name.trim().is_empty(), |ui| {
                    if primary_button(ui, "+ Add Profile", p).clicked() {
                        create_clicked = true;
                    }
                });
            });

            if let Some(err) = &app.profile_error {
                ui.add_space(6.0);
                ui.label(RichText::new(err).size(12.0).color(p.failed));
            }

            ui.add_space(12.0);

            for (idx, prof) in profiles.iter().enumerate() {
                let is_active = prof.id == active_id;
                let is_default = prof.id == DEFAULT_PROFILE_ID;
                let is_editing = app.editing_profile_id.as_deref() == Some(prof.id.as_str());
                let pending_delete =
                    app.pending_delete_profile_id.as_deref() == Some(prof.id.as_str());
                let ws_count = app
                    .profile_workstream_counts
                    .get(&prof.id)
                    .copied()
                    .unwrap_or(0);

                egui::Frame::NONE
                    .fill(if is_active { p.card_hover } else { p.card })
                    .stroke(Stroke::new(
                        if is_active { 1.4 } else { 1.0_f32 },
                        if is_active { p.accent } else { p.border_subtle },
                    ))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            if is_editing {
                                let resp = text_input(
                                    ui,
                                    &mut app.editing_profile_name,
                                    "Profile name",
                                    220.0,
                                    false,
                                    p,
                                );
                                if resp.lost_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                {
                                    commit_rename = Some((
                                        prof.id.clone(),
                                        app.editing_profile_name.clone(),
                                    ));
                                }
                                if primary_button(ui, "Save", p).clicked() {
                                    commit_rename = Some((
                                        prof.id.clone(),
                                        app.editing_profile_name.clone(),
                                    ));
                                }
                                if secondary_button(ui, "Cancel", p).clicked() {
                                    cancel_rename = true;
                                }
                            } else {
                                ui.vertical(|ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(&prof.name)
                                                .size(13.5)
                                                .strong()
                                                .color(p.text),
                                        );
                                        if is_active {
                                            pill_badge(ui, "active", p.finished, p.finished_soft);
                                        }
                                        if is_default {
                                            pill_badge(ui, "default", p.text_muted, p.elevated);
                                        }
                                    });
                                    let count_label = if ws_count == 1 {
                                        "1 active workstream".to_string()
                                    } else {
                                        format!("{ws_count} active workstreams")
                                    };
                                    ui.label(
                                        RichText::new(count_label)
                                            .size(11.5)
                                            .color(p.text_muted),
                                    );
                                });

                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if !is_default {
                                            if pending_delete {
                                                if danger_button(ui, "Confirm Delete", p)
                                                    .on_hover_text(
                                                        "Moves this profile's workstreams to the default profile",
                                                    )
                                                    .clicked()
                                                {
                                                    confirm_delete = Some(prof.id.clone());
                                                }
                                                if secondary_button(ui, "Cancel", p).clicked() {
                                                    app.pending_delete_profile_id = None;
                                                }
                                            } else if secondary_button(ui, "Delete", p).clicked() {
                                                app.pending_delete_profile_id =
                                                    Some(prof.id.clone());
                                            }
                                        }

                                        if secondary_button(ui, "Rename", p).clicked() {
                                            start_rename =
                                                Some((prof.id.clone(), prof.name.clone()));
                                        }

                                        if !is_active
                                            && secondary_button(ui, "Switch", p).clicked()
                                        {
                                            switch_to = Some(prof.id.clone());
                                        }
                                    },
                                );
                            }
                        });
                    });

                if idx + 1 < profiles.len() {
                    ui.add_space(6.0);
                }
            }
        });

    if create_clicked {
        let name = app.new_profile_name.clone();
        app.create_profile(&name);
    }
    if let Some(pid) = switch_to {
        app.select_profile(&pid);
    }
    if let Some((pid, name)) = start_rename {
        app.editing_profile_id = Some(pid);
        app.editing_profile_name = name;
        app.profile_error = None;
    }
    if let Some((pid, name)) = commit_rename {
        app.rename_profile(&pid, &name);
    }
    if cancel_rename {
        app.editing_profile_id = None;
        app.editing_profile_name.clear();
        app.profile_error = None;
    }
    if let Some(pid) = confirm_delete {
        app.delete_profile(&pid);
    }
}
