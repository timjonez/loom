use crate::app::LoomApp;
use crate::theme::Palette;
use crate::widgets::{
    centered_column, empty_state_card, pill_badge, primary_button, program_chip, secondary_button,
    status_pill,
};
use eframe::egui::{self, CornerRadius, Margin, RichText, Stroke};
use loom_core::models::{Session, SessionStatus};

/// Cross-workstream inbox: sessions in active workstreams that need you, are waiting for
/// their next prompt, failed, or haven't been launched.
pub fn render_next(app: &mut LoomApp, ui: &mut egui::Ui, p: &Palette) {
    let active = app.active_sessions();
    let by_status = |st: SessionStatus| -> Vec<Session> {
        active.iter().filter(|s| s.status == st).cloned().collect()
    };
    let needs_you = by_status(SessionStatus::NeedsYou);
    let idle = by_status(SessionStatus::Idle);
    let failed = by_status(SessionStatus::Failed);
    let ready = by_status(SessionStatus::Ready);

    egui::ScrollArea::vertical().show(ui, |ui| {
        egui::Frame::NONE
            .inner_margin(Margin::symmetric(24, 24))
            .show(ui, |ui| {
                centered_column(ui, 860.0, |ui| {
                    ui.label(RichText::new("Inbox").size(20.0).strong().color(p.text));
                    ui.label(
                        RichText::new("Sessions across all active workstreams waiting on you.")
                            .size(12.5)
                            .color(p.text_muted),
                    );
                    ui.add_space(18.0);

                    if needs_you.is_empty() && idle.is_empty() && failed.is_empty() && ready.is_empty() {
                        empty_state_card(
                            ui,
                            "All caught up",
                            "No sessions currently need your input, recovery, or launch.",
                            p,
                            |ui| {
                                if primary_button(ui, "+ New Workstream", p).clicked() {
                                    app.open_new_workstream(None);
                                }
                            },
                        );
                        return;
                    }

                    for (title, list, accent) in [
                        ("Needs Your Input", &needs_you, p.needs_you),
                        ("Waiting for Your Next Prompt", &idle, p.idle),
                        ("Failed — Needs Attention", &failed, p.failed),
                        ("Ready to Launch", &ready, p.ready),
                    ] {
                        if list.is_empty() {
                            continue;
                        }
                        section_header(ui, title, list.len(), accent, p);
                        for sess in list {
                            render_action_card(app, ui, sess, p);
                            ui.add_space(8.0);
                        }
                        ui.add_space(12.0);
                    }
                });
            });
    });
}

fn section_header(
    ui: &mut egui::Ui,
    title: &str,
    count: usize,
    accent: egui::Color32,
    p: &Palette,
) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).size(13.0).strong().color(p.text_secondary));
        pill_badge(ui, &count.to_string(), accent, p.elevated);
    });
    ui.add_space(8.0);
}

fn render_action_card(app: &mut LoomApp, ui: &mut egui::Ui, sess: &Session, p: &Palette) {
    let is_running = sess.status.is_running();
    let is_failed = sess.status == SessionStatus::Failed;
    let border_col = match sess.status {
        SessionStatus::NeedsYou => p.needs_you,
        SessionStatus::Idle => p.idle,
        SessionStatus::Failed => p.failed,
        _ => p.border,
    };
    let host_name = app.host_label(&sess.host_id);
    let workstream_label = app
        .workstream(&sess.workstream_id)
        .map(|u| app.workstream_label(u))
        .unwrap_or_default();

    let mut btn_min_x = f32::MAX;
    let mut btn_clicked = false;
    let frame_resp = egui::Frame::NONE
        .fill(p.card)
        .stroke(Stroke::new(1.0_f32, border_col))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        status_pill(ui, sess.status, None, p);
                        if let Some(program) = app.session_program(sess) {
                            program_chip(ui, &program, p);
                        }
                        ui.label(
                            RichText::new(&host_name)
                                .size(11.5)
                                .color(p.text_muted),
                        );
                    });
                    ui.add_space(6.0);
                    ui.label(RichText::new(&sess.title).size(14.5).strong().color(p.text));
                    ui.label(RichText::new(&workstream_label).size(11.5).color(p.text_muted));
                });

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if is_running {
                        let r = primary_button(ui, "Open", p);
                        btn_min_x = btn_min_x.min(r.rect.min.x);
                        if r.clicked() {
                            btn_clicked = true;
                            app.open_workstream(&sess.workstream_id, Some(&sess.id));
                        }
                    } else {
                        let label = if is_failed { "Retry" } else { "Launch" };
                        let r1 = primary_button(ui, label, p);
                        btn_min_x = btn_min_x.min(r1.rect.min.x);
                        if r1.clicked() {
                            btn_clicked = true;
                            app.launch_session(&sess.id);
                            app.open_workstream(&sess.workstream_id, Some(&sess.id));
                        }
                        let r2 = secondary_button(ui, "Open", p);
                        btn_min_x = btn_min_x.min(r2.rect.min.x);
                        if r2.clicked() {
                            btn_clicked = true;
                            app.open_workstream(&sess.workstream_id, Some(&sess.id));
                        }
                    }
                });
            });
        });

    let mut click_rect = frame_resp.response.rect;
    if btn_min_x < f32::MAX {
        click_rect.max.x = (btn_min_x - 8.0).max(click_rect.min.x);
    }
    if ui
        .interact(
            click_rect,
            ui.id().with(("next_card_click", &sess.id)),
            egui::Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
        && !btn_clicked
    {
        app.open_workstream(&sess.workstream_id, Some(&sess.id));
    }
}
