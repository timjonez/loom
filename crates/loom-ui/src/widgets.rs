use crate::theme::{Palette, best_contrast_text, status_color, status_soft_bg};
use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke};
use loom_core::models::SessionStatus;

/// Renders a compact rounded pill badge.
pub fn pill_badge(ui: &mut egui::Ui, text: &str, fg: Color32, bg: Color32) {
    egui::Frame::NONE
        .fill(bg)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.0).strong().color(fg));
        });
}

pub const UNSEEN_IDLE_HINT: &str = "Went idle while you were away. Opening it clears this.";

/// Hover text for a workstream's unseen-idle count.
pub fn unseen_idle_summary(count: usize) -> String {
    match count {
        1 => "1 session went idle while you were away".into(),
        n => format!("{n} sessions went idle while you were away"),
    }
}

/// Leading status dot for a session row or card.
///
/// Normal/read sessions render as a hollow ring in the session's status color;
/// unread (unseen-idle) sessions render as a solid filled dot with a subtle
/// soft halo so they stand out without a separate corner badge.
pub fn paint_session_dot(
    painter: &egui::Painter,
    center: egui::Pos2,
    radius: f32,
    color: Color32,
    unread: bool,
) {
    if unread {
        let halo_radius = radius * 1.65;
        painter.circle_filled(center, halo_radius, color.gamma_multiply(0.28));
        painter.circle_filled(center, radius, color);
    } else {
        let stroke_w = (radius * 0.375).max(1.0);
        let ring_radius = (radius - stroke_w * 0.5).max(0.5);
        painter.circle_stroke(center, ring_radius, Stroke::new(stroke_w, color));
    }
}

/// The bubble marking sessions that went idle while you weren't looking,
/// painted inside the top-right corner of `rect`. A plain dot for one session,
/// or a numbered pill when `count` is given. `ring` should match the fill
/// behind it. Returns the bubble's rect.
pub fn paint_unseen_bubble(
    painter: &egui::Painter,
    rect: egui::Rect,
    count: Option<usize>,
    ring: Color32,
    p: &Palette,
) -> egui::Rect {
    let inset = 7.0;
    let (bubble, label) = layout_bubble(painter, count, p);
    let bubble = bubble.translate(egui::vec2(rect.right() - inset - bubble.width(), rect.top() + inset));
    paint_bubble(painter, bubble, label, ring, p);
    bubble
}

/// [`paint_unseen_bubble`] laid out inline, for rows and headers.
pub fn unseen_bubble(ui: &mut egui::Ui, count: Option<usize>, ring: Color32, p: &Palette) -> egui::Response {
    let (size, label) = layout_bubble(ui.painter(), count, p);
    let (rect, resp) = ui.allocate_exact_size(size.size(), egui::Sense::hover());
    paint_bubble(ui.painter(), rect, label, ring, p);
    resp
}

/// The bubble's size at the origin, and its number if it has one.
fn layout_bubble(
    painter: &egui::Painter,
    count: Option<usize>,
    p: &Palette,
) -> (egui::Rect, Option<std::sync::Arc<egui::Galley>>) {
    let Some(n) = count else {
        return (egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(9.0, 9.0)), None);
    };
    let fg = best_contrast_text(p.idle, Color32::from_rgb(13, 14, 18), Color32::WHITE);
    let galley = painter.layout_no_wrap(n.to_string(), egui::FontId::proportional(10.5), fg);
    let h = 16.0;
    let w = (galley.size().x + 10.0).max(h);
    (egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, h)), Some(galley))
}

fn paint_bubble(
    painter: &egui::Painter,
    rect: egui::Rect,
    label: Option<std::sync::Arc<egui::Galley>>,
    ring: Color32,
    p: &Palette,
) {
    painter.rect(
        rect,
        CornerRadius::same((rect.height() / 2.0) as u8),
        p.idle,
        Stroke::new(2.0_f32, ring),
        egui::StrokeKind::Outside,
    );
    if let Some(galley) = label {
        painter.galley(rect.center() - galley.size() / 2.0, galley, Color32::PLACEHOLDER);
    }
}

