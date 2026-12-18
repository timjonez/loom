//! `loom` — CLI for inspecting and orchestrating Loom workstreams and sessions over
//! the local control socket (`$LOOM_CONTROL_SOCK`).

use anyhow::{Context, Result, bail};
use loom_core::control::client::ControlClient;
use loom_core::control::{
    ENV_SESSION_ID, ENV_WORKSTREAM_ID, SessionCreateParams, SessionIdParams, SessionLaunchParams,
    SessionListParams, SessionReadParams, SessionReadResult, SessionSendParams, SessionView,
    SessionWaitParams, SessionWaitResult, WorkstreamCreateParams, WorkstreamDetail, WorkstreamGetParams,
    WorkstreamListParams, WorkstreamView, WhoamiParams, WhoamiResult, resolve_socket_path,
};
use loom_core::models::{Host, SessionStatus};
use serde::Serialize;
use serde_json::{Value, json};
use std::io::Read;
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = r#"loom — control and orchestrate Loom workstreams and sessions

USAGE:
  loom [--json] [--socket <path>] <command> [args...]

COMMANDS:
  ping                                        Check connection to Loom
  whoami                                      Show current session ($LOOM_SESSION_ID) and workstream
  host list                                   List configured hosts

  workstream list [--all]                     List workstreams (active by default)
  workstream get <workstream-id>              Show workstream details and its sessions
  workstream create <title> [--cwd <dir>] [--host <id>]
                                              Create a new workstream
  (`ws` is accepted as a short alias for `workstream`)

  session list [--workstream <id>] [--status <st>] [--all]
                                              List sessions
  session get <session-id>                    Show session details
  session create [--workstream <id>] [--title <t>] [--cwd <dir>] [--host <id>]
                 [--worktree] [--no-launch] [--command <sh>] [-- <argv...>]
                                              Create (and launch) a session
  session launch <session-id> [--command <sh>] [-- <argv...>]
                                              Launch or restart a session
  session stop <session-id>                   Stop a running session
  session delete <session-id>                 Stop and delete a session
  session read <session-id> [--lines <n>]     Read recent terminal output
  session send <session-id> [<text>] [--no-enter] [--key <name>] [--stdin]
                                              Send input or a key to a session
  session wait <session-id>... [--for <st,...>] [--any] [--timeout <secs>] [--lines <n>]
                                              Wait until session(s) reach target status

KEYS (--key):
  enter, ctrl-c, ctrl-d, esc, tab, up, down, left, right

STATUSES:
  ready, working, idle, needs_you, finished, failed

ENVIRONMENT:
  LOOM_CONTROL_SOCK   Override control socket path
  LOOM_SESSION_ID     Current session ID (set automatically inside Loom terminals)
  LOOM_WORKSTREAM_ID  Default workstream ID for `session create`
"#;

