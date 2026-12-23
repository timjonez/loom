use crate::app::LoomApp;
use crate::theme::Palette;
use crate::widgets::{pill_badge, primary_button, program_chip, secondary_button, text_input};
use chrono::Utc;
use eframe::egui::{self, CornerRadius, Margin, RichText, Shadow, Stroke};
use loom_core::models::{Question, QuestionOption};

pub enum QuestionAction {
    Answer {
        question_id: String,
        selected_ids: Vec<String>,
        custom_text: Option<String>,
    },
    Dismiss {
        question_id: String,
    },
    OpenSession {
        workstream_id: String,
        session_id: String,
    },
    SetCollapsed {
        question_id: String,
        collapsed: bool,
    },
}

/// Where a question card is shown, which decides how much session context it repeats.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum QuestionCardPlacement {
    /// The cross-workstream Inbox: names the requesting session and links to it.
    Inbox,
    /// Modal popped up in front of the requesting session.
    InSession,
}

pub fn apply_question_actions(app: &mut LoomApp, actions: Vec<QuestionAction>) {
    for act in actions {
        match act {
            QuestionAction::Answer {
                question_id,
                selected_ids,
                custom_text,
            } => app.submit_question_answer(&question_id, selected_ids, custom_text),
            QuestionAction::Dismiss { question_id } => app.dismiss_question(&question_id),
            QuestionAction::OpenSession {
                workstream_id,
                session_id,
            } => app.open_workstream(&workstream_id, Some(&session_id)),
            QuestionAction::SetCollapsed {
                question_id,
                collapsed,
            } => app.set_question_collapsed(&question_id, collapsed),
        }
    }
}

pub fn render_question_card(
    app: &mut LoomApp,
    ui: &mut egui::Ui,
    q: &Question,
    placement: QuestionCardPlacement,
    p: &Palette,
) -> Option<QuestionAction> {
    let in_inbox = placement == QuestionCardPlacement::Inbox;
    if !in_inbox && app.collapsed_questions.contains(&q.id) {
        return render_collapsed_question(ui, q, p);
    }

    let mut action: Option<QuestionAction> = None;

    egui::Frame::NONE
        .fill(p.card)
        .stroke(Stroke::new(1.2_f32, p.accent))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(if in_inbox { Margin::same(16) } else { Margin::same(12) })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            action = render_question_body(app, ui, q, placement, p);
        });

    action
}

/// Renders pending, uncollapsed questions for the currently visible session as
/// a centered foreground modal in front of the session.
pub fn render_session_question_modal(app: &mut LoomApp, ctx: &egui::Context, p: &Palette) {
    if app.has_non_question_sub_modal() {
        return;
    }
    let questions = app.active_session_modal_questions();
    if questions.is_empty() {
        return;
    }

    let screen = ctx.content_rect();
    let modal_w = (screen.width() - 48.0).clamp(320.0, 640.0);
    let max_body_h = (screen.height() - 96.0).clamp(240.0, 720.0);

    let mut hide_all = false;
    // Dimming backdrop scrim behind the modal; clicking outside hides (collapses) it
    // so the user can inspect the session without dismissing the question.
    egui::Area::new(egui::Id::unique("session_question_scrim"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (rect, resp) = ui.allocate_exact_size(screen.size(), egui::Sense::click());
            ui.painter().rect_filled(rect, 0.0, p.scrim);
            if resp.clicked() {
                hide_all = true;
            }
        });

    let window_frame = egui::Frame::NONE
        .fill(p.card)
        .stroke(Stroke::new(1.2_f32, p.accent))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(20))
        .shadow(Shadow {
            offset: [0, 12],
            blur: 32,
            spread: 0,
            color: p.shadow,
        });

    let mut actions = Vec::new();
    let resp = egui::Window::new("Agent Question")
        .id(egui::Id::unique("session_question_modal"))
        .order(egui::Order::Foreground)
        .title_bar(false)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .default_width(modal_w)
        .min_width(modal_w)
        .max_width(modal_w)
        .frame(window_frame)
        .show(ctx, |ui| {
            let content_w = ui.available_width();
            ui.set_width(content_w);
            ui.set_max_width(content_w);

            egui::ScrollArea::vertical()
                .id_salt("session_question_modal_scroll")
                .max_height(max_body_h)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for (i, q) in questions.iter().enumerate() {
                        if i > 0 {
                            ui.add_space(16.0);
                            ui.separator();
                            ui.add_space(16.0);
                        }
                        if let Some(act) = render_question_body(
                            app,
                            ui,
                            q,
                            QuestionCardPlacement::InSession,
                            p,
                        ) {
                            actions.push(act);
                        }
                    }
                });
        });

    if let Some(inner) = resp {
        let layer_id = inner.response.layer_id;
        ctx.move_to_top(layer_id);
        if ctx.memory(|m| m.areas().top_layer_id(egui::Order::Foreground)) != Some(layer_id) {
            ctx.request_repaint();
        }
    }

    if hide_all && actions.is_empty() {
        for q in &questions {
            actions.push(QuestionAction::SetCollapsed {
                question_id: q.id.clone(),
                collapsed: true,
            });
        }
    }

    apply_question_actions(app, actions);
}

