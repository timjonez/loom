use crate::app::{DirPickTarget, LinkChoice, LoomApp};
use crate::theme::Palette;
use crate::views::board::{provider_badge, render_workstream_detail_modal};
use crate::views::history::render_session_history_modal;
use crate::views::question::render_session_question_modal;
use crate::views::tracker::render_ticket_detail_modal;
use crate::widgets::{
    danger_button, directory_input, pill_badge, primary_button, search_bar, secondary_button, text_area,
    text_input,
};
use eframe::egui::{self, RichText, Stroke};
use loom_core::dirs::join_dir;
use loom_core::models::{Host, Ticket, WorkstreamStatus};

pub fn render_modals(app: &mut LoomApp, ctx: &egui::Context, p: &Palette) {
    render_ticket_detail_modal(app, ctx, p);
    render_new_workstream_modal(app, ctx, p);
    render_workstream_detail_modal(app, ctx, p);
    render_session_question_modal(app, ctx, p);
    render_edit_workstream_modal(app, ctx, p);
    render_delete_workstream_confirm_modal(app, ctx, p);
    render_rename_session_modal(app, ctx, p);
    render_add_session_modal(app, ctx, p);
    render_dir_browser_modal(app, ctx, p);
    render_session_history_modal(app, ctx, p);
    render_link_modal(app, ctx, p);
    render_attach_ticket_modal(app, ctx, p);
    render_archive_modal(app, ctx, p);
    render_add_host_modal(app, ctx, p);
    render_delete_confirm_modal(app, ctx, p);
    render_archive_session_confirm_modal(app, ctx, p);
}

