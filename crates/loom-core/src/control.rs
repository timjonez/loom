//! Wire protocol and client for Loom's local control socket.
//!
//! Any session (or external script) can connect to the Unix domain socket at
//! `$LOOM_CONTROL_SOCK` (or [`default_socket_path`]) and exchange
//! newline-delimited JSON requests and responses to inspect and manage Loom
//! workstreams and sessions.

use crate::models::{
    Question, QuestionStatus, SessionStatus, WorkstreamLinkKind, WorkstreamStatus,
    default_profile_id,
};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::path::{Path, PathBuf};

pub const ENV_SESSION_ID: &str = "LOOM_SESSION_ID";
pub const ENV_WORKSTREAM_ID: &str = "LOOM_WORKSTREAM_ID";
pub const ENV_CONTROL_SOCK: &str = "LOOM_CONTROL_SOCK";

pub fn default_socket_path() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir).join("loom").join("control.sock");
    }
    let user = std::env::var("USER").unwrap_or_else(|_| "user".into());
    PathBuf::from(format!("/tmp/loom-{user}")).join("control.sock")
}

/// Resolves the control socket path from `$LOOM_CONTROL_SOCK`, falling back to
/// [`default_socket_path`].
pub fn resolve_socket_path() -> PathBuf {
    std::env::var_os(ENV_CONTROL_SOCK)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(default_socket_path)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ControlRequest {
    pub id: u64,
    pub method: String,
    #[serde(default)]
    pub params: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ControlResponse {
    pub id: u64,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl ControlResponse {
    pub fn ok(id: u64, result: serde_json::Value) -> Self {
        Self {
            id,
            ok: true,
            result: Some(result),
            error: None,
        }
    }

    pub fn err(id: u64, error: impl Into<String>) -> Self {
        Self {
            id,
            ok: false,
            result: None,
            error: Some(error.into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerInfo {
    pub server_id: String,
    pub name: String,
    pub hostname: String,
    pub loom_version: String,
    pub protocol: u32,
    pub rex_available: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionView {
    pub id: String,
    pub workstream_id: String,
    pub host_id: String,
    pub title: String,
    pub status: SessionStatus,
    pub cwd: String,
    pub worktree_path: Option<String>,
    pub attached: bool,
    pub persistent: bool,
    #[serde(default)]
    pub muted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileCreateParams {
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileUpdateParams {
    pub profile_id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileDeleteParams {
    pub profile_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkstreamView {
    pub id: String,
    pub title: String,
    pub ticket_id: Option<String>,
    pub default_host_id: String,
    pub default_cwd: String,
    pub status: WorkstreamStatus,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub details: String,
    #[serde(default = "default_profile_id")]
    pub profile_id: String,
    pub session_count: usize,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkstreamDetail {
    pub workstream: WorkstreamView,
    pub sessions: Vec<SessionView>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WorkstreamListParams {
    #[serde(default)]
    pub include_archived: bool,
    #[serde(default)]
    pub profile_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkstreamGetParams {
    pub workstream_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkstreamCreateParams {
    pub title: String,
    #[serde(default)]
    pub host_id: Option<String>,
    pub cwd: String,
    #[serde(default)]
    pub details: Option<String>,
    #[serde(default)]
    pub profile_id: Option<String>,
}

/// Changes only the fields that are set.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WorkstreamUpdateParams {
    pub workstream_id: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub host_id: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub muted: Option<bool>,
    /// An empty string clears the details.
    #[serde(default)]
    pub details: Option<String>,
    #[serde(default)]
    pub profile_id: Option<String>,
}

/// Attaches a ticket (by id or key, e.g. `ENG-12`), or detaches when `None`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkstreamTicketParams {
    pub workstream_id: String,
    #[serde(default)]
    pub ticket: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkstreamArchiveParams {
    pub workstream_id: String,
    /// Leave every session worktree on disk. Otherwise clean ones are removed
    /// and ones with uncommitted or unpushed work are kept.
    #[serde(default)]
    pub keep_worktrees: bool,
    /// Force-remove worktrees even if they have uncommitted or unpushed changes.
    #[serde(default)]
    pub force_worktrees: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorktreeInspectItem {
    pub session_id: String,
    pub session_title: String,
    pub repo_cwd: String,
    pub worktree_path: String,
    pub state: Result<crate::worktree::WorktreeState, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DirListParams {
    #[serde(default)]
    pub path: String,
}

/// One chunk of a file being sent to the server. Leave `upload_id` out of the
/// first chunk, then repeat the one it returns with the same `name`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileUploadParams {
    #[serde(default)]
    pub upload_id: Option<String>,
    pub name: String,
    /// Bytes sent before this chunk.
    #[serde(default)]
    pub offset: u64,
    pub data_b64: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileUploadResult {
    pub upload_id: String,
    /// Where the file is on the server.
    pub path: String,
    /// Bytes received so far.
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TicketIdParams {
    pub ticket_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TicketCommentParams {
    pub ticket_id: String,
    pub body: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkstreamArchiveResult {
    pub workstream: WorkstreamView,
    pub removed_worktrees: Vec<String>,
    /// Worktrees left on disk, with the reason.
    pub kept_worktrees: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkstreamLinkParams {
    pub from_workstream_id: String,
    pub to_workstream_id: String,
    #[serde(default = "default_link_kind")]
    pub kind: WorkstreamLinkKind,
}

fn default_link_kind() -> WorkstreamLinkKind {
    WorkstreamLinkKind::Related
}

/// Removes the link between two workstreams, in either direction.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkstreamUnlinkParams {
    pub workstream_id: String,
    pub other_workstream_id: String,
}

/// Changes only the fields that are set.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SessionUpdateParams {
    pub session_id: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub muted: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SessionListParams {
    #[serde(default)]
    pub workstream_id: Option<String>,
    #[serde(default)]
    pub status: Option<SessionStatus>,
    #[serde(default)]
    pub include_archived: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionIdParams {
    pub session_id: String,
}

/// Brings an archived session back into its workstream.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionRestoreParams {
    pub session_id: String,
    /// Also start it, resuming its recorded coding-agent session if it has one.
    #[serde(default)]
    pub launch: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionCreateParams {
    pub workstream_id: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub host_id: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub use_worktree: bool,
    #[serde(default)]
    pub command: Vec<String>,
    #[serde(default = "default_true")]
    pub launch: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionLaunchParams {
    pub session_id: String,
    #[serde(default)]
    pub command: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionReadParams {
    pub session_id: String,
    #[serde(default)]
    pub lines: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionReadResult {
    pub session_id: String,
    pub status: SessionStatus,
    pub attached: bool,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionSendParams {
    pub session_id: String,
    pub data: String,
    #[serde(default = "default_true")]
    pub enter: bool,
}

/// Raw input for a session's terminal, sent as-is (no Enter is added), for
/// keys such as Esc (`"\u001b"`), Ctrl+C (`"\u0003"`) or arrows.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionInputParams {
    pub session_id: String,
    pub data: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionWaitParams {
    pub session_ids: Vec<String>,
    /// Target statuses. When empty, defaults to `[Idle, NeedsYou, Finished, Failed]`.
    #[serde(default)]
    pub statuses: Vec<SessionStatus>,
    /// Return as soon as any listed session matches (true), or wait for all (false).
    #[serde(default)]
    pub any: bool,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub include_lines: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionWaitEntry {
    pub session: SessionView,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionWaitResult {
    pub timed_out: bool,
    pub sessions: Vec<SessionWaitEntry>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WhoamiParams {
    #[serde(default)]
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WhoamiResult {
    pub socket: String,
    pub session: Option<SessionView>,
    pub workstream: Option<WorkstreamView>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuestionOptionInput {
    #[serde(default)]
    pub id: Option<String>,
    pub label: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub recommended: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuestionAskParams {
    #[serde(default)]
    pub session_id: Option<String>,
    pub prompt: String,
    #[serde(default)]
    pub context: String,
    #[serde(default)]
    pub options: Vec<QuestionOptionInput>,
    #[serde(default)]
    pub multi_select: bool,
    #[serde(default = "default_true")]
    pub allow_custom: bool,
    #[serde(default = "default_true")]
    pub wait: bool,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuestionAskResult {
    pub question: Question,
    #[serde(default)]
    pub timed_out: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct QuestionListParams {
    #[serde(default)]
    pub status: Option<QuestionStatus>,
    #[serde(default)]
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuestionIdParams {
    pub question_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuestionAnswerParams {
    pub question_id: String,
    #[serde(default)]
    pub selected_ids: Vec<String>,
    #[serde(default)]
    pub custom_text: Option<String>,
}

/// Default statuses waited on by `session.wait` when the caller omits them:
/// any non-working, non-ready state where an orchestrator should take action.
pub fn default_wait_statuses() -> Vec<SessionStatus> {
    vec![
        SessionStatus::Idle,
        SessionStatus::NeedsYou,
        SessionStatus::Finished,
        SessionStatus::Failed,
    ]
}

#[cfg(unix)]
pub mod client {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;

    pub struct ControlClient {
        reader: BufReader<UnixStream>,
        writer: UnixStream,
        next_id: u64,
    }

    impl ControlClient {
        pub fn connect(path: &Path) -> Result<Self> {
            let stream = UnixStream::connect(path).with_context(|| {
                format!(
                    "connect to Loom control socket at {} (is Loom running?)",
                    path.display()
                )
            })?;
            let writer = stream.try_clone().context("clone control socket")?;
            Ok(Self {
                reader: BufReader::new(stream),
                writer,
                next_id: 1,
            })
        }

        pub fn connect_default() -> Result<Self> {
            Self::connect(&resolve_socket_path())
        }

        pub fn call<P: Serialize, R: DeserializeOwned>(
            &mut self,
            method: &str,
            params: &P,
        ) -> Result<R> {
            let id = self.next_id;
            self.next_id += 1;
            let req = ControlRequest {
                id,
                method: method.to_string(),
                params: serde_json::to_value(params).context("serialize params")?,
            };
            let mut line = serde_json::to_string(&req).context("serialize request")?;
            line.push('\n');
            self.writer
                .write_all(line.as_bytes())
                .context("write control request")?;
            self.writer.flush().context("flush control request")?;

            let mut resp_line = String::new();
            let n = self
                .reader
                .read_line(&mut resp_line)
                .context("read control response")?;
            if n == 0 {
                bail!("Loom control socket closed before replying");
            }
            let resp: ControlResponse =
                serde_json::from_str(&resp_line).context("parse control response")?;
            if !resp.ok {
                bail!(
                    "{}",
                    resp.error
                        .unwrap_or_else(|| "unknown control server error".into())
                );
            }
            let val = resp.result.unwrap_or(serde_json::Value::Null);
            serde_json::from_value(val).context("decode control response")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_request_and_response() {
        let req = ControlRequest {
            id: 7,
            method: "session.read".into(),
            params: serde_json::to_value(SessionReadParams {
                session_id: "s-1".into(),
                lines: Some(50),
            })
            .unwrap(),
        };
        let encoded = serde_json::to_string(&req).unwrap();
        let decoded: ControlRequest = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded.id, 7);
        assert_eq!(decoded.method, "session.read");

        let ok = ControlResponse::ok(7, serde_json::json!({"ok": true}));
        assert!(ok.ok);
        assert!(ok.error.is_none());

        let err = ControlResponse::err(7, "not found");
        assert!(!err.ok);
        assert_eq!(err.error.as_deref(), Some("not found"));
    }
}
