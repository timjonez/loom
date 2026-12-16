use crate::acp::AcpAdapter;
use crate::adapter::{
    AdapterCommand, HarnessAdapter, HarnessEvent, LaunchConfig, PermissionRequest, RunningSession,
};
use crate::claude::ClaudeStreamAdapter;
use crate::rex::RexBackend;
use anyhow::Result;
use chrono::Utc;
use loom_core::models::{
    ChatMessage, HarnessKind, Host, MessageRole, Session, SessionStatus, TransportKind,
};
use loom_core::store::SqliteStore;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;
use vte::{Params, Perform};

const MAX_PTY_CHARS: usize = 32_768;

pub struct SessionManager {
    store: SqliteStore,
    running: Arc<Mutex<HashMap<String, RunningSession>>>,
    pending_permissions: Arc<Mutex<HashMap<String, PermissionRequest>>>,
    pty_buffers: Arc<Mutex<HashMap<String, String>>>,
    event_tx: mpsc::Sender<(String, HarnessEvent)>,
}

impl SessionManager {
    pub fn new(store: SqliteStore) -> (Self, mpsc::Receiver<(String, HarnessEvent)>) {
        let (event_tx, event_rx) = mpsc::channel(256);
        let mgr = Self {
            store,
            running: Arc::new(Mutex::new(HashMap::new())),
            pending_permissions: Arc::new(Mutex::new(HashMap::new())),
            pty_buffers: Arc::new(Mutex::new(HashMap::new())),
            event_tx,
        };
        (mgr, event_rx)
    }

    pub fn event_sender(&self) -> mpsc::Sender<(String, HarnessEvent)> {
        self.event_tx.clone()
    }

    pub async fn launch_session(&self, session: &Session, host: &Host, prompt: Option<String>) -> Result<()> {
        let cfg = LaunchConfig {
            session_id: session.id.clone(),
            harness: session.harness,
            transport: session.transport,
            host: host.clone(),
            cwd: session.worktree_path.clone().unwrap_or_else(|| session.cwd.clone()),
            model: session.model.clone(),
            mode: session.mode.clone(),
            initial_prompt: prompt.clone(),
            resume_session_id: session.harness_session_id.clone(),
            rex_block_id: session.rex_block_id.clone(),
        };

        if let Some(p) = prompt {
            if !p.is_empty() {
                let _ = self.store.append_message(&ChatMessage {
                    id: uuid::Uuid::new_v4().to_string(),
                    session_id: session.id.clone(),
                    role: MessageRole::User,
                    content_json: serde_json::json!({ "text": p }).to_string(),
                    created_at: Utc::now().timestamp(),
                });
            }
        }

        let handle = match (session.transport, session.harness) {
            (TransportKind::RexPty, _) => RexBackend.spawn(cfg, self.event_tx.clone()).await?,
            (TransportKind::Structured, HarnessKind::Claude) => {
                ClaudeStreamAdapter.spawn(cfg, self.event_tx.clone()).await?
            }
            (TransportKind::Structured, HarnessKind::Agy | HarnessKind::OpenCode) => {
                AcpAdapter.spawn(cfg, self.event_tx.clone()).await?
            }
        };

        self.running
            .lock()
            .expect("running lock")
            .insert(session.id.clone(), handle);
        let _ = self
            .store
            .update_session_status(&session.id, SessionStatus::Working, Utc::now().timestamp());
        Ok(())
    }

    pub async fn stop_session(&self, session_id: &str) {
        let tx = self
            .running
            .lock()
            .expect("running lock")
            .remove(session_id)
            .map(|r| r.cmd_tx);
        if let Some(tx) = tx {
            let _ = tx.send(AdapterCommand::Stop).await;
        }
        let _ = self
            .store
            .update_session_status(session_id, SessionStatus::Finished, Utc::now().timestamp());
    }

    pub async fn send_message(&self, session_id: &str, text: String) -> Result<()> {
        let _ = self.store.append_message(&ChatMessage {
            id: uuid::Uuid::new_v4().to_string(),
            session_id: session_id.to_string(),
            role: MessageRole::User,
            content_json: serde_json::json!({ "text": text }).to_string(),
            created_at: Utc::now().timestamp(),
        });
        let tx = self
            .running
            .lock()
            .expect("running lock")
            .get(session_id)
            .map(|r| r.cmd_tx.clone());
        if let Some(tx) = tx {
            let _ = tx.send(AdapterCommand::SendUserMessage(text)).await;
        }
        Ok(())
    }

    pub async fn send_pty_bytes(&self, session_id: &str, bytes: Vec<u8>) -> Result<()> {
        let tx = self
            .running
            .lock()
            .expect("running lock")
            .get(session_id)
            .map(|r| r.cmd_tx.clone());
        if let Some(tx) = tx {
            let _ = tx.send(AdapterCommand::SendPtyBytes(bytes)).await;
        }
        Ok(())
    }

