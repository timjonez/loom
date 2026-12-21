use crate::app::{BoardFilter, LoomApp};
use crate::keys::LeaderAction;
use crate::theme::{Palette, status_color, status_soft_bg};
use crate::trackers;
use crate::views::chats;
use crate::widgets::{
    centered_column, empty_state_card, pill_badge, primary_button, search_bar, secondary_button,
};
use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke};
use loom_core::models::{
    Session, SessionStatus, Ticket, Workstream, WorkstreamLinkKind, WorkstreamStatus,
};

const CARD_MIN_W: f32 = 300.0;

pub fn render_board(app: &mut LoomApp, ui: &mut egui::Ui, p: &Palette) {
    let workstreams = filtered_workstreams(app);
    let mut open: Option<String> = None;
    let mut add_session: Option<String> = None;
    let mut link: Option<String> = None;
    let mut archive: Option<String> = None;
    let mut edit: Option<String> = None;
    let mut toggle_mute: Option<String> = None;
    let mut unarchive: Option<String> = None;
    let mut delete: Option<String> = None;

    egui::ScrollArea::vertical().show(ui, |ui| {
        egui::Frame::NONE
            .inner_margin(Margin::symmetric(24, 24))
            .show(ui, |ui| {
                centered_column(ui, 1280.0, |ui| {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(RichText::new("Workstreams").size(20.0).strong().color(p.text));
                            ui.label(
                                RichText::new("Each workstream groups the agent sessions for one ticket or one-off task.")
                                    .size(12.5)
                                    .color(p.text_muted),
                            );
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if primary_button(ui, "+ New Workstream", p).clicked() {
                                app.open_new_workstream(None);
                            }
                        });
                    });
                    ui.add_space(14.0);
                    render_filters(app, ui, p);
                    ui.add_space(14.0);

                    if workstreams.is_empty() {
                        let (title, body) = if app.workstreams.is_empty() {
                            (
                                "No workstreams yet",
                                "Create a workstream from a ticket or as a one-off, then add agent sessions to it.",
                            )
                        } else {
                            ("No matching workstreams", "Adjust the filters above to see more workstreams.")
                        };
                        centered_column(ui, 460.0, |ui| {
                            empty_state_card(ui, title, body, p, |ui| {
                                if primary_button(ui, "+ New Workstream", p).clicked() {
                                    app.open_new_workstream(None);
                                }
                            });
                        });
                        return;
                    }

                    let cols = ((ui.available_width() / CARD_MIN_W).floor() as usize).clamp(1, 4);
                    for row in workstreams.chunks(cols) {
                        ui.columns(cols, |columns| {
                            for (col, workstream) in columns.iter_mut().zip(row) {
                                let resp = render_workstream_card(app, col, p, workstream);
                                if resp.clicked() {
                                    open = Some(workstream.id.clone());
                                }
                                resp.context_menu(|ui| {
                                    if ui.button("Open").clicked() {
                                        open = Some(workstream.id.clone());
                                        ui.close_menu();
                                    }
                                    if workstream.status == WorkstreamStatus::Active {
                                        if ui.button("+ Add Session").clicked() {
                                            add_session = Some(workstream.id.clone());
                                            ui.close_menu();
                                        }
                                        if ui.button("Edit…").clicked() {
                                            edit = Some(workstream.id.clone());
                                            ui.close_menu();
                                        }
                                        if ui.button("Link to Workstream…").clicked() {
                                            link = Some(workstream.id.clone());
                                            ui.close_menu();
                                        }
                                        let mute_label = if workstream.muted {
                                            "Unmute Notifications"
                                        } else {
                                            "Mute Notifications"
                                        };
                                        if ui.button(mute_label).clicked() {
                                            toggle_mute = Some(workstream.id.clone());
                                            ui.close_menu();
                                        }
                                        ui.separator();
                                        if ui.button("Archive…").clicked() {
                                            archive = Some(workstream.id.clone());
                                            ui.close_menu();
                                        }
                                    } else if ui.button("Unarchive").clicked() {
                                        unarchive = Some(workstream.id.clone());
                                        ui.close_menu();
                                    }
                                    if ui.button("Delete…").clicked() {
                                        delete = Some(workstream.id.clone());
                                        ui.close_menu();
                                    }
                                });
                            }
                        });
                        ui.add_space(10.0);
                    }
                });
            });
    });

    if let Some(uid) = open {
        app.open_workstream(&uid, None);
    }
    if let Some(uid) = add_session {
        app.open_workstream(&uid, None);
        app.open_add_session(&uid);
    }
    if let Some(uid) = link {
        app.open_link_form(&uid, None);
    }
    if let Some(uid) = archive {
        app.open_archive(&uid);
    }
    if let Some(uid) = edit {
        app.open_edit_workstream(&uid);
    }
    if let Some(uid) = toggle_mute {
        app.toggle_workstream_muted(&uid);
    }
    if let Some(uid) = unarchive {
        app.unarchive_workstream(&uid);
    }
    if let Some(uid) = delete {
        app.pending_delete_workstream_id = Some(uid);
    }
}