/// A small monospace chip naming the program a session's terminal is running
/// (`opencode`, `cargo`, `zsh`).
pub fn program_chip(ui: &mut egui::Ui, program: &str, p: &Palette) -> egui::Response {
    egui::Frame::NONE
        .fill(p.elevated)
        .stroke(Stroke::new(1.0_f32, p.border_subtle))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(5, 1))
        .show(ui, |ui| {
            ui.label(
                RichText::new(program)
                    .monospace()
                    .size(10.5)
                    .color(p.text_secondary),
            );
        })
        .response
        .on_hover_text(format!("Running {program}"))
}

/// Renders a status pill with a colored indicator dot and text label.
pub fn status_pill(
    ui: &mut egui::Ui,
    status: SessionStatus,
    custom_label: Option<&str>,
    p: &Palette,
) {
    let fg = status_color(status, p);
    let bg = status_soft_bg(status, p);
    let label = custom_label.unwrap_or_else(|| status.display_label());
    egui::Frame::NONE
        .fill(bg)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                let (dot_rect, _) =
                    ui.allocate_exact_size(egui::vec2(6.0, 6.0), egui::Sense::hover());
                ui.painter().circle_filled(dot_rect.center(), 3.0, fg);
                ui.label(RichText::new(label).size(11.0).strong().color(fg));
            });
        });
}

/// Primary accent button.
pub fn primary_button(ui: &mut egui::Ui, label: &str, p: &Palette) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).size(12.5).strong().color(p.on_accent))
            .fill(p.accent)
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::same(6)),
    )
}

/// Secondary subtle button.
pub fn secondary_button(ui: &mut egui::Ui, label: &str, p: &Palette) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).size(12.5).color(p.text_secondary))
            .fill(p.elevated)
            .stroke(Stroke::new(1.0_f32, p.border))
            .corner_radius(CornerRadius::same(6)),
    )
}

/// Destructive action button.
pub fn danger_button(ui: &mut egui::Ui, label: &str, p: &Palette) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).size(12.5).strong().color(p.failed))
            .fill(p.failed_soft)
            .stroke(Stroke::new(1.0_f32, p.failed))
            .corner_radius(CornerRadius::same(6)),
    )
}

/// Polished search bar with a vector magnifying-glass icon, comfortable padding,
/// focus highlight, and a one-click clear button when non-empty.
pub fn search_bar(
    ui: &mut egui::Ui,
    value: &mut String,
    placeholder: &str,
    width: f32,
    p: &Palette,
) -> egui::Response {
    let id = ui.make_persistent_id(("search_bar_input", placeholder));
    let has_focus = ui.memory(|m| m.has_focus(id));

    let border_color = if has_focus { p.accent } else { p.border };
    let border_w = if has_focus { 1.3_f32 } else { 1.0_f32 };
    let fill = if has_focus { p.card } else { p.surface };

    let mut text_resp: Option<egui::Response> = None;
    let mut clear_clicked = false;

    let frame_resp = egui::Frame::NONE
        .fill(fill)
        .stroke(Stroke::new(border_w, border_color))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            // Subtract both inner horizontal margins (20) and stroke widths so the outer
            // frame never exceeds `width` and cannot ratchet auto-sizing windows wider.
            let inner_w = (width - 20.0 - border_w * 2.0).max(80.0);
            ui.set_width(inner_w);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 7.0;

                // Crisp vector magnifying glass icon
                let (icon_rect, _) =
                    ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
                let icon_color = if has_focus { p.accent } else { p.text_muted };
                let center = egui::pos2(icon_rect.left() + 5.8, icon_rect.top() + 5.8);
                let stroke = Stroke::new(1.5_f32, icon_color);
                ui.painter().circle_stroke(center, 4.3, stroke);
                ui.painter().line_segment(
                    [
                        egui::pos2(center.x + 3.1, center.y + 3.1),
                        egui::pos2(icon_rect.right() - 1.2, icon_rect.bottom() - 1.2),
                    ],
                    stroke,
                );

                let clear_reserve = if value.is_empty() { 0.0 } else { 22.0 };
                let edit_w = (ui.available_width() - clear_reserve).max(40.0);
                let resp = ui.add(
                    egui::TextEdit::singleline(value)
                        .id(id)
                        .frame(egui::Frame::NONE)
                        .font(egui::FontId::proportional(13.0))
                        .text_color(p.text)
                        .hint_text(
                            RichText::new(placeholder)
                                .size(13.0)
                                .color(p.text_muted),
                        )
                        .desired_width(edit_w),
                );
                text_resp = Some(resp);

                if !value.is_empty() {
                    let btn = ui
                        .add(
                            egui::Button::new(
                                RichText::new("×").size(13.0).color(p.text_muted),
                            )
                            .fill(Color32::TRANSPARENT)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(10))
                            .min_size(egui::vec2(18.0, 18.0)),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text("Clear search");
                    if btn.clicked() {
                        clear_clicked = true;
                    }
                }
            });
        });

    if clear_clicked {
        value.clear();
        ui.memory_mut(|m| m.request_focus(id));
    }

    text_resp.unwrap_or(frame_resp.response)
}