    pub async fn respond_permission(
        &self,
        session_id: &str,
        request_id: String,
        allow: bool,
        always: bool,
    ) -> Result<()> {
        self.pending_permissions
            .lock()
            .expect("perm lock")
            .remove(session_id);
        let tx = self
            .running
            .lock()
            .expect("running lock")
            .get(session_id)
            .map(|r| r.cmd_tx.clone());
        if let Some(tx) = tx {
            let _ = tx
                .send(AdapterCommand::RespondPermission {
                    request_id,
                    allow,
                    always,
                })
                .await;
        }
        Ok(())
    }

    pub fn apply_event(&self, session_id: &str, event: &HarnessEvent) {
        let now = Utc::now().timestamp();
        match event {
            HarnessEvent::StatusChanged(status) => {
                let _ = self.store.update_session_status(session_id, *status, now);
                if matches!(status, SessionStatus::NeedsYou | SessionStatus::Finished) {
                    if let Ok(Some(s)) = self.store.get_session(session_id) {
                        send_desktop_notification(&s.title, *status);
                    }
                }
            }
            HarnessEvent::Message {
                role,
                text,
                raw_json: _,
            } => {
                let _ = self.store.append_message(&ChatMessage {
                    id: uuid::Uuid::new_v4().to_string(),
                    session_id: session_id.to_string(),
                    role: *role,
                    content_json: serde_json::json!({ "text": text }).to_string(),
                    created_at: now,
                });
            }
            HarnessEvent::PermissionRequested(req) => {
                self.pending_permissions
                    .lock()
                    .expect("perm lock")
                    .insert(session_id.to_string(), req.clone());
                let _ = self.store.append_message(&ChatMessage {
                    id: uuid::Uuid::new_v4().to_string(),
                    session_id: session_id.to_string(),
                    role: MessageRole::Permission,
                    content_json: serde_json::json!({
                        "request_id": req.request_id,
                        "tool": req.tool_name,
                        "summary": req.summary,
                    })
                    .to_string(),
                    created_at: now,
                });
            }
            HarnessEvent::SessionIdAssigned(ext_id) => {
                if let Ok(Some(mut s)) = self.store.get_session(session_id) {
                    s.harness_session_id = Some(ext_id.clone());
                    s.updated_at = now;
                    let _ = self.store.upsert_session(&s);
                }
            }
            HarnessEvent::RexBlockAssigned(bid) => {
                if let Ok(Some(mut s)) = self.store.get_session(session_id) {
                    s.rex_block_id = Some(bid.clone());
                    s.updated_at = now;
                    let _ = self.store.upsert_session(&s);
                }
            }
            HarnessEvent::PtyBytes(bytes) => {
                let clean = strip_ansi_to_text(bytes);
                if !clean.is_empty() {
                    let mut map = self.pty_buffers.lock().expect("pty lock");
                    let buf = map.entry(session_id.to_string()).or_default();
                    buf.push_str(&clean);
                    if buf.len() > MAX_PTY_CHARS {
                        let drop_at = buf.len() - MAX_PTY_CHARS;
                        let safe = buf.ceil_char_boundary(drop_at);
                        buf.drain(..safe);
                    }
                }
            }
            HarnessEvent::Finished { exit_code } => {
                self.running.lock().expect("running lock").remove(session_id);
                let status = if *exit_code == 0 {
                    SessionStatus::Finished
                } else {
                    SessionStatus::Failed
                };
                let _ = self.store.update_session_status(session_id, status, now);
            }
        }
    }

    pub fn pending_permission(&self, session_id: &str) -> Option<PermissionRequest> {
        self.pending_permissions
            .lock()
            .expect("perm lock")
            .get(session_id)
            .cloned()
    }

    pub fn pty_output(&self, session_id: &str) -> String {
        self.pty_buffers
            .lock()
            .expect("pty lock")
            .get(session_id)
            .cloned()
            .unwrap_or_default()
    }
}

fn send_desktop_notification(title: &str, status: SessionStatus) {
    let summary = match status {
        SessionStatus::NeedsYou => format!("Loom · Needs you: {title}"),
        SessionStatus::Finished => format!("Loom · Finished: {title}"),
        _ => return,
    };
    let _ = std::process::Command::new("notify-send")
        .args(["-a", "Loom", &summary])
        .spawn();
}

fn strip_ansi_to_text(bytes: &[u8]) -> String {
    struct PlainSink(String);
    impl Perform for PlainSink {
        fn print(&mut self, c: char) {
            self.0.push(c);
        }
        fn execute(&mut self, byte: u8) {
            if byte == b'\n' || byte == b'\t' {
                self.0.push(byte as char);
            }
        }
        fn hook(&mut self, _p: &Params, _i: &[u8], _ig: bool, _a: char) {}
        fn put(&mut self, _b: u8) {}
        fn unhook(&mut self) {}
        fn osc_dispatch(&mut self, _p: &[&[u8]], _bt: bool) {}
        fn csi_dispatch(&mut self, _p: &Params, _i: &[u8], _ig: bool, _a: char) {}
        fn esc_dispatch(&mut self, _i: &[u8], _ig: bool, _b: u8) {}
    }
    let mut parser = vte::Parser::new();
    let mut sink = PlainSink(String::with_capacity(bytes.len()));
    parser.advance(&mut sink, bytes);
    sink.0
}