fn modal_width(ctx: &egui::Context, preferred: f32) -> f32 {
    let max_viewport = (ctx.content_rect().width() - 48.0).max(240.0);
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
    let resp = egui::Window::new(title)
        .order(order)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .default_width(w)
        .min_width(w)
        .max_width(w)
        .open(open)
        .show(ctx, |ui| {
            // egui 0.38 treats Window min/max width as the outer size, so the
            // content must fit inside the frame margins or it overflows the title bar.
            let content_w = ui.available_width();
            ui.set_width(content_w);
            ui.set_max_width(content_w);
            add_contents(ui);
        });
    if let Some(inner) = resp {
        let layer_id = inner.response.layer_id;
        ctx.move_to_top(layer_id);
        if ctx.memory(|m| m.areas().top_layer_id(order)) != Some(layer_id) {
            ctx.request_repaint();
        }
    }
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
                    app.set_new_workstream_host(h);
                }
                ui.end_row();

                field_label(ui, "Default directory", p);
                if directory_input(ui, &mut app.new_workstream.cwd, field_w, p) {
                    browse = true;
                }
                ui.end_row();

                field_label(ui, "Details (optional)", p);
                text_area(ui, &mut app.new_workstream.details, "Notes, goals, links…", field_w, 3, p);
                ui.end_row();
            });

        ui.add_space(10.0);
        ui.separator();
        ui.add_space(6.0);
        button_row(ui, |ui| {
            let creating = app.new_workstream.creating;
            ui.add_enabled_ui(!creating, |ui| {
                let label = if creating { "Creating…" } else { "Create Workstream" };
                if primary_button(ui, label, p).clicked() {
                    create = true;
                }
            });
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

fn render_edit_workstream_modal(app: &mut LoomApp, ctx: &egui::Context, p: &Palette) {
    if !app.edit_workstream.open {
        return;
    }
    let Some(workstream) = app.workstream(&app.edit_workstream.workstream_id).cloned() else {
        app.edit_workstream.open = false;
        return;
    };
    let hosts = app.session_hosts(&workstream);
    let profiles = app.profiles.clone();
    let is_remote = crate::app::host_server_key(&workstream.default_host_id).is_some();
    let mut open = true;
    let mut save = false;
    let mut delete = false;
    let mut browse = false;
    let mut new_host: Option<String> = None;

    show_modal(ctx, "Edit Workstream", 520.0, &mut open, |ui| {
        if let Some(t) = app.ticket_for_workstream(&workstream) {
            ui.label(
                RichText::new(format!("{} · {}", t.external_key, t.title))
                    .size(12.5)
                    .color(p.text_muted),
            );
            ui.add_space(6.0);
        }
        let field_w = (ui.available_width() - 130.0).clamp(140.0, 300.0);
        let form = &mut app.edit_workstream;
        egui::Grid::new("edit_workstream_grid")
            .num_columns(2)
            .spacing([14.0, 10.0])
            .show(ui, |ui| {
                field_label(ui, "Title", p);
                ui.vertical(|ui| {
                    text_input(ui, &mut form.title, "e.g. Fix flaky tests", field_w, false, p);
                    if form.title.trim().is_empty() {
                        ui.label(RichText::new("Give the workstream a title.").size(11.5).color(p.failed));
                    }
                });
                ui.end_row();

                field_label(ui, "Default host", p);
                new_host = host_combo(ui, "edit_workstream_host", &hosts, &form.host_id, field_w);
                ui.end_row();

                field_label(ui, "Default directory", p);
                ui.vertical(|ui| {
                    if directory_input(ui, &mut form.cwd, field_w, p) {
                        browse = true;
                    }
                    if form.cwd.trim().is_empty() {
                        ui.label(RichText::new("Set a directory for new sessions.").size(11.5).color(p.failed));
                    }
                });
                ui.end_row();

                field_label(ui, "Details (optional)", p);
                text_area(ui, &mut form.details, "Notes, goals, links…", field_w, 3, p);
                ui.end_row();

                if !is_remote && profiles.len() > 1 {
                    field_label(ui, "Profile", p);
                    let current_name = profiles
                        .iter()
                        .find(|pr| pr.id == form.profile_id)
                        .map(|pr| pr.name.as_str())
                        .unwrap_or("Default");
                    egui::ComboBox::from_id_salt("edit_workstream_profile")
                        .selected_text(current_name)
                        .width(field_w)
                        .show_ui(ui, |ui| {
                            for pr in &profiles {
                                ui.selectable_value(&mut form.profile_id, pr.id.clone(), &pr.name);
                            }
                        });
                    ui.end_row();
                }
            });
        ui.add_space(4.0);
        ui.label(
            RichText::new("New sessions start from these defaults. Existing sessions keep their own host and directory.")
                .size(11.5)
                .color(p.text_muted),
        );
        ui.add_space(8.0);
        ui.checkbox(&mut form.muted, "Mute desktop notifications for this workstream");

        let can_save = !form.title.trim().is_empty() && !form.cwd.trim().is_empty();
        ui.add_space(10.0);
        ui.separator();
        ui.add_space(6.0);
        button_row(ui, |ui| {
            ui.add_enabled_ui(can_save, |ui| {
                if primary_button(ui, "Save", p).clicked() {
                    save = true;
                }
            });
            if secondary_button(ui, "Cancel", p).clicked() {
                form.open = false;
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                if danger_button(ui, "Delete Workstream…", p).clicked() {
                    delete = true;
                }
            });
        });
    });

    if let Some(h) = new_host {
        app.set_edit_workstream_host(h);
    }
    if browse {
        app.browse_directory(DirPickTarget::EditWorkstream, ctx);
    }
    if !open {
        app.edit_workstream.open = false;
    }
    if delete {
        app.edit_workstream.open = false;
        app.pending_delete_workstream_id = Some(workstream.id.clone());
    } else if save {
        app.save_edit_workstream();
    }
}

fn render_delete_workstream_confirm_modal(app: &mut LoomApp, ctx: &egui::Context, p: &Palette) {
    let Some(wid) = app.pending_delete_workstream_id.clone() else {
        return;
    };
    let Some(workstream) = app.workstream(&wid).cloned() else {
        app.pending_delete_workstream_id = None;
        return;
    };
    let label = app.workstream_label(&workstream);
    let sessions = app.workstream_sessions(&wid);
    let running = sessions.iter().filter(|s| s.status.is_running()).count();
    let worktrees = sessions.iter().filter(|s| s.worktree_path.is_some()).count();
    let archived = workstream.status == WorkstreamStatus::Archived;

    let mut open = true;
    let mut confirm = false;
    let mut archive_instead = false;
    show_modal(ctx, "Delete Workstream?", 440.0, &mut open, |ui| {
        ui.label(RichText::new(&label).strong().color(p.text));
        ui.add_space(4.0);
        let mut what = format!(
            "Deletes the workstream, its {} session(s) and its links. This cannot be undone.",
            sessions.len()
        );
        if running > 0 {
            what.push_str(&format!(" {running} running session(s) will be stopped."));
        }
        ui.label(RichText::new(what).size(13.0).color(p.text_secondary));
        if worktrees > 0 {
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!(
                    "{worktrees} session worktree(s) stay on disk. Archive instead to remove clean ones safely."
                ))
                .size(11.5)
                .color(p.text_muted),
            );
        }
        ui.add_space(12.0);
        button_row(ui, |ui| {
            if danger_button(ui, "Delete Workstream", p).clicked() {
                confirm = true;
            }
            if secondary_button(ui, "Cancel", p).clicked() {
                app.pending_delete_workstream_id = None;
            }
            if !archived && worktrees > 0 && secondary_button(ui, "Archive Instead…", p).clicked() {
                archive_instead = true;
            }
        });
    });
    if !open {
        app.pending_delete_workstream_id = None;
    }
    if confirm {
        app.pending_delete_workstream_id = None;
        app.delete_workstream(&wid);
    } else if archive_instead {
        app.pending_delete_workstream_id = None;
        app.open_archive(&wid);
    }
}