/// Styled single-line form text input with comfortable padding and focus border.
pub fn text_input(
    ui: &mut egui::Ui,
    value: &mut String,
    hint: &str,
    width: f32,
    password: bool,
    p: &Palette,
) -> egui::Response {
    let mut edit = egui::TextEdit::singleline(value)
        .margin(Margin::symmetric(10, 6))
        .font(egui::FontId::proportional(13.0))
        .text_color(p.text)
        .background_color(p.card)
        .desired_width(width);
    if !hint.is_empty() {
        edit = edit.hint_text(RichText::new(hint).size(12.5).color(p.text_muted));
    }
    if password {
        edit = edit.password(true);
    }
    ui.add(edit)
}

/// Multi-line counterpart of `text_input` for free-form notes.
pub fn text_area(
    ui: &mut egui::Ui,
    value: &mut String,
    hint: &str,
    width: f32,
    rows: usize,
    p: &Palette,
) -> egui::Response {
    let mut edit = egui::TextEdit::multiline(value)
        .margin(Margin::symmetric(10, 6))
        .font(egui::FontId::proportional(13.0))
        .text_color(p.text)
        .background_color(p.card)
        .desired_width(width)
        .desired_rows(rows);
    if !hint.is_empty() {
        edit = edit.hint_text(RichText::new(hint).size(12.5).color(p.text_muted));
    }
    ui.add(edit)
}

/// Directory path field with a "Browse…" button. The text stays editable for
/// typing or pasting a path. Returns `true` when Browse was clicked.
pub fn directory_input(ui: &mut egui::Ui, value: &mut String, width: f32, p: &Palette) -> bool {
    let mut clicked = false;
    ui.horizontal(|ui| {
        let button_w = 72.0;
        let field_w = (width - button_w - ui.spacing().item_spacing.x).max(80.0);
        text_input(ui, value, "/path/to/repo", field_w, false, p);
        clicked = ui
            .add_sized(
                [button_w, ui.spacing().interact_size.y + 6.0],
                egui::Button::new(RichText::new("Browse…").size(12.5).color(p.text_secondary))
                    .fill(p.elevated)
                    .stroke(Stroke::new(1.0_f32, p.border))
                    .corner_radius(CornerRadius::same(6)),
            )
            .clicked();
    });
    clicked
}

