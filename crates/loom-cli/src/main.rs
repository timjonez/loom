//! `loom` — CLI for inspecting and orchestrating Loom workstreams and sessions over
//! the local control socket (`$LOOM_CONTROL_SOCK`).

mod mcp;

use anyhow::{Context, Result, bail};
use loom_core::control::client::ControlClient;
use loom_core::control::{
    ENV_SESSION_ID, ENV_WORKSTREAM_ID, ProfileCreateParams, ProfileDeleteParams,
    ProfileUpdateParams, QuestionAnswerParams, QuestionAskParams, QuestionAskResult,
    QuestionIdParams, QuestionListParams, QuestionOptionInput, SessionCreateParams,
    SessionIdParams, SessionLaunchParams, SessionListParams, SessionReadParams, SessionReadResult,
    SessionSendParams, SessionUpdateParams, SessionView, SessionWaitParams, SessionWaitResult,
    WorkstreamArchiveParams, WorkstreamArchiveResult, WorkstreamCreateParams, WorkstreamDetail,
    WorkstreamGetParams, WorkstreamLinkParams, WorkstreamListParams, WorkstreamTicketParams,
    WorkstreamUnlinkParams, WorkstreamUpdateParams, WorkstreamView, WhoamiParams, WhoamiResult,
    resolve_socket_path,
};
use loom_core::models::{Host, Profile, Question, QuestionStatus, SessionStatus, WorkstreamLinkKind};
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

  profile list                                List workspace profiles
  profile create <name>                       Create a new profile (e.g. Work, Personal)
  profile rename <id-or-name> <new-name>      Rename a profile
  profile delete <id-or-name>                 Delete a profile (moves its items to default)

  workstream list [--all] [--profile <p>]     List workstreams (active by default)
  workstream get <workstream-id>              Show workstream details and its sessions
  workstream create <title> [--cwd <dir>] [--host <id>] [--profile <p>] [--details <text>]
                                              Create a new workstream
  workstream update <workstream-id> [--title <t>] [--cwd <dir>] [--host <id>] [--profile <p>] [--details <text>]
                                              Rename or change default host/directory/profile/details
  workstream ticket <workstream-id> <ticket-id-or-key> | --detach
                                              Attach a synced ticket (e.g. ENG-12) or detach it
  workstream link <workstream-id> <other-id> [--blocks | --blocked-by | --related]
                                              Link two workstreams (related by default)
  workstream unlink <workstream-id> <other-id>
                                              Remove the link between two workstreams
  workstream mute|unmute <workstream-id>      Turn desktop notifications off/on for it
  workstream archive <workstream-id> [--keep-worktrees]
                                              Stop its sessions, remove clean worktrees, archive
  workstream unarchive <workstream-id>        Make an archived workstream active again
  workstream delete <workstream-id>           Stop its sessions and delete it (worktrees stay on disk)
  (`ws` is accepted as a short alias for `workstream`)

  session list [--workstream <id>] [--status <st>] [--all]
                                              List sessions
  session get <session-id>                    Show session details
  session rename <session-id> <title>         Rename a session
  session mute|unmute <session-id>            Turn desktop notifications off/on for it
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

  ask <prompt> [--context <text>] [--context-stdin] [--option <label[::desc]>]...
               [--recommended <label>] [--multi] [--no-custom] [--no-wait]
               [--session <id>] [--timeout <secs>]
                                              Queue a question in Loom's Inbox and wait for an answer
  question list [--status <st>] [--session <id>]
                                              List queued/past questions
  question answer <question-id> [--option <id-or-label>]... [--text <custom>]
                                              Answer a pending question
  question dismiss <question-id>              Dismiss a pending question
  mcp                                         Run the stdio MCP server (exposes `ask_user`)

  remote status                               Show Remote Control's address and connected phones
  remote on|off                               Turn Remote Control on or off
  remote pair                                 Show a QR code and one-time code to pair a phone
  remote devices                              List paired phones
  remote revoke <device-id>                   Forget a phone and disconnect it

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
    if cmd == "mcp" {
        mcp::run_stdio(&sock)?;
        return Ok(ExitCode::SUCCESS);
    }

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
        "profile" => run_profile(&mut client, &opts, &args[1..]),
        "workstream" | "ws" => run_workstream(&mut client, &opts, &args[1..]),
        "session" => run_session(&mut client, &opts, &args[1..]),
        "ask" => run_ask(&mut client, &opts, &args[1..]),
        "question" => run_question(&mut client, &opts, &args[1..]),
        "remote" => run_remote(&mut client, &opts, &args[1..]),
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

