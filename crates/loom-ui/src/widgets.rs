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