fn filtered_workstreams(app: &LoomApp) -> Vec<Workstream> {
    let q = app.board_search.trim().to_lowercase();
    app.workstreams
        .iter()
        .filter(|u| app.board_show_archived || u.status == WorkstreamStatus::Active)
        .filter(|u| match app.board_filter {
            BoardFilter::All => true,
            BoardFilter::Ticketed => u.ticket_id.is_some(),
            BoardFilter::OneOff => u.ticket_id.is_none(),
        })
        .filter(|u| match &app.board_host_filter {
            None => true,
            Some(h) => {
                &u.default_host_id == h
                    || app.sessions.iter().any(|s| {
                        s.workstream_id == u.id && &s.host_id == h && !s.is_archived()
                    })
            }
        })
        .filter(|u| {
            !app.board_needs_you_only
                || app
                    .sessions
                    .iter()
                    .any(|s| {
                        s.workstream_id == u.id
                            && s.status == SessionStatus::NeedsYou
                            && !s.is_archived()
                    })
        })
        .filter(|u| {
            q.is_empty()
                || app.workstream_label(u).to_lowercase().contains(&q)
                || u.default_cwd.to_lowercase().contains(&q)
        })
        .cloned()
        .collect()
}

fn render_filters(app: &mut LoomApp, ui: &mut egui::Ui, p: &Palette) {
    ui.horizontal_wrapped(|ui| {
        filter_chip(ui, &mut app.board_filter, BoardFilter::All, "All", p);
        let tracker_chip_label = app
            .active_tracker
            .as_deref()
            .and_then(|id| trackers::registry().get(id))
            .map(|p| p.name())
            .unwrap_or("Ticketed");
        filter_chip(
            ui,
            &mut app.board_filter,
            BoardFilter::Ticketed,
            tracker_chip_label,
            p,
        );
        filter_chip(ui, &mut app.board_filter, BoardFilter::OneOff, "One-off", p);
        ui.add_space(8.0);

        let host_label = app
            .board_host_filter
            .as_deref()
            .map(|h| app.host_label(h))
            .unwrap_or_else(|| "Any host".into());
        let hosts: Vec<(String, String)> = app
            .hosts
            .iter()
            .map(|h| (h.id.clone(), h.name.clone()))
            .collect();
        egui::ComboBox::from_id_salt("board_host_filter")
            .selected_text(RichText::new(host_label).size(12.0))
            .width(130.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut app.board_host_filter, None, "Any host");
                for (id, name) in hosts {
                    ui.selectable_value(&mut app.board_host_filter, Some(id), name);
                }
            });
        ui.checkbox(&mut app.board_needs_you_only, "Needs you");
        ui.checkbox(&mut app.board_show_archived, "Show archived");

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            search_bar(ui, &mut app.board_search, "Search workstreams…", 230.0, p);
        });
    });
}

