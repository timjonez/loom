//! Omarchy desktop theme discovery, parsing, and change detection.
//!
//! Supports both Omarchy 4.0+ (`~/.local/state/omarchy/current/theme/colors.toml`,
//! semantic keys like `background`, `dark_background`, `lighter_background`, `red`,
//! `bright_red`, `mode`) and legacy Omarchy 3.x (`~/.config/omarchy/current/theme/colors.toml`,
//! `color0..color15`, `theme_type`, `light.mode`).

use eframe::egui::Color32;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Resolved colors from an Omarchy `colors.toml` file, following the same
/// alias and fallback cascade as `omarchy-theme-color`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OmarchyColors {
    pub is_light: bool,
    pub accent: Color32,
    pub selection: Color32,
    pub selection_foreground: Color32,
    pub muted: Color32,
    pub cursor: Color32,
    pub background: Color32,
    pub dark_background: Color32,
    pub darker_background: Color32,
    pub lighter_background: Color32,
    pub foreground: Color32,
    pub dark_foreground: Color32,
    pub light_foreground: Color32,
    pub bright_foreground: Color32,
    pub red: Color32,
    pub yellow: Color32,
    pub orange: Color32,
    pub green: Color32,
    pub cyan: Color32,
    pub blue: Color32,
    pub magenta: Color32,
    pub bright_red: Color32,
    pub bright_yellow: Color32,
    pub bright_green: Color32,
    pub bright_cyan: Color32,
    pub bright_blue: Color32,
    pub bright_magenta: Color32,
}

/// Metadata for an installed Omarchy theme discovered on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OmarchyThemeInfo {
    pub slug: String,
    pub display_name: String,
    pub colors_path: PathBuf,
    pub is_light: bool,
}

/// A loaded Omarchy theme ready to be converted into a Loom palette and terminal theme.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedOmarchyTheme {
    pub slug: Option<String>,
    pub display_name: String,
    pub colors: OmarchyColors,
    pub colors_path: PathBuf,
}

/// Lightweight fingerprint for detecting live Omarchy theme switches without
/// re-parsing `colors.toml` on every frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OmarchyStamp {
    pub current_dir: PathBuf,
    pub generation: Option<String>,
    pub theme_name: Option<String>,
    pub colors_mtime: Option<SystemTime>,
    pub colors_len: Option<u64>,
}