fn run_profile(client: &mut ControlClient, opts: &GlobalOpts, args: &[String]) -> Result<ExitCode> {
    let Some(sub) = args.first().map(String::as_str) else {
        bail!("usage: loom profile <list|create|rename|delete>");
    };
    let rest = &args[1..];
    match sub {
        "list" | "ls" => {
            let profiles: Vec<Profile> = client.call("profile.list", &json!({}))?;
            if opts.json {
                print_json(&profiles)?;
            } else if profiles.is_empty() {
                println!("(no profiles)");
            } else {
                for p in profiles {
                    println!("{}\t{}", p.id, p.name);
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        "create" => {
            let name = rest
                .first()
                .context("usage: loom profile create <name>")?
                .clone();
            let profile: Profile = client.call("profile.create", &ProfileCreateParams { name })?;
            if opts.json {
                print_json(&profile)?;
            } else {
                println!("{}\t{}", profile.id, profile.name);
            }
            Ok(ExitCode::SUCCESS)
        }
        "rename" | "update" => {
            let (Some(profile_id), Some(name)) = (rest.first(), rest.get(1)) else {
                bail!("usage: loom profile rename <id-or-name> <new-name>");
            };
            let profile: Profile = client.call(
                "profile.update",
                &ProfileUpdateParams {
                    profile_id: profile_id.clone(),
                    name: name.clone(),
                },
            )?;
            if opts.json {
                print_json(&profile)?;
            } else {
                println!("{}\t{}", profile.id, profile.name);
            }
            Ok(ExitCode::SUCCESS)
        }
        "delete" | "rm" => {
            let profile_id = rest
                .first()
                .context("usage: loom profile delete <id-or-name>")?
                .clone();
            let res: Value = client.call("profile.delete", &ProfileDeleteParams { profile_id })?;
            if opts.json {
                print_json(&res)?;
            } else {
                println!("deleted");
            }
            Ok(ExitCode::SUCCESS)
        }
        other => bail!("unknown profile subcommand '{other}' (expected list|create|rename|delete)"),
    }
}

fn run_workstream(client: &mut ControlClient, opts: &GlobalOpts, args: &[String]) -> Result<ExitCode> {
    let Some(sub) = args.first().map(String::as_str) else {
        bail!("usage: loom workstream <list|get|create|update|ticket|link|unlink|mute|unmute|archive|unarchive|delete>");
    };
    let rest = &args[1..];
    match sub {
        "list" | "ls" => {
            let mut include_archived = false;
            let mut profile_id: Option<String> = None;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--all" | "-a" => include_archived = true,
                    "--profile" | "-p" => profile_id = Some(next_arg(rest, &mut i, "--profile")?),
                    other => bail!("unknown flag for `workstream list`: {other}"),
                }
                i += 1;
            }
            let workstreams: Vec<WorkstreamView> = client.call(
                "workstream.list",
                &WorkstreamListParams {
                    include_archived,
                    profile_id,
                },
            )?;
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
                if !u.details.is_empty() {
                    println!("  details:");
                    for line in u.details.lines() {
                        println!("    {line}");
                    }
                }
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
            let mut details: Option<String> = None;
            let mut profile_id: Option<String> = None;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--cwd" => {
                        cwd = Some(next_arg(rest, &mut i, "--cwd")?);
                    }
                    "--host" => {
                        host_id = Some(next_arg(rest, &mut i, "--host")?);
                    }
                    "--details" | "-d" => {
                        details = Some(next_arg(rest, &mut i, "--details")?);
                    }
                    "--profile" | "-p" => {
                        profile_id = Some(next_arg(rest, &mut i, "--profile")?);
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
            let title = title.context("usage: loom workstream create <title> [--cwd <dir>] [--host <id>] [--profile <p>] [--details <text>]")?;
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
                    details,
                    profile_id,
                },
            )?;
            if opts.json {
                print_json(&workstream)?;
            } else {
                println!("{}", workstream.id);
            }
            Ok(ExitCode::SUCCESS)
        }
        "update" | "edit" => {
            let workstream_id = rest
                .first()
                .context("usage: loom workstream update <workstream-id> [--title <t>] [--cwd <dir>] [--host <id>] [--details <text>]")?
                .clone();
            let mut params = WorkstreamUpdateParams {
                workstream_id,
                ..Default::default()
            };
            let mut i = 1;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--title" | "-t" => params.title = Some(next_arg(rest, &mut i, "--title")?),
                    "--cwd" => params.cwd = Some(next_arg(rest, &mut i, "--cwd")?),
                    "--host" => params.host_id = Some(next_arg(rest, &mut i, "--host")?),
                    "--details" | "-d" => params.details = Some(next_arg(rest, &mut i, "--details")?),
                    "--profile" | "-p" => params.profile_id = Some(next_arg(rest, &mut i, "--profile")?),
                    other => bail!("unknown argument for `workstream update`: {other}"),
                }
                i += 1;
            }
            if params.title.is_none()
                && params.cwd.is_none()
                && params.host_id.is_none()
                && params.details.is_none()
                && params.profile_id.is_none()
            {
                bail!("nothing to change: pass --title, --cwd, --host, --profile or --details");
            }
            let w: WorkstreamView = client.call("workstream.update", &params)?;
            print_workstream_line(opts, &w)
        }
        "mute" | "unmute" => {
            let workstream_id = rest
                .first()
                .with_context(|| format!("usage: loom workstream {sub} <workstream-id>"))?
                .clone();
            let w: WorkstreamView = client.call(
                "workstream.update",
                &WorkstreamUpdateParams {
                    workstream_id,
                    muted: Some(sub == "mute"),
                    ..Default::default()
                },
            )?;
            print_workstream_line(opts, &w)
        }
        "ticket" => {
            let usage = "usage: loom workstream ticket <workstream-id> <ticket-id-or-key> | --detach";
            let workstream_id = rest.first().context(usage)?.clone();
            let ticket = match rest.get(1).map(String::as_str) {
                Some("--detach") => None,
                Some(t) if !t.starts_with('-') => Some(t.to_string()),
                _ => bail!(usage),
            };
            let w: WorkstreamView =
                client.call("workstream.set_ticket", &WorkstreamTicketParams { workstream_id, ticket })?;
            print_workstream_line(opts, &w)
        }
        "link" => {
            let usage = "usage: loom workstream link <workstream-id> <other-id> [--blocks | --blocked-by | --related]";
            let (Some(this), Some(other)) = (rest.first(), rest.get(1)) else {
                bail!(usage);
            };
            let (from, to, kind) = match rest.get(2).map(String::as_str) {
                None | Some("--related") => (this.clone(), other.clone(), WorkstreamLinkKind::Related),
                Some("--blocks") => (this.clone(), other.clone(), WorkstreamLinkKind::Blocks),
                Some("--blocked-by") => (other.clone(), this.clone(), WorkstreamLinkKind::Blocks),
                Some(f) => bail!("unknown flag for `workstream link`: {f}"),
            };
            if rest.len() > 3 {
                bail!(usage);
            }
            let res: Value = client.call(
                "workstream.link",
                &WorkstreamLinkParams {
                    from_workstream_id: from.clone(),
                    to_workstream_id: to.clone(),
                    kind,
                },
            )?;
            if opts.json {
                print_json(&res)?;
            } else {
                println!("{from} {} {to}", kind.as_str());
            }
            Ok(ExitCode::SUCCESS)
        }
        "unlink" => {
            let (Some(this), Some(other)) = (rest.first(), rest.get(1)) else {
                bail!("usage: loom workstream unlink <workstream-id> <other-id>");
            };
            let res: Value = client.call(
                "workstream.unlink",
                &WorkstreamUnlinkParams {
                    workstream_id: this.clone(),
                    other_workstream_id: other.clone(),
                },
            )?;
            if opts.json {
                print_json(&res)?;
            } else {
                println!("unlinked");
            }
            Ok(ExitCode::SUCCESS)
        }
        "archive" => {
            let workstream_id = rest
                .first()
                .context("usage: loom workstream archive <workstream-id> [--keep-worktrees]")?
                .clone();
            let mut keep_worktrees = false;
            for flag in &rest[1..] {
                match flag.as_str() {
                    "--keep-worktrees" => keep_worktrees = true,
                    f => bail!("unknown flag for `workstream archive`: {f}"),
                }
            }
            let res: WorkstreamArchiveResult = client.call(
                "workstream.archive",
                &WorkstreamArchiveParams {
                    workstream_id,
                    keep_worktrees,
                    force_worktrees: false,
                },
            )?;
            if opts.json {
                print_json(&res)?;
            } else {
                println!("archived {}", res.workstream.id);
                for wt in &res.removed_worktrees {
                    println!("  removed {wt}");
                }
                for wt in &res.kept_worktrees {
                    println!("  kept    {wt}");
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        "unarchive" => {
            let workstream_id = rest
                .first()
                .context("usage: loom workstream unarchive <workstream-id>")?
                .clone();
            let w: WorkstreamView = client.call("workstream.unarchive", &WorkstreamGetParams { workstream_id })?;
            print_workstream_line(opts, &w)
        }
        "delete" | "rm" => {
            let workstream_id = rest
                .first()
                .context("usage: loom workstream delete <workstream-id>")?
                .clone();
            let res: Value = client.call("workstream.delete", &WorkstreamGetParams { workstream_id })?;
            if opts.json {
                print_json(&res)?;
            } else {
                println!("deleted");
                for wt in res["worktrees_left_on_disk"].as_array().into_iter().flatten() {
                    println!("  worktree left on disk: {}", wt.as_str().unwrap_or_default());
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        other => bail!("unknown `workstream` subcommand: {other}"),
    }
}

fn print_workstream_line(opts: &GlobalOpts, w: &WorkstreamView) -> Result<ExitCode> {
    if opts.json {
        print_json(w)?;
    } else {
        let muted = if w.muted { "\tmuted" } else { "" };
        println!(
            "{}\t{}\t{}\t{}\t{}{muted}",
            w.id,
            w.status.as_str(),
            w.default_host_id,
            w.default_cwd,
            w.title
        );
    }
    Ok(ExitCode::SUCCESS)
}

fn run_session(client: &mut ControlClient, opts: &GlobalOpts, args: &[String]) -> Result<ExitCode> {
    let Some(sub) = args.first().map(String::as_str) else {
        bail!("usage: loom session <list|get|rename|mute|unmute|create|launch|stop|delete|read|send|wait>");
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
        "rename" => {
            let (Some(session_id), Some(_)) = (rest.first(), rest.get(1)) else {
                bail!("usage: loom session rename <session-id> <title>");
            };
            let s: SessionView = client.call(
                "session.update",
                &SessionUpdateParams {
                    session_id: session_id.clone(),
                    title: Some(rest[1..].join(" ")),
                    ..Default::default()
                },
            )?;
            if opts.json {
                print_json(&s)?;
            } else {
                println!("{}  \"{}\"", s.id, s.title);
            }
            Ok(ExitCode::SUCCESS)
        }
        "mute" | "unmute" => {
            let session_id = rest
                .first()
                .with_context(|| format!("usage: loom session {sub} <session-id>"))?
                .clone();
            let s: SessionView = client.call(
                "session.update",
                &SessionUpdateParams {
                    session_id,
                    muted: Some(sub == "mute"),
                    ..Default::default()
                },
            )?;
            if opts.json {
                print_json(&s)?;
            } else {
                println!("{}  {}", s.id, if s.muted { "muted" } else { "unmuted" });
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

fn parse_question_status(s: &str) -> Result<QuestionStatus> {
    match s.trim().to_ascii_lowercase().as_str() {
        "pending" => Ok(QuestionStatus::Pending),
        "answered" => Ok(QuestionStatus::Answered),
        "dismissed" => Ok(QuestionStatus::Dismissed),
        "expired" => Ok(QuestionStatus::Expired),
        other => bail!("unknown question status '{other}' (expected: pending, answered, dismissed, expired)"),
    }
}

fn run_ask(client: &mut ControlClient, opts: &GlobalOpts, args: &[String]) -> Result<ExitCode> {
    let mut prompt: Option<String> = None;
    let mut context = String::new();
    let mut context_stdin = false;
    let mut options: Vec<QuestionOptionInput> = Vec::new();
    let mut recommended: Option<String> = None;
    let mut multi_select = false;
    let mut allow_custom = true;
    let mut wait = true;
    let mut session_id: Option<String> = None;
    let mut timeout_ms: Option<u64> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--context" | "-c" => context = next_arg(args, &mut i, "--context")?,
            "--context-stdin" => context_stdin = true,
            "--option" | "-o" => {
                let raw = next_arg(args, &mut i, "--option")?;
                let (label, description) = match raw.split_once("::") {
                    Some((l, d)) => (l.trim().to_string(), d.trim().to_string()),
                    None => (raw.trim().to_string(), String::new()),
                };
                options.push(QuestionOptionInput {
                    id: None,
                    label,
                    description,
                    recommended: false,
                });
            }
            "--recommended" | "-r" => {
                recommended = Some(next_arg(args, &mut i, "--recommended")?);
            }
            "--multi" => multi_select = true,
            "--no-custom" => allow_custom = false,
            "--no-wait" => wait = false,
            "--session" | "-s" => session_id = Some(next_arg(args, &mut i, "--session")?),
            "--timeout" => {
                let secs: u64 = next_arg(args, &mut i, "--timeout")?
                    .parse()
                    .context("--timeout expects a non-negative integer (seconds)")?;
                timeout_ms = Some(secs.saturating_mul(1000));
            }
            flag if flag.starts_with('-') => bail!("unknown flag for `ask`: {flag}"),
            val if prompt.is_none() => prompt = Some(val.to_string()),
            extra => bail!("unexpected argument for `ask`: {extra}"),
        }
        i += 1;
    }

    if context_stdin {
        let mut buf = String::new();
        std::io::stdin()
            .read_to_string(&mut buf)
            .context("read --context-stdin")?;
        if !context.is_empty() && !buf.is_empty() {
            context.push('\n');
        }
        context.push_str(&buf);
    }

    if let Some(rec) = recommended {
        let mut matched = false;
        for opt in &mut options {
            if opt.label.eq_ignore_ascii_case(rec.trim()) {
                opt.recommended = true;
                matched = true;
            }
        }
        if !matched {
            bail!("--recommended '{rec}' did not match any --option label");
        }
    }

    let prompt = prompt.context("usage: loom ask <prompt> [--context <text>] [--option <label[::desc]>]...")?;
    let session_id = session_id
        .or_else(|| std::env::var(ENV_SESSION_ID).ok().filter(|s| !s.is_empty()))
        .context("missing session id: pass --session <id> or run inside a Loom session ($LOOM_SESSION_ID)")?;

    let res: QuestionAskResult = client.call(
        "question.ask",
        &QuestionAskParams {
            session_id: Some(session_id),
            prompt,
            context,
            options,
            multi_select,
            allow_custom,
            wait,
            timeout_ms,
        },
    )?;

    if opts.json {
        print_json(&res)?;
        return Ok(if res.timed_out {
            ExitCode::from(2)
        } else if matches!(
            res.question.status,
            QuestionStatus::Dismissed | QuestionStatus::Expired
        ) {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        });
    }

    if !wait {
        println!("{}", res.question.id);
        return Ok(ExitCode::SUCCESS);
    }
    if res.timed_out {
        eprintln!("timed out waiting for answer to {}", res.question.id);
        return Ok(ExitCode::from(2));
    }
    match res.question.status {
        QuestionStatus::Answered => {
            if let Some(ans) = &res.question.answer {
                for label in &ans.selected_labels {
                    println!("{label}");
                }
                if let Some(custom) = &ans.custom_text {
                    println!("{custom}");
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        QuestionStatus::Dismissed => {
            eprintln!("question {} was dismissed", res.question.id);
            Ok(ExitCode::FAILURE)
        }
        QuestionStatus::Expired => {
            eprintln!("question {} expired", res.question.id);
            Ok(ExitCode::FAILURE)
        }
        QuestionStatus::Pending => Ok(ExitCode::SUCCESS),
    }
}

fn run_question(
    client: &mut ControlClient,
    opts: &GlobalOpts,
    args: &[String],
) -> Result<ExitCode> {
    let Some(sub) = args.first().map(String::as_str) else {
        bail!("usage: loom question <list|answer|dismiss>");
    };
    let rest = &args[1..];
    match sub {
        "list" | "ls" => {
            let mut status = None;
            let mut session_id = None;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--status" => {
                        status = Some(parse_question_status(&next_arg(rest, &mut i, "--status")?)?);
                    }
                    "--session" | "-s" => {
                        session_id = Some(next_arg(rest, &mut i, "--session")?);
                    }
                    other => bail!("unknown flag for `question list`: {other}"),
                }
                i += 1;
            }
            let list: Vec<Question> = client.call(
                "question.list",
                &QuestionListParams { status, session_id },
            )?;
            if opts.json {
                print_json(&list)?;
            } else if list.is_empty() {
                println!("(no questions)");
            } else {
                for q in list {
                    println!(
                        "{}\t{}\t{}\t{}",
                        q.id,
                        q.status.as_str(),
                        q.session_id,
                        q.prompt
                    );
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        "answer" => {
            let question_id = rest
                .first()
                .context("usage: loom question answer <question-id> [--option <id-or-label>]... [--text <custom>]")?
                .clone();
            let mut selected_ids = Vec::new();
            let mut custom_text = None;
            let mut i = 1;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--option" | "-o" => selected_ids.push(next_arg(rest, &mut i, "--option")?),
                    "--text" | "-t" => custom_text = Some(next_arg(rest, &mut i, "--text")?),
                    other => bail!("unknown flag for `question answer`: {other}"),
                }
                i += 1;
            }
            let q: Question = client.call(
                "question.answer",
                &QuestionAnswerParams {
                    question_id,
                    selected_ids,
                    custom_text,
                },
            )?;
            if opts.json {
                print_json(&q)?;
            } else {
                println!("answered {}", q.id);
            }
            Ok(ExitCode::SUCCESS)
        }
        "dismiss" => {
            let question_id = rest
                .first()
                .context("usage: loom question dismiss <question-id>")?
                .clone();
            let q: Question = client.call("question.dismiss", &QuestionIdParams { question_id })?;
            if opts.json {
                print_json(&q)?;
            } else {
                println!("dismissed {}", q.id);
            }
            Ok(ExitCode::SUCCESS)
        }
        other => bail!("unknown `question` subcommand '{other}' (expected: list, answer, dismiss)"),
    }
}

fn print_remote_status(st: &Value) {
    let enabled = st["enabled"].as_bool().unwrap_or(false);
    if !enabled {
        println!("Remote Control is off (turn it on with `loom remote on`)");
        return;
    }
    match st["address"].as_str() {
        Some(addr) => println!("listening on {addr}"),
        None => println!(
            "not running: {}",
            st["error"].as_str().unwrap_or("unknown error")
        ),
    }
    if let Some(fp) = st["fingerprint"].as_str() {
        println!("certificate sha256 {fp}");
    }
    let conns = st["connections"].as_array().cloned().unwrap_or_default();
    if conns.is_empty() {
        println!("no phones connected");
    }
    for c in conns {
        println!(
            "connected: {} ({}) from {}",
            c["device_name"].as_str().unwrap_or("?"),
            c["device_id"].as_str().unwrap_or("?"),
            c["ip"].as_str().unwrap_or("?")
        );
    }
}

fn run_remote(client: &mut ControlClient, opts: &GlobalOpts, args: &[String]) -> Result<ExitCode> {
    let usage = "usage: loom remote <status|on|off|pair|devices|revoke <device-id>>";
    match args.first().map(String::as_str) {
        Some("status") | None => {
            let st: Value = client.call("remote.status", &json!({}))?;
            if opts.json {
                print_json(&st)?;
            } else {
                print_remote_status(&st);
            }
        }
        Some(on @ ("on" | "off")) => {
            let st: Value = client.call("remote.enable", &json!({"enabled": on == "on"}))?;
            if opts.json {
                print_json(&st)?;
            } else {
                print_remote_status(&st);
            }
        }
        Some("pair") => {
            let p: Value = client.call("remote.pair", &json!({}))?;
            if opts.json {
                print_json(&p)?;
                return Ok(ExitCode::SUCCESS);
            }
            let uri = p["uri"].as_str().context("missing pairing link")?;
            let code = p["code"].as_str().unwrap_or_default();
            print!("{}", loom_core::qr::QrMatrix::encode(uri)?.to_terminal_string());
            println!();
            println!("Scan with the Loom app, or enter the code by hand:");
            if code.len() == 8 {
                println!("  code: {}-{}", &code[..4], &code[4..]);
            }
            println!("  link: {uri}");
            println!("The code works once and expires in 5 minutes.");
        }
        Some("devices" | "ls") => {
            let devices: Value = client.call("remote.devices", &json!({}))?;
            if opts.json {
                print_json(&devices)?;
            } else {
                let list = devices.as_array().cloned().unwrap_or_default();
                if list.is_empty() {
                    println!("(no paired phones)");
                }
                for d in list {
                    println!(
                        "{}\t{}\tlast seen {}",
                        d["id"].as_str().unwrap_or("?"),
                        d["name"].as_str().unwrap_or("?"),
                        d["last_ip"].as_str().unwrap_or("never")
                    );
                }
            }
        }
        Some("revoke" | "remove") => {
            let device_id = args.get(1).context("usage: loom remote revoke <device-id>")?;
            let res: Value = client.call("remote.revoke", &json!({"device_id": device_id}))?;
            if opts.json {
                print_json(&res)?;
            } else {
                println!("revoked {device_id}");
            }
        }
        Some(other) => bail!("unknown `remote` subcommand '{other}' ({usage})"),
    }
    Ok(ExitCode::SUCCESS)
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
