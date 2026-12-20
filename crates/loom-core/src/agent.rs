//! Which coding-agent session (Claude Code, OpenCode, Antigravity) runs in a
//! Loom session, so restoring the Loom session can resume exactly that one.
//!
//! Nothing here guesses from directories or timestamps. A session id is only
//! recorded when it is known for certain:
//! - Loom launched the agent with a resume argv (`claude --resume <id>`), or
//! - the agent process running in the Loom terminal (found by the
//!   `LOOM_SESSION_ID` every process there inherits) names it: Claude Code's
//!   `~/.claude/sessions/<pid>.json`, an Antigravity presence lock it holds
//!   open, or a `--resume`/`--session` id on its command line.

use crate::history::{HistoryAgent, REMOTE_PYTHON_CMD};
use crate::hosts::ssh_exec_args;
use crate::models::{Host, HostKind};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::process::{Command, Stdio};

/// A coding-agent session known to have run in a Loom session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSession {
    pub agent: HistoryAgent,
    pub id: String,
}

impl AgentSession {
    /// The command that reopens this agent session.
    pub fn resume_argv(&self) -> Vec<String> {
        self.agent.resume_argv(&self.id)
    }

    /// The agent session a launch command resumes, if it names one
    /// (`claude --resume <id>`, `opencode --session <id>`, `agy --resume <id>`).
    pub fn from_argv(argv: &[String]) -> Option<Self> {
        let program = argv.first()?;
        let agent = agent_for_program(program)?;
        let id = session_id_from_args(agent, &argv[1..])?;
        Some(Self { agent, id })
    }
}

/// The agent a program name or path refers to.
pub fn agent_for_program(program: &str) -> Option<HistoryAgent> {
    let name = program.rsplit('/').next().unwrap_or(program).trim_start_matches('.');
    match name {
        "claude" => Some(HistoryAgent::Claude),
        "opencode" => Some(HistoryAgent::OpenCode),
        "agy" | "antigravity" => Some(HistoryAgent::Antigravity),
        _ => None,
    }
}

/// The session id named by an agent's command-line flags, if any.
pub fn session_id_from_args(agent: HistoryAgent, args: &[String]) -> Option<String> {
    let flags: &[&str] = match agent {
        HistoryAgent::Claude => &["--resume", "-r", "--session-id"],
        HistoryAgent::OpenCode => &["--session", "-s"],
        HistoryAgent::Antigravity => &["--resume", "-r"],
    };
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let value = if flags.contains(&arg.as_str()) {
            it.next().cloned()
        } else {
            arg.split_once('=')
                .filter(|(flag, _)| flag.starts_with("--") && flags.contains(flag))
                .map(|(_, v)| v.to_string())
        };
        if let Some(v) = value.map(|v| v.trim().to_string())
            && !v.is_empty()
            && !v.starts_with('-')
        {
            return Some(v);
        }
    }
    None
}

/// What runs in a Loom session's terminal right now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentProbe {
    /// No coding agent is running there.
    NoAgent,
    /// An agent is running and its session id is known.
    Known(AgentSession),
    /// An agent is running, but which session it has open can't be told.
    Unknown(HistoryAgent),
}

impl AgentProbe {
    /// The binding to store after this probe: `Some(Some(_))` records a known
    /// session, `Some(None)` clears a stale one (another agent took over and
    /// its session can't be identified), `None` keeps what was recorded.
    pub fn binding_update(&self) -> Option<Option<AgentSession>> {
        match self {
            AgentProbe::NoAgent => None,
            AgentProbe::Known(s) => Some(Some(s.clone())),
            AgentProbe::Unknown(_) => Some(None),
        }
    }
}

#[derive(Debug, Deserialize)]
struct RawProbe {
    agent: String,
    #[serde(default)]
    argv: Vec<String>,
    #[serde(default)]
    file_id: Option<String>,
}

/// Interprets the probe script's output.
pub fn parse_probe_json(stdout: &str) -> Result<AgentProbe> {
    let raw: Option<RawProbe> = serde_json::from_str(stdout.trim()).context("parse agent probe JSON")?;
    let Some(raw) = raw else {
        return Ok(AgentProbe::NoAgent);
    };
    let Some(agent) = HistoryAgent::parse(&raw.agent) else {
        return Ok(AgentProbe::NoAgent);
    };
    let id = raw
        .file_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| session_id_from_args(agent, raw.argv.get(1..).unwrap_or_default()));
    Ok(match id {
        Some(id) => AgentProbe::Known(AgentSession { agent, id }),
        None => AgentProbe::Unknown(agent),
    })
}

/// Read-only Python 3 script that finds the outermost coding agent whose
/// environment carries `LOOM_SESSION_ID = SID` and reports its argv plus any
/// session id the agent itself records for its pid. Linux only (`/proc`);
/// elsewhere it reports nothing.
const PROBE_SCRIPT: &str = r#"
import json, os

