//! Desktop notifications for session status changes.

use anyhow::Result;
use loom_core::models::SessionStatus;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::mpsc;

/// How long after a user stops a session its exit is treated as expected.
/// Rex can report the exit a moment after the stop itself.
const STOP_GRACE: Duration = Duration::from_secs(10);

/// Saved in `~/.config/loom/notifications.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationSettings {
    pub enabled: bool,
    pub needs_you: bool,
    pub idle: bool,
    /// The session's terminal exited, cleanly or not.
    pub ended: bool,
    /// Skip the session that's already on screen while Loom has focus.
    pub skip_visible: bool,
    /// Play a ding sound when a session asks a question.
    pub question_sound: bool,
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            needs_you: true,
            idle: true,
            ended: true,
            skip_visible: true,
            question_sound: true,
        }
    }
}

impl NotificationSettings {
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

    fn allows(&self, kind: NotifyKind) -> bool {
        self.enabled
            && match kind {
                NotifyKind::NeedsYou => self.needs_you,
                NotifyKind::Idle => self.idle,
                NotifyKind::Finished | NotifyKind::Failed => self.ended,
            }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotifyKind {
    NeedsYou,
    Idle,
    Finished,
    Failed,
}

impl NotifyKind {
    /// The kind for a status reached from a status report (`exited` false) or
    /// from the terminal exiting.
    pub fn for_transition(status: SessionStatus, exited: bool) -> Option<Self> {
        match (status, exited) {
            (SessionStatus::NeedsYou, false) => Some(Self::NeedsYou),
            (SessionStatus::Idle, false) => Some(Self::Idle),
            (SessionStatus::Finished, true) => Some(Self::Finished),
            (SessionStatus::Failed, true) => Some(Self::Failed),
            _ => None,
        }
    }

    fn summary(self, session_title: &str) -> String {
        let what = match self {
            Self::NeedsYou => "Needs you",
            Self::Idle => "Ready for you",
            Self::Finished => "Finished",
            Self::Failed => "Failed",
        };
        format!("{what}: {session_title}")
    }
}

/// What the window is showing, so a notification can skip the session the
/// user is already looking at.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Attention {
    pub window_focused: bool,
    pub visible_session: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopNotification {
    pub session_id: String,
    pub kind: NotifyKind,
    pub summary: String,
    pub body: String,
}

/// The session and its workstream, as far as notifications care.
pub struct NotifyTarget<'a> {
    pub session_id: &'a str,
    pub session_title: &'a str,
    pub workstream_title: &'a str,
    /// The session or its workstream is muted.
    pub muted: bool,
}

type Sink = Box<dyn Fn(DesktopNotification) + Send + Sync>;
type SoundSink = Box<dyn Fn() + Send + Sync>;

/// Decides which status changes become desktop notifications and sends them.
pub struct Notifier {
    settings: RwLock<NotificationSettings>,
    settings_path: Mutex<Option<(PathBuf, Option<SystemTime>)>>,
    attention: RwLock<Attention>,
    stopped: Mutex<HashMap<String, Instant>>,
    sink: Sink,
    sound_sink: SoundSink,
}

impl Notifier {
    pub fn new(sink: Sink) -> Self {
        Self::with_sound_sink(sink, Box::new(|| {}))
    }

    pub fn with_sound_sink(sink: Sink, sound_sink: SoundSink) -> Self {
        Self {
            settings: RwLock::new(NotificationSettings::default()),
            settings_path: Mutex::new(None),
            attention: RwLock::new(Attention::default()),
            stopped: Mutex::new(HashMap::new()),
            sink,
            sound_sink,
        }
    }

    /// A notifier that shows notifications with `notify-send`. Clicking one
    /// invokes `on_focus` (and focuses the window on Hyprland) and sends its
    /// session id on `clicks`.
    pub fn desktop(
        on_focus: std::sync::Arc<dyn Fn() + Send + Sync>,
        clicks: mpsc::UnboundedSender<String>,
    ) -> Self {
        Self::with_sound_sink(
            Box::new(move |n| {
                let on_focus = on_focus.clone();
                let clicks = clicks.clone();
                std::thread::spawn(move || {
                    if show_and_wait_for_click(&n) {
                        raise_window(&*on_focus);
                        let _ = clicks.send(n.session_id);
                    }
                });
            }),
            Box::new(crate::sound::play_ding),
        )
    }

