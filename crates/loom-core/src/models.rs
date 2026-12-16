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
    pub url: Option<String>,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnitStatus {
    Active,
    Archived,
}

impl UnitStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            UnitStatus::Active => "active",
            UnitStatus::Archived => "archived",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "archived" => UnitStatus::Archived,
            _ => UnitStatus::Active,
        }
    }
}

/// A container for one effort: an optional ticket plus default host/cwd,
/// holding any number of sessions.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Unit {
    pub id: String,
    pub title: String,
    pub ticket_id: Option<String>,
    pub default_host_id: String,
    pub default_cwd: String,
    pub status: UnitStatus,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnitLinkKind {
    Related,
    /// `from_unit_id` blocks `to_unit_id`. Informational only.
    Blocks,
}

impl UnitLinkKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            UnitLinkKind::Related => "related",
            UnitLinkKind::Blocks => "blocks",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "blocks" => UnitLinkKind::Blocks,
            _ => UnitLinkKind::Related,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnitLink {
    pub from_unit_id: String,
    pub to_unit_id: String,
    pub kind: UnitLinkKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HarnessKind {
    Claude,
    OpenCode,
    Agy,
}

impl HarnessKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            HarnessKind::Claude => "claude",
            HarnessKind::OpenCode => "opencode",
            HarnessKind::Agy => "agy",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "opencode" => HarnessKind::OpenCode,
            "agy" => HarnessKind::Agy,
            _ => HarnessKind::Claude,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransportKind {
    Structured,
    RexPty,
}

impl TransportKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            TransportKind::Structured => "structured",
            TransportKind::RexPty => "rex_pty",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "rex_pty" => TransportKind::RexPty,
            _ => TransportKind::Structured,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Ready,
    Working,
    NeedsYou,
    Finished,
    Failed,
}

impl SessionStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            SessionStatus::Ready => "ready",
            SessionStatus::Working => "working",
            SessionStatus::NeedsYou => "needs_you",
            SessionStatus::Finished => "finished",
            SessionStatus::Failed => "failed",
        }
    }

    pub fn display_label(&self) -> &'static str {
        match self {
            SessionStatus::Ready => "Ready",
            SessionStatus::Working => "Working",
            SessionStatus::NeedsYou => "Needs you",
            SessionStatus::Finished => "Finished",
            SessionStatus::Failed => "Failed",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "working" => SessionStatus::Working,
            "needs_you" => SessionStatus::NeedsYou,
            "finished" => SessionStatus::Finished,
            "failed" => SessionStatus::Failed,
            _ => SessionStatus::Ready,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub unit_id: String,
    pub host_id: String,
    pub title: String,
    pub harness: HarnessKind,
    pub transport: TransportKind,
    pub model: String,
    pub mode: String,
    pub status: SessionStatus,
    pub harness_session_id: Option<String>,
    pub rex_block_id: Option<String>,
    pub cwd: String,
    pub worktree_path: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageRole {
    User,
    Assistant,
    Tool,
    Permission,
    System,
}

impl MessageRole {
    pub fn as_str(&self) -> &'static str {
        match self {
            MessageRole::User => "user",
            MessageRole::Assistant => "assistant",
            MessageRole::Tool => "tool",
            MessageRole::Permission => "permission",
            MessageRole::System => "system",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "user" => MessageRole::User,
            "assistant" => MessageRole::Assistant,
            "tool" => MessageRole::Tool,
            "permission" => MessageRole::Permission,
            _ => MessageRole::System,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub id: String,
    pub session_id: String,
    pub role: MessageRole,
    pub content_json: String,
    pub created_at: i64,
}