home = os.path.expanduser("~")
marker = b"LOOM_SESSION_ID=" + SID.encode()
AGENTS = {"claude": "claude", "opencode": "opencode", "agy": "agy", "antigravity": "agy"}

def read(path):
    try:
        with open(path, "rb") as f:
            return f.read()
    except OSError:
        return None

def stat(pid):
    raw = read("/proc/%d/stat" % pid)
    if not raw:
        return None, None
    fields = raw[raw.rindex(b")") + 2:].split()
    return int(fields[1]), fields[19].decode()

def agent_of(pid):
    raw = read("/proc/%d/cmdline" % pid)
    argv = [a.decode("utf-8", "replace") for a in (raw or b"").split(b"\0") if a]
    if not argv:
        return None, argv
    names = [os.path.basename(argv[0])]
    if names[0] in ("node", "bun", "deno") and len(argv) > 1:
        names.append(os.path.basename(argv[1]))
        argv = argv[1:]
    try:
        names.append(os.path.basename(os.readlink("/proc/%d/exe" % pid)))
    except OSError:
        pass
    for n in names:
        n = n.lstrip(".")
        if n in AGENTS:
            return AGENTS[n], argv
    return None, argv

found = {}
if os.path.isdir("/proc"):
    for entry in os.listdir("/proc"):
        if not entry.isdigit():
            continue
        pid = int(entry)
        env = read("/proc/%d/environ" % pid)
        if not env or marker not in env.split(b"\0"):
            continue
        agent, argv = agent_of(pid)
        if agent:
            ppid, start = stat(pid)
            found[pid] = (agent, argv, ppid, start)

def has_agent_ancestor(pid):
    seen = set()
    ppid = found[pid][2]
    while ppid and ppid > 1 and ppid not in seen:
        if ppid in found:
            return True
        seen.add(ppid)
        ppid = stat(ppid)[0]
    return False

roots = [pid for pid in found if not has_agent_ancestor(pid)]
out = None
if roots:
    pid = max(roots, key=lambda p: int(found[p][3] or 0))
    agent, argv, _, start = found[pid]
    file_id = None
    if agent == "claude":
        raw = read(os.path.join(home, ".claude", "sessions", "%d.json" % pid))
        try:
            data = json.loads(raw) if raw else {}
            proc_start = data.get("procStart")
            if proc_start is None or str(proc_start) == start:
                file_id = data.get("sessionId") or None
        except ValueError:
            pass
    elif agent == "agy":
        try:
            for fd in os.listdir("/proc/%d/fd" % pid):
                try:
                    target = os.readlink("/proc/%d/fd/%s" % (pid, fd))
                except OSError:
                    continue
                if "/antigravity-cli/presence/" in target and target.endswith(".lock"):
                    file_id = os.path.basename(target)[:-5]
                    break
        except OSError:
            pass
    out = {"agent": agent, "argv": argv, "file_id": file_id}
print(json.dumps(out))
"#;

fn probe_script(loom_session_id: &str) -> String {
    let sid = serde_json::to_string(loom_session_id).unwrap_or_else(|_| "\"\"".into());
    format!("SID = {sid}\n{PROBE_SCRIPT}")
}

/// Reports which agent session runs in the Loom session `loom_session_id` on
/// `host` (locally or over SSH).
pub fn probe_agent_session(host: &Host, loom_session_id: &str) -> Result<AgentProbe> {
    let cmd = if host.kind == HostKind::Ssh {
        let args = ssh_exec_args(host, REMOTE_PYTHON_CMD).context("missing ssh target")?;
        let mut c = Command::new("ssh");
        c.args(args);
        c
    } else {
        let mut c = Command::new("python3");
        c.arg("-");
        c
    };
    run_probe(cmd, loom_session_id)
}

