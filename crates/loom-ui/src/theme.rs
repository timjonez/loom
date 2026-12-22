use crate::omarchy::{
    LoadedOmarchyTheme, OmarchyColors, active_omarchy_current_dir, load_active_omarchy_theme,
    load_installed_omarchy_theme, mix_color,
};
use anyhow::Result;
use eframe::egui::{self, Color32, CornerRadius, Margin, Shadow, Stroke, Visuals};
use loom_core::models::SessionStatus;
use loom_term::{ColorPalette, TerminalTheme};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    /// Follow the active Omarchy desktop theme (or a pinned installed Omarchy theme).
    /// Falls back to Loom Dark if no Omarchy theme is available.
    Omarchy,
    /// Built-in Loom dark theme.
    Dark,
    /// Built-in Loom light theme.
    Light,
}

impl ThemeMode {
    pub fn label(self) -> &'static str {
        match self {
            ThemeMode::Omarchy => "Omarchy",
            ThemeMode::Dark => "Dark",
            ThemeMode::Light => "Light",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeSettings {
    /// Selected theme mode. When `None` (no saved preference yet), defaults to
    /// `Omarchy` when an active Omarchy desktop theme is detected, else `Dark`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<ThemeMode>,
    /// Optional pinned Omarchy theme slug (e.g. `"tokyo-night"`). When `None` and
    /// `mode == Omarchy`, Loom follows the live system Omarchy theme.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub omarchy_theme: Option<String>,
}

impl ThemeSettings {
    pub fn load(path: impl AsRef<Path>) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: impl AsRef<Path>) -> Result<()> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)?;
        std::fs::write(path, json)?;
        Ok(())
    }

    pub fn resolved_mode(&self, omarchy_available: bool) -> ThemeMode {
        if let Some(mode) = self.mode {
            mode
        } else if omarchy_available {
            ThemeMode::Omarchy
        } else {
            ThemeMode::Dark
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Palette {
    pub is_light: bool,
    pub bg: Color32,
    pub surface: Color32,
    pub card: Color32,
    pub card_hover: Color32,
    pub elevated: Color32,
    pub extreme_bg: Color32,
    pub border: Color32,
    pub border_subtle: Color32,
    pub border_active: Color32,
    pub text: Color32,
    pub text_secondary: Color32,
    pub text_muted: Color32,
    pub accent: Color32,
    pub accent_soft: Color32,
    pub on_accent: Color32,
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
    pub scrim: Color32,
    pub shadow: Color32,
    pub term_bg: Color32,
}

#[derive(Debug, Clone)]
pub struct ResolvedTheme {
    pub palette: Palette,
    pub terminal: TerminalTheme,
    pub display_name: String,
}

impl ResolvedTheme {
    pub fn dark() -> Self {
        Self {
            palette: dark_palette(),
            terminal: dark_terminal_theme(),
            display_name: "Loom Dark".to_string(),
        }
    }

    pub fn light() -> Self {
        Self {
            palette: light_palette(),
            terminal: light_terminal_theme(),
            display_name: "Loom Light".to_string(),
        }
    }

    pub fn from_omarchy(loaded: &LoadedOmarchyTheme) -> Self {
        Self {
            palette: palette_from_omarchy(&loaded.colors),
            terminal: terminal_theme_from_omarchy(&loaded.colors),
            display_name: loaded.display_name.clone(),
        }
    }

    /// Resolves a `ThemeSettings` into a concrete UI palette and terminal theme.
    pub fn resolve(settings: &ThemeSettings) -> Self {
        let has_active_omarchy = active_omarchy_current_dir().is_some();
        match settings.resolved_mode(has_active_omarchy) {
            ThemeMode::Dark => Self::dark(),
            ThemeMode::Light => Self::light(),
            ThemeMode::Omarchy => {
                let loaded = match settings.omarchy_theme.as_deref() {
                    Some(slug) => {
                        load_installed_omarchy_theme(slug).or_else(load_active_omarchy_theme)
                    }
                    None => load_active_omarchy_theme(),
                };
                match loaded {
                    Some(theme) => Self::from_omarchy(&theme),
                    None => Self {
                        display_name: "Omarchy (unavailable · Dark fallback)".to_string(),
                        ..Self::dark()
                    },
                }
            }
        }
    }
}

pub fn dark_palette() -> Palette {
    let accent = Color32::from_rgb(245, 126, 46);
    Palette {
        is_light: false,
        bg: Color32::from_rgb(13, 14, 18),
        surface: Color32::from_rgb(19, 21, 27),
        card: Color32::from_rgb(25, 28, 36),
        card_hover: Color32::from_rgb(33, 37, 47),
        elevated: Color32::from_rgb(30, 34, 43),
        extreme_bg: Color32::from_rgb(16, 18, 24),
        border: Color32::from_rgb(46, 51, 64),
        border_subtle: Color32::from_rgb(35, 39, 49),
        border_active: accent,
        text: Color32::from_rgb(240, 243, 248),
        text_secondary: Color32::from_rgb(186, 194, 210),
        text_muted: Color32::from_rgb(126, 135, 155),
        accent,
        accent_soft: with_alpha(accent, 34),
        on_accent: Color32::from_rgb(13, 14, 18),
        needs_you: Color32::from_rgb(250, 130, 48),
        needs_you_soft: Color32::from_rgba_unmultiplied(250, 130, 48, 36),
        ready: Color32::from_rgb(45, 200, 180),
        ready_soft: Color32::from_rgba_unmultiplied(45, 200, 180, 32),
        working: Color32::from_rgb(76, 163, 255),
        working_soft: Color32::from_rgba_unmultiplied(76, 163, 255, 32),
        finished: Color32::from_rgb(56, 204, 138),
        finished_soft: Color32::from_rgba_unmultiplied(56, 204, 138, 30),
        failed: Color32::from_rgb(240, 82, 82),
        failed_soft: Color32::from_rgba_unmultiplied(240, 82, 82, 34),
        idle: Color32::from_rgb(240, 206, 78),
        idle_soft: Color32::from_rgba_unmultiplied(240, 206, 78, 32),
        dot_grid: Color32::from_rgba_unmultiplied(68, 74, 92, 95),
        scrim: Color32::from_black_alpha(165),
        shadow: Color32::from_black_alpha(140),
        term_bg: Color32::from_rgb(10, 11, 14),
    }
}

pub fn light_palette() -> Palette {
    let accent = Color32::from_rgb(214, 93, 24);
    let needs_you = Color32::from_rgb(196, 82, 10);
    let ready = Color32::from_rgb(13, 132, 118);
    let working = Color32::from_rgb(29, 106, 214);
    let finished = Color32::from_rgb(22, 130, 82);
    let failed = Color32::from_rgb(206, 44, 44);
    let idle = Color32::from_rgb(154, 114, 0);
    Palette {
        is_light: true,
        bg: Color32::from_rgb(244, 246, 250),
        surface: Color32::from_rgb(235, 238, 245),
        card: Color32::from_rgb(255, 255, 255),
        card_hover: Color32::from_rgb(246, 248, 252),
        elevated: Color32::from_rgb(228, 232, 241),
        extreme_bg: Color32::from_rgb(238, 241, 247),
        border: Color32::from_rgb(203, 210, 224),
        border_subtle: Color32::from_rgb(222, 227, 237),
        border_active: accent,
        text: Color32::from_rgb(23, 27, 38),
        text_secondary: Color32::from_rgb(66, 74, 92),
        text_muted: Color32::from_rgb(104, 114, 134),
        accent,
        accent_soft: with_alpha(accent, 34),
        on_accent: Color32::WHITE,
        needs_you,
        needs_you_soft: with_alpha(needs_you, 34),
        ready,
        ready_soft: with_alpha(ready, 32),
        working,
        working_soft: with_alpha(working, 32),
        finished,
        finished_soft: with_alpha(finished, 32),
        failed,
        failed_soft: with_alpha(failed, 32),
        idle,
        idle_soft: with_alpha(idle, 32),
        dot_grid: Color32::from_rgba_unmultiplied(150, 160, 180, 115),
        scrim: Color32::from_rgba_unmultiplied(15, 20, 32, 90),
        shadow: Color32::from_rgba_unmultiplied(15, 20, 32, 38),
        term_bg: Color32::from_rgb(250, 251, 253),
    }
}

pub fn dark_terminal_theme() -> TerminalTheme {
    let bg = Color32::from_rgb(10, 11, 14);
    let fg = Color32::from_rgb(230, 233, 239);
    TerminalTheme::new(Box::new(ColorPalette {
        background: color_to_hex(bg),
        foreground: color_to_hex(fg),
        black: color_to_hex(bg),
        ..ColorPalette::default()
    }))
}

pub fn light_terminal_theme() -> TerminalTheme {
    let bg = Color32::from_rgb(250, 251, 253);
    let fg = Color32::from_rgb(28, 32, 42);
    let red = Color32::from_rgb(198, 40, 40);
    let green = Color32::from_rgb(28, 128, 66);
    let yellow = Color32::from_rgb(168, 108, 0);
    let blue = Color32::from_rgb(26, 98, 204);
    let magenta = Color32::from_rgb(138, 56, 178);
    let cyan = Color32::from_rgb(12, 126, 134);
    let muted = Color32::from_rgb(112, 122, 140);
    let bright_red = Color32::from_rgb(218, 52, 52);
    let bright_green = Color32::from_rgb(36, 148, 78);
    let bright_yellow = Color32::from_rgb(188, 122, 10);
    let bright_blue = Color32::from_rgb(44, 118, 224);
    let bright_magenta = Color32::from_rgb(156, 72, 198);
    let bright_cyan = Color32::from_rgb(18, 146, 156);
    let bright_white = Color32::from_rgb(16, 20, 28);

    build_terminal_theme(
        bg,
        fg,
        bg,
        red,
        green,
        yellow,
        blue,
        magenta,
        cyan,
        fg,
        muted,
        bright_red,
        bright_green,
        bright_yellow,
        bright_blue,
        bright_magenta,
        bright_cyan,
        bright_white,
    )
}

/// Derives a complete Loom UI `Palette` from an Omarchy `colors.toml` palette,
/// preserving the theme's identity while guaranteeing clean surface separation
/// and readable text contrast across all dark and light themes.
pub fn palette_from_omarchy(c: &OmarchyColors) -> Palette {
    if c.is_light {
        light_palette_from_omarchy(c)
    } else {
        dark_palette_from_omarchy(c)
    }
}

fn dark_palette_from_omarchy(c: &OmarchyColors) -> Palette {
    let bg_lum = relative_luminance(c.background);
    let dark_bg_lum = relative_luminance(c.dark_background);
    let lighter_bg_lum = relative_luminance(c.lighter_background);

    // Canvas is slightly deeper than terminal background when `dark_background`
    // is actually darker than `background`; handles inverted themes like vantablack.
    let bg = if dark_bg_lum + 0.002 < bg_lum {
        c.dark_background
    } else {
        c.background
    };
    let extreme_bg = if relative_luminance(c.darker_background) < relative_luminance(bg) {
        c.darker_background
    } else {
        mix_color(bg, Color32::BLACK, 0.25)
    };

    let surface = if (bg_lum - relative_luminance(bg)).abs() > 0.004 {
        mix_color(bg, c.background, 0.72)
    } else {
        mix_color(bg, c.foreground, 0.045)
    };

    // Card sits noticeably above bg/surface; guard against themes where
    // lighter_background == background (e.g. solitude).
    let card = if lighter_bg_lum > bg_lum + 0.005 && lighter_bg_lum < bg_lum + 0.16 {
        c.lighter_background
    } else {
        mix_color(surface, c.foreground, 0.065)
    };
    let elevated = mix_color(card, c.foreground, 0.055);
    let card_hover = mix_color(card, c.foreground, 0.095);

    let border_subtle = mix_color(card, c.foreground, 0.11);
    let border = mix_color(card, c.foreground, 0.20);

    let text = ensure_contrast(c.bright_foreground, card, c.foreground, Color32::WHITE, 7.0);
    let text_secondary_base = if c.foreground == c.bright_foreground {
        mix_color(text, card, 0.22)
    } else {
        c.foreground
    };
    let text_secondary = ensure_contrast(text_secondary_base, card, text, Color32::WHITE, 4.8);
    let text_muted_base = if contrast_ratio(c.dark_foreground, card) >= 3.6 {
        c.dark_foreground
    } else {
        mix_color(c.dark_foreground, text, 0.35)
    };
    let text_muted = ensure_contrast(text_muted_base, card, text, Color32::WHITE, 3.8);

    let accent = ensure_contrast(c.accent, card, c.bright_blue, Color32::WHITE, 3.2);
    let on_accent = best_contrast_text(accent, bg, text);

    let ready = ensure_contrast(c.cyan, card, c.bright_cyan, Color32::WHITE, 3.2);
    let working = ensure_contrast(c.blue, card, c.bright_blue, Color32::WHITE, 3.2);
    let finished = ensure_contrast(c.green, card, c.bright_green, Color32::WHITE, 3.2);
    let failed = ensure_contrast(c.red, card, c.bright_red, Color32::WHITE, 3.2);
    let idle = distinct_idle_color(
        c,
        working,
        card,
        c.bright_yellow,
        Color32::WHITE,
        Color32::from_rgb(240, 206, 78),
        3.2,
    );
    let needs_you_base = if color_distance(c.orange, c.yellow) >= 55.0 {
        c.orange
    } else {
        mix_color(c.red, c.yellow, 0.45)
    };
    let needs_you = ensure_contrast(needs_you_base, card, c.bright_yellow, Color32::WHITE, 3.2);

    Palette {
        is_light: false,
        bg,
        surface,
        card,
        card_hover,
        elevated,
        extreme_bg,
        border,
        border_subtle,
        border_active: accent,
        text,
        text_secondary,
        text_muted,
        accent,
        accent_soft: with_alpha(accent, 36),
        on_accent,
        needs_you,
        needs_you_soft: with_alpha(needs_you, 36),
        ready,
        ready_soft: with_alpha(ready, 32),
        working,
        working_soft: with_alpha(working, 32),
        finished,
        finished_soft: with_alpha(finished, 32),
        failed,
        failed_soft: with_alpha(failed, 36),
        idle,
        idle_soft: with_alpha(idle, 32),
        dot_grid: with_alpha(mix_color(bg, c.foreground, 0.32), 95),
        scrim: Color32::from_black_alpha(165),
        shadow: Color32::from_black_alpha(145),
        term_bg: c.background,
    }
}

fn light_palette_from_omarchy(c: &OmarchyColors) -> Palette {
    let bg_lum = relative_luminance(c.background);

    // If background is pure white (like Omarchy's "white" theme), slightly tint
    // the canvas so crisp white cards still separate cleanly from the canvas.
    let (bg, surface, card) = if bg_lum > 0.96 {
        let canvas = if relative_luminance(c.dark_background) < bg_lum - 0.02
            && relative_luminance(c.dark_background) > 0.80
        {
            c.dark_background
        } else {
            mix_color(c.background, c.foreground, 0.04)
        };
        let sidebar = mix_color(canvas, c.foreground, 0.045);
        (canvas, sidebar, Color32::WHITE)
    } else {
        let sidebar = if relative_luminance(c.dark_background) < bg_lum - 0.015
            && relative_luminance(c.dark_background) > bg_lum - 0.20
        {
            c.dark_background
        } else {
            mix_color(c.background, c.foreground, 0.055)
        };
        let lifted_card = mix_color(c.background, Color32::WHITE, 0.68);
        (c.background, sidebar, lifted_card)
    };

    let elevated = mix_color(bg, c.foreground, 0.075);
    let card_hover = mix_color(card, c.foreground, 0.055);
    let extreme_bg = mix_color(bg, c.foreground, 0.05);

    let border_subtle = mix_color(bg, c.foreground, 0.13);
    let border = mix_color(bg, c.foreground, 0.24);

    let text = ensure_contrast(c.foreground, card, Color32::BLACK, Color32::BLACK, 7.0);
    let text_secondary_base = if c.light_foreground != c.foreground
        && contrast_ratio(c.light_foreground, card) >= 4.8
    {
        c.light_foreground
    } else {
        mix_color(text, bg, 0.22)
    };
    let text_secondary = ensure_contrast(text_secondary_base, card, text, Color32::BLACK, 4.8);
    let text_muted_base = if contrast_ratio(c.dark_foreground, card) >= 4.0 {
        c.dark_foreground
    } else {
        mix_color(text, bg, 0.44)
    };
    let text_muted = ensure_contrast(text_muted_base, card, text, Color32::BLACK, 4.0);

    let accent = ensure_contrast(c.accent, card, text, Color32::BLACK, 3.6);
    let on_accent = best_contrast_text(accent, Color32::WHITE, text);

    let ready = ensure_contrast(c.cyan, card, text, Color32::BLACK, 3.4);
    let working = ensure_contrast(c.blue, card, text, Color32::BLACK, 3.4);
    let finished = ensure_contrast(c.green, card, text, Color32::BLACK, 3.4);
    let failed = ensure_contrast(c.red, card, text, Color32::BLACK, 3.4);
    let idle = distinct_idle_color(
        c,
        working,
        card,
        text,
        Color32::BLACK,
        Color32::from_rgb(154, 114, 0),
        3.4,
    );
    let needs_you_base = if color_distance(c.orange, c.yellow) >= 55.0 {
        c.orange
    } else {
        mix_color(c.red, c.yellow, 0.45)
    };
    let needs_you = ensure_contrast(needs_you_base, card, text, Color32::BLACK, 3.4);

    Palette {
        is_light: true,
        bg,
        surface,
        card,
        card_hover,
        elevated,
        extreme_bg,
        border,
        border_subtle,
        border_active: accent,
        text,
        text_secondary,
        text_muted,
        accent,
        accent_soft: with_alpha(accent, 36),
        on_accent,
        needs_you,
        needs_you_soft: with_alpha(needs_you, 36),
        ready,
        ready_soft: with_alpha(ready, 32),
        working,
        working_soft: with_alpha(working, 32),
        finished,
        finished_soft: with_alpha(finished, 32),
        failed,
        failed_soft: with_alpha(failed, 34),
        idle,
        idle_soft: with_alpha(idle, 34),
        dot_grid: with_alpha(mix_color(bg, c.foreground, 0.35), 115),
        scrim: Color32::from_rgba_unmultiplied(15, 20, 32, 88),
        shadow: Color32::from_rgba_unmultiplied(15, 20, 32, 38),
        term_bg: c.background,
    }
}

pub fn terminal_theme_from_omarchy(c: &OmarchyColors) -> TerminalTheme {
    // Matches Omarchy's alacritty.toml.tpl and herdr-app.json.tpl ANSI mapping.
    build_terminal_theme(
        c.background,
        c.foreground,
        c.background,
        c.red,
        c.green,
        c.yellow,
        c.blue,
        c.magenta,
        c.cyan,
        c.foreground,
        c.muted,
        c.bright_red,
        c.bright_green,
        c.bright_yellow,
        c.bright_blue,
        c.bright_magenta,
        c.bright_cyan,
        c.bright_foreground,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_terminal_theme(
    background: Color32,
    foreground: Color32,
    black: Color32,
    red: Color32,
    green: Color32,
    yellow: Color32,
    blue: Color32,
    magenta: Color32,
    cyan: Color32,
    white: Color32,
    bright_black: Color32,
    bright_red: Color32,
    bright_green: Color32,
    bright_yellow: Color32,
    bright_blue: Color32,
    bright_magenta: Color32,
    bright_cyan: Color32,
    bright_white: Color32,
) -> TerminalTheme {
    let dim = |c: Color32| color_to_hex(mix_color(c, background, 0.35));
    TerminalTheme::new(Box::new(ColorPalette {
        foreground: color_to_hex(foreground),
        background: color_to_hex(background),
        black: color_to_hex(black),
        red: color_to_hex(red),
        green: color_to_hex(green),
        yellow: color_to_hex(yellow),
        blue: color_to_hex(blue),
        magenta: color_to_hex(magenta),
        cyan: color_to_hex(cyan),
        white: color_to_hex(white),
        bright_black: color_to_hex(bright_black),
        bright_red: color_to_hex(bright_red),
        bright_green: color_to_hex(bright_green),
        bright_yellow: color_to_hex(bright_yellow),
        bright_blue: color_to_hex(bright_blue),
        bright_magenta: color_to_hex(bright_magenta),
        bright_cyan: color_to_hex(bright_cyan),
        bright_white: color_to_hex(bright_white),
        bright_foreground: Some(color_to_hex(bright_white)),
        dim_foreground: dim(foreground),
        dim_black: dim(black),
        dim_red: dim(red),
        dim_green: dim(green),
        dim_yellow: dim(yellow),
        dim_blue: dim(blue),
        dim_magenta: dim(magenta),
        dim_cyan: dim(cyan),
        dim_white: dim(white),
    }))
}

pub fn color_to_hex(c: Color32) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b())
}

fn with_alpha(c: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), alpha)
}

