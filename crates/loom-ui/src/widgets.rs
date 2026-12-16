use crate::theme::{Palette, status_color, status_soft_bg};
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
        egui::Button::new(RichText::new(label).size(12.5).strong().color(p.bg))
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
            let inner_w = (width - 20.0).max(80.0);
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
                        .frame(false)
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
