//! Concurrent multi-server connection pool (`MultiServerPool`) that maintains
//! live connections to 1..N `loomd` servers and merges their views.

use crate::connection::{ServerConnection, ServerEndpoint, ServerEvent};
use anyhow::{Result, bail};
use loom_core::control::{
    QuestionListParams, ServerInfo, SessionListParams, SessionView, WorkstreamListParams,
    WorkstreamView,
};
use loom_core::models::{Question, QuestionStatus, Ticket, WorkstreamLink};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, Notify, RwLock, broadcast};
use tokio::task::JoinHandle;

const BACKOFF_STEPS: &[Duration] = &[
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(10),
];

/// An item tagged with the `loomd` server it came from.
#[derive(Debug, Clone)]
pub struct Scoped<T> {
    pub server_key: String,
    pub server_name: String,
    pub item: T,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionState {
    Connecting,
    Connected(ServerInfo),
    Reconnecting { last_error: String },
    AuthFailed { error: String },
}

#[derive(Debug, Clone)]
pub struct ServerStatus {
    pub key: String,
    pub display_name: String,
    pub is_local: bool,
    pub state: ConnectionState,
}

struct ServerSlot {
    display_name: String,
    is_local: bool,
    state: RwLock<ConnectionState>,
    conn: RwLock<Option<Arc<ServerConnection>>>,
    stop: Arc<Notify>,
    task: Mutex<Option<JoinHandle<()>>>,
}

/// Manages concurrent connections to local and remote `loomd` servers.
pub struct MultiServerPool {
    slots: RwLock<HashMap<String, Arc<ServerSlot>>>,
    events_tx: broadcast::Sender<ServerEvent>,
}

impl Default for MultiServerPool {
    fn default() -> Self {
        Self::new()
    }
}

impl MultiServerPool {
    pub fn new() -> Self {
        let (events_tx, _) = broadcast::channel(512);
        Self {
            slots: RwLock::new(HashMap::new()),
            events_tx,
        }
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<ServerEvent> {
        self.events_tx.subscribe()
    }

    /// Registers a server and starts its background connect/reconnect supervisor.
    /// Replaces any existing server with the same `key`.
    pub async fn add_server(
        &self,
        key: impl Into<String>,
        display_name: impl Into<String>,
        endpoint: ServerEndpoint,
    ) {
        let key = key.into();
        let display_name = display_name.into();
        self.remove_server(&key).await;

        let is_local = matches!(endpoint, ServerEndpoint::Unix { .. });
        let slot = Arc::new(ServerSlot {
            display_name,
            is_local,
            state: RwLock::new(ConnectionState::Connecting),
            conn: RwLock::new(None),
            stop: Arc::new(Notify::new()),
            task: Mutex::new(None),
        });

        let events_tx = self.events_tx.clone();
        let slot_for_task = slot.clone();
        let key_for_task = key.clone();
        let handle = tokio::spawn(async move {
            supervise_server(key_for_task, endpoint, slot_for_task, events_tx).await;
        });
        *slot.task.lock().await = Some(handle);
        self.slots.write().await.insert(key, slot);
    }

    pub async fn remove_server(&self, key: &str) {
        if let Some(slot) = self.slots.write().await.remove(key) {
            slot.stop.notify_one();
            if let Some(task) = slot.task.lock().await.take() {
                task.abort();
            }
            *slot.conn.write().await = None;
        }
    }

    pub async fn server_statuses(&self) -> Vec<ServerStatus> {
        let slots: Vec<(String, Arc<ServerSlot>)> = self
            .slots
            .read()
            .await
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let mut out = Vec::with_capacity(slots.len());
        for (key, slot) in slots {
            let state = slot.state.read().await.clone();
            let display_name = match &state {
                ConnectionState::Connected(info) if !info.name.is_empty() => info.name.clone(),
                _ => slot.display_name.clone(),
            };
            out.push(ServerStatus {
                key,
                display_name,
                is_local: slot.is_local,
                state,
            });
        }
        out.sort_by(|a, b| b.is_local.cmp(&a.is_local).then(a.display_name.cmp(&b.display_name)));
        out
    }

    /// Waits up to `timeout` for `server_key` to reach `Connected`.
    pub async fn wait_connected(&self, server_key: &str, timeout: Duration) -> Result<ServerInfo> {
        let deadline = tokio::time::Instant::now() + timeout;
        let mut rx = self.subscribe_events();
        loop {
            if let Some(slot) = self.slots.read().await.get(server_key) {
                match &*slot.state.read().await {
                    ConnectionState::Connected(info) => return Ok(info.clone()),
                    ConnectionState::AuthFailed { error } => bail!("{error}"),
                    _ => {}
                }
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                bail!("timed out waiting for server {server_key} to connect");
            }
            let _ = tokio::time::timeout(remaining.min(Duration::from_millis(100)), rx.recv()).await;
        }
    }

    /// Sends one typed RPC to a specific server.
    pub async fn call<P: Serialize, R: DeserializeOwned>(
        &self,
        server_key: &str,
        method: &str,
        params: &P,
    ) -> Result<R> {
        let conn = self.connected_handle(server_key).await?;
        conn.call(method, params).await
    }

    pub async fn call_raw(&self, server_key: &str, method: &str, params: Value) -> Result<Value> {
        let conn = self.connected_handle(server_key).await?;
        conn.call_raw(method, params).await
    }

    async fn connected_handle(&self, server_key: &str) -> Result<Arc<ServerConnection>> {
        let slot = self
            .slots
            .read()
            .await
            .get(server_key)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("unknown server: {server_key}"))?;
        let conn = slot
            .conn
            .read()
            .await
            .clone()
            .ok_or_else(|| anyhow::anyhow!("server {server_key} is not connected"))?;
        Ok(conn)
    }

