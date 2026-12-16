use crate::app::{LinkChoice, LoomApp};
use crate::theme::Palette;
use crate::views::board::provider_badge;
use crate::widgets::{danger_button, pill_badge, primary_button, secondary_button};
use eframe::egui::{self, RichText, Stroke};
use loom_core::models::{HarnessKind, Host, Ticket, TransportKind, UnitStatus};

pub fn render_modals(app: &mut LoomApp, ctx: &egui::Context, p: &Palette) {
    render_new_unit_modal(app, ctx, p);
    render_add_session_modal(app, ctx, p);
    render_link_modal(app, ctx, p);
    render_attach_ticket_modal(app, ctx, p);
    render_archive_modal(app, ctx, p);
    render_hosts_modal(app, ctx, p);
    render_delete_confirm_modal(app, ctx, p);
}

fn modal(title: &str, width: f32) -> egui::Window<'_> {
    egui::Window::new(title)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .default_width(width)
}

/// Right-aligned action buttons on a single row. A bare right-to-left layout
/// would expand to fill the window's remaining height.
fn button_row(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), add);
    });
}

fn field_label(ui: &mut egui::Ui, text: &str, p: &Palette) {
    ui.label(RichText::new(text).color(p.text_secondary));
}

fn host_combo(ui: &mut egui::Ui, id: &str, hosts: &[Host], selected: &str) -> Option<String> {
    let label = hosts
        .iter()
        .find(|h| h.id == selected)
        .map(host_display)
        .unwrap_or_else(|| selected.to_string());
    let mut changed = None;
    egui::ComboBox::from_id_salt(id)
        .selected_text(label)
        .width(300.0)
        .show_ui(ui, |ui| {
            for h in hosts {
                if ui.selectable_label(h.id == selected, host_display(h)).clicked() {
                    changed = Some(h.id.clone());
                }
            }
        });
    changed
}

fn host_display(h: &Host) -> String {
    match &h.ssh_uri {
        Some(u) => format!("{} ({})", h.name, u.strip_prefix("ssh://").unwrap_or(u)),
        None => h.name.clone(),
    }
}

fn matches_ticket(t: &Ticket, q: &str) -> bool {
    q.is_empty()
        || t.title.to_lowercase().contains(q)
        || t.external_key.to_lowercase().contains(q)
}

