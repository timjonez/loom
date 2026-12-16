use loom_core::models::{HarnessKind, Session, SessionStatus};

/// How to start a session's harness TUI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HarnessCommand {
    pub argv: Vec<String>,
    pub cwd: String,
    pub env: Vec<(String, String)>,
}

/// The `mode` value that passes no permission-mode flag.
pub const DEFAULT_MODE: &str = "default";

/// Whether launching `session` again should continue its previous
/// conversation rather than start a new one.
pub fn should_resume(session: &Session) -> bool {
    session.harness_session_id.is_some() || session.status != SessionStatus::Ready
}

/// Builds the harness command line. `harness_session_id` is the id Loom
/// assigns to new claude sessions so they can be resumed later; the other
/// harnesses continue the most recent conversation in the session's
/// directory, which is its own worktree when it has one.
pub fn harness_command(
    session: &Session,
    harness_session_id: &str,
    prompt: Option<&str>,
    resume: bool,
) -> HarnessCommand {
    let model = session.model.trim();
    let mode = session.mode.trim();
    let mode = (!mode.is_empty() && mode != DEFAULT_MODE).then_some(mode);
    let prompt = prompt.map(str::trim).filter(|p| !p.is_empty() && !resume);
    let mut argv = vec![session.harness.as_str().to_string()];

    match session.harness {
        HarnessKind::Claude => {
            if resume {
                argv.extend(["--resume".into(), harness_session_id.into()]);
            } else {
                argv.extend(["--session-id".into(), harness_session_id.into()]);
            }
            if !model.is_empty() {
                argv.extend(["--model".into(), model.into()]);
            }
            if let Some(mode) = mode {
                argv.extend(["--permission-mode".into(), mode.into()]);
            }
            if let Some(p) = prompt {
                argv.push(p.into());
            }
        }
        // opencode picks its model from its own config; it has no --model.
        HarnessKind::OpenCode => {
            if resume {
                argv.push("--continue".into());
            }
            if mode == Some("auto") {
                argv.push("--auto".into());
            }
            if let Some(p) = prompt {
                argv.extend(["--prompt".into(), p.into()]);
            }
        }
        HarnessKind::Agy => {
            if resume {
                argv.push("--continue".into());
            }
            if !model.is_empty() {
                argv.extend(["--model".into(), model.into()]);
            }
            if let Some(mode) = mode {
                argv.extend(["--mode".into(), mode.into()]);
            }
            if let Some(p) = prompt {
                argv.extend(["--prompt-interactive".into(), p.into()]);
            }
        }
    }

    HarnessCommand {
        argv,
        cwd: session
            .worktree_path
            .clone()
            .unwrap_or_else(|| session.cwd.clone()),
        env: vec![("LOOM_SESSION_ID".into(), session.id.clone())],
    }
}

/// Quotes `s` for a POSIX shell.
pub fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./=:@,+%".contains(&b))
    {
        return s.to_string();
    }
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The command as one shell line, run in its directory with its environment.
pub fn shell_line(cmd: &HarnessCommand) -> String {
    let env = cmd
        .env
        .iter()
        .map(|(k, v)| format!("{k}={}", shell_quote(v)))
        .collect::<Vec<_>>()
        .join(" ");
    let argv = cmd
        .argv
        .iter()
        .map(|a| shell_quote(a))
        .collect::<Vec<_>>()
        .join(" ");
    format!("cd {} && exec env {env} {argv}", shell_quote(&cmd.cwd))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(harness: HarnessKind) -> Session {
        Session {
            id: "s-1".into(),
            unit_id: "u".into(),
            host_id: "local".into(),
            title: "t".into(),
            harness,
            model: "sonnet".into(),
            mode: DEFAULT_MODE.into(),
            status: SessionStatus::Ready,
            harness_session_id: None,
            rex_session_id: None,
            rex_block_id: None,
            cwd: "/repo".into(),
            worktree_path: Some("/repo/.wt/s-1".into()),
            created_at: 0,
            updated_at: 0,
        }
    }

    #[test]
    fn claude_new_and_resume() {
        let s = session(HarnessKind::Claude);
        let cmd = harness_command(&s, "abc", Some("fix it"), false);
        assert_eq!(
            cmd.argv,
            ["claude", "--session-id", "abc", "--model", "sonnet", "fix it"]
        );
        assert_eq!(cmd.cwd, "/repo/.wt/s-1");
        let cmd = harness_command(&s, "abc", Some("ignored"), true);
        assert_eq!(cmd.argv, ["claude", "--resume", "abc", "--model", "sonnet"]);
    }

    #[test]
    fn opencode_takes_prompt_flag_and_no_model() {
        let mut s = session(HarnessKind::OpenCode);
        s.mode = "auto".into();
        let cmd = harness_command(&s, "x", Some("hi"), false);
        assert_eq!(cmd.argv, ["opencode", "--auto", "--prompt", "hi"]);
        assert_eq!(harness_command(&s, "x", None, true).argv, ["opencode", "--continue", "--auto"]);
    }

    #[test]
    fn agy_prompt_is_interactive() {
        let mut s = session(HarnessKind::Agy);
        s.model = String::new();
        s.mode = "plan".into();
        let cmd = harness_command(&s, "x", Some("go"), false);
        assert_eq!(cmd.argv, ["agy", "--mode", "plan", "--prompt-interactive", "go"]);
    }

    #[test]
    fn shell_line_quotes_everything() {
        let cmd = HarnessCommand {
            argv: vec!["claude".into(), "it's done".into()],
            cwd: "/my repo".into(),
            env: vec![("LOOM_SESSION_ID".into(), "s-1".into())],
        };
        assert_eq!(
            shell_line(&cmd),
            r"cd '/my repo' && exec env LOOM_SESSION_ID=s-1 claude 'it'\''s done'"
        );
    }
}
