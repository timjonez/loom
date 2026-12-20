use crate::app::{DirPickTarget, LinkChoice, LoomApp};
use crate::theme::Palette;
use crate::views::board::{provider_badge, render_workstream_detail_modal};
use crate::views::tracker::render_ticket_detail_modal;
use crate::widgets::{
    danger_button, directory_input, pill_badge, primary_button, search_bar, secondary_button, text_input,
};
use eframe::egui::{self, RichText, Stroke};
use loom_core::dirs::{join_dir, parent_dir};
use loom_core::models::{Host, Ticket, WorkstreamStatus};

pub fn render_modals(app: &mut LoomApp, ctx: &egui::Context, p: &Palette) {
    render_workstream_detail_modal(app, ctx, p);
    render_ticket_detail_modal(app, ctx, p);
    render_new_workstream_modal(app, ctx, p);
    render_add_session_modal(app, ctx, p);
    render_dir_browser_modal(app, ctx, p);
    render_link_modal(app, ctx, p);
    render_attach_ticket_modal(app, ctx, p);
    render_archive_modal(app, ctx, p);
    render_delete_confirm_modal(app, ctx, p);
    render_archive_session_confirm_modal(app, ctx, p);
}

fn modal_width(ctx: &egui::Context, preferred: f32) -> f32 {
    let max_viewport = (ctx.screen_rect().width() - 48.0).max(240.0);
    preferred.min(max_viewport)
}

fn show_modal(
    ctx: &egui::Context,
    title: &str,
    width: f32,
    open: &mut bool,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    show_modal_ordered(ctx, title, width, egui::Order::Middle, open, add_contents);
}