fn filter_chip(
    ui: &mut egui::Ui,
    current: &mut BoardFilter,
    target: BoardFilter,
    label: &str,
    p: &Palette,
) {
    let active = *current == target;
    let btn = egui::Button::new(
        RichText::new(label)
            .size(12.0)
            .color(if active { p.text } else { p.text_muted }),
    )
    .fill(if active { p.elevated } else { p.surface })
    .stroke(Stroke::new(1.0_f32, if active { p.accent } else { p.border_subtle }))
    .corner_radius(CornerRadius::same(12));
    if ui.add(btn).clicked() {
        *current = target;
    }
}

pub fn provider_badge(ui: &mut egui::Ui, ticket: Option<&Ticket>, p: &Palette) {
    match ticket {
        Some(t) => {
            let (fg, bg) = trackers::provider_colors(&t.provider, p);
            pill_badge(ui, trackers::registry().name(&t.provider), fg, bg)
        }
        None => pill_badge(ui, "One-off", p.ready, p.ready_soft),
    }
}

fn status_counts(sessions: &[Session]) -> Vec<(SessionStatus, usize)> {
    [
        SessionStatus::NeedsYou,
        SessionStatus::Working,
        SessionStatus::Idle,
        SessionStatus::Failed,
        SessionStatus::Ready,
        SessionStatus::Finished,
    ]
    .into_iter()
    .map(|st| (st, sessions.iter().filter(|s| s.status == st).count()))
    .filter(|(_, n)| *n > 0)
    .collect()
}