fn render_new_unit_modal(app: &mut LoomApp, ctx: &egui::Context, p: &Palette) {
    if !app.new_unit.open {
        return;
    }
    let mut open = true;
    let mut create = false;
    let mut open_existing: Option<String> = None;
    let hosts = app.hosts.clone();

    modal("New Unit of Work", 520.0)
        .open(&mut open)
        .show(ctx, |ui| {
            field_label(ui, "Ticket", p);
            ui.horizontal(|ui| {
                let one_off = app.new_unit.ticket_id.is_none();
                if ui.selectable_label(one_off, "One-off (no ticket)").clicked() {
                    app.new_unit.ticket_id = None;
                }
                if let Some(t) = app.new_unit.ticket_id.as_deref().and_then(|t| app.ticket(t)) {
                    pill_badge(ui, &format!("{} · {}", t.external_key, t.title), p.accent, p.accent_soft);
                }
            });
            ui.add(
                egui::TextEdit::singleline(&mut app.new_unit.ticket_query)
                    .hint_text("Search tickets…")
                    .desired_width(f32::INFINITY),
            );
            let q = app.new_unit.ticket_query.trim().to_lowercase();
            let mut pick: Option<Ticket> = None;
            egui::ScrollArea::vertical()
                .id_salt("new_unit_tickets")
                .max_height(180.0)
                .show(ui, |ui| {
                    if app.tickets.is_empty() {
                        ui.label(
                            RichText::new("No synced tickets. Configure trackers in the Tracker tab.")
                                .size(12.0)
                                .color(p.text_muted),
                        );
                    }
                    for t in app.tickets.iter().filter(|t| matches_ticket(t, &q)).take(50) {
                        ui.horizontal(|ui| {
                            provider_badge(ui, Some(t), p);
                            let existing = app.unit_for_ticket(&t.id).map(|u| u.id.clone());
                            let selected = app.new_unit.ticket_id.as_deref() == Some(t.id.as_str());
                            let label = format!("{} · {}", t.external_key, t.title);
                            match existing {
                                Some(uid) => {
                                    ui.label(RichText::new(label).color(p.text_muted));
                                    if ui.small_button("Open existing unit").clicked() {
                                        open_existing = Some(uid);
                                    }
                                }
                                None => {
                                    if ui.selectable_label(selected, label).clicked() {
                                        pick = Some(t.clone());
                                    }
                                }
                            }
                        });
                    }
                });
            if let Some(t) = pick {
                let prev_title = app
                    .new_unit
                    .ticket_id
                    .as_deref()
                    .and_then(|id| app.ticket(id))
                    .map(|t| t.title.clone());
                if app.new_unit.title.trim().is_empty() || prev_title.as_deref() == Some(app.new_unit.title.as_str()) {
                    app.new_unit.title = t.title.clone();
                }
                app.new_unit.ticket_id = Some(t.id);
            }

            ui.add_space(8.0);
            egui::Grid::new("new_unit_grid")
                .num_columns(2)
                .spacing([14.0, 10.0])
                .show(ui, |ui| {
                    field_label(ui, "Title", p);
                    ui.add(
                        egui::TextEdit::singleline(&mut app.new_unit.title)
                            .hint_text("e.g. Fix flaky tests")
                            .desired_width(300.0),
                    );
                    ui.end_row();

                    field_label(ui, "Default host", p);
                    if let Some(h) = host_combo(ui, "new_unit_host", &hosts, &app.new_unit.host_id) {
                        if let Some(root) = app.default_cwd_for_host(&h) {
                            app.new_unit.cwd = root;
                        }
                        app.new_unit.host_id = h;
                    }
                    ui.end_row();

                    field_label(ui, "Default directory", p);
                    ui.add(
                        egui::TextEdit::singleline(&mut app.new_unit.cwd)
                            .hint_text("/path/to/repo")
                            .desired_width(300.0),
                    );
                    ui.end_row();
                });

            ui.add_space(10.0);
            ui.separator();
            ui.add_space(6.0);
            button_row(ui, |ui| {
                if primary_button(ui, "Create Unit", p).clicked() {
                    create = true;
                }
                if secondary_button(ui, "Cancel", p).clicked() {
                    app.new_unit.open = false;
                }
            });
        });

    if !open {
        app.new_unit.open = false;
    }
    if let Some(uid) = open_existing {
        app.new_unit.open = false;
        app.open_unit(&uid, None);
    } else if create {
        app.create_unit_from_form();
    }
}

fn render_add_session_modal(app: &mut LoomApp, ctx: &egui::Context, p: &Palette) {
    if !app.add_session.open {
        return;
    }
    let Some(unit) = app.unit(&app.add_session.unit_id).cloned() else {
        app.add_session.open = false;
        return;
    };
    let has_ticket = unit.ticket_id.is_some();
    let hosts = app.hosts.clone();
    let mut open = true;
    let mut create = false;
    let mut new_host: Option<String> = None;
    let mut insert_ticket = false;

    modal("Add Session", 480.0)
        .open(&mut open)
        .show(ctx, |ui| {
            ui.label(RichText::new(app.unit_label(&unit)).size(12.5).color(p.text_muted));
            ui.add_space(6.0);
            let form = &mut app.add_session;
            egui::Grid::new("add_sess_grid")
                .num_columns(2)
                .spacing([14.0, 10.0])
                .show(ui, |ui| {
                    field_label(ui, "Title", p);
                    ui.add(
                        egui::TextEdit::singleline(&mut form.title)
                            .hint_text("e.g. Implement auth middleware")
                            .desired_width(300.0),
                    );
                    ui.end_row();

                    field_label(ui, "Harness", p);
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut form.harness, HarnessKind::Claude, "claude");
                        ui.selectable_value(&mut form.harness, HarnessKind::OpenCode, "opencode");
                        ui.selectable_value(&mut form.harness, HarnessKind::Agy, "agy");
                    });
                    ui.end_row();

                    field_label(ui, "Transport", p);
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut form.transport, TransportKind::Structured, "Structured Chat");
                        ui.selectable_value(&mut form.transport, TransportKind::RexPty, "Rex PTY (SSH-safe)");
                    });
                    ui.end_row();

                    field_label(ui, "Model", p);
                    ui.add(egui::TextEdit::singleline(&mut form.model).desired_width(300.0));
                    ui.end_row();

                    field_label(ui, "Host", p);
                    new_host = host_combo(ui, "add_sess_host", &hosts, &form.host_id);
                    ui.end_row();

                    field_label(ui, "Directory", p);
                    ui.add(egui::TextEdit::singleline(&mut form.cwd).desired_width(300.0));
                    ui.end_row();

                    field_label(ui, "Initial prompt", p);
                    ui.vertical(|ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut form.prompt)
                                .hint_text("Optional instructions for the agent…")
                                .desired_rows(4)
                                .desired_width(300.0),
                        );
                        if has_ticket && ui.small_button("Insert ticket context").clicked() {
                            insert_ticket = true;
                        }
                    });
                    ui.end_row();
                });
            ui.add_space(6.0);
            ui.checkbox(&mut form.use_worktree, "Isolate in its own git worktree");
            ui.checkbox(&mut form.auto_launch, "Launch immediately");
            ui.add_space(10.0);
            ui.separator();
            ui.add_space(6.0);
            button_row(ui, |ui| {
                if primary_button(ui, "Create Session", p).clicked() {
                    create = true;
                }
                if secondary_button(ui, "Cancel", p).clicked() {
                    form.open = false;
                }
            });
        });

    if let Some(h) = new_host {
        app.set_add_session_host(h);
    }
    if insert_ticket {
        app.insert_ticket_context();
    }
    app.probe_worktree_default();
    if !open {
        app.add_session.open = false;
    }
    if create {
        app.create_session_from_form();
    }
}

