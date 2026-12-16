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
    Local,
    Linear,
    Huly,
}

impl TicketProvider {
    pub fn as_str(&self) -> &'static str {
        match self {
            TicketProvider::Local => "local",
            TicketProvider::Linear => "linear",
            TicketProvider::Huly => "huly",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "linear" => TicketProvider::Linear,
            "huly" => TicketProvider::Huly,
            _ => TicketProvider::Local,
        }
    }
}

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
    pub default_host_id: Option<String>,
    pub workspace_path: Option<String>,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum NodeRole {
    Head,
    Thread,
    Waiting,
}

impl NodeRole {
    pub fn as_str(&self) -> &'static str {
        match self {
            NodeRole::Head => "HEAD",
            NodeRole::Thread => "THREAD",
            NodeRole::Waiting => "WAITING",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "HEAD" => NodeRole::Head,
            "WAITING" => NodeRole::Waiting,
            _ => NodeRole::Thread,
        }
    }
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
    WaitingOnSibling,
    Ready,
    Working,
    NeedsYou,
    Finished,
    Failed,
}

impl SessionStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            SessionStatus::WaitingOnSibling => "waiting_on_sibling",
            SessionStatus::Ready => "ready",
            SessionStatus::Working => "working",
            SessionStatus::NeedsYou => "needs_you",
            SessionStatus::Finished => "finished",
            SessionStatus::Failed => "failed",
        }
    }

    pub fn display_label(&self) -> &'static str {
        match self {
            SessionStatus::WaitingOnSibling => "Waiting on sibling",
            SessionStatus::Ready => "Ready",
            SessionStatus::Working => "Working",
            SessionStatus::NeedsYou => "Needs you",
            SessionStatus::Finished => "Finished",
            SessionStatus::Failed => "Failed",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "waiting_on_sibling" => SessionStatus::WaitingOnSibling,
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
    pub ticket_id: String,
    pub host_id: String,
    pub node_role: NodeRole,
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
pub enum EdgeType {
    Tree,
    Dependency,
}

impl EdgeType {
    pub fn as_str(&self) -> &'static str {
        match self {
            EdgeType::Tree => "tree",
            EdgeType::Dependency => "dependency",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "dependency" => EdgeType::Dependency,
            _ => EdgeType::Tree,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionEdge {
    pub parent_id: String,
    pub child_id: String,
    pub edge_type: EdgeType,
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