    async fn connected_servers(&self) -> Vec<(String, String, Arc<ServerConnection>)> {
        let slots: Vec<(String, Arc<ServerSlot>)> = self
            .slots
            .read()
            .await
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let mut out = Vec::new();
        for (key, slot) in slots {
            if let Some(conn) = slot.conn.read().await.clone() {
                let name = if conn.info().name.is_empty() {
                    slot.display_name.clone()
                } else {
                    conn.info().name.clone()
                };
                out.push((key, name, conn));
            }
        }
        out
    }

    /// Merged workstreams across all currently connected servers.
    pub async fn list_workstreams(&self, include_archived: bool) -> Vec<Scoped<WorkstreamView>> {
        let mut out = Vec::new();
        for (key, name, conn) in self.connected_servers().await {
            if let Ok(list) = conn
                .call::<_, Vec<WorkstreamView>>(
                    "workstream.list",
                    &WorkstreamListParams {
                        include_archived,
                        profile_id: None,
                    },
                )
                .await
            {
                for item in list {
                    out.push(Scoped {
                        server_key: key.clone(),
                        server_name: name.clone(),
                        item,
                    });
                }
            }
        }
        out.sort_by(|a, b| b.item.updated_at.cmp(&a.item.updated_at));
        out
    }

    /// Merged sessions across all currently connected servers.
    pub async fn list_sessions(&self, include_archived: bool) -> Vec<Scoped<SessionView>> {
        let mut out = Vec::new();
        for (key, name, conn) in self.connected_servers().await {
            if let Ok(list) = conn
                .call::<_, Vec<SessionView>>(
                    "session.list",
                    &SessionListParams {
                        workstream_id: None,
                        status: None,
                        include_archived,
                    },
                )
                .await
            {
                for item in list {
                    out.push(Scoped {
                        server_key: key.clone(),
                        server_name: name.clone(),
                        item,
                    });
                }
            }
        }
        out.sort_by(|a, b| b.item.updated_at.cmp(&a.item.updated_at));
        out
    }

