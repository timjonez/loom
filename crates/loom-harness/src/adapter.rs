use async_trait_or_box::BoxFuture;
use loom_core::models::{HarnessKind, Host, MessageRole, SessionStatus, TransportKind};
use tokio::sync::mpsc;

pub mod async_trait_or_box {
    use std::future::Future;
    use std::pin::Pin;
    pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
}

#[derive(Debug, Clone)]
pub struct LaunchConfig {
    pub session_id: String,
    pub harness: HarnessKind,
    pub transport: TransportKind,
    pub host: Host,
    pub cwd: String,
    pub model: String,
    pub mode: String,
    pub initial_prompt: Option<String>,
    pub resume_session_id: Option<String>,
    pub rex_block_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PermissionRequest {
    pub request_id: String,
    pub tool_name: String,
    pub summary: String,
    pub raw_json: String,
}

#[derive(Debug, Clone)]
pub enum HarnessEvent {
    StatusChanged(SessionStatus),
    Message {
        role: MessageRole,
        text: String,
        raw_json: String,
    },
    PermissionRequested(PermissionRequest),
    SessionIdAssigned(String),
    RexBlockAssigned(String),
    PtyBytes(Vec<u8>),
    Finished {
        exit_code: i32,
    },
}

#[derive(Debug, Clone)]
pub enum AdapterCommand {
    SendUserMessage(String),
    RespondPermission {
        request_id: String,
        allow: bool,
        always: bool,
    },
    SendPtyBytes(Vec<u8>),
    Stop,
}

pub struct RunningSession {
    pub cmd_tx: mpsc::Sender<AdapterCommand>,
}

pub trait HarnessAdapter: Send + Sync {
    fn spawn(
        &self,
        cfg: LaunchConfig,
        event_tx: mpsc::Sender<(String, HarnessEvent)>,
    ) -> BoxFuture<'static, anyhow::Result<RunningSession>>;
}