fn run_probe(mut cmd: Command, loom_session_id: &str) -> Result<AgentProbe> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("start agent probe")?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(probe_script(loom_session_id).as_bytes());
    }
    let out = child.wait_with_output().context("read agent probe output")?;
    if !out.status.success() {
        bail!("agent probe failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    parse_probe_json(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(s: &[&str]) -> Vec<String> {
        s.iter().map(|a| a.to_string()).collect()
    }

    #[test]
    fn launch_argv_names_the_resumed_session() {
        let known = |a: &[&str]| AgentSession::from_argv(&argv(a));
        assert_eq!(
            known(&["claude", "--resume", "abc"]),
            Some(AgentSession { agent: HistoryAgent::Claude, id: "abc".into() })
        );
        assert_eq!(known(&["/usr/bin/claude", "--session-id=xyz"]).unwrap().id, "xyz");
        assert_eq!(
            known(&["opencode", "-s", "ses_1"]),
            Some(AgentSession { agent: HistoryAgent::OpenCode, id: "ses_1".into() })
        );
        assert_eq!(known(&["agy", "--resume", "c-1"]).unwrap().agent, HistoryAgent::Antigravity);
        // Round-trips with the resume command Loom launches.
        let s = AgentSession { agent: HistoryAgent::OpenCode, id: "ses_9".into() };
        assert_eq!(AgentSession::from_argv(&s.resume_argv()), Some(s));

        assert_eq!(known(&["claude"]), None, "fresh session, id unknown");
        assert_eq!(known(&["claude", "--resume"]), None, "picker, no id");
        assert_eq!(known(&["claude", "--resume", "--verbose"]), None);
        assert_eq!(known(&["opencode", "--resume", "x"]), None, "not an opencode flag");
        assert_eq!(known(&["vim", "--resume", "x"]), None);
        assert_eq!(known(&[]), None);
    }

    #[test]
    fn probe_output_prefers_the_agents_own_record() {
        assert_eq!(parse_probe_json("null").unwrap(), AgentProbe::NoAgent);
        assert_eq!(
            parse_probe_json(r#"{"agent":"claude","argv":["claude","--resume","old"],"file_id":"new"}"#).unwrap(),
            AgentProbe::Known(AgentSession { agent: HistoryAgent::Claude, id: "new".into() })
        );
        assert_eq!(
            parse_probe_json(r#"{"agent":"opencode","argv":["opencode","--session","ses_2"],"file_id":null}"#)
                .unwrap(),
            AgentProbe::Known(AgentSession { agent: HistoryAgent::OpenCode, id: "ses_2".into() })
        );
        assert_eq!(
            parse_probe_json(r#"{"agent":"opencode","argv":["opencode"]}"#).unwrap(),
            AgentProbe::Unknown(HistoryAgent::OpenCode)
        );
        assert_eq!(
            parse_probe_json(r#"{"agent":"mystery","argv":[]}"#).unwrap(),
            AgentProbe::NoAgent
        );
        assert!(parse_probe_json("garbage").is_err());

        assert_eq!(AgentProbe::NoAgent.binding_update(), None);
        assert_eq!(AgentProbe::Unknown(HistoryAgent::Claude).binding_update(), Some(None));
    }

    /// Spawns fake agents (symlinks to `sleep`/`sh`) tagged with a Loom session
    /// id and checks the probe finds the right process and session id.
    #[cfg(target_os = "linux")]
    #[test]
    fn probe_finds_agent_processes_in_a_loom_session() {
        use std::os::unix::fs::symlink;
        use std::process::Child;

        let root = std::env::temp_dir().join(format!("loom-agent-probe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(root.join(".claude/sessions")).unwrap();
        symlink("/bin/sleep", bin.join("claude")).unwrap();
        symlink("/bin/sh", bin.join("opencode")).unwrap();

        let probe = |sid: &str| {
            let mut cmd = Command::new("python3");
            cmd.arg("-").env("HOME", &root);
            run_probe(cmd, sid).unwrap()
        };
        let spawn = |sid: &str, program: &str, args: &[&str]| -> Child {
            Command::new(bin.join(program))
                .args(args)
                .env("LOOM_SESSION_ID", sid)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap()
        };
        let mut children = Vec::new();

        assert_eq!(probe("s-none"), AgentProbe::NoAgent);

        // Claude records its session id per pid; that wins over argv.
        let c = spawn("s-claude", "claude", &["30"]);
        let pid = c.id();
        children.push(c);
        std::fs::write(
            root.join(format!(".claude/sessions/{pid}.json")),
            format!(r#"{{"pid":{pid},"sessionId":"claude-live"}}"#),
        )
        .unwrap();
        assert_eq!(
            probe("s-claude"),
            AgentProbe::Known(AgentSession { agent: HistoryAgent::Claude, id: "claude-live".into() })
        );

        // A pid file left by a dead process that reused the pid is ignored.
        std::fs::write(
            root.join(format!(".claude/sessions/{pid}.json")),
            format!(r#"{{"pid":{pid},"sessionId":"stale","procStart":"1"}}"#),
        )
        .unwrap();
        assert_eq!(probe("s-claude"), AgentProbe::Unknown(HistoryAgent::Claude));

        // The outermost agent counts, not one it spawned (OpenCode running
        // Claude as a subprocess is still an OpenCode session).
        let claude = bin.join("claude").to_string_lossy().into_owned();
        children.push(spawn("s-nested", "opencode", &["-c", &format!("{claude} 30; :")]));
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert_eq!(probe("s-nested"), AgentProbe::Unknown(HistoryAgent::OpenCode));

        // Other Loom sessions' agents are not ours.
        assert_eq!(probe("s-elsewhere"), AgentProbe::NoAgent);

        for mut c in children {
            let _ = c.kill();
            let _ = c.wait();
        }
        let _ = std::process::Command::new("pkill").args(["-f", &claude]).status();
        let _ = std::fs::remove_dir_all(&root);
    }
}