/// `show_modal` on a chosen layer, for modals opened on top of another modal.
fn show_modal_ordered(
    ctx: &egui::Context,
    title: &str,
    width: f32,
    order: egui::Order,
    open: &mut bool,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    let w = modal_width(ctx, width);
    egui::Window::new(title)
        .order(order)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .default_width(w)
        .min_width(w)
        .max_width(w)
        .open(open)
        .show(ctx, |ui| {
            ui.set_width(w);
            ui.set_max_width(w);
            add_contents(ui);
        });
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

fn host_combo(
    ui: &mut egui::Ui,
    id: &str,
    hosts: &[Host],
    selected: &str,
    width: f32,
) -> Option<String> {
    let label = hosts
        .iter()
        .find(|h| h.id == selected)
        .map(host_display)
        .unwrap_or_else(|| selected.to_string());
    let mut changed = None;
    egui::ComboBox::from_id_salt(id)
        .selected_text(label)
        .width(width)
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

fn render_new_workstream_modal(app: &mut LoomApp, ctx: &egui::Context, p: &Palette) {
    if !app.new_workstream.open {
        return;
    }
    let mut open = true;
    let mut create = false;
    let mut open_existing: Option<String> = None;
    let mut browse = false;
    let hosts = app.hosts.clone();

    show_modal(ctx, "New Workstream of Work", 520.0, &mut open, |ui| {
        field_label(ui, "Ticket", p);
        ui.horizontal(|ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            let one_off = app.new_workstream.ticket_id.is_none();
            if ui.selectable_label(one_off, "One-off (no ticket)").clicked() {
                app.new_workstream.ticket_id = None;
            }
            if let Some(t) = app.new_workstream.ticket_id.as_deref().and_then(|t| app.ticket(t)) {
                pill_badge(ui, &format!("{} · {}", t.external_key, t.title), p.accent, p.accent_soft);
            }
        });
        let search_w = ui.available_width();
        search_bar(
            ui,
            &mut app.new_workstream.ticket_query,
            "Search tickets…",
            search_w,
            p,
        );
        let q = app.new_workstream.ticket_query.trim().to_lowercase();
        let mut pick: Option<Ticket> = None;
        egui::ScrollArea::vertical()
            .id_salt("new_workstream_tickets")
            .max_height(180.0)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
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
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                        let existing = app.workstream_for_ticket(&t.id).map(|u| u.id.clone());
                        let selected = app.new_workstream.ticket_id.as_deref() == Some(t.id.as_str());
                        let label = format!("{} · {}", t.external_key, t.title);
                        match existing {
                            Some(uid) => {
                                if ui.small_button("Open existing workstream").clicked() {
                                    open_existing = Some(uid);
                                }
                                ui.add(
                                    egui::Label::new(RichText::new(label).color(p.text_muted))
                                        .truncate(),
                                );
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
                .new_workstream
                .ticket_id
                .as_deref()
                .and_then(|id| app.ticket(id))
                .map(|t| t.title.clone());
            if app.new_workstream.title.trim().is_empty() || prev_title.as_deref() == Some(app.new_workstream.title.as_str()) {
                app.new_workstream.title = t.title.clone();
            }
            app.new_workstream.ticket_id = Some(t.id);
        }

        ui.add_space(8.0);
        let field_w = (ui.available_width() - 130.0).clamp(140.0, 300.0);
        egui::Grid::new("new_workstream_grid")
            .num_columns(2)
            .spacing([14.0, 10.0])
            .show(ui, |ui| {
                field_label(ui, "Title", p);
                text_input(
                    ui,
                    &mut app.new_workstream.title,
                    "e.g. Fix flaky tests",
                    field_w,
                    false,
                    p,
                );
                ui.end_row();

                field_label(ui, "Default host", p);
                if let Some(h) =
                    host_combo(ui, "new_workstream_host", &hosts, &app.new_workstream.host_id, field_w)
                {
                    if let Some(root) = app.default_cwd_for_host(&h) {
                        app.new_workstream.cwd = root;
                    }
                    app.new_workstream.host_id = h;
                }
                ui.end_row();

                field_label(ui, "Default directory", p);
                if directory_input(ui, &mut app.new_workstream.cwd, field_w, p) {
                    browse = true;
                }
                ui.end_row();
            });

        ui.add_space(10.0);
        ui.separator();
        ui.add_space(6.0);
        button_row(ui, |ui| {
            if primary_button(ui, "Create Workstream", p).clicked() {
                create = true;
            }
            if secondary_button(ui, "Cancel", p).clicked() {
                app.new_workstream.open = false;
            }
        });
    });

    if browse {
        app.browse_directory(DirPickTarget::NewWorkstream, ctx);
    }
    if !open {
        app.new_workstream.open = false;
    }
    if let Some(uid) = open_existing {
        app.new_workstream.open = false;
        app.open_workstream(&uid, None);
    } else if create {
        app.create_workstream_from_form();
    }
}

fn render_add_session_modal(app: &mut LoomApp, ctx: &egui::Context, p: &Palette) {
    if !app.add_session.open {
        return;
    }
    let Some(workstream) = app.workstream(&app.add_session.workstream_id).cloned() else {
        app.add_session.open = false;
        return;
    };
    let hosts = app.hosts.clone();
    let mut open = true;
    let mut create = false;
    let mut new_host: Option<String> = None;
    let mut browse = false;

    show_modal(ctx, "Add Session", 460.0, &mut open, |ui| {
            ui.label(RichText::new(app.workstream_label(&workstream)).size(12.5).color(p.text_muted));
            ui.add_space(6.0);
            let field_w = (ui.available_width() - 100.0).clamp(140.0, 300.0);
            let form = &mut app.add_session;
            egui::Grid::new("add_sess_grid")
                .num_columns(2)
                .spacing([14.0, 10.0])
                .show(ui, |ui| {
                    field_label(ui, "Title", p);
                    text_input(
                        ui,
                        &mut form.title,
                        "e.g. Shell, Tests, Agent",
                        field_w,
                        false,
                        p,
                    );
                    ui.end_row();

                    field_label(ui, "Host", p);
                    new_host = host_combo(ui, "add_sess_host", &hosts, &form.host_id, field_w);
                    ui.end_row();

                    field_label(ui, "Directory", p);
                    if directory_input(ui, &mut form.cwd, field_w, p) {
                        browse = true;
                    }
                    ui.end_row();
                });
            ui.add_space(6.0);
            ui.checkbox(&mut form.use_worktree, "Isolate in its own git worktree");
            let can_create = !form.cwd.trim().is_empty();
            ui.add_space(10.0);
            ui.separator();
            ui.add_space(6.0);
            button_row(ui, |ui| {
                ui.add_enabled_ui(can_create, |ui| {
                    if primary_button(ui, "Create Session", p).clicked() {
                        create = true;
                    }
                });
                if secondary_button(ui, "Cancel", p).clicked() {
                    form.open = false;
                }
            });
        });

    if let Some(h) = new_host {
        app.set_add_session_host(h);
    }
    if browse {
        app.browse_directory(DirPickTarget::AddSession, ctx);
    }
    app.probe_worktree_default();
    if !open {
        app.add_session.open = false;
    }
    if create {
        app.create_session_from_form();
    }
}

/// In-app directory browser for SSH hosts, opened from a form's Browse button.
fn render_dir_browser_modal(app: &mut LoomApp, ctx: &egui::Context, p: &Palette) {
    if !app.dir_browser.open {
        return;
    }
    let target_open = match app.dir_browser.target {
        DirPickTarget::NewWorkstream => app.new_workstream.open,
        DirPickTarget::AddSession => app.add_session.open,
    };
    let host_label = app
        .host(&app.dir_browser.host_id)
        .map(host_display)
        .unwrap_or_else(|| app.dir_browser.host_id.clone());
    if !target_open {
        app.dir_browser.open = false;
        return;
    }
    let mut open = true;
    let mut navigate: Option<String> = None;
    let mut select = false;

    show_modal_ordered(ctx, "Choose Directory", 480.0, egui::Order::Foreground, &mut open, |ui| {
        let b = &mut app.dir_browser;
        ui.label(RichText::new(format!("On {host_label}")).size(12.0).color(p.text_muted));
        ui.add_space(4.0);

        ui.horizontal(|ui| {
            let parent = parent_dir(&b.path);
            ui.add_enabled_ui(parent.is_some() && !b.loading, |ui| {
                if secondary_button(ui, "Up", p).on_hover_text("Parent directory").clicked() {
                    navigate = parent.clone();
                }
            });
            let w = ui.available_width();
            let resp = text_input(ui, &mut b.path_input, "~ or /absolute/path", w, false, p);
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                navigate = Some(b.path_input.clone());
            }
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let w = (ui.available_width() - 110.0).max(120.0);
            search_bar(ui, &mut b.filter, "Filter folders…", w, p);
            ui.checkbox(&mut b.show_hidden, "Hidden");
        });
        if let Some(err) = &b.error {
            ui.label(RichText::new(err).size(12.0).color(p.failed));
        }

        ui.add_space(4.0);
        let q = b.filter.trim().to_lowercase();
        egui::Frame::NONE
            .fill(p.card)
            .stroke(Stroke::new(1.0_f32, p.border_subtle))
            .corner_radius(egui::CornerRadius::same(6))
            .inner_margin(egui::Margin::same(6))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("dir_browser_list")
                    .min_scrolled_height(260.0)
                    .max_height(260.0)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.set_min_height(260.0);
                        if b.loading {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(RichText::new("Loading…").size(12.0).color(p.text_muted));
                            });
                        }
                        let visible: Vec<&String> = b
                            .dirs
                            .iter()
                            .filter(|d| b.show_hidden || !d.starts_with('.'))
                            .filter(|d| q.is_empty() || d.to_lowercase().contains(&q))
                            .collect();
                        if !b.loading && visible.is_empty() && b.error.is_none() {
                            ui.label(RichText::new("No subfolders").size(12.0).color(p.text_muted));
                        }
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                        for d in visible {
                            let row = ui.add_sized(
                                [ui.available_width(), 22.0],
                                egui::Button::new(RichText::new(format!("{d}/")).size(12.5).color(p.text))
                                    .frame(false),
                            );
                            if row.clicked() && !b.loading {
                                navigate = Some(join_dir(&b.path, d));
                            }
                        }
                    });
            });

        ui.add_space(10.0);
        ui.separator();
        ui.add_space(6.0);
        button_row(ui, |ui| {
            ui.add_enabled_ui(!b.path.is_empty() && !b.loading, |ui| {
                if primary_button(ui, "Use This Directory", p).clicked() {
                    select = true;
                }
            });
            if secondary_button(ui, "Cancel", p).clicked() {
                b.open = false;
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                ui.label(RichText::new(&b.path).size(12.0).monospace().color(p.text_secondary));
            });
        });
    });

    if !open {
        app.dir_browser.open = false;
    }
    if select {
        app.dir_browser_select();
    } else if let Some(path) = navigate {
        app.dir_browser_navigate(path);
    }
}