/// WCAG 2.1 relative luminance in `0.0..=1.0`.
pub fn relative_luminance(c: Color32) -> f32 {
    fn channel(v: u8) -> f32 {
        let s = v as f32 / 255.0;
        if s <= 0.03928 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
}

/// WCAG 2.1 contrast ratio in `1.0..=21.0`.
pub fn contrast_ratio(a: Color32, b: Color32) -> f32 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// Picks whichever of `cand_a` or `cand_b` has stronger WCAG contrast against `bg`.
pub(crate) fn best_contrast_text(bg: Color32, cand_a: Color32, cand_b: Color32) -> Color32 {
    if contrast_ratio(cand_a, bg) >= contrast_ratio(cand_b, bg) {
        cand_a
    } else {
        cand_b
    }
}

/// Weighted RGB perceptual distance (redmean approximation, `0.0..=~765.0`).
fn color_distance(a: Color32, b: Color32) -> f32 {
    let rmean = (a.r() as f32 + b.r() as f32) * 0.5;
    let dr = a.r() as f32 - b.r() as f32;
    let dg = a.g() as f32 - b.g() as f32;
    let db = a.b() as f32 - b.b() as f32;
    (((2.0 + rmean / 256.0) * dr * dr)
        + 4.0 * dg * dg
        + ((2.0 + (255.0 - rmean) / 256.0) * db * db))
        .sqrt()
}

/// Picks a warm `idle` color from an Omarchy theme that stays clearly distinct from
/// `working` even in desaturated or monochrome themes.
fn distinct_idle_color(
    c: &OmarchyColors,
    working: Color32,
    card: Color32,
    pull_primary: Color32,
    pull_fallback: Color32,
    warm_fallback: Color32,
    min_ratio: f32,
) -> Color32 {
    const MIN_WORKING_IDLE_DISTANCE: f32 = 110.0;
    let primary = ensure_contrast(c.yellow, card, pull_primary, pull_fallback, min_ratio);
    if color_distance(working, primary) >= MIN_WORKING_IDLE_DISTANCE {
        return primary;
    }
    let candidates = [
        primary,
        ensure_contrast(c.bright_yellow, card, pull_primary, pull_fallback, min_ratio),
        ensure_contrast(c.orange, card, pull_primary, pull_fallback, min_ratio),
        ensure_contrast(warm_fallback, card, pull_primary, pull_fallback, min_ratio),
    ];
    candidates
        .into_iter()
        .max_by(|a, b| color_distance(working, *a).total_cmp(&color_distance(working, *b)))
        .unwrap_or(primary)
}

/// Nudges `fg` toward `pull_primary` (then `pull_fallback`) until it reaches
/// `min_ratio` contrast against `bg`, preserving hue whenever possible.
fn ensure_contrast(
    fg: Color32,
    bg: Color32,
    pull_primary: Color32,
    pull_fallback: Color32,
    min_ratio: f32,
) -> Color32 {
    if contrast_ratio(fg, bg) >= min_ratio {
        return fg;
    }
    for target in [pull_primary, pull_fallback] {
        if contrast_ratio(target, bg) <= contrast_ratio(fg, bg) {
            continue;
        }
        for step in 1..=10 {
            let mixed = mix_color(fg, target, step as f32 * 0.1);
            if contrast_ratio(mixed, bg) >= min_ratio {
                return mixed;
            }
        }
    }
    if contrast_ratio(pull_fallback, bg) > contrast_ratio(fg, bg) {
        mix_color(fg, pull_fallback, 0.7)
    } else {
        fg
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

pub fn configure_theme(ctx: &egui::Context, p: &Palette) {
    let theme = if p.is_light {
        egui::Theme::Light
    } else {
        egui::Theme::Dark
    };
    ctx.set_theme(theme);
    let mut style = (*ctx.style_of(theme)).clone();

    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(10.0, 5.0);
    style.spacing.window_margin = Margin::same(16);
    style.spacing.menu_margin = Margin::same(8);
    style.spacing.indent = 16.0;
    style.spacing.scroll.bar_width = 7.0;

    let mut visuals = if p.is_light {
        Visuals::light()
    } else {
        Visuals::dark()
    };
    visuals.window_fill = p.surface;
    visuals.window_stroke = Stroke::new(1.0_f32, p.border);
    visuals.window_corner_radius = CornerRadius::same(10);
    visuals.window_shadow = Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 0,
        color: p.shadow,
    };
    visuals.panel_fill = p.bg;
    visuals.faint_bg_color = p.surface;
    visuals.extreme_bg_color = p.extreme_bg;
    visuals.hyperlink_color = p.accent;
    visuals.warn_fg_color = p.needs_you;
    visuals.error_fg_color = p.failed;
    visuals.popup_shadow = visuals.window_shadow;
    visuals.menu_corner_radius = CornerRadius::same(8);

    visuals.widgets.noninteractive.bg_fill = p.card;
    visuals.widgets.noninteractive.weak_bg_fill = p.card;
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

    visuals.widgets.open.bg_fill = p.elevated;
    visuals.widgets.open.weak_bg_fill = p.elevated;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, p.accent);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, p.text);
    visuals.widgets.open.corner_radius = CornerRadius::same(6);

    visuals.selection.bg_fill = p.accent_soft;
    visuals.selection.stroke = Stroke::new(1.0_f32, p.accent);

    style.visuals = visuals;
    ctx.set_style_of(theme, style);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::omarchy::{list_installed_omarchy_themes_in, parse_colors_toml};
    use std::path::PathBuf;

    #[test]
    fn dark_and_light_palettes_have_accessible_contrast() {
        for p in [dark_palette(), light_palette()] {
            assert!(contrast_ratio(p.text, p.card) >= 7.0);
            assert!(contrast_ratio(p.text_secondary, p.card) >= 4.5);
            assert!(contrast_ratio(p.text_muted, p.card) >= 3.8);
            assert!(contrast_ratio(p.on_accent, p.accent) >= 3.0);
            assert!(contrast_ratio(p.working, p.card) >= 3.2);
            assert!(contrast_ratio(p.idle, p.card) >= 3.2);
            assert!(
                color_distance(p.working, p.idle) >= 150.0,
                "working ({:?}) and idle ({:?}) should be clearly distinct",
                p.working,
                p.idle
            );
        }
        assert!(!dark_palette().is_light);
        assert!(light_palette().is_light);
    }

    #[test]
    fn omarchy_palettes_keep_working_and_idle_distinct() {
        // Muted pastel dark theme where blue and magenta are nearly identical
        // and no separate `orange` key is defined.
        let pastel_dark = parse_colors_toml(
            r##"
            mode = "dark"
            background = "#12151b"
            lighter_background = "#292d3b"
            foreground = "#d8dee9"
            red = "#bf616a"
            green = "#a3be8c"
            yellow = "#ebcb8b"
            blue = "#abbcda"
            magenta = "#baacd1"
            cyan = "#66cccc"
            "##,
            None,
        )
        .unwrap();
        let p_dark = palette_from_omarchy(&pastel_dark);
        assert!(
            color_distance(p_dark.working, p_dark.idle) >= 110.0,
            "working ({:?}) and idle ({:?}) too close",
            p_dark.working,
            p_dark.idle
        );
        assert!(
            color_distance(p_dark.idle, p_dark.needs_you) >= 50.0,
            "idle ({:?}) and needs_you ({:?}) too close when orange is omitted",
            p_dark.idle,
            p_dark.needs_you
        );

        // Monochrome dark theme where blue and yellow are both neutral gray.
        let mono_dark = parse_colors_toml(
            r##"
            mode = "dark"
            background = "#111111"
            lighter_background = "#222222"
            foreground = "#dddddd"
            red = "#888888"
            green = "#999999"
            yellow = "#a0a0a0"
            blue = "#9e9e9e"
            magenta = "#a2a2a2"
            cyan = "#aaaaaa"
            "##,
            None,
        )
        .unwrap();
        let p_mono = palette_from_omarchy(&mono_dark);
        assert!(
            color_distance(p_mono.working, p_mono.idle) >= 110.0,
            "monochrome fallback failed to separate working ({:?}) and idle ({:?})",
            p_mono.working,
            p_mono.idle
        );
        assert!(contrast_ratio(p_mono.idle, p_mono.card) >= 3.2);

        // Light Omarchy theme.
        let light_theme = parse_colors_toml(
            r##"
            mode = "light"
            background = "#eff1f5"
            foreground = "#4c4f69"
            red = "#d20f39"
            green = "#40a02b"
            yellow = "#df8e1d"
            blue = "#1e66f5"
            magenta = "#8839ef"
            cyan = "#179299"
            "##,
            None,
        )
        .unwrap();
        let p_light = palette_from_omarchy(&light_theme);
        assert!(
            color_distance(p_light.working, p_light.idle) >= 110.0,
            "light working ({:?}) and idle ({:?}) too close",
            p_light.working,
            p_light.idle
        );
        assert!(contrast_ratio(p_light.idle, p_light.card) >= 3.4);
    }

    #[test]
    fn all_system_omarchy_themes_produce_readable_palettes() {
        let dir = PathBuf::from("/usr/share/omarchy/themes");
        if !dir.is_dir() {
            return;
        }
        let themes = list_installed_omarchy_themes_in(&[dir]);
        for info in themes {
            let contents = std::fs::read_to_string(&info.colors_path).unwrap();
            let colors = parse_colors_toml(&contents, info.colors_path.parent()).unwrap();
            let p = palette_from_omarchy(&colors);
            assert_eq!(p.is_light, info.is_light, "mode mismatch for {}", info.slug);
            assert!(
                contrast_ratio(p.text, p.card) >= 4.5,
                "{}: low text/card contrast ({:.2})",
                info.slug,
                contrast_ratio(p.text, p.card)
            );
            assert!(
                contrast_ratio(p.text_muted, p.card) >= 3.5,
                "{}: low muted/card contrast ({:.2})",
                info.slug,
                contrast_ratio(p.text_muted, p.card)
            );
            assert!(
                contrast_ratio(p.on_accent, p.accent) >= 3.0,
                "{}: low on_accent contrast ({:.2})",
                info.slug,
                contrast_ratio(p.on_accent, p.accent)
            );
            assert!(
                color_distance(p.working, p.idle) >= 110.0,
                "{}: working ({:?}) and idle ({:?}) too close ({:.1})",
                info.slug,
                p.working,
                p.idle,
                color_distance(p.working, p.idle)
            );
        }
    }

    #[test]
    fn theme_settings_round_trip_and_default_mode() {
        let default_cfg = ThemeSettings::default();
        assert_eq!(default_cfg.resolved_mode(true), ThemeMode::Omarchy);
        assert_eq!(default_cfg.resolved_mode(false), ThemeMode::Dark);

        let dir = std::env::temp_dir().join(format!("loom-theme-test-{}", uuid::Uuid::new_v4()));
        let path = dir.join("theme.json");
        let cfg = ThemeSettings {
            mode: Some(ThemeMode::Light),
            omarchy_theme: Some("catppuccin-latte".into()),
        };
        cfg.save(&path).unwrap();
        let loaded = ThemeSettings::load(&path);
        assert_eq!(loaded, cfg);
        assert_eq!(loaded.resolved_mode(true), ThemeMode::Light);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
