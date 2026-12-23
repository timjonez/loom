use crate::app::LoomApp;
use crate::theme::Palette;
use crate::views::question::{
    QuestionAction, QuestionCardPlacement, apply_question_actions, render_question_card,
};
use crate::widgets::{
    centered_column, empty_state_card, pill_badge, primary_button, program_chip, status_pill,
};
use eframe::egui::{self, CornerRadius, Margin, RichText, Stroke};
use loom_core::models::{Session, SessionStatus};
use std::collections::HashSet;

/// Cross-workstream inbox: queued agent questions and sessions currently
/// waiting on user input.
pub fn render_next(app: &mut LoomApp, ui: &mut egui::Ui, p: &Palette) {
    let questions = app.pending_questions.clone();
    let question_session_ids: HashSet<&str> =
        questions.iter().map(|q| q.session_id.as_str()).collect();
    let needs_you: Vec<Session> = app
        .active_sessions()
        .into_iter()
        .filter(|s| {
            s.status == SessionStatus::NeedsYou && !question_session_ids.contains(s.id.as_str())
        })
        .collect();

    let mut actions: Vec<QuestionAction> = Vec::new();

    egui::ScrollArea::vertical().show(ui, |ui| {
        egui::Frame::NONE
            .inner_margin(Margin::symmetric(24, 24))
            .show(ui, |ui| {
                centered_column(ui, 860.0, |ui| {
                    ui.label(RichText::new("Inbox").size(20.0).strong().color(p.text));
                    ui.label(
                        RichText::new(
                            "Agent questions and sessions across active workstreams waiting on you.",
                        )
                        .size(12.5)
                        .color(p.text_muted),
                    );
                    ui.add_space(18.0);

                    if questions.is_empty() && needs_you.is_empty() {
                        empty_state_card(
                            ui,
                            "All caught up",
                            "No agent questions or sessions currently need your input.",
                            p,
                            |ui| {
                                if primary_button(ui, "+ New Workstream", p).clicked() {
                                    app.open_new_workstream(None);
                                }
                            },
                        );
                        return;
                    }

                    if !questions.is_empty() {
                        section_header(ui, "Questions", questions.len(), p.accent, p);
                        for q in &questions {
                            if let Some(act) = render_question_card(app, ui, q, QuestionCardPlacement::Inbox, p) {
                                actions.push(act);
                            }
                            ui.add_space(12.0);
                        }
                        ui.add_space(8.0);
                    }

                    if !needs_you.is_empty() {
                        section_header(ui, "Needs Your Input", needs_you.len(), p.needs_you, p);
                        for sess in &needs_you {
                            render_action_card(app, ui, sess, p);
                            ui.add_space(8.0);
                        }
                    }
                });
            });
    });

    apply_question_actions(app, actions);
}

fn section_header(
    ui: &mut egui::Ui,
    title: &str,
    count: usize,
    accent: egui::Color32,
    p: &Palette,
) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(title)
                .size(13.0)
                .strong()
                .color(p.text_secondary),
        );
        pill_badge(ui, &count.to_string(), accent, p.elevated);
    });
    ui.add_space(8.0);
}


fn render_action_card(app: &mut LoomApp, ui: &mut egui::Ui, sess: &Session, p: &Palette) {
    let host_name = app.host_label(&sess.host_id);
    let workstream_label = app
        .workstream(&sess.workstream_id)
        .map(|u| app.workstream_label(u))
        .unwrap_or_default();

    let mut btn_min_x = f32::MAX;
    let mut btn_clicked = false;
    let frame_resp = egui::Frame::NONE
        .fill(p.card)
        .stroke(Stroke::new(1.0_f32, p.needs_you))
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
                        ui.label(RichText::new(&host_name).size(11.5).color(p.text_muted));
                    });
                    ui.add_space(6.0);
                    ui.label(RichText::new(&sess.title).size(14.5).strong().color(p.text));
                    ui.label(
                        RichText::new(&workstream_label)
                            .size(11.5)
                            .color(p.text_muted),
                    );
                });

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let r = primary_button(ui, "Open", p);
                    btn_min_x = btn_min_x.min(r.rect.min.x);
                    if r.clicked() {
                        btn_clicked = true;
                        app.open_workstream(&sess.workstream_id, Some(&sess.id));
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
            ui.scope_id().with(("next_card_click", &sess.id)),
            egui::Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
        && !btn_clicked
    {
        app.open_workstream(&sess.workstream_id, Some(&sess.id));
    }
}