fn render_question_body(
    app: &mut LoomApp,
    ui: &mut egui::Ui,
    q: &Question,
    placement: QuestionCardPlacement,
    p: &Palette,
) -> Option<QuestionAction> {
    let in_inbox = placement == QuestionCardPlacement::Inbox;
    let sess = app.session(&q.session_id).cloned();
    let session_title = sess
        .as_ref()
        .map(|s| s.title.clone())
        .unwrap_or_else(|| q.session_id.clone());
    let host_name = sess
        .as_ref()
        .map(|s| app.host_label(&s.host_id))
        .unwrap_or_default();
    let program = sess.as_ref().and_then(|s| app.session_program(s));
    let workstream_label = app
        .workstream(&q.workstream_id)
        .map(|w| app.workstream_label(w))
        .unwrap_or_default();
    let age = relative_age(q.created_at);

    let mut action: Option<QuestionAction> = None;

    // ── Header: requesting session metadata + Open Session / Hide ──
    ui.horizontal(|ui| {
        let badge = if in_inbox { "Question" } else { "Agent is asking" };
        pill_badge(ui, badge, p.needs_you, p.needs_you_soft);
        if in_inbox {
            if let Some(prog) = &program {
                program_chip(ui, prog, p);
            }
            if !host_name.is_empty() {
                ui.label(RichText::new(&host_name).size(11.5).color(p.text_muted));
            }
            ui.label(RichText::new("·").size(11.5).color(p.text_muted));
        } else if !session_title.is_empty() {
            ui.label(RichText::new(&session_title).size(12.0).color(p.text_secondary));
            ui.label(RichText::new("·").size(11.5).color(p.text_muted));
        }
        ui.label(RichText::new(&age).size(11.5).color(p.text_muted));

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if in_inbox {
                if secondary_button(ui, "Open Session ↗", p)
                    .on_hover_text("Jump to the requesting session's terminal")
                    .clicked()
                {
                    action = Some(QuestionAction::OpenSession {
                        workstream_id: q.workstream_id.clone(),
                        session_id: q.session_id.clone(),
                    });
                }
            } else if secondary_button(ui, "Hide", p)
                .on_hover_text(HIDE_HINT)
                .clicked()
            {
                action = Some(QuestionAction::SetCollapsed {
                    question_id: q.id.clone(),
                    collapsed: true,
                });
            }
        });
    });

    if in_inbox {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let link = ui
                .add(
                    egui::Label::new(
                        RichText::new(&session_title)
                            .size(12.0)
                            .strong()
                            .color(p.accent),
                    )
                    .sense(egui::Sense::click()),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text("Open session");
            if link.clicked() {
                action = Some(QuestionAction::OpenSession {
                    workstream_id: q.workstream_id.clone(),
                    session_id: q.session_id.clone(),
                });
            }
            if !workstream_label.is_empty() {
                ui.label(RichText::new("in").size(11.5).color(p.text_muted));
                ui.label(
                    RichText::new(&workstream_label)
                        .size(11.5)
                        .color(p.text_secondary),
                );
            }
        });
    }

    ui.add_space(if in_inbox { 10.0 } else { 12.0 });

    // ── Question Prompt ──────────────────────────────────────────
    ui.add(
        egui::Label::new(
            RichText::new(&q.prompt)
                .size(if in_inbox { 15.0 } else { 16.0 })
                .strong()
                .color(p.text),
        )
        .wrap(),
    );

    // ── Context / Details ────────────────────────────────────────
    if !q.context.is_empty() {
        ui.add_space(10.0);
        egui::Frame::NONE
            .fill(p.surface)
            .stroke(Stroke::new(1.0_f32, p.border_subtle))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::ScrollArea::vertical()
                    .id_salt(("question_ctx", &q.id))
                    .max_height(if in_inbox { 180.0 } else { 200.0 })
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&q.context)
                                    .size(12.5)
                                    .color(p.text_secondary),
                            )
                            .wrap(),
                        );
                    });
            });
    }

    let draft = app.question_drafts.entry(q.id.clone()).or_default();

    // ── Multiple-Choice Options ──────────────────────────────────
    if !q.options.is_empty() {
        ui.add_space(14.0);
        if q.multi_select {
            ui.label(
                RichText::new("Select one or more options:")
                    .size(11.5)
                    .color(p.text_muted),
            );
            ui.add_space(4.0);
        }
        for opt in &q.options {
            let selected = draft.selected_ids.iter().any(|id| id == &opt.id);
            if render_option_row(ui, &q.id, opt, selected, q.multi_select, p) {
                draft.error = None;
                if q.multi_select {
                    if selected {
                        draft.selected_ids.retain(|id| id != &opt.id);
                    } else {
                        draft.selected_ids.push(opt.id.clone());
                    }
                } else if selected {
                    draft.selected_ids.clear();
                } else {
                    draft.selected_ids = vec![opt.id.clone()];
                }
            }
            ui.add_space(if in_inbox { 6.0 } else { 8.0 });
        }
    }

    // ── Optional Custom Reply ────────────────────────────────────
    let mut enter_submit = false;
    if q.allow_custom {
        ui.add_space(6.0);
        let hint = if q.options.is_empty() {
            "Type your answer..."
        } else {
            "Or add a custom answer..."
        };
        let resp = text_input(
            ui,
            &mut draft.custom_text,
            hint,
            ui.available_width(),
            false,
            p,
        );
        if resp.changed() {
            draft.error = None;
        }
        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            enter_submit = true;
        }
    }

    // ── Validation Error ─────────────────────────────────────────
    if let Some(err) = &draft.error {
        ui.add_space(6.0);
        ui.label(RichText::new(err).size(12.0).color(p.failed));
    }

    // ── Footer Actions ───────────────────────────────────────────
    let has_selection = !draft.selected_ids.is_empty();
    let has_custom = !draft.custom_text.trim().is_empty();
    let can_submit = has_selection || has_custom;

    ui.add_space(if in_inbox { 12.0 } else { 16.0 });
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let submit_clicked = ui
                .add_enabled_ui(can_submit, |ui| primary_button(ui, "Send Answer", p))
                .inner
                .clicked();
            if (submit_clicked || (enter_submit && can_submit)) && action.is_none() {
                let custom = if has_custom {
                    Some(draft.custom_text.trim().to_string())
                } else {
                    None
                };
                action = Some(QuestionAction::Answer {
                    question_id: q.id.clone(),
                    selected_ids: draft.selected_ids.clone(),
                    custom_text: custom,
                });
            }
            if secondary_button(ui, "Dismiss", p)
                .on_hover_text("Cancel this question without answering")
                .clicked()
                && action.is_none()
            {
                action = Some(QuestionAction::Dismiss {
                    question_id: q.id.clone(),
                });
            }
        });
    });

    action
}