fn render_rename_session_modal(app: &mut LoomApp, ctx: &egui::Context, p: &Palette) {
    if !app.rename_session.open {
        return;
    }
    if app.session(&app.rename_session.session_id).is_none() {
        app.rename_session.open = false;
        return;
    }
    let mut open = true;
    let mut save = false;
    show_modal(ctx, "Rename Session", 400.0, &mut open, |ui| {
        let form = &mut app.rename_session;
        let w = ui.available_width();
        let resp = text_input(ui, &mut form.title, "e.g. Tests, Agent, Shell", w, false, p);
        if !resp.has_focus() && !resp.lost_focus() {
            resp.request_focus();
        }
        let blank = form.title.trim().is_empty();
        if blank {
            ui.label(RichText::new("Give the session a title.").size(11.5).color(p.failed));
        }
        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !blank {
            save = true;
        }
        ui.add_space(10.0);
        button_row(ui, |ui| {
            ui.add_enabled_ui(!blank, |ui| {
                if primary_button(ui, "Rename", p).clicked() {
                    save = true;
                }
            });
            if secondary_button(ui, "Cancel", p).clicked() {
                form.open = false;
            }
        });
    });
    if !open {
        app.rename_session.open = false;
    }
    if save {
        app.save_rename_session();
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
    let hosts = app.session_hosts(&workstream);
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
            let can_create = !form.cwd.trim().is_empty() && !form.creating;
            ui.add_space(10.0);
            ui.separator();
            ui.add_space(6.0);
            button_row(ui, |ui| {
                ui.add_enabled_ui(can_create, |ui| {
                    if primary_button(ui, if form.creating { "Creating…" } else { "Create Session" }, p).clicked() {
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
/// One path box drives it: the text after the last `/` filters the folder
/// before it, Tab completes into the highlighted folder, Enter picks.
fn render_dir_browser_modal(app: &mut LoomApp, ctx: &egui::Context, p: &Palette) {
    if !app.dir_browser.open {
        return;
    }
    let target_open = match app.dir_browser.target {
        DirPickTarget::NewWorkstream => app.new_workstream.open,
        DirPickTarget::EditWorkstream => app.edit_workstream.open,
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
    let mut select: Option<String> = None;
    let query_before = app.dir_browser.query.clone();
    let highlight_before = app.dir_browser.highlight;

    show_modal_ordered(ctx, "Choose Directory", 520.0, egui::Order::Foreground, &mut open, |ui| {
        let b = &mut app.dir_browser;
        let input_id = egui::Id::unique("dir_browser_query");
        let focused = ui.memory(|m| m.has_focus(input_id));
        let mut scroll_to_highlight = false;
        if focused {
            let (tab, up, down, enter) = ui.input_mut(|i| {
                (
                    i.consume_key(egui::Modifiers::NONE, egui::Key::Tab),
                    i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                    i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                    i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
                )
            });
            if up || down {
                b.move_highlight(if up { -1 } else { 1 });
                scroll_to_highlight = true;
            }
            if tab && let Some(name) = b.highlighted().map(|d| d.name.clone()) {
                b.descend(&name);
            }
            if enter {
                select = b.selection();
            }
        }

        ui.label(RichText::new(format!("On {host_label}")).size(12.0).color(p.text_muted));
        ui.add_space(2.0);
        dir_breadcrumbs(ui, b, p);
        ui.add_space(4.0);

        let output = egui::TextEdit::singleline(&mut b.query)
            .id(input_id)
            .margin(egui::Margin::symmetric(10, 7))
            .font(egui::FontId::monospace(13.0))
            .text_color(p.text)
            .background_color(p.card)
            .hint_text(RichText::new("~/path/to/folder").size(12.5).color(p.text_muted))
            .desired_width(ui.available_width())
            .show(ui);
        if b.cursor_to_end {
            b.cursor_to_end = false;
            let mut state = output.state;
            let end = egui::text::CCursor::new(b.query.chars().count());
            state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
            state.store(ui.ctx(), input_id);
            ui.memory_mut(|m| m.request_focus(input_id));
        }
        if output.response.changed() {
            b.highlight = 0;
        }

        if !b.recent.is_empty() {
            ui.add_space(4.0);
            let mut jump: Option<String> = None;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                ui.label(RichText::new("Recent").size(11.5).color(p.text_muted));
                for dir in &b.recent {
                    let name = dir.rsplit('/').find(|s| !s.is_empty()).unwrap_or(dir);
                    let chip = ui
                        .add(
                            egui::Button::new(RichText::new(name).size(11.5).color(p.text_secondary))
                                .fill(p.elevated)
                                .stroke(Stroke::new(1.0_f32, p.border_subtle))
                                .corner_radius(egui::CornerRadius::same(10)),
                        )
                        .on_hover_text(dir);
                    if chip.clicked() {
                        jump = Some(format!("{dir}/"));
                    }
                }
            });
            if let Some(q) = jump {
                b.set_query(q);
            }
        }

        ui.add_space(6.0);
        let mut descend: Option<String> = None;
        egui::Frame::NONE
            .fill(p.card)
            .stroke(Stroke::new(1.0_f32, p.border_subtle))
            .corner_radius(egui::CornerRadius::same(6))
            .inner_margin(egui::Margin::same(4))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("dir_browser_list")
                    .min_scrolled_height(280.0)
                    .max_height(280.0)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.set_min_height(280.0);
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let muted = |ui: &mut egui::Ui, text: String, color| {
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                ui.add_space(8.0);
                                ui.label(RichText::new(text).size(12.0).color(color));
                            });
                        };
                        let listing_path = match b.current() {
                            None => {
                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    ui.add_space(8.0);
                                    ui.spinner();
                                    ui.label(RichText::new("Loading…").size(12.0).color(p.text_muted));
                                });
                                return;
                            }
                            Some(Err(e)) => {
                                muted(ui, e.clone(), p.failed);
                                muted(ui, "Fix the path, or Backspace to go up.".into(), p.text_muted);
                                return;
                            }
                            Some(Ok(l)) => l.path.clone(),
                        };
                        let matches = b.matches();
                        if matches.is_empty() {
                            let msg = if b.partial().is_empty() {
                                "No subfolders. Press Enter to choose this one.".to_string()
                            } else {
                                format!("No folders match \u{201c}{}\u{201d}", b.partial())
                            };
                            muted(ui, msg, p.text_muted);
                            return;
                        }
                        let hl = b.highlight.min(matches.len() - 1);
                        for (i, d) in matches.iter().enumerate() {
                            let row = dir_row(ui, &d.name, d.is_repo, i == hl, p);
                            if i == hl && scroll_to_highlight {
                                row.row.scroll_to_me(None);
                            }
                            if row.select || row.row.double_clicked() {
                                select = Some(join_dir(&listing_path, &d.name));
                            } else if row.row.clicked() {
                                descend = Some(d.name.clone());
                            }
                        }
                    });
            });
        if let Some(name) = descend {
            b.descend(&name);
        }

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Tab open folder · Up/Down move · Enter choose")
                    .size(11.5)
                    .color(p.text_muted),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.checkbox(&mut b.show_hidden, "Hidden").changed() {
                    b.highlight = 0;
                }
            });
        });

        ui.add_space(6.0);
        ui.separator();
        ui.add_space(6.0);
        let picked = b.selection();
        button_row(ui, |ui| {
            ui.add_enabled_ui(picked.is_some(), |ui| {
                if primary_button(ui, "Choose", p).clicked() {
                    select = picked.clone();
                }
            });
            if secondary_button(ui, "Cancel", p).clicked() {
                b.open = false;
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                let text = picked.as_deref().unwrap_or("");
                ui.label(RichText::new(text).size(12.0).monospace().color(p.text_secondary));
            });
        });
    });

    if !open {
        app.dir_browser.open = false;
    }
    if let Some(path) = select {
        app.dir_browser_select(path);
    } else if app.dir_browser.query != query_before || app.dir_browser.highlight != highlight_before {
        app.dir_browser_sync();
    }
}

