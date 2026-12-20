//! Past agent session discovery across local and SSH hosts.
//!
//! Discovers resumable sessions from Claude Code (`~/.claude/projects/*/*.jsonl`),
//! OpenCode (`~/.local/share/opencode/opencode.db`), and Antigravity
//! (`~/.gemini/antigravity-cli/conversation_summaries.db`), matching the
//! read-only discovery pattern used by Herdr desktop.

use crate::hosts::ssh_exec_args;
use crate::models::{Host, HostKind};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::process::{Command, Stdio};

/// Maximum sessions returned per host by the discovery script.
pub const MAX_PER_HOST: usize = 600;

/// Which agent harness owns a historical session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HistoryAgent {
    Claude,
    OpenCode,
    #[serde(rename = "agy")]
    Antigravity,
}

impl HistoryAgent {
    pub const ALL: [HistoryAgent; 3] = [
        HistoryAgent::Claude,
        HistoryAgent::OpenCode,
        HistoryAgent::Antigravity,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            HistoryAgent::Claude => "Claude Code",
            HistoryAgent::OpenCode => "OpenCode",
            HistoryAgent::Antigravity => "Antigravity",
        }
    }

    /// Stable identifier, matching the serde name (`claude`, `opencode`, `agy`).
    pub fn as_str(self) -> &'static str {
        match self {
            HistoryAgent::Claude => "claude",
            HistoryAgent::OpenCode => "opencode",
            HistoryAgent::Antigravity => "agy",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        HistoryAgent::ALL.into_iter().find(|a| a.as_str() == s)
    }

    pub fn short_label(self) -> &'static str {
        match self {
            HistoryAgent::Claude => "Claude",
            HistoryAgent::OpenCode => "OpenCode",
            HistoryAgent::Antigravity => "Agy",
        }
    }

    /// Command arguments to reopen `session_id` in its harness.
    pub fn resume_argv(self, session_id: &str) -> Vec<String> {
        match self {
            HistoryAgent::Claude => vec!["claude".into(), "--resume".into(), session_id.into()],
            HistoryAgent::OpenCode => vec!["opencode".into(), "--session".into(), session_id.into()],
            HistoryAgent::Antigravity => vec!["agy".into(), "--resume".into(), session_id.into()],
        }
    }
}

/// A resumable past agent session discovered on a host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistorySession {
    pub agent: HistoryAgent,
    pub id: String,
    pub title: String,
    pub dir: String,
    /// Last-modified timestamp in Unix epoch milliseconds.
    #[serde(rename = "time")]
    pub time_ms: i64,
}

impl HistorySession {
    pub fn resume_argv(&self) -> Vec<String> {
        self.agent.resume_argv(&self.id)
    }

    /// Shortens `/home/<user>/...` or `/Users/<user>/...` to `~/...`.
    pub fn short_dir(&self) -> String {
        short_dir(&self.dir)
    }

    /// Human-readable relative age (`just now`, `45m ago`, `2h ago`, `3d ago`, or `YYYY-MM-DD`).
    pub fn relative_time(&self, now_ms: i64) -> String {
        format_relative_time(self.time_ms, now_ms)
    }
}

/// Shortens `/home/<user>` or `/Users/<user>` prefixes to `~`.
pub fn short_dir(dir: &str) -> String {
    let trimmed = dir.trim();
    if trimmed.is_empty() {
        return "~".into();
    }
    for prefix in ["/home/", "/Users/"] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            return match rest.find('/') {
                Some(idx) => format!("~{}", &rest[idx..]),
                None => "~".into(),
            };
        }
    }
    trimmed.to_string()
}

/// Formats `time_ms` relative to `now_ms`.
pub fn format_relative_time(time_ms: i64, now_ms: i64) -> String {
    let diff_ms = now_ms.saturating_sub(time_ms);
    let mins = diff_ms / 60_000;
    if mins < 1 {
        return "just now".into();
    }
    if mins < 60 {
        return format!("{mins}m ago");
    }
    let hours = mins / 60;
    if hours < 24 {
        return format!("{hours}h ago");
    }
    let days = hours / 24;
    if days < 30 {
        return format!("{days}d ago");
    }
    let secs = time_ms / 1000;
    format_utc_date(secs)
}

