//! Loom's keyboard handling. Every key goes to whatever has focus (normally a
//! session's terminal) except the leader: press the leader, then one action key.
//! Pressing the leader twice sends it through, so no key is ever lost to Loom.

use crate::theme::Palette;
use anyhow::Result;
use eframe::egui::{self, Event, Key, Modifiers, RichText};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::Path;

/// A key plus the modifiers held with it, e.g. `Ctrl+Space`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chord {
    pub key: Key,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// Cmd on macOS.
    pub cmd: bool,
}

impl Chord {
    pub fn new(key: Key, modifiers: Modifiers) -> Self {
        Self {
            key,
            ctrl: modifiers.ctrl,
            alt: modifiers.alt,
            shift: modifiers.shift,
            cmd: modifiers.mac_cmd,
        }
    }

    pub fn matches(&self, key: Key, modifiers: Modifiers) -> bool {
        self.key == key
            && self.ctrl == modifiers.ctrl
            && self.alt == modifiers.alt
            && self.shift == modifiers.shift
            && self.cmd == modifiers.mac_cmd
    }

    #[cfg(test)]
    pub fn modifiers(&self) -> Modifiers {
        Modifiers {
            alt: self.alt,
            ctrl: self.ctrl,
            shift: self.shift,
            mac_cmd: self.cmd,
            command: if cfg!(target_os = "macos") { self.cmd } else { self.ctrl },
        }
    }

    /// The input layer turns these into clipboard events before Loom sees a
    /// key, so they can never work as the leader.
    fn is_clipboard_shortcut(&self) -> bool {
        let command = if cfg!(target_os = "macos") { self.cmd } else { self.ctrl };
        command && matches!(self.key, Key::C | Key::X | Key::V)
    }
}

impl Default for Chord {
    fn default() -> Self {
        Self::new(Key::Space, Modifiers::CTRL)
    }
}

impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.ctrl {
            f.write_str("Ctrl+")?;
        }
        if self.alt {
            f.write_str("Alt+")?;
        }
        if self.shift {
            f.write_str("Shift+")?;
        }
        if self.cmd {
            f.write_str("Cmd+")?;
        }
        f.write_str(key_label(self.key))
    }
}

/// `]` rather than `CloseBracket`, but `Minus` and `Down` rather than the
/// Unicode symbols egui uses for those.
fn key_label(key: Key) -> &'static str {
    let symbol = key.symbol_or_name();
    if symbol.is_ascii() { symbol } else { key.name() }
}

impl std::str::FromStr for Chord {
    type Err = String;

    /// Parses `Ctrl+Space`, `ctrl+]`, `Alt+Shift+B` and so on. A trailing `++`
    /// means the Plus key.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim();
        let (mods, key_name) = match s.strip_suffix("++") {
            Some(rest) => (rest, "+"),
            None => match s.rsplit_once('+') {
                Some((mods, key)) => (mods, key),
                None => ("", s),
            },
        };
        let key_name = key_name.trim();
        let key = Key::ALL
            .iter()
            .copied()
            .find(|k| {
                k.name().eq_ignore_ascii_case(key_name)
                    || k.symbol_or_name().eq_ignore_ascii_case(key_name)
            })
            .or_else(|| Key::from_name(key_name))
            .ok_or_else(|| format!("unknown key \"{key_name}\""))?;
        let mut chord = Chord::new(key, Modifiers::NONE);
        for m in mods.split('+').map(str::trim).filter(|m| !m.is_empty()) {
            match m.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => chord.ctrl = true,
                "alt" | "option" | "opt" => chord.alt = true,
                "shift" => chord.shift = true,
                "cmd" | "command" | "super" | "meta" => chord.cmd = true,
                other => return Err(format!("unknown modifier \"{other}\"")),
            }
        }
        validate_leader(&chord)?;
        Ok(chord)
    }
}

/// Why `chord` can't be the leader, if it can't.
pub fn validate_leader(chord: &Chord) -> Result<(), String> {
    if chord.key == Key::Escape {
        return Err("Esc can't be the leader: it cancels a pending leader.".into());
    }
    if chord.is_clipboard_shortcut() {
        return Err(format!("{chord} is taken by the clipboard and never reaches Loom."));
    }
    Ok(())
}

impl Serialize for Chord {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Chord {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d)?.parse().map_err(serde::de::Error::custom)
    }
}