/// Clickable segments of the resolved directory being listed.
fn dir_breadcrumbs(ui: &mut egui::Ui, b: &mut crate::app::DirBrowser, p: &Palette) {
    let path = match b.current() {
        Some(Ok(l)) => l.path.clone(),
        _ => String::new(),
    };
    let mut jump: Option<String> = None;
    ui.horizontal(|ui| {
        ui.set_min_height(18.0);
        ui.spacing_mut().item_spacing.x = 2.0;
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
        let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        let crumb = |ui: &mut egui::Ui, label: &str, last: bool| {
            let color = if last { p.text } else { p.text_secondary };
            ui.add(egui::Button::new(RichText::new(label).size(12.0).color(color)).frame(false))
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
        };
        if path.is_empty() {
            return;
        }
        if crumb(ui, "/", segments.is_empty()) {
            jump = Some("/".into());
        }
        let mut acc = String::new();
        for (i, seg) in segments.iter().enumerate() {
            acc.push('/');
            acc.push_str(seg);
            if i > 0 {
                ui.label(RichText::new("/").size(12.0).color(p.text_muted));
            }
            if crumb(ui, seg, i + 1 == segments.len()) {
                jump = Some(format!("{acc}/"));
            }
        }
    });
    if let Some(q) = jump {
        b.set_query(q);
    }
}