fn render_workstream_card(app: &LoomApp, ui: &mut egui::Ui, p: &Palette, workstream: &Workstream) -> egui::Response {
    let ticket = app.ticket_for_workstream(workstream).cloned();
    let sessions = app.visible_workstream_sessions(&workstream.id);
    let blockers = app.blocked_by(&workstream.id);
    let needs_you = sessions
        .iter()
        .filter(|s| s.status == SessionStatus::NeedsYou)
        .count();
    let archived = workstream.status == WorkstreamStatus::Archived;
    let border = if needs_you > 0 { p.needs_you } else { p.border };

    let resp = egui::Frame::NONE
        .fill(p.card)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if archived {
                ui.set_opacity(0.6);
            }
            ui.horizontal(|ui| {
                provider_badge(ui, ticket.as_ref(), p);
                if let Some(t) = &ticket {
                    ui.label(
                        RichText::new(&t.external_key)
                            .size(12.0)
                            .strong()
                            .color(p.text_secondary),
                    );
                }
                if archived {
                    pill_badge(ui, "Archived", p.text_muted, p.elevated);
                }
                if workstream.muted {
                    pill_badge(ui, "Muted", p.text_muted, p.elevated);
                }
                if needs_you > 0 {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        pill_badge(
                            ui,
                            &format!("{needs_you} needs you"),
                            p.needs_you,
                            p.needs_you_soft,
                        );
                    });
                }
            });
            ui.add_space(6.0);
            ui.add(
                egui::Label::new(RichText::new(&workstream.title).size(14.5).strong().color(p.text))
                    .truncate(),
            );
            ui.add(
                egui::Label::new(
                    RichText::new(format!(
                        "{} · {}",
                        app.host_label(&workstream.default_host_id),
                        workstream.default_cwd
                    ))
                    .size(11.5)
                    .color(p.text_muted),
                )
                .truncate(),
            );

            for b in &blockers {
                ui.add_space(4.0);
                pill_badge(
                    ui,
                    &format!("Blocked by {}", app.workstream_label(b)),
                    p.failed,
                    p.failed_soft,
                );
            }

            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                let counts = status_counts(&sessions);
                if counts.is_empty() {
                    ui.label(RichText::new("No sessions yet").size(11.5).color(p.text_muted));
                }
                for (st, n) in counts {
                    pill_badge(
                        ui,
                        &format!("{n} {}", st.display_label()),
                        status_color(st, p),
                        status_soft_bg(st, p),
                    );
                }
            });
        })
        .response;
    resp.interact(egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn render_workstream_detail_modal(app: &mut LoomApp, ctx: &egui::Context, p: &Palette) {
    let Some(workstream_id) = app.open_workstream_id.clone() else {
        return;
    };
    if app.workstream(&workstream_id).is_none() {
        app.open_workstream_id = None;
        return;
    }
    if app.fullscreen_session().is_some() {
        return;
    }

    let has_sub_modal = app.has_sub_modal();
    let screen = ctx.screen_rect();
    let margin_x = (screen.width() * 0.055).clamp(20.0, 64.0);
    let margin_y = (screen.height() * 0.055).clamp(20.0, 48.0);
    let modal_w = (screen.width() - margin_x * 2.0).clamp(320.0, 1200.0);
    let modal_h = (screen.height() - margin_y * 2.0).clamp(280.0, 820.0);
    let modal_rect = egui::Rect::from_center_size(screen.center(), egui::vec2(modal_w, modal_h));

    let mut close = false;

    let overlay_resp = egui::Area::new(egui::Id::new("workstream_detail_overlay"))
        .order(egui::Order::Middle)
        .fixed_pos(screen.min)
        .constrain(false)
        .interactable(!has_sub_modal)
        .show(ctx, |ui| {
            // Paint dimmed scrim and capture clicks outside the modal card.
            let backdrop_resp = ui.allocate_rect(screen, egui::Sense::click());
            ui.painter().rect_filled(screen, 0.0, p.scrim);

            if !has_sub_modal
                && backdrop_resp.clicked()
                && backdrop_resp
                    .interact_pointer_pos()
                    .is_some_and(|pos| !modal_rect.contains(pos))
            {
                close = true;
            }

            ui.scope_builder(egui::UiBuilder::new().max_rect(modal_rect), |ui| {
                egui::Frame::NONE
                    .fill(p.bg)
                    .stroke(Stroke::new(1.2_f32, p.border))
                    .corner_radius(CornerRadius::same(12))
                    .shadow(egui::Shadow {
                        offset: [0, 12],
                        blur: 32,
                        spread: 0,
                        color: p.shadow,
                    })
                    .show(ui, |ui| {
                        ui.set_min_size(modal_rect.size());
                        ui.set_max_size(modal_rect.size());
                        ui.add_enabled_ui(!has_sub_modal, |ui| {
                            render_workstream_detail(app, ui, p, &workstream_id, &mut close);
                        });
                    });
            });
        });

    if !has_sub_modal {
        let layer_id = overlay_resp.response.layer_id;
        ctx.move_to_top(layer_id);
        if ctx.memory(|m| m.areas().top_layer_id(egui::Order::Middle)) != Some(layer_id) {
            ctx.request_repaint();
        }
    }

    if close {
        app.close_workstream();
    }
}

fn render_workstream_detail(
    app: &mut LoomApp,
    ui: &mut egui::Ui,
    p: &Palette,
    workstream_id: &str,
    close: &mut bool,
) {
    let Some(workstream) = app.workstream(workstream_id).cloned() else {
        return;
    };
    let ticket = app.ticket_for_workstream(&workstream).cloned();
    let close_keys = app.leader_hint(LeaderAction::Close);
    let sessions = app.workstream_sessions(workstream_id);
    let (archived_sessions, visible_sessions): (Vec<Session>, Vec<Session>) =
        sessions.iter().cloned().partition(|s| s.is_archived());
    let archived = workstream.status == WorkstreamStatus::Archived;

    let links: Vec<(String, String, String, WorkstreamLinkKind, bool)> = app
        .workstream_links
        .iter()
        .filter_map(|l| {
            let (other, outgoing) = if l.from_workstream_id == workstream_id {
                (&l.to_workstream_id, true)
            } else if l.to_workstream_id == workstream_id {
                (&l.from_workstream_id, false)
            } else {
                return None;
            };
            let other_workstream = app.workstream(other)?;
            Some((
                l.from_workstream_id.clone(),
                l.to_workstream_id.clone(),
                app.workstream_label(other_workstream),
                l.kind,
                outgoing,
            ))
        })
        .collect();

    egui::TopBottomPanel::top("workstream_header")
        .frame(
            egui::Frame::NONE
                .fill(p.surface)
                .stroke(Stroke::new(1.0_f32, p.border_subtle))
                .corner_radius(CornerRadius {
                    nw: 12,
                    ne: 12,
                    sw: 0,
                    se: 0,
                })
                .inner_margin(Margin::symmetric(18, 12)),
        )
        .show_inside(ui, |ui| {
            egui::Sides::new().show(
                ui,
                |ui| {
                    provider_badge(ui, ticket.as_ref(), p);
                    if let Some(t) = &ticket {
                        match &t.url {
                            Some(url) => {
                                ui.hyperlink_to(
                                    RichText::new(&t.external_key).strong().color(p.text_secondary),
                                    url,
                                );
                            }
                            None => {
                                ui.label(
                                    RichText::new(&t.external_key).strong().color(p.text_secondary),
                                );
                            }
                        }
                        pill_badge(ui, &t.status, p.finished, p.finished_soft);
                    }
                    if archived {
                        pill_badge(ui, "Archived", p.text_muted, p.elevated);
                    }
                    if workstream.muted {
                        pill_badge(ui, "Muted", p.text_muted, p.elevated);
                    }
                    ui.add(
                        egui::Label::new(
                            RichText::new(&workstream.title).size(17.0).strong().color(p.text),
                        )
                        .truncate(),
                    );
                },
                |ui| {
                    if archived {
                        if primary_button(ui, "Unarchive", p).clicked() {
                            app.unarchive_workstream(workstream_id);
                        }
                        if secondary_button(ui, "Delete…", p).clicked() {
                            app.pending_delete_workstream_id = Some(workstream_id.to_string());
                        }
                    } else {
                        if ticket.is_some() {
                            if secondary_button(ui, "Detach Ticket", p).clicked() {
                                app.detach_ticket(workstream_id);
                            }
                        } else if secondary_button(ui, "Attach Ticket…", p).clicked() {
                            app.attach_form.open = true;
                            app.attach_form.workstream_id = workstream_id.to_string();
                            app.attach_form.query.clear();
                        }
                        if secondary_button(ui, "Link…", p).clicked() {
                            app.open_link_form(workstream_id, None);
                        }
                        if secondary_button(ui, "Edit…", p)
                            .on_hover_text("Rename, change defaults, mute or delete")
                            .clicked()
                        {
                            app.open_edit_workstream(workstream_id);
                        }
                        if secondary_button(ui, "Archive…", p).clicked() {
                            app.open_archive(workstream_id);
                        }
                        if primary_button(ui, "+ Session", p).clicked() {
                            app.open_add_session(workstream_id);
                        }
                    }
                    if secondary_button(ui, "✕", p)
                        .on_hover_text(format!("Close ({close_keys})"))
                        .clicked()
                    {
                        *close = true;
                    }
                },
            );
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!(
                        "Default: {} · {}",
                        app.host_label(&workstream.default_host_id),
                        workstream.default_cwd
                    ))
                    .size(11.5)
                    .color(p.text_muted),
                );
                let mut remove: Option<(String, String)> = None;
                let mut goto: Option<String> = None;
                for (from, to, label, kind, outgoing) in &links {
                    let (text, fg, bg) = match (kind, outgoing) {
                        (WorkstreamLinkKind::Blocks, true) => (format!("Blocks {label}"), p.needs_you, p.needs_you_soft),
                        (WorkstreamLinkKind::Blocks, false) => (format!("Blocked by {label}"), p.failed, p.failed_soft),
                        (WorkstreamLinkKind::Related, _) => (format!("Related: {label}"), p.text_secondary, p.elevated),
                    };
                    link_chip(ui, &text, fg, bg, |action| match action {
                        ChipAction::Open => goto = Some(if *outgoing { to.clone() } else { from.clone() }),
                        ChipAction::Remove => remove = Some((from.clone(), to.clone())),
                    });
                }
                if let Some((f, t)) = remove {
                    app.remove_link(&f, &t);
                }
                if let Some(uid) = goto {
                    app.open_workstream(&uid, None);
                }
            });
            if !workstream.details.is_empty() {
                ui.add_space(6.0);
                egui::ScrollArea::vertical()
                    .id_salt("workstream_details")
                    .max_height(96.0)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(
                            egui::Label::new(
                                RichText::new(&workstream.details).size(12.5).color(p.text_secondary),
                            )
                            .wrap(),
                        );
                    });
            }
        });

    let mut session_action = None;
    let rail_width = (ui.available_width() * 0.28).clamp(220.0, 280.0);
    egui::SidePanel::left("workstream_sessions_rail")
        .exact_width(rail_width)
        .frame(
            egui::Frame::NONE
                .fill(p.surface)
                .stroke(Stroke::new(1.0_f32, p.border_subtle))
                .corner_radius(CornerRadius {
                    nw: 0,
                    ne: 0,
                    sw: 12,
                    se: 0,
                })
                .inner_margin(Margin::same(12)),
        )
        .show_inside(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Sessions").size(13.5).strong().color(p.text));
                ui.label(
                    RichText::new(visible_sessions.len().to_string())
                        .size(12.0)
                        .color(p.text_muted),
                );
                if !archived {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("+ New").clicked() {
                            app.open_add_session(workstream_id);
                        }
                    });
                }
            });
            ui.add_space(8.0);
            session_action =
                chats::render_session_list(app, ui, p, &visible_sessions, &archived_sessions);
        });
    match session_action {
        Some(chats::SessionListAction::Select(sid)) => app.select_session(&sid),
        Some(chats::SessionListAction::Archive(sid)) => app.request_archive_session(&sid),
        Some(chats::SessionListAction::Restore(sid)) => app.restore_session(&sid),
        Some(chats::SessionListAction::ToggleArchived) => {
            app.show_archived_sessions = !app.show_archived_sessions;
        }
        Some(chats::SessionListAction::Rename(sid)) => app.open_rename_session(&sid),
        Some(chats::SessionListAction::ToggleMute(sid)) => app.toggle_session_muted(&sid),
        None => {}
    }

    let selected = app
        .selected_session_id
        .as_deref()
        .and_then(|sid| sessions.iter().find(|s| s.id == sid))
        .cloned();
    match selected {
        Some(sess) => chats::render_chat_pane(app, ui, p, &sess),
        None => {
            let top_pad = ((ui.available_height() - 160.0) * 0.4).max(24.0);
            ui.add_space(top_pad);
            centered_column(ui, 420.0, |ui| {
                let (title, body) = if sessions.is_empty() {
                    ("No sessions yet", "Add an agent session to start working in this workstream.")
                } else if visible_sessions.is_empty() {
                    (
                        "No open sessions",
                        "Add a new session, or restore one from Archived in the left rail.",
                    )
                } else {
                    ("No session selected", "Pick a session from the left rail.")
                };
                empty_state_card(ui, title, body, p, |ui| {
                    if !archived && primary_button(ui, "+ Add Session", p).clicked() {
                        app.open_add_session(workstream_id);
                    }
                });
            });
        }
    }
}

enum ChipAction {
    Open,
    Remove,
}

fn link_chip(
    ui: &mut egui::Ui,
    text: &str,
    fg: Color32,
    bg: Color32,
    mut on: impl FnMut(ChipAction),
) {
    egui::Frame::NONE
        .fill(bg)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let label = ui
                .add(
                    egui::Label::new(RichText::new(text).size(11.0).strong().color(fg))
                        .sense(egui::Sense::click()),
                )
                .on_hover_text("Open workstream")
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if label.clicked() {
                on(ChipAction::Open);
            }
            let x = ui
                .add(
                    egui::Label::new(RichText::new("×").size(12.0).color(fg))
                        .sense(egui::Sense::click()),
                )
                .on_hover_text("Remove link");
            if x.clicked() {
                on(ChipAction::Remove);
            }
        });
}
