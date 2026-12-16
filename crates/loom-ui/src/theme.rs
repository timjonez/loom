use eframe::egui::{self, Color32, Stroke, Visuals};
use loom_core::models::SessionStatus;

pub struct Palette {
    pub bg: Color32,
    pub surface: Color32,
    pub card: Color32,
    pub card_hover: Color32,
    pub border: Color32,
    pub border_active: Color32,
    pub text: Color32,
    pub text_muted: Color32,
    pub accent: Color32,
    pub accent_soft: Color32,
    pub working: Color32,
    pub finished: Color32,
    pub failed: Color32,
    pub dot_grid: Color32,
}

pub fn palette() -> Palette {
    Palette {
        bg: Color32::from_rgb(14, 15, 18),
        surface: Color32::from_rgb(20, 21, 25),
        card: Color32::from_rgb(25, 27, 32),
        card_hover: Color32::from_rgb(33, 35, 42),
        border: Color32::from_rgb(48, 51, 61),
        border_active: Color32::from_rgb(242, 115, 31),
        text: Color32::from_rgb(237, 240, 245),
        text_muted: Color32::from_rgb(140, 148, 166),
        accent: Color32::from_rgb(242, 115, 31),
        accent_soft: Color32::from_rgba_unmultiplied(242, 115, 31, 36),
        working: Color32::from_rgb(61, 158, 250),
        finished: Color32::from_rgb(51, 199, 133),
        failed: Color32::from_rgb(235, 71, 71),
        dot_grid: Color32::from_rgba_unmultiplied(64, 68, 82, 110),
    }
}

pub fn status_color(status: SessionStatus, p: &Palette) -> Color32 {
    match status {
        SessionStatus::NeedsYou | SessionStatus::Ready => p.accent,
        SessionStatus::Working => p.working,
        SessionStatus::Finished => p.finished,
        SessionStatus::Failed => p.failed,
        SessionStatus::WaitingOnSibling => p.text_muted,
    }
}

pub fn configure_theme(ctx: &egui::Context) {
    let p = palette();
    let mut visuals = Visuals::dark();
    visuals.window_fill = p.bg;
    visuals.panel_fill = p.bg;
    visuals.faint_bg_color = p.surface;
    visuals.extreme_bg_color = p.bg;
    visuals.widgets.noninteractive.bg_fill = p.card;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.border);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, p.text);
    visuals.widgets.inactive.bg_fill = p.card;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, p.border);
    visuals.widgets.hovered.bg_fill = p.card_hover;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, p.border_active);
    visuals.selection.bg_fill = p.accent_soft;
    visuals.selection.stroke = Stroke::new(1.0_f32, p.accent);
    ctx.set_visuals(visuals);
}