    /// A headless notifier that shows desktop notifications via `notify-send`
    /// without a local GUI window to raise.
    pub fn headless() -> Self {
        Self::with_sound_sink(
            Box::new(|n| {
                std::thread::spawn(move || {
                    let _ = show_without_click(&n);
                });
            }),
            Box::new(crate::sound::play_ding),
        )
    }

    /// Watches `path` and reloads [`NotificationSettings`] whenever the file's
    /// modification time changes (so headless `loomd` picks up Settings edits).
    pub fn set_settings_path(&self, path: PathBuf) {
        let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        let loaded = NotificationSettings::load(&path);
        *self.settings.write().expect("notify settings") = loaded;
        *self.settings_path.lock().expect("notify settings path") = Some((path, mtime));
    }

    pub fn settings(&self) -> NotificationSettings {
        if let Some((path, last_mtime)) = self
            .settings_path
            .lock()
            .expect("notify settings path")
            .as_mut()
        {
            let mtime = std::fs::metadata(&*path).and_then(|m| m.modified()).ok();
            if mtime != *last_mtime {
                *last_mtime = mtime;
                let loaded = NotificationSettings::load(&*path);
                *self.settings.write().expect("notify settings") = loaded;
            }
        }
        self.settings.read().expect("notify settings").clone()
    }

    pub fn set_settings(&self, settings: NotificationSettings) {
        *self.settings.write().expect("notify settings") = settings;
    }

    /// Called by the UI whenever focus or the visible session changes.
    pub fn set_attention(&self, attention: Attention) {
        *self.attention.write().expect("notify attention") = attention;
    }

    /// Marks a session as stopped by the user, so its exit doesn't notify.
    pub fn note_stopped(&self, session_id: &str) {
        self.stopped
            .lock()
            .expect("notify stopped")
            .insert(session_id.to_string(), Instant::now());
    }

    /// Forgets a stop once the session runs again.
    pub fn note_launched(&self, session_id: &str) {
        self.stopped.lock().expect("notify stopped").remove(session_id);
    }

    fn recently_stopped(&self, session_id: &str) -> bool {
        self.stopped
            .lock()
            .expect("notify stopped")
            .get(session_id)
            .is_some_and(|at| at.elapsed() < STOP_GRACE)
    }

    /// Sends a notification for `kind` unless settings, mutes, a user stop or
    /// the session being on screen rule it out. Returns whether it sent one.
    pub fn notify(&self, kind: NotifyKind, target: NotifyTarget<'_>) -> bool {
        let settings = self.settings();
        if target.muted || !settings.allows(kind) {
            return false;
        }
        if matches!(kind, NotifyKind::Finished | NotifyKind::Failed)
            && self.recently_stopped(target.session_id)
        {
            return false;
        }
        if settings.skip_visible {
            let att = self.attention.read().expect("notify attention");
            if att.window_focused && att.visible_session.as_deref() == Some(target.session_id) {
                return false;
            }
        }
        (self.sink)(DesktopNotification {
            session_id: target.session_id.to_string(),
            kind,
            summary: kind.summary(target.session_title),
            body: target.workstream_title.to_string(),
        });
        true
    }

    /// Sends a desktop notification and/or plays the question ding for a newly
    /// queued agent question.
    pub fn notify_question(&self, target: NotifyTarget<'_>, prompt: &str) -> bool {
        let settings = self.settings();
        if target.muted {
            return false;
        }
        if settings.question_sound {
            (self.sound_sink)();
        }
        if !settings.allows(NotifyKind::NeedsYou) {
            return false;
        }
        if settings.skip_visible {
            let att = self.attention.read().expect("notify attention");
            if att.window_focused && att.visible_session.as_deref() == Some(target.session_id) {
                return false;
            }
        }
        let body = if target.workstream_title.is_empty() {
            prompt.to_string()
        } else {
            format!("{} — {prompt}", target.workstream_title)
        };
        (self.sink)(DesktopNotification {
            session_id: target.session_id.to_string(),
            kind: NotifyKind::NeedsYou,
            summary: format!("Question: {}", target.session_title),
            body,
        });
        true
    }
}

/// Shows `n` and blocks until it's closed. True when the user clicked it.
fn show_and_wait_for_click(n: &DesktopNotification) -> bool {
    let base = ["-a", "Loom", "-i", "loom-desktop", "-h", "string:desktop-entry:loom-desktop"];
    let out = Command::new("notify-send")
        .args(base)
        .args(["--action=default=Open", "--wait"])
        .args([&n.summary, &n.body])
        .stderr(Stdio::null())
        .output();
    match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).trim() == "default",
        // notify-send before libnotify 0.7.12 has no --action: show it without one.
        Ok(_) => {
            let _ = Command::new("notify-send")
                .args(base)
                .args([&n.summary, &n.body])
                .stderr(Stdio::null())
                .status();
            false
        }
        Err(_) => false,
    }
}