const HIDE_HINT: &str = "Hide this question to see the whole session. It stays pending, and your answer so far is kept.";

/// A hidden question as a one-line bar, so the terminal gets the space back but
/// the question stays visible as pending.
pub fn render_collapsed_question(
    ui: &mut egui::Ui,
    q: &Question,
    p: &Palette,
) -> Option<QuestionAction> {
    let show = || QuestionAction::SetCollapsed {
        question_id: q.id.clone(),
        collapsed: false,
    };
    let mut btn_rect = egui::Rect::NOTHING;
    let mut action = None;
    let frame = egui::Frame::NONE
        .fill(p.card)
        .stroke(Stroke::new(1.0_f32, p.accent))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                pill_badge(ui, "Agent is asking", p.needs_you, p.needs_you_soft);
                let reserve = 64.0;
                ui.scope(|ui| {
                    ui.set_max_width((ui.available_width() - reserve).max(40.0));
                    ui.add(
                        egui::Label::new(RichText::new(&q.prompt).size(13.0).strong().color(p.text))
                            .truncate(),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let btn = secondary_button(ui, "Show", p)
                        .on_hover_text("Show the question so you can answer it");
                    btn_rect = btn.rect;
                    if btn.clicked() {
                        action = Some(show());
                    }
                });
            });
        });
    let mut bar = frame.response.rect;
    bar.max.x = (btn_rect.min.x - 4.0).max(bar.min.x);
    if ui
        .interact(bar, ui.scope_id().with(("q_collapsed", &q.id)), egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(&q.prompt)
        .clicked()
    {
        action = Some(show());
    }
    action
}