/// Converts a theme slug like `"catppuccin-latte"` into `"Catppuccin Latte"`.
pub fn prettify_theme_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "Omarchy".to_string();
    }
    trimmed
        .split(['-', '_'])
        .filter(|s| !s.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Parses a `#RRGGBB` (or `#RRGGBBAA` / `RRGGBB`) hex string into a `Color32`.
pub fn parse_hex_color(raw: &str) -> Option<Color32> {
    let s = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    if s.len() != 6 && s.len() != 8 {
        return None;
    }
    let r = u8::from_str_radix(&s[0..2], 16).ok()?;
    let g = u8::from_str_radix(&s[2..4], 16).ok()?;
    let b = u8::from_str_radix(&s[4..6], 16).ok()?;
    Some(Color32::from_rgb(r, g, b))
}

/// Linearly interpolates `a` toward `b` by `t` in `0.0..=1.0`.
pub fn mix_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let lerp = |x: u8, y: u8| -> u8 {
        ((x as f32) * (1.0 - t) + (y as f32) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color32::from_rgb(lerp(a.r(), b.r()), lerp(a.g(), b.g()), lerp(a.b(), b.b()))
}

/// Parses an Omarchy `colors.toml` string into resolved semantic + ANSI colors.
/// `theme_dir` is checked for a legacy `light.mode` marker file if present.
pub fn parse_colors_toml(contents: &str, theme_dir: Option<&Path>) -> Option<OmarchyColors> {
    let raw = parse_key_values(contents);
    if raw.is_empty() {
        return None;
    }

    let get_hex = |keys: &[&str]| -> Option<Color32> {
        for &k in keys {
            if let Some(v) = raw.get(k)
                && let Some(c) = parse_hex_color(v)
            {
                return Some(c);
            }
        }
        None
    };

    // Determine light vs dark mode (matches omarchy-theme-color precedence).
    let mode_str = raw
        .get("mode")
        .or_else(|| raw.get("theme_type"))
        .map(|s| s.trim().to_ascii_lowercase());

    let background = get_hex(&["background", "color0"]);
    let is_light = match mode_str.as_deref() {
        Some("light") => true,
        Some("dark") => false,
        _ => {
            if theme_dir.is_some_and(|d| d.join("light.mode").exists()) {
                true
            } else if let Some(bg) = background {
                (bg.r() as u16 + bg.g() as u16 + bg.b() as u16) > 382
            } else {
                false
            }
        }
    };

    let background = background.unwrap_or(if is_light {
        Color32::from_rgb(0xef, 0xf1, 0xf5)
    } else {
        Color32::from_rgb(0x1a, 0x1b, 0x26)
    });
    let foreground = get_hex(&["foreground", "color7"]).unwrap_or(if is_light {
        Color32::from_rgb(0x4c, 0x4f, 0x69)
    } else {
        Color32::from_rgb(0xcd, 0xd6, 0xf4)
    });

    let red = get_hex(&["red", "color1"]).unwrap_or(if is_light {
        Color32::from_rgb(0xd2, 0x0f, 0x39)
    } else {
        Color32::from_rgb(0xf3, 0x8b, 0xa8)
    });
    let green = get_hex(&["green", "color2"]).unwrap_or(if is_light {
        Color32::from_rgb(0x40, 0xa0, 0x2b)
    } else {
        Color32::from_rgb(0xa6, 0xe3, 0xa1)
    });
    let yellow = get_hex(&["yellow", "color3"]).unwrap_or(if is_light {
        Color32::from_rgb(0xdf, 0x8e, 0x1d)
    } else {
        Color32::from_rgb(0xf9, 0xe2, 0xaf)
    });
    let blue = get_hex(&["blue", "color4"]).unwrap_or(if is_light {
        Color32::from_rgb(0x1e, 0x66, 0xf5)
    } else {
        Color32::from_rgb(0x89, 0xb4, 0xfa)
    });
    let magenta = get_hex(&["magenta", "purple", "color5"]).unwrap_or(if is_light {
        Color32::from_rgb(0x88, 0x39, 0xef)
    } else {
        Color32::from_rgb(0xcb, 0xa6, 0xf7)
    });
    let cyan = get_hex(&["cyan", "color6"]).unwrap_or(if is_light {
        Color32::from_rgb(0x17, 0x92, 0x99)
    } else {
        Color32::from_rgb(0x94, 0xe2, 0xd5)
    });
    let orange = get_hex(&["orange"]).unwrap_or(yellow);

    let bright_red =
        get_hex(&["bright_red", "color9"]).unwrap_or_else(|| mix_color(red, Color32::WHITE, 0.20));
    let bright_green = get_hex(&["bright_green", "color10"])
        .unwrap_or_else(|| mix_color(green, Color32::WHITE, 0.20));
    let bright_yellow = get_hex(&["bright_yellow", "color11"])
        .unwrap_or_else(|| mix_color(yellow, Color32::WHITE, 0.20));
    let bright_blue = get_hex(&["bright_blue", "color12"])
        .unwrap_or_else(|| mix_color(blue, Color32::WHITE, 0.20));
    let bright_magenta = get_hex(&["bright_magenta", "bright_purple", "color13"])
        .unwrap_or_else(|| mix_color(magenta, Color32::WHITE, 0.20));
    let bright_cyan = get_hex(&["bright_cyan", "color14"])
        .unwrap_or_else(|| mix_color(cyan, Color32::WHITE, 0.20));

    let accent = get_hex(&["accent"]).unwrap_or(blue);
    let light_foreground = get_hex(&["light_foreground", "color7"]).unwrap_or(foreground);
    let bright_foreground = get_hex(&["bright_foreground", "color15"]).unwrap_or(foreground);
    let cursor = get_hex(&["cursor"]).unwrap_or(bright_foreground);

    let dark_foreground = get_hex(&["dark_foreground", "color8"])
        .unwrap_or_else(|| mix_color(foreground, background, 0.45));
    let muted = get_hex(&["muted", "color8"]).unwrap_or(dark_foreground);

    let dark_background = get_hex(&["dark_background"])
        .unwrap_or_else(|| mix_color(background, Color32::BLACK, 0.25));
    let darker_background = get_hex(&["darker_background"])
        .unwrap_or_else(|| mix_color(background, Color32::BLACK, 0.50));
    let lighter_background = get_hex(&["lighter_background", "color0"]).unwrap_or(background);

    let selection = get_hex(&["selection", "selection_background", "color8", "color0"])
        .unwrap_or(lighter_background);
    let selection_foreground =
        get_hex(&["selection_foreground"]).unwrap_or(bright_foreground);

    Some(OmarchyColors {
        is_light,
        accent,
        selection,
        selection_foreground,
        muted,
        cursor,
        background,
        dark_background,
        darker_background,
        lighter_background,
        foreground,
        dark_foreground,
        light_foreground,
        bright_foreground,
        red,
        yellow,
        orange,
        green,
        cyan,
        blue,
        magenta,
        bright_red,
        bright_yellow,
        bright_green,
        bright_cyan,
        bright_blue,
        bright_magenta,
    })
}

fn parse_key_values(contents: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for raw_line in contents.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('[') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k
            .trim()
            .trim_matches(|c| c == '"' || c == '\'')
            .to_string();
        if key.is_empty() {
            continue;
        }
        let v = v.trim();
        let value = if let Some(rest) = v.strip_prefix('"') {
            rest.split('"').next().unwrap_or("").to_string()
        } else if let Some(rest) = v.strip_prefix('\'') {
            rest.split('\'').next().unwrap_or("").to_string()
        } else {
            v.split('#').next().unwrap_or("").trim().to_string()
        };
        if !value.is_empty() {
            map.insert(key, value);
        }
    }
    map
}

/// Candidate directories that hold Omarchy's active theme (`theme/colors.toml`, `theme.name`).
fn active_current_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    // Omarchy 4.0+ ($XDG_STATE_HOME/omarchy/current or ~/.local/state/omarchy/current)
    if let Some(state_home) = std::env::var_os("XDG_STATE_HOME").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(state_home).join("omarchy/current"));
    } else if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(&home).join(".local/state/omarchy/current"));
    }
    // Legacy Omarchy 3.x ($XDG_CONFIG_HOME/omarchy/current or ~/.config/omarchy/current)
    if let Some(cfg_home) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(cfg_home).join("omarchy/current"));
    } else if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join(".config/omarchy/current"));
    }
    dirs
}