fn render_link_modal(app: &mut LoomApp, ctx: &egui::Context, p: &Palette) {
    if !app.link_form.open {
        return;
    }
    let Some(unit) = app.unit(&app.link_form.unit_id).cloned() else {
        app.link_form.open = false;
        return;
    };
    let candidates: Vec<(String, String)> = app
        .active_units()
        .into_iter()
        .filter(|u| u.id != unit.id)
        .map(|u| (u.id.clone(), app.unit_label(&u)))
        .collect();
    let mut open = true;
    let mut save = false;

    modal("Link Units", 440.0)
        .open(&mut open)
        .show(ctx, |ui| {
            ui.label(RichText::new(app.unit_label(&unit)).strong().color(p.text));
            ui.add_space(6.0);
            let form = &mut app.link_form;
            ui.horizontal(|ui| {
                ui.selectable_value(&mut form.kind, LinkChoice::Related, "is related to");
                ui.selectable_value(&mut form.kind, LinkChoice::Blocks, "blocks");
                ui.selectable_value(&mut form.kind, LinkChoice::BlockedBy, "is blocked by");
            });
            ui.add_space(6.0);
            let selected = form
                .target_id
                .as_ref()
                .and_then(|t| candidates.iter().find(|(id, _)| id == t))
                .map(|(_, l)| l.clone())
                .unwrap_or_else(|| "Select a unit…".into());
            egui::ComboBox::from_id_salt("link_target")
                .selected_text(selected)
                .width(380.0)
                .show_ui(ui, |ui| {
                    for (id, label) in &candidates {
                        ui.selectable_value(&mut form.target_id, Some(id.clone()), label);
                    }
                });
            if candidates.is_empty() {
                ui.label(RichText::new("No other active units to link to.").size(12.0).color(p.text_muted));
            }
            ui.add_space(4.0);
            ui.label(
                RichText::new("Links are informational: \"blocks\" shows a badge and graph edge but never gates sessions.")
                    .size(11.5)
                    .color(p.text_muted),
            );
            ui.add_space(10.0);
            ui.separator();
            ui.add_space(6.0);
            button_row(ui, |ui| {
                ui.add_enabled_ui(form.target_id.is_some(), |ui| {
                    if primary_button(ui, "Save Link", p).clicked() {
                        save = true;
                    }
                });
                if secondary_button(ui, "Cancel", p).clicked() {
                    form.open = false;
                }
            });
        });

    if !open {
        app.link_form.open = false;
    }
    if save {
        app.save_link_form();
    }
}