fn render_option_row(
    ui: &mut egui::Ui,
    question_id: &str,
    opt: &QuestionOption,
    selected: bool,
    multi_select: bool,
    p: &Palette,
) -> bool {
    let fill = if selected { p.card_hover } else { p.surface };
    let border = if selected { p.accent } else { p.border };
    let stroke_w = if selected { 1.4_f32 } else { 1.0_f32 };

    let resp = egui::Frame::NONE
        .fill(fill)
        .stroke(Stroke::new(stroke_w, border))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                // Radio circle or checkbox square
                let (ind_rect, _) =
                    ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());
                let painter = ui.painter();
                if multi_select {
                    painter.rect(
                        ind_rect.shrink(1.0),
                        CornerRadius::same(3),
                        if selected {
                            p.accent
                        } else {
                            egui::Color32::TRANSPARENT
                        },
                        Stroke::new(1.5, if selected { p.accent } else { p.text_muted }),
                        egui::StrokeKind::Inside,
                    );
                    if selected {
                        painter.text(
                            ind_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            "✓",
                            egui::FontId::proportional(11.0),
                            p.on_accent,
                        );
                    }
                } else {
                    painter.circle_stroke(
                        ind_rect.center(),
                        6.5,
                        Stroke::new(1.5, if selected { p.accent } else { p.text_muted }),
                    );
                    if selected {
                        painter.circle_filled(ind_rect.center(), 3.5, p.accent);
                    }
                }

                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(&opt.label).size(13.5).strong().color(p.text));
                        if opt.recommended {
                            pill_badge(ui, "Recommended", p.accent, p.elevated);
                        }
                    });
                    if !opt.description.is_empty() {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&opt.description)
                                    .size(12.0)
                                    .color(p.text_muted),
                            )
                            .wrap(),
                        );
                    }
                });
            });
        })
        .response;

    ui.interact(
        resp.rect,
        ui.scope_id().with(("q_opt", question_id, &opt.id)),
        egui::Sense::click(),
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand)
    .clicked()
}

fn relative_age(created_at: i64) -> String {
    let diff = (Utc::now().timestamp() - created_at).max(0);
    if diff < 60 {
        "just now".into()
    } else if diff < 3600 {
        format!("{}m ago", diff / 60)
    } else if diff < 86400 {
        format!("{}h ago", diff / 3600)
    } else {
        format!("{}d ago", diff / 86400)
    }
}