#[derive(Debug, Default)]
struct GlobalOpts {
    json: bool,
    socket: Option<PathBuf>,
}

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(raw_args: Vec<String>) -> Result<ExitCode> {
    let (opts, args) = extract_global_opts(raw_args)?;
    let Some(cmd) = args.first().map(String::as_str) else {
        print!("{USAGE}");
        return Ok(ExitCode::SUCCESS);
    };
    if matches!(cmd, "-h" | "--help" | "help") {
        print!("{USAGE}");
        return Ok(ExitCode::SUCCESS);
    }

    let sock = opts.socket.clone().unwrap_or_else(resolve_socket_path);
    let mut client = ControlClient::connect(&sock)?;

    match cmd {
        "ping" => {
            let res: Value = client.call("ping", &json!({}))?;
            if opts.json {
                print_json(&res)?;
            } else {
                println!("ok ({})", sock.display());
            }
            Ok(ExitCode::SUCCESS)
        }
        "whoami" => {
            let sid = std::env::var(ENV_SESSION_ID).ok().filter(|s| !s.is_empty());
            let res: WhoamiResult = client.call("whoami", &WhoamiParams { session_id: sid })?;
            if opts.json {
                print_json(&res)?;
            } else {
                println!("socket: {}", res.socket);
                match res.session {
                    Some(s) => println!(
                        "session: {}  \"{}\"  [{}]",
                        s.id,
                        s.title,
                        s.status.as_str()
                    ),
                    None => println!("session: (not inside a Loom session)"),
                }
                if let Some(u) = res.workstream {
                    println!("workstream:    {}  \"{}\"", u.id, u.title);
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        "host" => run_host(&mut client, &opts, &args[1..]),
        "workstream" | "ws" => run_workstream(&mut client, &opts, &args[1..]),
        "session" => run_session(&mut client, &opts, &args[1..]),
        other => bail!("unknown command '{other}' (run `loom --help`)"),
    }
}

fn run_host(client: &mut ControlClient, opts: &GlobalOpts, args: &[String]) -> Result<ExitCode> {
    match args.first().map(String::as_str) {
        Some("list" | "ls") => {
            let hosts: Vec<Host> = client.call("host.list", &json!({}))?;
            if opts.json {
                print_json(&hosts)?;
            } else if hosts.is_empty() {
                println!("(no hosts)");
            } else {
                for h in hosts {
                    let uri = h.ssh_uri.as_deref().unwrap_or("-");
                    let rex = if h.rex_enabled { "rex" } else { "pty" };
                    println!("{}\t{}\t{}\t{}\t{}", h.id, h.name, h.kind.as_str(), rex, uri);
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        _ => bail!("usage: loom host list"),
    }
}

fn run_workstream(client: &mut ControlClient, opts: &GlobalOpts, args: &[String]) -> Result<ExitCode> {
    let Some(sub) = args.first().map(String::as_str) else {
        bail!("usage: loom workstream <list|get|create>");
    };
    let rest = &args[1..];
    match sub {
        "list" | "ls" => {
            let mut include_archived = false;
            for a in rest {
                match a.as_str() {
                    "--all" | "-a" => include_archived = true,
                    other => bail!("unknown flag for `workstream list`: {other}"),
                }
            }
            let workstreams: Vec<WorkstreamView> =
                client.call("workstream.list", &WorkstreamListParams { include_archived })?;
            if opts.json {
                print_json(&workstreams)?;
            } else if workstreams.is_empty() {
                println!("(no workstreams)");
            } else {
                for u in workstreams {
                    println!(
                        "{}\t{}\t{} sessions\t{}\t{}",
                        u.id,
                        u.status.as_str(),
                        u.session_count,
                        u.default_host_id,
                        u.title
                    );
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        "get" => {
            let workstream_id = rest
                .first()
                .context("usage: loom workstream get <workstream-id>")?
                .clone();
            let detail: WorkstreamDetail = client.call("workstream.get", &WorkstreamGetParams { workstream_id })?;
            if opts.json {
                print_json(&detail)?;
            } else {
                let u = &detail.workstream;
                println!("{}  \"{}\"", u.id, u.title);
                println!("  status: {}  host: {}  cwd: {}", u.status.as_str(), u.default_host_id, u.default_cwd);
                if detail.sessions.is_empty() {
                    println!("  sessions: (none)");
                } else {
                    println!("  sessions:");
                    for s in &detail.sessions {
                        println!("    {}  [{}]  {}", s.id, s.status.as_str(), s.title);
                    }
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        "create" => {
            let mut title: Option<String> = None;
            let mut cwd: Option<String> = None;
            let mut host_id: Option<String> = None;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--cwd" => {
                        cwd = Some(next_arg(rest, &mut i, "--cwd")?);
                    }
                    "--host" => {
                        host_id = Some(next_arg(rest, &mut i, "--host")?);
                    }
                    flag if flag.starts_with('-') => {
                        bail!("unknown flag for `workstream create`: {flag}");
                    }
                    val => {
                        if title.is_none() {
                            title = Some(val.to_string());
                        } else {
                            bail!("unexpected positional argument: {val}");
                        }
                    }
                }
                i += 1;
            }
            let title = title.context("usage: loom workstream create <title> [--cwd <dir>] [--host <id>]")?;
            let cwd = match cwd {
                Some(c) => c,
                None => std::env::current_dir()
                    .context("determine current directory")?
                    .to_string_lossy()
                    .into_owned(),
            };
            let workstream: WorkstreamView = client.call(
                "workstream.create",
                &WorkstreamCreateParams {
                    title,
                    host_id,
                    cwd,
                },
            )?;
            if opts.json {
                print_json(&workstream)?;
            } else {
                println!("{}", workstream.id);
            }
            Ok(ExitCode::SUCCESS)
        }
        other => bail!("unknown `workstream` subcommand: {other}"),
    }
}

fn run_session(client: &mut ControlClient, opts: &GlobalOpts, args: &[String]) -> Result<ExitCode> {
    let Some(sub) = args.first().map(String::as_str) else {
        bail!("usage: loom session <list|get|create|launch|stop|delete|read|send|wait>");
    };
    let rest = &args[1..];
    match sub {
        "list" | "ls" => {
            let mut workstream_id = None;
            let mut status = None;
            let mut include_archived = false;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--workstream" => workstream_id = Some(next_arg(rest, &mut i, "--workstream")?),
                    "--status" | "-s" => {
                        let raw = next_arg(rest, &mut i, "--status")?;
                        status = Some(parse_status(&raw)?);
                    }
                    "--all" | "-a" => include_archived = true,
                    other => bail!("unknown flag for `session list`: {other}"),
                }
                i += 1;
            }
            let sessions: Vec<SessionView> = client.call(
                "session.list",
                &SessionListParams {
                    workstream_id,
                    status,
                    include_archived,
                },
            )?;
            if opts.json {
                print_json(&sessions)?;
            } else if sessions.is_empty() {
                println!("(no sessions)");
            } else {
                for s in sessions {
                    let att = if s.attached { "live" } else { "detached" };
                    println!(
                        "{}\t{}\t{}\t{}\t{}\t{}",
                        s.id,
                        s.status.as_str(),
                        att,
                        s.workstream_id,
                        s.host_id,
                        s.title
                    );
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        "get" => {
            let session_id = rest
                .first()
                .context("usage: loom session get <session-id>")?
                .clone();
            let s: SessionView = client.call("session.get", &SessionIdParams { session_id })?;
            if opts.json {
                print_json(&s)?;
            } else {
                print_session_detail(&s);
            }
            Ok(ExitCode::SUCCESS)
        }
        "create" => {
            let mut workstream_id: Option<String> = None;
            let mut title: Option<String> = None;
            let mut cwd: Option<String> = None;
            let mut host_id: Option<String> = None;
            let mut use_worktree = false;
            let mut launch = true;
            let mut command: Vec<String> = Vec::new();

            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--" => {
                        command = rest[i + 1..].to_vec();
                        break;
                    }
                    "--workstream" => workstream_id = Some(next_arg(rest, &mut i, "--workstream")?),
                    "--title" | "-t" => title = Some(next_arg(rest, &mut i, "--title")?),
                    "--cwd" => cwd = Some(next_arg(rest, &mut i, "--cwd")?),
                    "--host" => host_id = Some(next_arg(rest, &mut i, "--host")?),
                    "--worktree" | "-w" => use_worktree = true,
                    "--no-launch" => launch = false,
                    "--command" | "-c" => {
                        let cmd = next_arg(rest, &mut i, "--command")?;
                        command = vec!["sh".into(), "-lc".into(), cmd];
                    }
                    other => bail!("unknown argument for `session create`: {other}"),
                }
                i += 1;
            }
            let workstream_id = workstream_id
                .or_else(|| std::env::var(ENV_WORKSTREAM_ID).ok().filter(|v| !v.is_empty()))
                .context("specify --workstream <workstream-id> (or run inside a Loom session where $LOOM_WORKSTREAM_ID is set)")?;

            let s: SessionView = client.call(
                "session.create",
                &SessionCreateParams {
                    workstream_id,
                    title,
                    host_id,
                    cwd,
                    use_worktree,
                    command,
                    launch,
                },
            )?;
            if opts.json {
                print_json(&s)?;
            } else {
                println!("{}", s.id);
            }
            Ok(ExitCode::SUCCESS)
        }
        "launch" => {
            let session_id = rest
                .first()
                .context("usage: loom session launch <session-id> [--command <sh>] [-- <argv...>]")?
                .clone();
            let mut command = Vec::new();
            let mut i = 1;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--" => {
                        command = rest[i + 1..].to_vec();
                        break;
                    }
                    "--command" | "-c" => {
                        let cmd = next_arg(rest, &mut i, "--command")?;
                        command = vec!["sh".into(), "-lc".into(), cmd];
                    }
                    other => bail!("unknown argument for `session launch`: {other}"),
                }
                i += 1;
            }
            let s: SessionView = client.call(
                "session.launch",
                &SessionLaunchParams {
                    session_id,
                    command,
                },
            )?;
            if opts.json {
                print_json(&s)?;
            } else {
                println!("{}  [{}]", s.id, s.status.as_str());
            }
            Ok(ExitCode::SUCCESS)
        }
        "stop" => {
            let session_id = rest
                .first()
                .context("usage: loom session stop <session-id>")?
                .clone();
            let s: SessionView = client.call("session.stop", &SessionIdParams { session_id })?;
            if opts.json {
                print_json(&s)?;
            } else {
                println!("{}  [{}]", s.id, s.status.as_str());
            }
            Ok(ExitCode::SUCCESS)
        }
        "delete" | "rm" => {
            let session_id = rest
                .first()
                .context("usage: loom session delete <session-id>")?
                .clone();
            let res: Value = client.call("session.delete", &SessionIdParams { session_id })?;
            if opts.json {
                print_json(&res)?;
            } else {
                println!("deleted");
            }
            Ok(ExitCode::SUCCESS)
        }
        "read" => {
            let session_id = rest
                .first()
                .context("usage: loom session read <session-id> [--lines <n>]")?
                .clone();
            let mut lines = None;
            let mut i = 1;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--lines" | "-n" => {
                        let raw = next_arg(rest, &mut i, "--lines")?;
                        lines = Some(raw.parse::<usize>().context("--lines must be an integer")?);
                    }
                    other => bail!("unknown flag for `session read`: {other}"),
                }
                i += 1;
            }
            let res: SessionReadResult =
                client.call("session.read", &SessionReadParams { session_id, lines })?;
            if opts.json {
                print_json(&res)?;
            } else {
                print!("{}", res.text);
            }
            Ok(ExitCode::SUCCESS)
        }
        "send" => {
            let session_id = rest
                .first()
                .context("usage: loom session send <session-id> [<text>] [--no-enter] [--key <name>] [--stdin]")?
                .clone();
            let mut text_parts: Vec<String> = Vec::new();
            let mut enter = true;
            let mut key: Option<String> = None;
            let mut from_stdin = false;
            let mut i = 1;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--no-enter" => enter = false,
                    "--stdin" => from_stdin = true,
                    "--key" | "-k" => {
                        key = Some(next_arg(rest, &mut i, "--key")?);
                        enter = false;
                    }
                    "--" => {
                        text_parts.extend(rest[i + 1..].iter().cloned());
                        break;
                    }
                    flag if flag.starts_with('-') => {
                        bail!("unknown flag for `session send`: {flag}");
                    }
                    val => text_parts.push(val.to_string()),
                }
                i += 1;
            }
            let data = if let Some(k) = key {
                key_sequence(&k)?.to_string()
            } else if from_stdin {
                let mut buf = String::new();
                std::io::stdin()
                    .read_to_string(&mut buf)
                    .context("read stdin")?;
                buf
            } else if !text_parts.is_empty() {
                text_parts.join(" ")
            } else {
                bail!("provide text, --key <name>, or --stdin");
            };

            let res: Value = client.call(
                "session.send",
                &SessionSendParams {
                    session_id,
                    data,
                    enter,
                },
            )?;
            if opts.json {
                print_json(&res)?;
            }
            Ok(ExitCode::SUCCESS)
        }
        "wait" => {
            let mut session_ids = Vec::new();
            let mut statuses = Vec::new();
            let mut any = false;
            let mut timeout_ms = None;
            let mut include_lines = None;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--for" => {
                        let raw = next_arg(rest, &mut i, "--for")?;
                        for part in raw.split(',').filter(|s| !s.is_empty()) {
                            statuses.push(parse_status(part.trim())?);
                        }
                    }
                    "--any" => any = true,
                    "--timeout" => {
                        let raw = next_arg(rest, &mut i, "--timeout")?;
                        let secs: f64 = raw.parse().context("--timeout must be seconds")?;
                        if secs < 0.0 {
                            bail!("--timeout must be non-negative");
                        }
                        timeout_ms = Some((secs * 1000.0) as u64);
                    }
                    "--lines" | "-n" => {
                        let raw = next_arg(rest, &mut i, "--lines")?;
                        include_lines =
                            Some(raw.parse::<usize>().context("--lines must be an integer")?);
                    }
                    flag if flag.starts_with('-') => {
                        bail!("unknown flag for `session wait`: {flag}");
                    }
                    val => session_ids.push(val.to_string()),
                }
                i += 1;
            }
            if session_ids.is_empty() {
                bail!("usage: loom session wait <session-id>... [--for <st,...>] [--any] [--timeout <secs>]");
            }
            let res: SessionWaitResult = client.call(
                "session.wait",
                &SessionWaitParams {
                    session_ids,
                    statuses,
                    any,
                    timeout_ms,
                    include_lines,
                },
            )?;
            if opts.json {
                print_json(&res)?;
            } else {
                for entry in &res.sessions {
                    println!(
                        "{}\t{}\t{}",
                        entry.session.id,
                        entry.session.status.as_str(),
                        entry.session.title
                    );
                    if let Some(text) = &entry.text {
                        print!("{text}");
                    }
                }
            }
            if res.timed_out {
                Ok(ExitCode::from(124))
            } else {
                Ok(ExitCode::SUCCESS)
            }
        }
        other => bail!("unknown `session` subcommand: {other}"),
    }
}