/// Candidate roots containing installed Omarchy theme subdirectories.
fn installed_theme_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    // User themes take precedence over system themes (mirrors omarchy-theme-dir).
    if let Some(cfg_home) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        roots.push(PathBuf::from(cfg_home).join("omarchy/themes"));
    } else if let Some(home) = std::env::var_os("HOME") {
        roots.push(PathBuf::from(home).join(".config/omarchy/themes"));
    }
    if let Some(omarchy_path) = std::env::var_os("OMARCHY_PATH").filter(|v| !v.is_empty()) {
        roots.push(PathBuf::from(omarchy_path).join("themes"));
    }
    let system_themes = PathBuf::from("/usr/share/omarchy/themes");
    if !roots.contains(&system_themes) {
        roots.push(system_themes);
    }
    roots
}

/// Locates the active Omarchy `current` directory that contains `theme/colors.toml`.
pub fn active_omarchy_current_dir() -> Option<PathBuf> {
    active_current_dirs()
        .into_iter()
        .find(|dir| dir.join("theme/colors.toml").is_file())
}

/// Captures a cheap fingerprint of the active Omarchy theme for live reload polling.
pub fn current_omarchy_stamp() -> Option<OmarchyStamp> {
    let current_dir = active_omarchy_current_dir()?;
    let colors_path = current_dir.join("theme/colors.toml");
    let meta = std::fs::metadata(&colors_path).ok();
    let generation = std::fs::read_to_string(current_dir.join("theme.generation"))
        .ok()
        .map(|s| s.trim().to_string());
    let theme_name = std::fs::read_to_string(current_dir.join("theme.name"))
        .ok()
        .map(|s| s.trim().to_string());
    Some(OmarchyStamp {
        current_dir,
        generation,
        theme_name,
        colors_mtime: meta.as_ref().and_then(|m| m.modified().ok()),
        colors_len: meta.as_ref().map(|m| m.len()),
    })
}

