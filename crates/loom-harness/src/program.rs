//! What a session's terminal is running, for display on its card.
//!
//! Two sources feed it. A harness reports itself with OSC 7501's `app` key
//! (`claude-code`, `opencode`, `antigravity`). Rex also reports the terminal's
//! foreground process, which covers every other command. Only the program's
//! name is kept, never its arguments, which can hold secrets.

/// Shells, which mean the terminal is sitting at a prompt.
const SHELLS: &[&str] = &[
    "sh", "bash", "zsh", "fish", "dash", "ksh", "mksh", "tcsh", "csh", "nu", "elvish", "xonsh",
    "ash", "busybox",
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProgramState {
    /// The `app` of the root OSC 7501 record, if a program reported one.
    pub app: Option<String>,
    /// The foreground process name, when the terminal reports it (Rex).
    pub foreground: Option<String>,
}

impl ProgramState {
    /// The name to show: the shell at a prompt, otherwise the harness's own
    /// name when it reported one, otherwise the foreground command.
    pub fn label(&self) -> Option<String> {
        let fg = self.foreground.as_deref().and_then(command_name);
        let app = self.app.as_deref().map(app_label);
        match (fg, app) {
            // A stale `app` can outlive its program; the shell is the truth.
            (Some(fg), _) if is_shell(&fg) => Some(fg),
            (_, Some(app)) => Some(app),
            (fg, None) => fg,
        }
    }
}

/// The name users type for a harness that reports `app`.
pub fn app_label(app: &str) -> String {
    match app {
        "claude-code" | "claude_code" => "claude".into(),
        "antigravity" => "agy".into(),
        other => other.to_string(),
    }
}

/// The bare program name from a process name or path: no directory, no
/// login-shell `-` prefix, no arguments.
pub fn command_name(raw: &str) -> Option<String> {
    let first = raw.split_whitespace().next()?;
    let base = first.rsplit('/').next().unwrap_or(first);
    let base = base.trim_start_matches('-');
    (!base.is_empty()).then(|| base.to_string())
}

pub fn is_shell(name: &str) -> bool {
    SHELLS.contains(&name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(app: Option<&str>, fg: Option<&str>) -> ProgramState {
        ProgramState {
            app: app.map(Into::into),
            foreground: fg.map(Into::into),
        }
    }

    #[test]
    fn strips_paths_args_and_login_dash() {
        assert_eq!(command_name("/usr/bin/cargo").as_deref(), Some("cargo"));
        assert_eq!(command_name("cargo test --workspace").as_deref(), Some("cargo"));
        assert_eq!(command_name("-zsh").as_deref(), Some("zsh"));
        assert_eq!(command_name("  ").as_deref(), None);
        assert_eq!(command_name("/").as_deref(), None);
    }

    #[test]
    fn maps_harness_apps_to_their_commands() {
        assert_eq!(app_label("claude-code"), "claude");
        assert_eq!(app_label("antigravity"), "agy");
        assert_eq!(app_label("opencode"), "opencode");
    }

    #[test]
    fn prefers_harness_app_over_its_process_name() {
        assert_eq!(state(Some("claude-code"), Some("node")).label().as_deref(), Some("claude"));
        assert_eq!(state(Some("opencode"), None).label().as_deref(), Some("opencode"));
    }

    #[test]
    fn shell_prompt_wins_over_a_stale_app() {
        assert_eq!(state(Some("opencode"), Some("-zsh")).label().as_deref(), Some("zsh"));
    }

    #[test]
    fn falls_back_to_foreground_command() {
        assert_eq!(state(None, Some("/usr/bin/htop")).label().as_deref(), Some("htop"));
        assert_eq!(state(None, None).label(), None);
    }
}