fn extract_global_opts(raw: Vec<String>) -> Result<(GlobalOpts, Vec<String>)> {
    let mut opts = GlobalOpts::default();
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    let mut passthrough = false;
    while i < raw.len() {
        if passthrough {
            out.push(raw[i].clone());
            i += 1;
            continue;
        }
        match raw[i].as_str() {
            "--" => {
                passthrough = true;
                out.push(raw[i].clone());
            }
            "--json" => opts.json = true,
            "--socket" => {
                let val = next_arg(&raw, &mut i, "--socket")?;
                opts.socket = Some(PathBuf::from(val));
            }
            _ => out.push(raw[i].clone()),
        }
        i += 1;
    }
    Ok((opts, out))
}

fn next_arg(args: &[String], idx: &mut usize, flag: &str) -> Result<String> {
    *idx += 1;
    args.get(*idx)
        .cloned()
        .with_context(|| format!("{flag} requires a value"))
}

fn parse_status(s: &str) -> Result<SessionStatus> {
    match s.to_ascii_lowercase().as_str() {
        "ready" => Ok(SessionStatus::Ready),
        "working" => Ok(SessionStatus::Working),
        "idle" => Ok(SessionStatus::Idle),
        "needs_you" | "needs-you" => Ok(SessionStatus::NeedsYou),
        "finished" => Ok(SessionStatus::Finished),
        "failed" => Ok(SessionStatus::Failed),
        other => bail!(
            "invalid status '{other}' (expected: ready, working, idle, needs_you, finished, failed)"
        ),
    }
}

