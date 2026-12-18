use eframe::egui::{self, Color32, CornerRadius, Margin, Shadow, Stroke, Visuals};
use loom_core::models::SessionStatus;

pub struct Palette {
    pub bg: Color32,
    pub surface: Color32,
    pub card: Color32,
    pub card_hover: Color32,
    pub elevated: Color32,
    pub border: Color32,
    pub border_subtle: Color32,
    pub border_active: Color32,
    pub text: Color32,
    pub text_secondary: Color32,
    pub text_muted: Color32,
    pub accent: Color32,
    pub accent_soft: Color32,
    pub needs_you: Color32,
    pub needs_you_soft: Color32,
    pub ready: Color32,
    pub ready_soft: Color32,
    pub working: Color32,
    pub working_soft: Color32,
    pub finished: Color32,
    pub finished_soft: Color32,
    pub failed: Color32,
    pub failed_soft: Color32,
    pub idle: Color32,
    pub idle_soft: Color32,
    pub dot_grid: Color32,
}

pub fn palette() -> Palette {
    Palette {
        bg: Color32::from_rgb(13, 14, 18),
        surface: Color32::from_rgb(19, 21, 27),
        card: Color32::from_rgb(25, 28, 36),
        card_hover: Color32::from_rgb(33, 37, 47),
        elevated: Color32::from_rgb(30, 34, 43),
        border: Color32::from_rgb(46, 51, 64),
        border_subtle: Color32::from_rgb(35, 39, 49),
        border_active: Color32::from_rgb(245, 126, 46),
        text: Color32::from_rgb(240, 243, 248),
        text_secondary: Color32::from_rgb(186, 194, 210),
        text_muted: Color32::from_rgb(126, 135, 155),
        accent: Color32::from_rgb(245, 126, 46),
        accent_soft: Color32::from_rgba_unmultiplied(245, 126, 46, 34),
        needs_you: Color32::from_rgb(250, 145, 48),
        needs_you_soft: Color32::from_rgba_unmultiplied(250, 145, 48, 36),
        ready: Color32::from_rgb(45, 200, 180),
        ready_soft: Color32::from_rgba_unmultiplied(45, 200, 180, 32),
        working: Color32::from_rgb(76, 163, 255),
        working_soft: Color32::from_rgba_unmultiplied(76, 163, 255, 32),
        finished: Color32::from_rgb(56, 204, 138),
        finished_soft: Color32::from_rgba_unmultiplied(56, 204, 138, 30),
        failed: Color32::from_rgb(240, 82, 82),
        failed_soft: Color32::from_rgba_unmultiplied(240, 82, 82, 34),
        idle: Color32::from_rgb(167, 139, 250),
        idle_soft: Color32::from_rgba_unmultiplied(167, 139, 250, 32),
        dot_grid: Color32::from_rgba_unmultiplied(68, 74, 92, 95),
    }
}

pub fn status_color(status: SessionStatus, p: &Palette) -> Color32 {
    match status {
        SessionStatus::NeedsYou => p.needs_you,
        SessionStatus::Ready => p.ready,
        SessionStatus::Working => p.working,
        SessionStatus::Idle => p.idle,
        SessionStatus::Finished => p.finished,
        SessionStatus::Failed => p.failed,
    }
}

pub fn status_soft_bg(status: SessionStatus, p: &Palette) -> Color32 {
    match status {
        SessionStatus::NeedsYou => p.needs_you_soft,
        SessionStatus::Ready => p.ready_soft,
        SessionStatus::Working => p.working_soft,
        SessionStatus::Idle => p.idle_soft,
        SessionStatus::Finished => p.finished_soft,
        SessionStatus::Failed => p.failed_soft,
    }
}

pub fn configure_theme(ctx: &egui::Context) {
    let p = palette();
    let mut style = (*ctx.style()).clone();

    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(10.0, 5.0);
    style.spacing.window_margin = Margin::same(16);
    style.spacing.menu_margin = Margin::same(8);
    style.spacing.indent = 16.0;
    style.spacing.scroll.bar_width = 7.0;

    let mut visuals = Visuals::dark();
    visuals.window_fill = p.surface;
    visuals.window_stroke = Stroke::new(1.0_f32, p.border);
    visuals.window_corner_radius = CornerRadius::same(10);
    visuals.window_shadow = Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 0,
        color: Color32::from_black_alpha(120),
    };
    visuals.panel_fill = p.bg;
    visuals.faint_bg_color = p.surface;
    visuals.extreme_bg_color = Color32::from_rgb(16, 18, 24);
    visuals.popup_shadow = visuals.window_shadow;
    visuals.menu_corner_radius = CornerRadius::same(8);

    visuals.widgets.noninteractive.bg_fill = p.card;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.border_subtle);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, p.text);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(6);

    visuals.widgets.inactive.bg_fill = p.card;
    visuals.widgets.inactive.weak_bg_fill = p.card;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, p.border);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, p.text_secondary);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(6);

    visuals.widgets.hovered.bg_fill = p.card_hover;
    visuals.widgets.hovered.weak_bg_fill = p.card_hover;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, p.border_active);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, p.text);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(6);

    visuals.widgets.active.bg_fill = p.elevated;
    visuals.widgets.active.weak_bg_fill = p.elevated;
    visuals.widgets.active.bg_stroke = Stroke::new(1.2_f32, p.accent);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, p.text);
    visuals.widgets.active.corner_radius = CornerRadius::same(6);

    visuals.selection.bg_fill = p.accent_soft;
    visuals.selection.stroke = Stroke::new(1.0_f32, p.accent);

    style.visuals = visuals;
    ctx.set_style(style);
}