    /// Merged questions across all currently connected servers.
    pub async fn list_questions(&self, status: Option<QuestionStatus>) -> Vec<Scoped<Question>> {
        let mut out = Vec::new();
        for (key, name, conn) in self.connected_servers().await {
            if let Ok(list) = conn
                .call::<_, Vec<Question>>(
                    "question.list",
                    &QuestionListParams {
                        status,
                        session_id: None,
                    },
                )
                .await
            {
                for item in list {
                    out.push(Scoped {
                        server_key: key.clone(),
                        server_name: name.clone(),
                        item,
                    });
                }
            }
        }
        out.sort_by(|a, b| a.item.created_at.cmp(&b.item.created_at));
        out
    }

    /// Merged tickets across all currently connected servers (deduplicated by ticket id).
    pub async fn list_tickets(&self) -> Vec<Scoped<Ticket>> {
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for (key, name, conn) in self.connected_servers().await {
            if let Ok(list) = conn.call::<_, Vec<Ticket>>("ticket.list", &json!({})).await {
                for item in list {
                    if seen.insert(item.id.clone()) {
                        out.push(Scoped {
                            server_key: key.clone(),
                            server_name: name.clone(),
                            item,
                        });
                    }
                }
            }
        }
        out.sort_by(|a, b| b.item.updated_at.cmp(&a.item.updated_at));
        out
    }

    /// Merged workstream links across all currently connected servers.
    pub async fn list_workstream_links(&self) -> Vec<Scoped<WorkstreamLink>> {
        let mut out = Vec::new();
        for (key, name, conn) in self.connected_servers().await {
            if let Ok(list) = conn
                .call::<_, Vec<WorkstreamLink>>("workstream.links", &json!({}))
                .await
            {
                for item in list {
                    out.push(Scoped {
                        server_key: key.clone(),
                        server_name: name.clone(),
                        item,
                    });
                }
            }
        }
        out
    }
}

async fn supervise_server(
    key: String,
    endpoint: ServerEndpoint,
    slot: Arc<ServerSlot>,
    events_tx: broadcast::Sender<ServerEvent>,
) {
    let mut attempt = 0usize;
    loop {
        match ServerConnection::connect(key.clone(), &endpoint, events_tx.clone()).await {
            Ok(conn) => {
                attempt = 0;
                let info = conn.info().clone();
                let conn = Arc::new(conn);
                *slot.conn.write().await = Some(conn.clone());
                *slot.state.write().await = ConnectionState::Connected(info.clone());
                let _ = events_tx.send(ServerEvent::Connected {
                    server_key: key.clone(),
                    info,
                });

                // Wait until disconnected or stopped.
                let mut rx = events_tx.subscribe();
                loop {
                    tokio::select! {
                        _ = slot.stop.notified() => return,
                        ev = rx.recv() => match ev {
                            Ok(ServerEvent::Disconnected { server_key, reason }) if server_key == key => {
                                *slot.conn.write().await = None;
                                *slot.state.write().await = ConnectionState::Reconnecting { last_error: reason };
                                break;
                            }
                            Err(broadcast::error::RecvError::Closed) => return,
                            _ => {
                                if conn.is_closed() {
                                    *slot.conn.write().await = None;
                                    *slot.state.write().await = ConnectionState::Reconnecting {
                                        last_error: "connection closed".into(),
                                    };
                                    break;
                                }
                            }
                        }
                    }
                }
            }
            Err(e) => {
                let msg = format!("{e:#}");
                *slot.conn.write().await = None;
                if msg.contains("unknown device") || msg.contains("fingerprint mismatch") {
                    *slot.state.write().await = ConnectionState::AuthFailed { error: msg };
                    return;
                }
                *slot.state.write().await = ConnectionState::Reconnecting { last_error: msg };
            }
        }

        let delay = BACKOFF_STEPS[attempt.min(BACKOFF_STEPS.len() - 1)];
        attempt = attempt.saturating_add(1);
        tokio::select! {
            _ = slot.stop.notified() => return,
            _ = tokio::time::sleep(delay) => {}
        }
    }
}