fn key_sequence(name: &str) -> Result<&'static str> {
    match name.to_ascii_lowercase().as_str() {
        "enter" | "return" => Ok("\r"),
        "ctrl-c" | "c-c" => Ok("\x03"),
        "ctrl-d" | "c-d" => Ok("\x04"),
        "esc" | "escape" => Ok("\x1b"),
        "tab" => Ok("\t"),
        "up" => Ok("\x1b[A"),
        "down" => Ok("\x1b[B"),
        "right" => Ok("\x1b[C"),
        "left" => Ok("\x1b[D"),
        other => bail!(
            "unknown key '{other}' (expected: enter, ctrl-c, ctrl-d, esc, tab, up, down, left, right)"
        ),
    }
}

fn print_json<T: Serialize>(v: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(v)?);
    Ok(())
}

fn print_session_detail(s: &SessionView) {
    println!("{}  \"{}\"", s.id, s.title);
    println!(
        "  status: {}  attached: {}  persistent: {}",
        s.status.as_str(),
        s.attached,
        s.persistent
    );
    println!("  workstream:   {}  host: {}", s.workstream_id, s.host_id);
    println!("  cwd:    {}", s.cwd);
    if let Some(wt) = &s.worktree_path {
        println!("  wt:     {wt}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_global_flags_before_double_dash_only() {
        let args = vec![
            "session".into(),
            "create".into(),
            "--json".into(),
            "--socket".into(),
            "/tmp/x.sock".into(),
            "--".into(),
            "echo".into(),
            "--json".into(),
        ];
        let (opts, rest) = extract_global_opts(args).unwrap();
        assert!(opts.json);
        assert_eq!(opts.socket, Some(PathBuf::from("/tmp/x.sock")));
        assert_eq!(rest, vec!["session", "create", "--", "echo", "--json"]);
    }

    #[test]
    fn parses_statuses_and_keys() {
        assert_eq!(parse_status("needs-you").unwrap(), SessionStatus::NeedsYou);
        assert_eq!(parse_status("idle").unwrap(), SessionStatus::Idle);
        assert!(parse_status("bogus").is_err());

        assert_eq!(key_sequence("ctrl-c").unwrap(), "\x03");
        assert_eq!(key_sequence("enter").unwrap(), "\r");
        assert!(key_sequence("f99").is_err());
    }
}
