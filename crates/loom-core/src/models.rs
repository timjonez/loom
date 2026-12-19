use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostKind {
    Local,
    Ssh,
}

impl HostKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            HostKind::Local => "local",
            HostKind::Ssh => "ssh",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "ssh" => HostKind::Ssh,
            _ => HostKind::Local,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Host {
    pub id: String,
    pub name: String,
    pub kind: HostKind,
    pub ssh_uri: Option<String>,
    pub rex_enabled: bool,
    pub default_repo_root: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TicketProvider {
    Linear,
    Huly,
}

impl TicketProvider {
    pub fn as_str(&self) -> &'static str {
        match self {
            TicketProvider::Linear => "linear",
            TicketProvider::Huly => "huly",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            TicketProvider::Linear => "Linear",
            TicketProvider::Huly => "Huly",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "huly" => TicketProvider::Huly,
            _ => TicketProvider::Linear,
        }
    }
}

/// A read-only issue synced from an external tracker.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Ticket {
    pub id: String,
    pub provider: TicketProvider,
    pub external_id: Option<String>,
    pub external_key: String,
    pub title: String,
    pub description: String,
    pub status: String,
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub priority: Option<String>,
    #[serde(default)]
    pub assignee: Option<String>,
    #[serde(default)]
    pub labels: Vec<String>,
    pub url: Option<String>,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkstreamStatus {
    Active,
    Archived,
}

impl WorkstreamStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            WorkstreamStatus::Active => "active",
            WorkstreamStatus::Archived => "archived",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "archived" => WorkstreamStatus::Archived,
            _ => WorkstreamStatus::Active,
        }
    }
}

/// A container for one effort: an optional ticket plus default host/cwd,
/// holding any number of sessions.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Workstream {
    pub id: String,
    pub title: String,
    pub ticket_id: Option<String>,
    pub default_host_id: String,
    pub default_cwd: String,
    pub status: WorkstreamStatus,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkstreamLinkKind {
    Related,
    /// `from_workstream_id` blocks `to_workstream_id`. Informational only.
    Blocks,
}

impl WorkstreamLinkKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            WorkstreamLinkKind::Related => "related",
            WorkstreamLinkKind::Blocks => "blocks",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "blocks" => WorkstreamLinkKind::Blocks,
            _ => WorkstreamLinkKind::Related,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkstreamLink {
    pub from_workstream_id: String,
    pub to_workstream_id: String,
    pub kind: WorkstreamLinkKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Ready,
    Working,
    /// The agent finished its turn and is waiting for the next prompt.
    Idle,
    NeedsYou,
    Finished,
    Failed,
}

impl SessionStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            SessionStatus::Ready => "ready",
            SessionStatus::Working => "working",
            SessionStatus::Idle => "idle",
            SessionStatus::NeedsYou => "needs_you",
            SessionStatus::Finished => "finished",
            SessionStatus::Failed => "failed",
        }
    }

    pub fn display_label(&self) -> &'static str {
        match self {
            SessionStatus::Ready => "Ready",
            SessionStatus::Working => "Working",
            SessionStatus::Idle => "Idle",
            SessionStatus::NeedsYou => "Needs you",
            SessionStatus::Finished => "Finished",
            SessionStatus::Failed => "Failed",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "working" => SessionStatus::Working,
            "idle" => SessionStatus::Idle,
            "needs_you" => SessionStatus::NeedsYou,
            "finished" => SessionStatus::Finished,
            "failed" => SessionStatus::Failed,
            _ => SessionStatus::Ready,
        }
    }

    /// The harness process is alive: working, idle or waiting on the user.
    pub fn is_running(&self) -> bool {
        matches!(
            self,
            SessionStatus::Working | SessionStatus::Idle | SessionStatus::NeedsYou
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub workstream_id: String,
    pub host_id: String,
    pub title: String,
    pub status: SessionStatus,
    /// The Rex session and block the terminal runs in, when the host has Rex.
    pub rex_session_id: Option<String>,
    pub rex_block_id: Option<String>,
    pub cwd: String,
    pub worktree_path: Option<String>,
    /// When the user archived (hid) this session; `None` while it's visible.
    #[serde(default)]
    pub archived_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl Session {
    pub fn is_archived(&self) -> bool {
        self.archived_at.is_some()
    }
}
