use loom_core::control::{ENV_CONTROL_SOCK, ENV_SESSION_ID, ENV_WORKSTREAM_ID};
use loom_core::models::Session;
use std::path::Path;

/// How to start a session's terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellSpec {
    /// Optional command to run instead of the user's default shell.
    /// Empty means start an interactive login shell.
    pub argv: Vec<String>,
    pub cwd: String,
    pub env: Vec<(String, String)>,
}

/// Builds the plain-shell spec for `session`, using its worktree when it has one.
pub fn shell_spec(session: &Session) -> ShellSpec {
    shell_spec_with(session, Vec::new(), None)
}

/// Builds a shell spec for `session` with an optional command and control socket path.
pub fn shell_spec_with(
    session: &Session,
    argv: Vec<String>,
    control_sock: Option<&Path>,
) -> ShellSpec {
    let mut env = vec![
        (ENV_SESSION_ID.into(), session.id.clone()),
        (ENV_WORKSTREAM_ID.into(), session.workstream_id.clone()),
    ];
    if let Some(sock) = control_sock {
        env.push((ENV_CONTROL_SOCK.into(), sock.to_string_lossy().into_owned()));
    }
    ShellSpec {
        argv,
        cwd: session
            .worktree_path
            .clone()
            .unwrap_or_else(|| session.cwd.clone()),
        env,
    }
}

/// The local user's shell for the non-Rex PTY fallback.
pub fn local_shell() -> String {
    std::env::var("SHELL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/bin/sh".into())
}

/// Quotes `s` for a POSIX shell.
pub fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./=:@,+%".contains(&b))
    {
        return s.to_string();
    }
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The command as one shell line for `ssh -t`, run in its directory with its
/// environment. When `argv` is empty, execs the remote user's shell.
pub fn shell_line(spec: &ShellSpec) -> String {
    let env = spec
        .env
        .iter()
        .map(|(k, v)| format!("{k}={}", shell_quote(v)))
        .collect::<Vec<_>>()
        .join(" ");
    let env_prefix = if env.is_empty() {
        String::new()
    } else {
        format!("env {env} ")
    };
    let tail = if spec.argv.is_empty() {
        r#"${SHELL:-/bin/sh} -l"#.to_string()
    } else {
        spec.argv
            .iter()
            .map(|a| shell_quote(a))
            .collect::<Vec<_>>()
            .join(" ")
    };
    format!("cd {} && exec {env_prefix}{tail}", shell_quote(&spec.cwd))
}

#[cfg(test)]
mod tests {
    use super::*;
    use loom_core::models::SessionStatus;

    fn session() -> Session {
        Session {
            id: "s-1".into(),
            workstream_id: "u".into(),
            host_id: "local".into(),
            title: "t".into(),
            status: SessionStatus::Ready,
            rex_session_id: None,
            rex_block_id: None,
            cwd: "/repo".into(),
            worktree_path: Some("/repo/.wt/s-1".into()),
            archived_at: None,
            agent_session: None,
            muted: false,
            created_at: 0,
            updated_at: 0,
        }
    }

    #[test]
    fn shell_spec_uses_worktree_and_no_command() {
        let spec = shell_spec(&session());
        assert!(spec.argv.is_empty());
        assert_eq!(spec.cwd, "/repo/.wt/s-1");
        assert_eq!(
            spec.env,
            vec![
                ("LOOM_SESSION_ID".into(), "s-1".into()),
                ("LOOM_WORKSTREAM_ID".into(), "u".into()),
            ]
        );
    }

    #[test]
    fn shell_spec_with_injects_control_sock_and_command() {
        let spec = shell_spec_with(
            &session(),
            vec!["echo".into(), "hi".into()],
            Some(Path::new("/run/user/1000/loom/control.sock")),
        );
        assert_eq!(spec.argv, vec!["echo", "hi"]);
        assert_eq!(
            spec.env,
            vec![
                ("LOOM_SESSION_ID".into(), "s-1".into()),
                ("LOOM_WORKSTREAM_ID".into(), "u".into()),
                (
                    "LOOM_CONTROL_SOCK".into(),
                    "/run/user/1000/loom/control.sock".into()
                ),
            ]
        );
    }

    #[test]
    fn shell_line_defaults_to_remote_login_shell() {
        let spec = shell_spec(&session());
        assert_eq!(
            shell_line(&spec),
            r"cd /repo/.wt/s-1 && exec env LOOM_SESSION_ID=s-1 LOOM_WORKSTREAM_ID=u ${SHELL:-/bin/sh} -l"
        );
    }

    #[test]
    fn shell_line_quotes_explicit_argv() {
        let spec = ShellSpec {
            argv: vec!["sh".into(), "-c".into(), "echo 'hi'".into()],
            cwd: "/my repo".into(),
            env: vec![("LOOM_SESSION_ID".into(), "s-1".into())],
        };
        assert_eq!(
            shell_line(&spec),
            r"cd '/my repo' && exec env LOOM_SESSION_ID=s-1 sh -c 'echo '\''hi'\'''"
        );
    }
}