/// Keyboard settings, saved to `~/.config/loom/keys.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeySettings {
    #[serde(default)]
    pub leader: Chord,
}

impl KeySettings {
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
        std::fs::write(path, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }
}

/// What the key after the leader asks Loom to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaderAction {
    /// Closes the open workstream, or the ticket detail when no workstream is open.
    Close,
    ToggleFullscreen,
    NewWorkstream,
    SessionHistory,
}

impl LeaderAction {
    /// Each action with its key, in the order the hint lists them.
    pub const ALL: [(Key, LeaderAction, &'static str); 4] = [
        (Key::Q, LeaderAction::Close, "close"),
        (Key::F, LeaderAction::ToggleFullscreen, "fullscreen"),
        (Key::N, LeaderAction::NewWorkstream, "new workstream"),
        (Key::H, LeaderAction::SessionHistory, "history"),
    ];

    fn for_key(key: Key) -> Option<Self> {
        Self::ALL.iter().find(|(k, ..)| *k == key).map(|(_, a, _)| *a)
    }

    pub fn key(self) -> Key {
        Self::ALL.iter().find(|(_, a, _)| *a == self).map(|(k, ..)| *k).expect("every action has a key")
    }

    /// How to press it with `leader`, e.g. `Ctrl+Space q`.
    pub fn keys_with(self, leader: &Chord) -> String {
        format!("{leader} {}", key_label(self.key()).to_lowercase())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaderOutcome {
    Action(LeaderAction),
    /// The next chord pressed while recording a new leader.
    Recorded(Chord),
}

#[derive(Debug, Default)]
pub struct LeaderState {
    /// The leader was pressed and the next key is Loom's.
    pub armed: bool,
    /// The next chord pressed becomes the leader.
    pub recording: bool,
    pub record_error: Option<String>,
    /// A key Loom took, whose repeats and release it keeps taking until it's let go.
    held: Option<Key>,
}

impl LeaderState {
    /// Takes the leader and the key after it out of `events`; every other
    /// event stays for whatever has focus.
    pub fn filter(&mut self, leader: &Chord, events: &mut Vec<Event>) -> Vec<LeaderOutcome> {
        let mut out = Vec::new();
        // The text event that follows a key Loom took belongs to that key.
        let mut drop_text = false;
        events.retain(|event| match *event {
            Event::Key { key, pressed, repeat, modifiers, .. } => {
                if self.held == Some(key) && (repeat || !pressed) {
                    if !pressed {
                        self.held = None;
                    }
                    drop_text = pressed;
                    return false;
                }
                if !pressed {
                    return true;
                }
                drop_text = false;
                if self.recording {
                    self.recording = false;
                    if key != Key::Escape {
                        let chord = Chord::new(key, modifiers);
                        match validate_leader(&chord) {
                            Ok(()) => {
                                self.record_error = None;
                                out.push(LeaderOutcome::Recorded(chord));
                            }
                            Err(e) => self.record_error = Some(e),
                        }
                    }
                    self.take(key, &mut drop_text);
                    return false;
                }
                let is_leader = leader.matches(key, modifiers);
                if self.armed {
                    self.armed = false;
                    if is_leader {
                        // Leader twice: the second one goes through.
                        return true;
                    }
                    if let Some(action) = LeaderAction::for_key(key) {
                        out.push(LeaderOutcome::Action(action));
                    }
                    self.take(key, &mut drop_text);
                    return false;
                }
                if is_leader {
                    self.armed = true;
                    self.take(key, &mut drop_text);
                    return false;
                }
                true
            }
            Event::Text(_) if drop_text => {
                drop_text = false;
                false
            }
            Event::Copy | Event::Cut | Event::Paste(_) if self.recording => {
                self.recording = false;
                self.record_error =
                    Some("That shortcut is taken by the clipboard and never reaches Loom.".into());
                false
            }
            Event::Copy | Event::Cut | Event::Paste(_) if self.armed => {
                self.armed = false;
                false
            }
            _ => true,
        });
        out
    }

    fn take(&mut self, key: Key, drop_text: &mut bool) {
        self.held = Some(key);
        *drop_text = true;
    }
}

/// While the leader is pending, lists what each key does.
pub fn render_leader_hint(ctx: &egui::Context, p: &Palette, leader: &Chord) {
    let screen = ctx.content_rect();
    egui::Area::new(egui::Id::unique("leader_hint"))
        .order(egui::Order::Tooltip)
        .pivot(egui::Align2::CENTER_BOTTOM)
        .fixed_pos(egui::pos2(screen.center().x, screen.bottom() - 24.0))
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::NONE
                .fill(p.elevated)
                .stroke(egui::Stroke::new(1.0_f32, p.accent))
                .corner_radius(egui::CornerRadius::same(8))
                .inner_margin(egui::Margin::symmetric(14, 8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(leader.to_string()).strong().color(p.accent));
                        let mut item = |key: &str, what: &str| {
                            ui.add_space(8.0);
                            ui.label(RichText::new(key).monospace().strong().color(p.text));
                            ui.label(RichText::new(what).size(12.0).color(p.text_muted));
                        };
                        for (key, _, what) in LeaderAction::ALL {
                            item(&key_label(key).to_lowercase(), what);
                        }
                        item(&leader.to_string(), "send to session");
                        item("Esc", "cancel");
                    });
                });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(key: Key, modifiers: Modifiers) -> Event {
        Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
    }