/// Shows `n` without waiting for a click action.
fn show_without_click(n: &DesktopNotification) -> bool {
    let base = ["-a", "Loom", "-i", "loom-desktop", "-h", "string:desktop-entry:loom-desktop"];
    Command::new("notify-send")
        .args(base)
        .args([&n.summary, &n.body])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Brings the Loom window to the front.
fn raise_window(on_focus: &(dyn Fn() + Send + Sync)) {
    on_focus();
    // Hyprland ignores focus requests from clients by default.
    if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
        let _ = Command::new("hyprctl")
            .args(["dispatch", "focuswindow", &format!("pid:{}", std::process::id())])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn recording() -> (Notifier, Arc<Mutex<Vec<DesktopNotification>>>) {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let sink_sent = sent.clone();
        let notifier = Notifier::new(Box::new(move |n| sink_sent.lock().unwrap().push(n)));
        (notifier, sent)
    }

    fn target(muted: bool) -> NotifyTarget<'static> {
        NotifyTarget {
            session_id: "s1",
            session_title: "Tests",
            workstream_title: "Fix CI",
            muted,
        }
    }

    #[test]
    fn transitions_map_to_kinds() {
        assert_eq!(NotifyKind::for_transition(SessionStatus::NeedsYou, false), Some(NotifyKind::NeedsYou));
        assert_eq!(NotifyKind::for_transition(SessionStatus::Idle, false), Some(NotifyKind::Idle));
        assert_eq!(NotifyKind::for_transition(SessionStatus::Failed, true), Some(NotifyKind::Failed));
        assert_eq!(NotifyKind::for_transition(SessionStatus::Working, false), None);
        assert_eq!(NotifyKind::for_transition(SessionStatus::Finished, false), None);
    }

    #[test]
    fn sends_with_title_and_workstream() {
        let (n, sent) = recording();
        assert!(n.notify(NotifyKind::NeedsYou, target(false)));
        let sent = sent.lock().unwrap();
        assert_eq!(sent[0].summary, "Needs you: Tests");
        assert_eq!(sent[0].body, "Fix CI");
        assert_eq!(sent[0].session_id, "s1");
    }

    #[test]
    fn mutes_and_settings_suppress() {
        let (n, sent) = recording();
        assert!(!n.notify(NotifyKind::NeedsYou, target(true)), "muted");

        n.set_settings(NotificationSettings { idle: false, ..Default::default() });
        assert!(!n.notify(NotifyKind::Idle, target(false)), "idle off");
        assert!(n.notify(NotifyKind::NeedsYou, target(false)));

        n.set_settings(NotificationSettings { enabled: false, ..Default::default() });
        assert!(!n.notify(NotifyKind::NeedsYou, target(false)), "all off");

        n.set_settings(NotificationSettings { ended: false, ..Default::default() });
        assert!(!n.notify(NotifyKind::Failed, target(false)), "ended off");
        assert_eq!(sent.lock().unwrap().len(), 1);
    }

    #[test]
    fn skips_the_visible_session_only_while_focused() {
        let (n, _) = recording();
        n.set_attention(Attention { window_focused: true, visible_session: Some("s1".into()) });
        assert!(!n.notify(NotifyKind::Idle, target(false)));

        n.set_attention(Attention { window_focused: false, visible_session: Some("s1".into()) });
        assert!(n.notify(NotifyKind::Idle, target(false)));

        n.set_attention(Attention { window_focused: true, visible_session: Some("s2".into()) });
        assert!(n.notify(NotifyKind::Idle, target(false)));

        n.set_settings(NotificationSettings { skip_visible: false, ..Default::default() });
        n.set_attention(Attention { window_focused: true, visible_session: Some("s1".into()) });
        assert!(n.notify(NotifyKind::Idle, target(false)));
    }

    #[test]
    fn user_stops_dont_notify_until_relaunched() {
        let (n, _) = recording();
        n.note_stopped("s1");
        assert!(!n.notify(NotifyKind::Finished, target(false)));
        assert!(!n.notify(NotifyKind::Failed, target(false)));
        assert!(n.notify(NotifyKind::NeedsYou, target(false)), "only exits are expected");
        n.note_launched("s1");
        assert!(n.notify(NotifyKind::Failed, target(false)));
    }

    #[test]
    fn settings_round_trip_and_default_missing_fields() {
        let dir = std::env::temp_dir().join(format!("loom-notify-{}", std::process::id()));
        let path = dir.join("notifications.json");
        let s = NotificationSettings {
            idle: false,
            question_sound: false,
            ..Default::default()
        };
        s.save(&path).unwrap();
        assert_eq!(NotificationSettings::load(&path), s);

        std::fs::write(&path, r#"{"needs_you": false}"#).unwrap();
        let partial = NotificationSettings::load(&path);
        assert!(!partial.needs_you);
        assert!(partial.idle && partial.enabled && partial.question_sound);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn question_sound_respects_setting_and_mute_independently_of_desktop_popups() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let sent = Arc::new(Mutex::new(Vec::new()));
        let sink_sent = sent.clone();
        let dings = Arc::new(AtomicUsize::new(0));
        let sound_dings = dings.clone();
        let n = Notifier::with_sound_sink(
            Box::new(move |notif| sink_sent.lock().unwrap().push(notif)),
            Box::new(move || {
                sound_dings.fetch_add(1, Ordering::SeqCst);
            }),
        );

        // Default: both desktop notification and ding fire.
        assert!(n.notify_question(target(false), "Deploy now?"));
        assert_eq!(dings.load(Ordering::SeqCst), 1);
        assert_eq!(sent.lock().unwrap().len(), 1);

        // Muted session suppresses both.
        assert!(!n.notify_question(target(true), "Deploy now?"));
        assert_eq!(dings.load(Ordering::SeqCst), 1);

        // Turning off question_sound suppresses the ding while keeping desktop popups.
        n.set_settings(NotificationSettings {
            question_sound: false,
            ..Default::default()
        });
        assert!(n.notify_question(target(false), "Deploy now?"));
        assert_eq!(dings.load(Ordering::SeqCst), 1);
        assert_eq!(sent.lock().unwrap().len(), 2);

        // Turning off desktop popups still plays the ding when question_sound is on.
        n.set_settings(NotificationSettings {
            enabled: false,
            question_sound: true,
            ..Default::default()
        });
        assert!(!n.notify_question(target(false), "Deploy now?"));
        assert_eq!(dings.load(Ordering::SeqCst), 2);
        assert_eq!(sent.lock().unwrap().len(), 2);

        // Focused visible session skips the desktop popup but still plays the ding.
        n.set_settings(NotificationSettings::default());
        n.set_attention(Attention {
            window_focused: true,
            visible_session: Some("s1".into()),
        });
        assert!(!n.notify_question(target(false), "Deploy now?"));
        assert_eq!(dings.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn settings_path_reloads_when_file_changes() {
        let dir = std::env::temp_dir().join(format!("loom-notify-reload-{}", std::process::id()));
        let path = dir.join("notifications.json");
        NotificationSettings::default().save(&path).unwrap();

        let (n, _) = recording();
        n.set_settings_path(path.clone());
        assert!(n.settings().question_sound);

        // Sleep briefly so the filesystem mtime advances.
        std::thread::sleep(Duration::from_millis(20));
        NotificationSettings {
            question_sound: false,
            ..Default::default()
        }
        .save(&path)
        .unwrap();

        assert!(!n.settings().question_sound);
        let _ = std::fs::remove_dir_all(dir);
    }
}