fn render_attach_ticket_modal(app: &mut LoomApp, ctx: &egui::Context, p: &Palette) {
    if !app.attach_form.open {
        return;
    }
    let unit_id = app.attach_form.unit_id.clone();
    let mut open = true;
    let mut pick: Option<String> = None;

    modal("Attach Ticket", 480.0)
        .open(&mut open)
        .show(ctx, |ui| {
            ui.add(
                egui::TextEdit::singleline(&mut app.attach_form.query)
                    .hint_text("Search tickets…")
                    .desired_width(f32::INFINITY),
            );
            ui.add_space(6.0);
            let q = app.attach_form.query.trim().to_lowercase();
            let available: Vec<&Ticket> = app
                .tickets
                .iter()
                .filter(|t| app.unit_for_ticket(&t.id).is_none())
                .filter(|t| matches_ticket(t, &q))
                .take(50)
                .collect();
            egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                if available.is_empty() {
                    ui.label(
                        RichText::new("No unattached tickets match. Tickets already in a unit are hidden.")
                            .size(12.0)
                            .color(p.text_muted),
                    );
                }
                for t in available {
                    ui.horizontal(|ui| {
                        provider_badge(ui, Some(t), p);
                        if ui
                            .selectable_label(false, format!("{} · {}", t.external_key, t.title))
                            .clicked()
                        {
                            pick = Some(t.id.clone());
                        }
                    });
                }
            });
        });

    if !open {
        app.attach_form.open = false;
    }
    if let Some(tid) = pick {
        app.attach_ticket(&unit_id, &tid);
    }
}

fn render_archive_modal(app: &mut LoomApp, ctx: &egui::Context, p: &Palette) {
    let Some(unit_id) = app.archive_form.unit_id.clone() else {
        return;
    };
    let Some(unit) = app.unit(&unit_id).cloned() else {
        app.archive_form = Default::default();
        return;
    };
    if unit.status == UnitStatus::Archived {
        app.archive_form = Default::default();
        return;
    }
    let has_ticket = unit.ticket_id.is_some();
    let label = app.unit_label(&unit);
    let mut open = true;
    let mut confirm = false;

    modal("Archive Unit", 520.0)
        .open(&mut open)
        .show(ctx, |ui| {
            ui.label(RichText::new(&label).strong().color(p.text));
            ui.label(
                RichText::new("Running sessions will be stopped. Archived units leave the board and graph but can be restored.")
                    .size(12.0)
                    .color(p.text_muted),
            );
            ui.add_space(8.0);
            let form = &mut app.archive_form;
            if has_ticket {
                ui.checkbox(&mut form.post_summary, "Post a summary comment to the ticket");
            }

            if form.inspecting {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Checking worktrees for uncommitted work…").size(12.0));
                });
            } else if !form.reports.is_empty() {
                ui.checkbox(&mut form.remove_worktrees, "Remove session worktrees and branches");
                ui.add_space(4.0);
                for r in &form.reports {
                    egui::Frame::NONE
                        .fill(p.card)
                        .stroke(Stroke::new(1.0_f32, p.border_subtle))
                        .corner_radius(egui::CornerRadius::same(6))
                        .inner_margin(egui::Margin::same(8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&r.session_title).size(12.5).color(p.text));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    match &r.state {
                                        Err(_) => pill_badge(ui, "check failed", p.failed, p.failed_soft),
                                        Ok(s) if !s.exists => pill_badge(ui, "missing", p.text_muted, p.elevated),
                                        Ok(s) if s.is_safe_to_remove() => {
                                            pill_badge(ui, "clean", p.finished, p.finished_soft)
                                        }
                                        Ok(s) => {
                                            if s.unpushed_commits > 0 {
                                                pill_badge(
                                                    ui,
                                                    &format!("{} unpushed", s.unpushed_commits),
                                                    p.needs_you,
                                                    p.needs_you_soft,
                                                );
                                            }
                                            if s.dirty {
                                                pill_badge(ui, "uncommitted", p.needs_you, p.needs_you_soft);
                                            }
                                        }
                                    }
                                });
                            });
                            let detail = match &r.state {
                                Ok(s) => format!(
                                    "{}{}",
                                    s.path,
                                    s.branch.as_deref().map(|b| format!(" · {b}")).unwrap_or_default()
                                ),
                                Err(e) => e.clone(),
                            };
                            ui.add(
                                egui::Label::new(RichText::new(detail).size(11.0).color(p.text_muted))
                                    .truncate(),
                            );
                        });
                    ui.add_space(4.0);
                }
                let unsafe_count = form
                    .reports
                    .iter()
                    .filter(|r| r.state.is_ok() && !r.is_safe())
                    .count();
                if form.remove_worktrees && unsafe_count > 0 {
                    ui.add_space(4.0);
                    ui.checkbox(
                        &mut form.force,
                        RichText::new(format!(
                            "Also force-remove {unsafe_count} worktree(s) with unsaved work (discards changes)"
                        ))
                        .color(p.failed),
                    );
                    if !form.force {
                        ui.label(
                            RichText::new("Worktrees with unsaved work will be kept.")
                                .size(11.5)
                                .color(p.text_muted),
                        );
                    }
                }
            }

            ui.add_space(10.0);
            ui.separator();
            ui.add_space(6.0);
            let inspecting = form.inspecting;
            button_row(ui, |ui| {
                ui.add_enabled_ui(!inspecting, |ui| {
                    if danger_button(ui, "Archive Unit", p).clicked() {
                        confirm = true;
                    }
                });
                if secondary_button(ui, "Cancel", p).clicked() {
                    form.unit_id = None;
                }
            });
        });

    if !open {
        app.archive_form = Default::default();
    }
    if confirm {
        app.confirm_archive();
    }
}