/// Loads the currently active Omarchy desktop theme, if Omarchy is present.
pub fn load_active_omarchy_theme() -> Option<LoadedOmarchyTheme> {
    let current_dir = active_omarchy_current_dir()?;
    load_omarchy_theme_from_current_dir(&current_dir)
}

/// Loads the active theme from a specific Omarchy `current/` directory.
pub fn load_omarchy_theme_from_current_dir(current_dir: &Path) -> Option<LoadedOmarchyTheme> {
    let theme_dir = current_dir.join("theme");
    let colors_path = theme_dir.join("colors.toml");
    let contents = std::fs::read_to_string(&colors_path).ok()?;
    let colors = parse_colors_toml(&contents, Some(&theme_dir))?;
    let slug = std::fs::read_to_string(current_dir.join("theme.name"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let display_name = slug
        .as_deref()
        .map(prettify_theme_name)
        .unwrap_or_else(|| "Omarchy".to_string());
    Some(LoadedOmarchyTheme {
        slug,
        display_name,
        colors,
        colors_path,
    })
}

/// Loads a specific installed Omarchy theme by slug (e.g. `"tokyo-night"`).
pub fn load_installed_omarchy_theme(slug: &str) -> Option<LoadedOmarchyTheme> {
    for root in installed_theme_roots() {
        let theme_dir = root.join(slug);
        let colors_path = theme_dir.join("colors.toml");
        if let Ok(contents) = std::fs::read_to_string(&colors_path)
            && let Some(colors) = parse_colors_toml(&contents, Some(&theme_dir))
        {
            return Some(LoadedOmarchyTheme {
                slug: Some(slug.to_string()),
                display_name: prettify_theme_name(slug),
                colors,
                colors_path,
            });
        }
    }
    None
}

/// Lists all installed Omarchy themes (user overrides + packaged themes), sorted by display name.
pub fn list_installed_omarchy_themes() -> Vec<OmarchyThemeInfo> {
    list_installed_omarchy_themes_in(&installed_theme_roots())
}

pub fn list_installed_omarchy_themes_in(roots: &[PathBuf]) -> Vec<OmarchyThemeInfo> {
    let mut by_slug: HashMap<String, OmarchyThemeInfo> = HashMap::new();
    for root in roots {
        let Ok(entries) = std::fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(slug) = path.file_name().and_then(|n| n.to_str()).map(str::to_string) else {
                continue;
            };
            if by_slug.contains_key(&slug) {
                continue;
            }
            let colors_path = path.join("colors.toml");
            let Ok(contents) = std::fs::read_to_string(&colors_path) else {
                continue;
            };
            let Some(colors) = parse_colors_toml(&contents, Some(&path)) else {
                continue;
            };
            by_slug.insert(
                slug.clone(),
                OmarchyThemeInfo {
                    display_name: prettify_theme_name(&slug),
                    slug,
                    colors_path,
                    is_light: colors.is_light,
                },
            );
        }
    }
    let mut list: Vec<OmarchyThemeInfo> = by_slug.into_values().collect();
    list.sort_by_key(|a| a.display_name.to_lowercase());
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_omarchy_v4_light_and_dark_colors_toml() {
        let latte = r##"
mode = "light"
accent = "#1e66f5"
selection = "#ccd0da"
muted = "#acb0be"
background = "#eff1f5"
dark_background = "#e3e4e8"
darker_background = "#d7d8dc"
lighter_background = "#dce0e8"
foreground = "#4c4f69"
dark_foreground = "#9ca0b0"
light_foreground = "#5c5f77"
bright_foreground = "#4c4f69"
red = "#d20f39"
yellow = "#df8e1d"
orange = "#d84e2b"
green = "#40a02b"
cyan = "#179299"
blue = "#1e66f5"
magenta = "#ea76cb"
bright_red = "#d20f39"
bright_yellow = "#df8e1d"
bright_green = "#40a02b"
bright_cyan = "#179299"
bright_blue = "#1e66f5"
bright_magenta = "#ea76cb"
"##;
        let c = parse_colors_toml(latte, None).expect("latte parsed");
        assert!(c.is_light);
        assert_eq!(c.accent, Color32::from_rgb(0x1e, 0x66, 0xf5));
        assert_eq!(c.background, Color32::from_rgb(0xef, 0xf1, 0xf5));
        assert_eq!(c.foreground, Color32::from_rgb(0x4c, 0x4f, 0x69));
        assert_eq!(c.orange, Color32::from_rgb(0xd8, 0x4e, 0x2b));

        let tokyo = r##"
mode = "dark"
accent = "#7aa2f7"
background = "#1a1b26"
foreground = "#a9b1d6"
red = "#f7768e"
green = "#9ece6a"
yellow = "#e0af68"
blue = "#7aa2f7"
magenta = "#ad8ee6"
cyan = "#449dab"
"##;
        let t = parse_colors_toml(tokyo, None).expect("tokyo parsed");
        assert!(!t.is_light);
        assert_eq!(t.accent, Color32::from_rgb(0x7a, 0xa2, 0xf7));
        assert_eq!(t.orange, t.yellow);
    }

    #[test]
    fn parses_legacy_omarchy_v3_color_keys_and_luminance_mode() {
        let legacy = r##"
accent = "#89b4fa"
background = "#1e1e2e"
foreground = "#cdd6f4"
selection_background = "#45475a"
color0 = "#45475a"
color1 = "#f38ba8"
color2 = "#a6e3a1"
color3 = "#f9e2af"
color4 = "#89b4fa"
color5 = "#f5c2e7"
color6 = "#94e2d5"
color7 = "#bac2de"
color8 = "#585b70"
color9 = "#f38ba8"
color10 = "#a6e3a1"
color11 = "#f9e2af"
color12 = "#89b4fa"
color13 = "#f5c2e7"
color14 = "#94e2d5"
color15 = "#a6adc8"
"##;
        let c = parse_colors_toml(legacy, None).expect("legacy parsed");
        assert!(!c.is_light);
        assert_eq!(c.red, Color32::from_rgb(0xf3, 0x8b, 0xa8));
        assert_eq!(c.muted, Color32::from_rgb(0x58, 0x5b, 0x70));
        assert_eq!(c.selection, Color32::from_rgb(0x45, 0x47, 0x5a));
        assert_eq!(c.bright_foreground, Color32::from_rgb(0xa6, 0xad, 0xc8));

        let legacy_light = r##"
background = "#ffffff"
foreground = "#111111"
color4 = "#205ea6"
"##;
        let l = parse_colors_toml(legacy_light, None).expect("legacy light parsed");
        assert!(l.is_light);
        assert_eq!(l.accent, Color32::from_rgb(0x20, 0x5e, 0xa6));
    }

    #[test]
    fn prettifies_theme_slugs() {
        assert_eq!(prettify_theme_name("catppuccin-latte"), "Catppuccin Latte");
        assert_eq!(prettify_theme_name("tokyo-night"), "Tokyo Night");
        assert_eq!(prettify_theme_name("anduril_bluechip"), "Anduril Bluechip");
        assert_eq!(prettify_theme_name(""), "Omarchy");
    }

    #[test]
    fn parses_all_system_omarchy_themes_if_installed() {
        let dir = Path::new("/usr/share/omarchy/themes");
        if !dir.is_dir() {
            return;
        }
        let themes = list_installed_omarchy_themes_in(&[dir.to_path_buf()]);
        assert!(!themes.is_empty(), "expected installed omarchy themes");
        for info in &themes {
            let contents = std::fs::read_to_string(&info.colors_path).unwrap();
            assert!(
                parse_colors_toml(&contents, info.colors_path.parent()).is_some(),
                "failed to parse {}",
                info.slug
            );
        }
    }
}