/// Filter dropdown that automatically adds an inline search bar when there are
/// more than 6 options. Ephemeral search text is stored in egui memory and
/// cleared when a selection is made.
#[allow(clippy::too_many_arguments)]
pub fn searchable_filter_dropdown(
    ui: &mut egui::Ui,
    id: &str,
    prefix: &str,
    all_label: &str,
    selected: &mut Option<String>,
    pinned_options: &[&str],
    options: &std::collections::BTreeSet<String>,
    width: f32,
    p: &Palette,
) {
    let selected_text = match selected.as_deref() {
        Some(v) => format!("{prefix}: {v}"),
        None => format!("{prefix}: {all_label}"),
    };
    let query_id = egui::Id::unique((id, "dropdown_search_query"));
    let show_search = options.len() + pinned_options.len() > 6;

    let mut combo = egui::ComboBox::from_id_salt(id)
        .selected_text(selected_text)
        .width(width);
    if show_search {
        combo = combo.close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    }
    combo.show_ui(ui, |ui| {
            let mut query = if show_search {
                ui.data(|d| d.get_temp::<String>(query_id).unwrap_or_default())
            } else {
                String::new()
            };

            if show_search {
                let popup_w = (width.max(210.0)).min(280.0);
                search_bar(
                    ui,
                    &mut query,
                    &format!("Filter {}…", prefix.to_lowercase()),
                    popup_w,
                    p,
                );
                ui.add_space(4.0);
                ui.separator();
                ui.add_space(2.0);
            }

            let q = query.trim().to_lowercase();
            let mut picked = false;

            egui::ScrollArea::vertical()
                .max_height(260.0)
                .show(ui, |ui| {
                    if q.is_empty() || all_label.to_lowercase().contains(&q) {
                        if ui.selectable_label(selected.is_none(), all_label).clicked() {
                            *selected = None;
                            picked = true;
                        }
                    }

                    let mut any_shown = q.is_empty() || all_label.to_lowercase().contains(&q);

                    for &pin in pinned_options {
                        if q.is_empty() || pin.to_lowercase().contains(&q) {
                            any_shown = true;
                            let is_sel = selected.as_deref() == Some(pin);
                            if ui.selectable_label(is_sel, pin).clicked() {
                                *selected = Some(pin.to_string());
                                picked = true;
                            }
                        }
                    }

                    for opt in options {
                        if q.is_empty() || opt.to_lowercase().contains(&q) {
                            any_shown = true;
                            let is_sel = selected.as_deref() == Some(opt.as_str());
                            if ui.selectable_label(is_sel, opt).clicked() {
                                *selected = Some(opt.clone());
                                picked = true;
                            }
                        }
                    }

                    if !any_shown {
                        ui.label(
                            RichText::new("No matches")
                                .size(12.0)
                                .italics()
                                .color(p.text_muted),
                        );
                    }
                });

            if show_search {
                if picked {
                    ui.data_mut(|d| d.remove::<String>(query_id));
                    egui::Popup::close_all(ui.ctx());
                } else {
                    ui.data_mut(|d| d.insert_temp(query_id, query));
                }
            }
        });
}

/// A Settings section: a full-width surface card with a title and a line of
/// explanation above `add_contents`.
pub fn settings_section(
    ui: &mut egui::Ui,
    title: &str,
    subtitle: &str,
    p: &Palette,
    header_right: impl FnOnce(&mut egui::Ui),
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    egui::Frame::NONE
        .fill(p.surface)
        .stroke(Stroke::new(1.0_f32, p.border_subtle))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(18))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(title).size(15.0).strong().color(p.text));
                    ui.add(
                        egui::Label::new(RichText::new(subtitle).size(12.0).color(p.text_muted))
                            .wrap(),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), header_right);
            });
            ui.add_space(12.0);
            add_contents(ui);
        });
}

/// Draws a QR code as dark modules on white with a quiet zone, `size` points
/// square, regardless of theme so phones can always scan it.
pub fn qr_code(ui: &mut egui::Ui, qr: &loom_remote::qr::QrMatrix, size: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    let quiet = 3;
    let total = qr.width + quiet * 2;
    let module = size / total as f32;
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::same(6), Color32::WHITE);
    for y in 0..qr.width {
        for x in 0..qr.width {
            if qr.is_dark(x, y) {
                let min = rect.min
                    + egui::vec2((x + quiet) as f32 * module, (y + quiet) as f32 * module);
                // Slight overlap avoids hairline seams between modules.
                painter.rect_filled(
                    egui::Rect::from_min_size(min, egui::vec2(module + 0.5, module + 0.5)),
                    CornerRadius::ZERO,
                    Color32::BLACK,
                );
            }
        }
    }
    resp
}

/// Centers a column of content up to `max_width`, never hugging the left edge on wide windows.
pub fn centered_column(
    ui: &mut egui::Ui,
    max_width: f32,
    add_contents: impl FnOnce(&mut egui::Ui),
) {
    let avail = ui.available_width();
    let content_w = avail.min(max_width);
    let side_pad = ((avail - content_w) * 0.5).max(0.0);
    ui.horizontal_top(|ui| {
        if side_pad > 0.0 {
            ui.add_space(side_pad);
        }
        ui.vertical(|ui| {
            ui.set_width(content_w);
            add_contents(ui);
        });
    });
}

/// Standard empty-state card with title, explanation, and optional action buttons.
pub fn empty_state_card(
    ui: &mut egui::Ui,
    title: &str,
    subtitle: &str,
    p: &Palette,
    actions: impl FnOnce(&mut egui::Ui),
) {
    egui::Frame::NONE
        .fill(p.card)
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(24))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(title).size(15.0).strong().color(p.text));
                ui.add_space(4.0);
                ui.label(RichText::new(subtitle).size(12.5).color(p.text_muted));
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    actions(ui);
                });
            });
        });
}