fn render_link_modal(app: &mut LoomApp, ctx: &egui::Context, p: &Palette) {
    if !app.link_form.open {
        return;
    }
    let Some(workstream) = app.workstream(&app.link_form.workstream_id).cloned() else {
        app.link_form.open = false;
        return;
    };
    let candidates: Vec<(String, String)> = app
        .active_workstreams()
        .into_iter()
        .filter(|u| u.id != workstream.id)
        .map(|u| (u.id.clone(), app.workstream_label(&u)))
        .collect();
    let mut open = true;
    let mut save = false;

    show_modal(ctx, "Link Workstreams", 440.0, &mut open, |ui| {
            ui.label(RichText::new(app.workstream_label(&workstream)).strong().color(p.text));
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
                .unwrap_or_else(|| "Select a workstream…".into());
            let combo_w = ui.available_width().min(380.0);
            egui::ComboBox::from_id_salt("link_target")
                .selected_text(selected)
                .width(combo_w)
                .show_ui(ui, |ui| {
                    for (id, label) in &candidates {
                        ui.selectable_value(&mut form.target_id, Some(id.clone()), label);
                    }
                });
            if candidates.is_empty() {
                ui.label(RichText::new("No other active workstreams to link to.").size(12.0).color(p.text_muted));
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
    let workstream_id = app.attach_form.workstream_id.clone();
    let mut open = true;
    let mut pick: Option<String> = None;

    show_modal(ctx, "Attach Ticket", 480.0, &mut open, |ui| {
        let search_w = ui.available_width();
        search_bar(
            ui,
            &mut app.attach_form.query,
            "Search tickets…",
            search_w,
            p,
        );
        ui.add_space(6.0);
        let q = app.attach_form.query.trim().to_lowercase();
        let available: Vec<&Ticket> = app
            .tickets
            .iter()
            .filter(|t| app.workstream_for_ticket(&t.id).is_none())
            .filter(|t| matches_ticket(t, &q))
            .take(50)
            .collect();
        egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if available.is_empty() {
                ui.label(
                    RichText::new("No unattached tickets match. Tickets already in a workstream are hidden.")
                        .size(12.0)
                        .color(p.text_muted),
                );
            }
            for t in available {
                ui.horizontal(|ui| {
                    provider_badge(ui, Some(t), p);
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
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
        app.attach_ticket(&workstream_id, &tid);
    }
}

fn render_archive_modal(app: &mut LoomApp, ctx: &egui::Context, p: &Palette) {
    let Some(workstream_id) = app.archive_form.workstream_id.clone() else {
        return;
    };
    let Some(workstream) = app.workstream(&workstream_id).cloned() else {
        app.archive_form = Default::default();
        return;
    };
    if workstream.status == WorkstreamStatus::Archived {
        app.archive_form = Default::default();
        return;
    }
    let has_ticket = workstream.ticket_id.is_some();
    let label = app.workstream_label(&workstream);
    let mut open = true;
    let mut confirm = false;

    show_modal(ctx, "Archive Workstream", 520.0, &mut open, |ui| {
            ui.label(RichText::new(&label).strong().color(p.text));
            ui.label(
                RichText::new("Running sessions will be stopped. Archived workstreams leave the board and graph but can be restored.")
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
                    if danger_button(ui, "Archive Workstream", p).clicked() {
                        confirm = true;
                    }
                });
                if secondary_button(ui, "Cancel", p).clicked() {
                    form.workstream_id = None;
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
    show_modal(ctx, "Delete Session?", 380.0, &mut open, |ui| {
            ui.label(
                RichText::new(format!(
                    "Delete \"{title}\"? Its terminal is closed and this cannot be undone."
                ))
                .size(13.0)
                .color(p.text_secondary),
            );
            if let Some(wt) = &worktree {
                ui.label(
                    RichText::new(format!(
                        "Its git worktree at {wt} is left on disk. Archive the workstream instead to clean it up safely."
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

fn render_archive_session_confirm_modal(app: &mut LoomApp, ctx: &egui::Context, p: &Palette) {
    let Some(sid) = app.pending_archive_session_id.clone() else {
        return;
    };
    let title = app
        .session(&sid)
        .map(|s| s.title.clone())
        .unwrap_or_else(|| "this session".into());

    let mut open = true;
    show_modal(ctx, "Archive Running Session?", 380.0, &mut open, |ui| {
        ui.label(
            RichText::new(format!(
                "\"{title}\" is still running. Archiving stops it and hides it from the sessions list."
            ))
            .size(13.0)
            .color(p.text_secondary),
        );
        ui.label(
            RichText::new("You can restore it later from Archived at the bottom of the list.")
                .size(11.5)
                .color(p.text_muted),
        );
        ui.add_space(12.0);
        button_row(ui, |ui| {
            if danger_button(ui, "Stop & Archive", p).clicked() {
                app.archive_session(&sid);
                app.pending_archive_session_id = None;
            }
            if secondary_button(ui, "Cancel", p).clicked() {
                app.pending_archive_session_id = None;
            }
        });
    });
    if !open {
        app.pending_archive_session_id = None;
    }
}
