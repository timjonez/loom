use serde::{Deserialize, Serialize};

pub const DEFAULT_PROFILE_ID: &str = "default";

pub fn default_profile_id() -> String {
    DEFAULT_PROFILE_ID.to_string()
}

/// A workspace profile (e.g. "Work" or "Personal") that scopes workstreams,
/// tickets, tracker configuration, and remote servers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub created_at: i64,
    pub updated_at: i64,
}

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

/// A read-only issue synced from an external tracker.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Ticket {
    pub id: String,
    /// Id of the tracker plugin that synced this ticket, e.g. `linear`.
    pub provider: String,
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
    #[serde(default = "default_profile_id")]
    pub profile_id: String,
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
    /// Desktop notifications are off for every session in this workstream.
    #[serde(default)]
    pub muted: bool,
    /// Free-form notes about the effort; empty when unset.
    #[serde(default)]
    pub details: String,
    #[serde(default = "default_profile_id")]
    pub profile_id: String,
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
    /// Desktop notifications are off for this session.
    #[serde(default)]
    pub muted: bool,
    /// The coding-agent session last known to run here, which restoring the
    /// session resumes. Only its own setter writes it, never upserts.
    #[serde(default)]
    pub agent_session: Option<crate::agent::AgentSession>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl Session {
    pub fn is_archived(&self) -> bool {
        self.archived_at.is_some()
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionOption {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default)]
    pub recommended: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuestionStatus {
    Pending,
    Answered,
    Dismissed,
    Expired,
}

impl QuestionStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            QuestionStatus::Pending => "pending",
            QuestionStatus::Answered => "answered",
            QuestionStatus::Dismissed => "dismissed",
            QuestionStatus::Expired => "expired",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "answered" => QuestionStatus::Answered,
            "dismissed" => QuestionStatus::Dismissed,
            "expired" => QuestionStatus::Expired,
            _ => QuestionStatus::Pending,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionAnswer {
    #[serde(default)]
    pub selected_ids: Vec<String>,
    #[serde(default)]
    pub selected_labels: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_text: Option<String>,
}

/// A phone or other client paired with Loom Remote Control. Only a hash of
/// its token is kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteDevice {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing, default)]
    pub token_hash: String,
    #[serde(default)]
    pub last_seen_at: Option<i64>,
    #[serde(default)]
    pub last_ip: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// A structured question queued by an agent session for the user to answer in
/// the Inbox.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    pub id: String,
    pub session_id: String,
    pub workstream_id: String,
    pub prompt: String,
    #[serde(default)]
    pub context: String,
    #[serde(default)]
    pub options: Vec<QuestionOption>,
    #[serde(default)]
    pub multi_select: bool,
    #[serde(default = "default_true")]
    pub allow_custom: bool,
    pub status: QuestionStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<QuestionAnswer>,
    pub created_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_at: Option<i64>,
}