struct DirRow {
    row: egui::Response,
    /// The row's inline Choose button was clicked.
    select: bool,
}

fn dir_row(ui: &mut egui::Ui, name: &str, is_repo: bool, highlighted: bool, p: &Palette) -> DirRow {
    let (rect, row) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 26.0), egui::Sense::click());
    let hovered = ui.rect_contains_pointer(rect);
    let painter = ui.painter_at(rect);
    if highlighted {
        painter.rect_filled(rect, 4.0, p.accent_soft);
    } else if hovered {
        painter.rect_filled(rect, 4.0, p.card_hover);
    }

    // Folder glyph: a tab over a body.
    let icon_color = if is_repo { p.accent } else { p.text_muted };
    let c = egui::pos2(rect.left() + 16.0, rect.center().y);
    let body = egui::Rect::from_center_size(c + egui::vec2(0.0, 1.0), egui::vec2(13.0, 9.0));
    let tab = egui::Rect::from_min_size(body.left_top() - egui::vec2(0.0, 2.0), egui::vec2(6.0, 3.0));
    painter.rect_filled(tab, 1.0, icon_color);
    painter.rect_filled(body, 1.5, icon_color);

    let text_color = if highlighted { p.text } else { p.text_secondary };
    let galley = painter.layout_no_wrap(name.to_string(), egui::FontId::proportional(13.0), text_color);
    let text_pos = egui::pos2(rect.left() + 30.0, rect.center().y - galley.size().y / 2.0);
    let name_end = text_pos.x + galley.size().x;
    painter.galley(text_pos, galley, text_color);

    if is_repo {
        let badge = painter.layout_no_wrap("git".into(), egui::FontId::proportional(10.5), p.text_muted);
        let r = egui::Rect::from_min_size(
            egui::pos2(name_end + 8.0, rect.center().y - 8.0),
            egui::vec2(badge.size().x + 10.0, 16.0),
        );
        painter.rect_stroke(r, 8.0, Stroke::new(1.0_f32, p.border), egui::StrokeKind::Inside);
        painter.galley(r.center() - badge.size() / 2.0, badge, p.text_muted);
    }

    // Painted and hit-tested by hand: adding a real widget here would take
    // layout space and push the rows below it down.
    let mut select = false;
    if hovered {
        let label = painter.layout_no_wrap("Choose".into(), egui::FontId::proportional(11.5), p.text_secondary);
        let size = label.size() + egui::vec2(16.0, 6.0);
        let btn = egui::Rect::from_min_size(
            egui::pos2(rect.right() - size.x - 6.0, rect.center().y - size.y / 2.0),
            size,
        );
        let resp = ui.interact(btn, row.id.with("choose"), egui::Sense::click());
        let fill = if resp.hovered() { p.card_hover } else { p.elevated };
        painter.rect(btn, 5.0, fill, Stroke::new(1.0_f32, p.border), egui::StrokeKind::Inside);
        painter.galley(btn.center() - label.size() / 2.0, label, p.text_secondary);
        select = resp.clicked();
    }
    DirRow { row: row.on_hover_cursor(egui::CursorIcon::PointingHand), select }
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
        .filter(|u| u.id != workstream.id && app.can_link(&workstream.id, &u.id))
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
            let form = &mut app.archive_form;

            if form.inspecting {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Checking worktrees for uncommitted work…").size(12.0));
                });
            } else if !form.reports.is_empty() {
                ui.add_space(8.0);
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

fn render_add_host_modal(app: &mut LoomApp, ctx: &egui::Context, p: &Palette) {
    if !app.add_host.open {
        return;
    }
    let mut open = true;
    let mut cancel = false;
    let mut submit = false;

    show_modal(ctx, "Add SSH Host", 480.0, &mut open, |ui| {
        ui.label(
            RichText::new(
                "Add a remote machine accessible over SSH. Only hosts you explicitly add appear here.",
            )
            .size(12.0)
            .color(p.text_muted),
        );
        ui.add_space(10.0);

        let field_w = (ui.available_width() - 150.0).clamp(140.0, 310.0);
        let mut enter_pressed = false;
        egui::Grid::new("add_ssh_host_grid")
            .num_columns(2)
            .spacing([14.0, 10.0])
            .show(ui, |ui| {
                field_label(ui, "Name / Alias", p);
                let name_resp = text_input(
                    ui,
                    &mut app.add_host.name,
                    "e.g. devbox",
                    field_w,
                    false,
                    p,
                );
                if app.add_host.focus_name {
                    name_resp.request_focus();
                    app.add_host.focus_name = false;
                }
                if name_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    enter_pressed = true;
                }
                ui.end_row();

                field_label(ui, "SSH Target", p);
                let uri_resp = text_input(
                    ui,
                    &mut app.add_host.uri,
                    "user@host or ssh://user@host",
                    field_w,
                    false,
                    p,
                );
                if uri_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    enter_pressed = true;
                }
                ui.end_row();

                field_label(ui, "Repo Root (optional)", p);
                let repo_resp = text_input(
                    ui,
                    &mut app.add_host.repo_root,
                    "/home/tim/Projects",
                    field_w,
                    false,
                    p,
                );
                if repo_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    enter_pressed = true;
                }
                ui.end_row();
            });

        if enter_pressed {
            submit = true;
        }

        if let Some(err) = &app.add_host.error {
            ui.add_space(8.0);
            ui.label(RichText::new(err).size(12.0).color(p.failed));
        }

        ui.add_space(12.0);
        ui.separator();
        ui.add_space(6.0);
        button_row(ui, |ui| {
            if primary_button(ui, "Add SSH Host", p).clicked() {
                submit = true;
            }
            if secondary_button(ui, "Cancel", p).clicked() {
                cancel = true;
            }
        });
    });

    if !open || cancel {
        app.add_host.open = false;
        app.add_host.error = None;
    } else if submit {
        app.add_ssh_host();
    }
}