/// Formats Unix epoch seconds as `YYYY-MM-DD` (Howard Hinnant's civil-from-days algorithm).
fn format_utc_date(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

/// Multi-word case-insensitive match across title, directory, host, harness, and extra metadata.
pub fn matches_query(
    session: &HistorySession,
    host_name: &str,
    extra: &str,
    query: &str,
) -> bool {
    let words: Vec<String> = query
        .split_whitespace()
        .map(|w| w.to_lowercase())
        .collect();
    if words.is_empty() {
        return true;
    }
    let haystack = format!(
        "{} {} {} {} {} {} {}",
        session.title,
        session.dir,
        session.short_dir(),
        host_name,
        session.agent.display_name(),
        session.agent.short_label(),
        extra,
    )
    .to_lowercase();
    words.iter().all(|w| haystack.contains(w))
}

/// Truncates a title to at most `max_chars` characters, appending `…` if truncated.
pub fn truncate_title(title: &str, max_chars: usize) -> String {
    let clean = title.trim();
    if max_chars == 0 {
        return String::new();
    }
    let count = clean.chars().count();
    if count <= max_chars {
        return clean.to_string();
    }
    let mut out: String = clean.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Derives a concise workstream title from a session directory.
/// Recognizes Loom worktree paths (`<repo>/.loom-worktrees/<id>`) and uses `<repo>`.
pub fn workstream_title_for_dir(dir: &str, fallback_title: &str) -> String {
    let trimmed = dir.trim().trim_end_matches('/');
    let effective = match trimmed.split_once("/.loom-worktrees/") {
        Some((repo_root, _)) if !repo_root.is_empty() => repo_root,
        _ => trimmed,
    };
    if let Some(name) = effective.rsplit('/').find(|s| !s.is_empty())
        && name != "~"
    {
        return name.to_string();
    }
    let fallback = truncate_title(fallback_title, 40);
    if fallback.is_empty() {
        "Resumed session".into()
    } else {
        fallback
    }
}

/// Whether `session_dir` matches `workstream_cwd` (exact match or inside it,
/// such as a `.loom-worktrees/...` checkout under the repo root).
pub fn dirs_related(workstream_cwd: &str, session_dir: &str) -> bool {
    let ws = workstream_cwd.trim().trim_end_matches('/');
    let sd = session_dir.trim().trim_end_matches('/');
    if ws.is_empty() || sd.is_empty() {
        return false;
    }
    if ws == sd {
        return true;
    }
    sd.strip_prefix(ws).is_some_and(|rest| rest.starts_with('/'))
}

/// Read-only Python 3 script that lists past Claude Code, OpenCode, and Antigravity
/// sessions on the target machine as a JSON array sorted newest first.
const DISCOVERY_SCRIPT: &str = r#"
import datetime, glob, json, os, re, sqlite3, urllib.parse

home = os.path.expanduser("~")
out = []

def clean_title(s):
    return " ".join(s.split())[:160]

# 1. Claude Code (~/.claude/projects/*/*.jsonl)
claude_files = sorted(
    glob.glob(os.path.join(home, ".claude", "projects", "*", "*.jsonl")),
    key=lambda p: os.path.getmtime(p) if os.path.exists(p) else 0,
    reverse=True,
)[:400]
pat = re.compile(rb'"(customTitle|aiTitle|lastPrompt)":"((?:[^"\\]|\\.)*)"')
cwd_pat = re.compile(rb'"cwd":"((?:[^"\\]|\\.)*)"')
dec = lambda b: json.loads(b'"' + b + b'"')
for f in claude_files:
    base = os.path.basename(f)
    if base.startswith("agent-") or not base.endswith(".jsonl"):
        continue
    try:
        data = open(f, "rb").read()
    except OSError:
        continue
    found = {}
    for m in pat.finditer(data):
        found[m.group(1)] = m.group(2)
    title_raw = found.get(b"customTitle") or found.get(b"aiTitle") or found.get(b"lastPrompt")
    if not title_raw:
        continue
    cwd_m = cwd_pat.search(data)
    try:
        title = clean_title(dec(title_raw))
        if not title:
            continue
        cwd = dec(cwd_m.group(1)) if cwd_m else ""
        out.append({
            "agent": "claude",
            "id": base[:-6],
            "title": title,
            "dir": cwd,
            "time": int(os.path.getmtime(f) * 1000),
        })
    except (ValueError, OSError):
        pass

# 2. OpenCode (~/.local/share/opencode/opencode.db)
oc_db = os.path.join(home, ".local", "share", "opencode", "opencode.db")
if os.path.exists(oc_db):
    try:
        con = sqlite3.connect("file:" + oc_db + "?mode=ro", uri=True, timeout=2)
        tables = {r[0] for r in con.execute("select name from sqlite_master where type='table'")}
        seen = set()
        for table in ("session_v2", "session"):
            if table not in tables:
                continue
            for sid, d, title, t in con.execute(
                f"select id, directory, title, time_updated from {table} "
                "where parent_id is null and time_archived is null "
                "order by time_updated desc limit 400"
            ):
                if sid in seen or not title:
                    continue
                seen.add(sid)
                t_ms = int(t * 1000) if t and t < 1_000_000_000_000 else int(t or 0)
                out.append({
                    "agent": "opencode",
                    "id": sid,
                    "title": clean_title(str(title)),
                    "dir": d or "",
                    "time": t_ms,
                })
        con.close()
    except sqlite3.Error:
        pass

# 3. Antigravity (~/.gemini/antigravity-cli/conversation_summaries.db)
agy_db = os.path.join(home, ".gemini", "antigravity-cli", "conversation_summaries.db")
if os.path.exists(agy_db):
    try:
        con = sqlite3.connect("file:" + agy_db + "?mode=ro", uri=True, timeout=2)
        tables = {r[0] for r in con.execute("select name from sqlite_master where type='table'")}
        if "conversation_summaries" in tables:
            for cid, title, uris_raw, modified in con.execute(
                "select conversation_id, title, workspace_uris, last_modified_time "
                "from conversation_summaries "
                "where (parent_conversation_id = '' or parent_conversation_id is null) "
                "and title != '' "
                "order by last_modified_time desc limit 400"
            ):
                title_clean = clean_title(str(title or ""))
                if not cid or not title_clean:
                    continue
                d = ""
                try:
                    uris = json.loads(uris_raw or "[]")
                    if isinstance(uris, list):
                        for u in uris:
                            if isinstance(u, str) and u:
                                d = urllib.parse.unquote(u[7:]) if u.startswith("file://") else u
                                break
                except ValueError:
                    pass
                t_ms = 0
                if isinstance(modified, (int, float)):
                    t_ms = int(modified * 1000) if modified < 1_000_000_000_000 else int(modified)
                elif isinstance(modified, str) and modified:
                    try:
                        norm = re.sub(r"(\.\d{6})\d+", r"\1", modified.strip().replace("Z", "+00:00"))
                        t_ms = int(datetime.datetime.fromisoformat(norm).timestamp() * 1000)
                    except ValueError:
                        t_ms = 0
                out.append({
                    "agent": "agy",
                    "id": cid,
                    "title": title_clean,
                    "dir": d,
                    "time": t_ms,
                })
        con.close()
    except sqlite3.Error:
        pass

out.sort(key=lambda s: -s["time"])
print(json.dumps(out[:600]))
"#;

pub(crate) const REMOTE_PYTHON_CMD: &str =
    "sh -c 'command -v python3 >/dev/null 2>&1 || exit 127; exec python3 -'";

/// Parses the JSON output produced by `DISCOVERY_SCRIPT`, skipping entries
/// with unknown agents or empty ids/titles and sorting newest first.
pub fn parse_history_json(stdout: &str) -> Result<Vec<HistorySession>> {
    let raw: Vec<serde_json::Value> =
        serde_json::from_str(stdout.trim()).context("parse session history JSON")?;
    let mut sessions = Vec::with_capacity(raw.len());
    for item in raw {
        let Ok(s) = serde_json::from_value::<HistorySession>(item) else {
            continue;
        };
        if s.id.trim().is_empty() || s.title.trim().is_empty() {
            continue;
        }
        sessions.push(s);
    }
    sessions.sort_by(|a, b| b.time_ms.cmp(&a.time_ms));
    sessions.truncate(MAX_PER_HOST);
    Ok(sessions)
}

/// Discovers past agent sessions on `host` (locally or over SSH).
pub fn list_history(host: &Host) -> Result<Vec<HistorySession>> {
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
    run_discovery_command(cmd, &host.name)
}

fn run_discovery_command(mut cmd: Command, host_name: &str) -> Result<Vec<HistorySession>> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("start history discovery on {host_name}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(DISCOVERY_SCRIPT.as_bytes());
    }
    let out = child
        .wait_with_output()
        .with_context(|| format!("read history output from {host_name}"))?;
    if !out.status.success() {
        if out.status.code() == Some(127) {
            bail!("python3 not found on {host_name}");
        }
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        bail!(
            "{}",
            if stderr.is_empty() {
                format!("Could not read history from {host_name}")
            } else {
                stderr
            }
        );
    }
    parse_history_json(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    #[test]
    fn agent_resume_commands_match_harnesses() {
        assert_eq!(
            HistoryAgent::Claude.resume_argv("abc-123"),
            vec!["claude", "--resume", "abc-123"]
        );
        assert_eq!(
            HistoryAgent::OpenCode.resume_argv("ses_xyz"),
            vec!["opencode", "--session", "ses_xyz"]
        );
        assert_eq!(
            HistoryAgent::Antigravity.resume_argv("conv-1"),
            vec!["agy", "--resume", "conv-1"]
        );
    }

    #[test]
    fn shortens_home_directories() {
        assert_eq!(short_dir("/home/tim/Projects/loom"), "~/Projects/loom");
        assert_eq!(short_dir("/home/tim"), "~");
        assert_eq!(short_dir("/Users/alice/src/app"), "~/src/app");
        assert_eq!(short_dir("/var/tmp/work"), "/var/tmp/work");
        assert_eq!(short_dir(""), "~");
    }

    #[test]
    fn formats_relative_times_and_dates() {
        let now = 1_797_734_944_000_i64; // 2026-12-20
        assert_eq!(format_relative_time(now - 20_000, now), "just now");
        assert_eq!(format_relative_time(now - 45 * 60_000, now), "45m ago");
        assert_eq!(format_relative_time(now - 3 * 3_600_000, now), "3h ago");
        assert_eq!(format_relative_time(now - 5 * 86_400_000, now), "5d ago");
        // 2026-01-15T00:00:00Z = 1768435200s
        assert_eq!(format_relative_time(1_768_435_200_000, now), "2026-01-15");
    }

    #[test]
    fn workstream_title_and_dir_matching() {
        assert_eq!(
            workstream_title_for_dir(
                "/home/tim/Projects/loom/.loom-worktrees/bd89b17a-69c02177",
                "Some title"
            ),
            "loom"
        );
        assert_eq!(
            workstream_title_for_dir("/home/tim/Projects/bible-app/", "Some title"),
            "bible-app"
        );
        assert_eq!(workstream_title_for_dir("", "Fix flaky tests"), "Fix flaky tests");

        assert!(dirs_related("/home/tim/Projects/loom", "/home/tim/Projects/loom"));
        assert!(dirs_related(
            "/home/tim/Projects/loom",
            "/home/tim/Projects/loom/.loom-worktrees/abc"
        ));
        assert!(!dirs_related(
            "/home/tim/Projects/loom",
            "/home/tim/Projects/loom-worktrees/abc"
        ));
    }

    #[test]
    fn multi_word_search_matches_across_fields() {
        let s = HistorySession {
            agent: HistoryAgent::OpenCode,
            id: "ses_1".into(),
            title: "Remote directory selection UX".into(),
            dir: "/home/tim/Projects/loom".into(),
            time_ms: 1000,
        };
        assert!(matches_query(&s, "devbox", "", ""));
        assert!(matches_query(&s, "devbox", "", "remote loom"));
        assert!(matches_query(&s, "devbox", "", "opencode devbox ux"));
        assert!(!matches_query(&s, "devbox", "", "claude remote"));
    }

    #[test]
    fn parses_json_and_ignores_unknown_agents() {
        let raw = r#"[
            {"agent":"claude","id":"c1","title":"Older","dir":"/tmp/a","time":100},
            {"agent":"unknown","id":"x","title":"Skip","dir":"/tmp","time":999},
            {"agent":"agy","id":"a1","title":"Newer","dir":"/tmp/b","time":200}
        ]"#;
        let list = parse_history_json(raw).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, "a1");
        assert_eq!(list[0].agent, HistoryAgent::Antigravity);
        assert_eq!(list[1].id, "c1");
    }

    #[test]
    fn discovery_script_reads_claude_opencode_and_agy_from_temp_home() {
        let root = std::env::temp_dir().join(format!("loom-history-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);

        // 1. Mock Claude Code JSONL (and an ignored subagent file)
        let claude_dir = root.join(".claude/projects/-home-tim-loom");
        std::fs::create_dir_all(&claude_dir).unwrap();
        std::fs::write(
            claude_dir.join("claude-sess-1.jsonl"),
            r#"{"cwd":"/home/tim/Projects/loom","lastPrompt":"Initial prompt"}
{"aiTitle":"Directory field file selector"}
"#,
        )
        .unwrap();
        std::fs::write(
            claude_dir.join("agent-sub-1.jsonl"),
            r#"{"cwd":"/home/tim/Projects/loom","lastPrompt":"Subagent prompt"}"#,
        )
        .unwrap();

        // 2. Mock OpenCode SQLite DB
        let oc_dir = root.join(".local/share/opencode");
        std::fs::create_dir_all(&oc_dir).unwrap();
        let oc_conn = Connection::open(oc_dir.join("opencode.db")).unwrap();
        oc_conn
            .execute_batch(
                "CREATE TABLE session (id TEXT, parent_id TEXT, directory TEXT, title TEXT, time_updated INTEGER, time_archived INTEGER);
                 INSERT INTO session VALUES ('ses_oc1', NULL, '/home/tim/Projects/loom', 'Restoring archived session contents', 1797730000000, NULL);
                 INSERT INTO session VALUES ('ses_sub', 'ses_oc1', '/home/tim/Projects/loom', 'Child session', 1797730001000, NULL);
                 INSERT INTO session VALUES ('ses_arch', NULL, '/home/tim/Projects/loom', 'Archived one', 1797730002000, 1797730003000);",
            )
            .unwrap();
        drop(oc_conn);

        // 3. Mock Antigravity SQLite DB
        let agy_dir = root.join(".gemini/antigravity-cli");
        std::fs::create_dir_all(&agy_dir).unwrap();
        let agy_conn = Connection::open(agy_dir.join("conversation_summaries.db")).unwrap();
        agy_conn
            .execute_batch(
                "CREATE TABLE conversation_summaries (conversation_id TEXT, title TEXT, workspace_uris TEXT, last_modified_time TEXT, parent_conversation_id TEXT);
                 INSERT INTO conversation_summaries VALUES ('agy-1', 'Arch Linux CI Packaging', '[\"file:///home/tim/Projects/my%20app\"]', '2026-12-20 02:49:15.372486778+00:00', '');
                 INSERT INTO conversation_summaries VALUES ('agy-child', 'Subagent work', '[\"file:///home/tim/Projects/loom\"]', '2026-12-20 02:50:00+00:00', 'agy-1');",
            )
            .unwrap();
        drop(agy_conn);

        let mut cmd = Command::new("python3");
        cmd.arg("-").env("HOME", &root);
        let list = run_discovery_command(cmd, "local").unwrap();

        assert_eq!(list.len(), 3, "got: {list:#?}");
        let by_id = |id: &str| list.iter().find(|s| s.id == id).unwrap();

        let c = by_id("claude-sess-1");
        assert_eq!(c.agent, HistoryAgent::Claude);
        assert_eq!(c.title, "Directory field file selector");
        assert_eq!(c.dir, "/home/tim/Projects/loom");

        let oc = by_id("ses_oc1");
        assert_eq!(oc.agent, HistoryAgent::OpenCode);
        assert_eq!(oc.title, "Restoring archived session contents");
        assert_eq!(oc.time_ms, 1_797_730_000_000);

        let agy = by_id("agy-1");
        assert_eq!(agy.agent, HistoryAgent::Antigravity);
        assert_eq!(agy.title, "Arch Linux CI Packaging");
        assert_eq!(agy.dir, "/home/tim/Projects/my app");
        assert!(agy.time_ms > 1_700_000_000_000);

        // Also verify REMOTE_PYTHON_CMD runs cleanly under installed login shells.
        for shell in ["sh", "bash", "zsh", "fish"] {
            let mut sh_cmd = Command::new(shell);
            sh_cmd.arg("-c").arg(REMOTE_PYTHON_CMD).env("HOME", &root);
            let Ok(res) = run_discovery_command(sh_cmd, shell) else {
                continue;
            };
            assert_eq!(res.len(), 3, "shell={shell}");
        }

        let _ = std::fs::remove_dir_all(&root);
    }
}