fn render_hosts_modal(app: &mut LoomApp, ctx: &egui::Context, p: &Palette) {
    if !app.show_hosts_modal {
        return;
    }
    let mut open = app.show_hosts_modal;
    let hosts = app.hosts.clone();
    let rex_map = app.rex_status.lock().expect("rex map").clone();
    let mut install_target: Option<Host> = None;
    let mut refresh = false;

    egui::Window::new("Hosts & Rex Servers")
        .open(&mut open)
        .collapsible(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .default_width(500.0)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Discovered from ~/.ssh/config")
                        .size(12.0)
                        .color(p.text_muted),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if secondary_button(ui, "Check Rex Availability", p).clicked() {
                        refresh = true;
                    }
                });
            });
            ui.add_space(6.0);
            ui.separator();
            ui.add_space(6.0);

            for h in hosts {
                egui::Frame::NONE
                    .fill(p.card)
                    .stroke(Stroke::new(1.0_f32, p.border_subtle))
                    .corner_radius(egui::CornerRadius::same(8))
                    .inner_margin(egui::Margin::same(10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let uri = h.ssh_uri.as_deref().unwrap_or("local");
                            ui.vertical(|ui| {
                                ui.label(RichText::new(&h.name).strong().color(p.text));
                                ui.label(RichText::new(uri).size(11.5).color(p.text_muted));
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if h.ssh_uri.is_some()
                                    && secondary_button(ui, "Install Rex", p).clicked()
                                {
                                    install_target = Some(h.clone());
                                }
                                match rex_map.get(&h.id) {
                                    Some(true) => pill_badge(ui, "rex ready", p.finished, p.finished_soft),
                                    Some(false) => {
                                        pill_badge(ui, "rex missing", p.needs_you, p.needs_you_soft)
                                    }
                                    None => pill_badge(ui, "unchecked", p.text_muted, p.elevated),
                                }
                            });
                        });
                    });
                ui.add_space(6.0);
            }
        });
    app.show_hosts_modal = open;
    if refresh {
        app.check_rex_hosts();
    }
    if let Some(h) = install_target {
        app.install_rex_on_host(h);
    }
}

fn render_delete_confirm_modal(app: &mut LoomApp, ctx: &egui::Context, p: &Palette) {
    let Some(sid) = app.pending_delete_session_id.clone() else {
        return;
    };
    let sess = app.session(&sid).cloned();
    let title = sess
        .as_ref()
        .map(|s| s.title.clone())
        .unwrap_or_else(|| "this session".into());
    let worktree = sess.as_ref().and_then(|s| s.worktree_path.clone());

    let mut open = true;
    modal("Delete Session?", 380.0)
        .open(&mut open)
        .show(ctx, |ui| {
            ui.label(
                RichText::new(format!(
                    "Delete \"{title}\" and its chat history? This cannot be undone."
                ))
                .size(13.0)
                .color(p.text_secondary),
            );
            if let Some(wt) = &worktree {
                ui.label(
                    RichText::new(format!(
                        "Its git worktree at {wt} is left on disk. Archive the unit instead to clean it up safely."
                    ))
                    .size(11.5)
                    .color(p.text_muted),
                );
            }
            ui.add_space(12.0);
            button_row(ui, |ui| {
                if danger_button(ui, "Delete Session", p).clicked() {
                    app.delete_session(&sid);
                    app.pending_delete_session_id = None;
                }
                if secondary_button(ui, "Cancel", p).clicked() {
                    app.pending_delete_session_id = None;
                }
            });
        });
    if !open {
        app.pending_delete_session_id = None;
    }
}