    fn release(key: Key, modifiers: Modifiers) -> Event {
        Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers }
    }

    fn text(s: &str) -> Event {
        Event::Text(s.into())
    }

    #[test]
    fn chord_round_trips_through_text() {
        for s in ["Ctrl+Space", "Ctrl+]", "Alt+Shift+B", "F12", "Ctrl++"] {
            let chord: Chord = s.parse().unwrap();
            assert_eq!(chord.to_string(), s);
            assert_eq!(chord.to_string().parse::<Chord>().unwrap(), chord);
        }
        assert_eq!("ctrl+space".parse::<Chord>().unwrap(), Chord::default());
        assert_eq!(
            "control + closebracket".parse::<Chord>().unwrap(),
            Chord::new(Key::CloseBracket, Modifiers::CTRL)
        );
    }

    #[test]
    fn chord_rejects_unusable_leaders() {
        assert!("Ctrl+Nope".parse::<Chord>().is_err());
        assert!("Hyper+A".parse::<Chord>().is_err());
        assert!("Escape".parse::<Chord>().is_err());
        #[cfg(not(target_os = "macos"))]
        for s in ["Ctrl+C", "Ctrl+X", "Ctrl+Shift+V"] {
            assert!(s.parse::<Chord>().is_err(), "{s}");
        }
    }

    #[test]
    fn settings_fall_back_to_default_leader() {
        let dir = std::env::temp_dir().join(format!("loom-keys-{}", std::process::id()));
        let path = dir.join("keys.json");
        assert_eq!(KeySettings::load(&path).leader, Chord::default());

        let settings = KeySettings { leader: "Ctrl+]".parse().unwrap() };
        settings.save(&path).unwrap();
        assert_eq!(KeySettings::load(&path), settings);

        std::fs::write(&path, r#"{"leader":"Ctrl+Bogus"}"#).unwrap();
        assert_eq!(KeySettings::load(&path).leader, Chord::default());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn keys_without_the_leader_pass_through_untouched() {
        let mut state = LeaderState::default();
        let mut events = vec![
            press(Key::Escape, Modifiers::NONE),
            press(Key::F11, Modifiers::NONE),
            press(Key::N, Modifiers::CTRL),
            press(Key::Q, Modifiers::NONE),
            text("q"),
            Event::Copy,
        ];
        let before = events.clone();
        let out = state.filter(&Chord::default(), &mut events);
        assert!(out.is_empty());
        assert_eq!(events, before);
        assert!(!state.armed);
    }

    #[test]
    fn leader_then_key_runs_the_action_and_hides_both() {
        let mut state = LeaderState::default();
        let leader = Chord::default();
        let mut events = vec![
            press(Key::Space, Modifiers::CTRL),
            release(Key::Space, Modifiers::CTRL),
            press(Key::F, Modifiers::NONE),
            text("f"),
            release(Key::F, Modifiers::NONE),
            press(Key::A, Modifiers::NONE),
            text("a"),
        ];
        let out = state.filter(&leader, &mut events);
        assert_eq!(out, vec![LeaderOutcome::Action(LeaderAction::ToggleFullscreen)]);
        assert_eq!(events, vec![press(Key::A, Modifiers::NONE), text("a")]);
        assert!(!state.armed);
    }

    #[test]
    fn leader_stays_armed_across_frames() {
        let mut state = LeaderState::default();
        let leader = Chord::default();
        let mut first = vec![press(Key::Space, Modifiers::CTRL)];
        assert!(state.filter(&leader, &mut first).is_empty());
        assert!(first.is_empty() && state.armed);

        let mut second = vec![press(Key::Q, Modifiers::NONE), text("q")];
        assert_eq!(
            state.filter(&leader, &mut second),
            vec![LeaderOutcome::Action(LeaderAction::Close)]
        );
        assert!(second.is_empty());
    }

    #[test]
    fn leader_twice_sends_the_leader_through() {
        let mut state = LeaderState::default();
        let leader = Chord::default();
        let mut events = vec![
            press(Key::Space, Modifiers::CTRL),
            release(Key::Space, Modifiers::CTRL),
            press(Key::Space, Modifiers::CTRL),
        ];
        assert!(state.filter(&leader, &mut events).is_empty());
        assert_eq!(events, vec![press(Key::Space, Modifiers::CTRL)]);
        assert!(!state.armed);
    }

    #[test]
    fn escape_or_an_unbound_key_cancels_the_leader() {
        let leader = Chord::default();
        for key in [Key::Escape, Key::Z] {
            let mut state = LeaderState::default();
            let mut events = vec![
                press(Key::Space, Modifiers::CTRL),
                press(key, Modifiers::NONE),
                text("z"),
                press(Key::B, Modifiers::NONE),
            ];
            assert!(state.filter(&leader, &mut events).is_empty());
            assert_eq!(events, vec![press(Key::B, Modifiers::NONE)]);
            assert!(!state.armed);
        }
    }

    #[test]
    fn held_action_key_does_not_repeat_into_the_session() {
        let mut state = LeaderState::default();
        let leader = Chord::default();
        let repeat = Event::Key {
            key: Key::F,
            physical_key: None,
            pressed: true,
            repeat: true,
            modifiers: Modifiers::NONE,
        };
        let mut events = vec![
            press(Key::Space, Modifiers::CTRL),
            press(Key::F, Modifiers::NONE),
            text("f"),
            repeat.clone(),
            text("f"),
            repeat,
            text("f"),
            release(Key::F, Modifiers::NONE),
            press(Key::F, Modifiers::NONE),
            text("f"),
        ];
        let out = state.filter(&leader, &mut events);
        assert_eq!(out, vec![LeaderOutcome::Action(LeaderAction::ToggleFullscreen)]);
        assert_eq!(events, vec![press(Key::F, Modifiers::NONE), text("f")]);
    }

    #[test]
    fn the_leader_is_whatever_is_configured() {
        let mut state = LeaderState::default();
        let leader: Chord = "Alt+X".parse().unwrap();
        let mut events = vec![
            press(Key::Space, Modifiers::CTRL),
            press(Key::X, Modifiers::ALT),
            text("x"),
            press(Key::N, Modifiers::NONE),
            text("n"),
        ];
        let out = state.filter(&leader, &mut events);
        assert_eq!(out, vec![LeaderOutcome::Action(LeaderAction::NewWorkstream)]);
        assert_eq!(events, vec![press(Key::Space, Modifiers::CTRL)]);
    }

    #[test]
    fn recording_takes_the_next_chord() {
        let mut state = LeaderState { recording: true, ..Default::default() };
        let mut events = vec![press(Key::CloseBracket, Modifiers::CTRL), press(Key::A, Modifiers::NONE)];
        let out = state.filter(&Chord::default(), &mut events);
        assert_eq!(
            out,
            vec![LeaderOutcome::Recorded(Chord::new(Key::CloseBracket, Modifiers::CTRL))]
        );
        assert_eq!(events, vec![press(Key::A, Modifiers::NONE)]);
        assert!(!state.recording);

        // Escape cancels; clipboard shortcuts are refused.
        let mut state = LeaderState { recording: true, ..Default::default() };
        assert!(state.filter(&Chord::default(), &mut vec![press(Key::Escape, Modifiers::NONE)]).is_empty());
        assert!(!state.recording && state.record_error.is_none());

        let mut state = LeaderState { recording: true, ..Default::default() };
        assert!(state.filter(&Chord::default(), &mut vec![Event::Copy]).is_empty());
        assert!(!state.recording && state.record_error.is_some());
    }
}
