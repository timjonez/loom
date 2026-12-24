//! Persistent async connection to one `loomd` server (over Unix socket or WSS).

use crate::tls::pinned_client_config;
use anyhow::{Context, Result, bail};
use futures_util::{SinkExt, StreamExt};
use loom_core::control::{ControlRequest, ControlResponse, ServerInfo};
use loom_remote::protocol::{
    EVENT_QUESTION_CREATED, EVENT_SESSION_UPDATED, EVENT_STATE_CHANGED, EVENT_TERMINAL_BYTES,
    EVENT_TERMINAL_CLOSED, EVENT_TERMINAL_STREAM_INIT, HelloParams, PROTOCOL_VERSION, PairParams,
    QuestionEvent, SessionEvent, TerminalBytes, TerminalClosed, TerminalStreamInit, Welcome,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpStream, UnixStream};
use tokio::sync::{Mutex, broadcast, mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_tungstenite::tungstenite::Message;

const RPC_TIMEOUT: Duration = Duration::from_secs(30);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone)]
pub enum ServerEndpoint {
    Unix {
        path: PathBuf,
    },
    Wss {
        address: String,
        fingerprint: String,
        token: String,
    },
}

#[derive(Debug, Clone)]
pub enum ServerEvent {
    Connected {
        server_key: String,
        info: ServerInfo,
    },
    Disconnected {
        server_key: String,
        reason: String,
    },
    SessionUpdated {
        server_key: String,
        event: SessionEvent,
    },
    QuestionCreated {
        server_key: String,
        event: QuestionEvent,
    },
    StateChanged {
        server_key: String,
    },
    TerminalStreamInit {
        server_key: String,
        init: TerminalStreamInit,
    },
    TerminalBytes {
        server_key: String,
        chunk: TerminalBytes,
    },
    TerminalClosed {
        server_key: String,
        session_id: String,
    },
}

type PendingMap = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value>>>>>;

/// One active connection to a `loomd` server. Dropping it closes the
/// underlying transport and aborts its reader/writer tasks.
pub struct ServerConnection {
    server_key: String,
    info: ServerInfo,
    out_tx: mpsc::Sender<String>,
    pending: PendingMap,
    next_id: AtomicU64,
    tasks: Vec<JoinHandle<()>>,
}

impl ServerConnection {
    /// Connects to `endpoint`, authenticates/subscribes to events, fetches
    /// `server.info`, and forwards server-pushed events to `events_tx`.
    pub async fn connect(
        server_key: String,
        endpoint: &ServerEndpoint,
        events_tx: broadcast::Sender<ServerEvent>,
    ) -> Result<Self> {
        let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));
        let (out_tx, out_rx) = mpsc::channel::<String>(256);

        let tasks = match endpoint {
            ServerEndpoint::Unix { path } => {
                let stream = tokio::time::timeout(CONNECT_TIMEOUT, UnixStream::connect(path))
                    .await
                    .context("Unix socket connect timed out")?
                    .with_context(|| format!("connect to {}", path.display()))?;
                spawn_unix_io(
                    server_key.clone(),
                    stream,
                    out_rx,
                    pending.clone(),
                    events_tx.clone(),
                )
            }
            ServerEndpoint::Wss {
                address,
                fingerprint,
                token,
            } => {
                let ws = connect_wss(address, Some(fingerprint.clone())).await?;
                let tasks = spawn_wss_io(
                    server_key.clone(),
                    ws,
                    out_rx,
                    pending.clone(),
                    events_tx.clone(),
                );
                let mut conn_tmp = Self {
                    server_key: server_key.clone(),
                    info: placeholder_info(),
                    out_tx: out_tx.clone(),
                    pending: pending.clone(),
                    next_id: AtomicU64::new(1),
                    tasks,
                };
                let _welcome: Welcome = conn_tmp
                    .call(
                        "hello",
                        &HelloParams {
                            token: token.clone(),
                            protocol: PROTOCOL_VERSION,
                        },
                    )
                    .await?;
                conn_tmp.info = conn_tmp.call("server.info", &json!({})).await?;
                return Ok(conn_tmp);
            }
        };

        let mut conn = Self {
            server_key,
            info: placeholder_info(),
            out_tx,
            pending,
            next_id: AtomicU64::new(1),
            tasks,
        };
        let _: Value = conn.call("events.subscribe", &json!({})).await?;
        conn.info = conn.call("server.info", &json!({})).await?;
        Ok(conn)
    }

    pub fn server_key(&self) -> &str {
        &self.server_key
    }

    pub fn info(&self) -> &ServerInfo {
        &self.info
    }

    /// Sends one JSON-RPC request and awaits its response.
    pub async fn call<P: Serialize, R: DeserializeOwned>(
        &self,
        method: &str,
        params: &P,
    ) -> Result<R> {
        let val = self.call_raw(method, serde_json::to_value(params)?).await?;
        serde_json::from_value(val).with_context(|| format!("decode response for {method}"))
    }

    pub async fn call_raw(&self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let req = ControlRequest {
            id,
            method: method.to_string(),
            params,
        };
        let encoded = serde_json::to_string(&req)?;
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, tx);
        if self.out_tx.send(encoded).await.is_err() {
            self.pending.lock().await.remove(&id);
            bail!("connection to {} is closed", self.server_key);
        }
        match tokio::time::timeout(RPC_TIMEOUT, rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => bail!("connection to {} closed while waiting for {method}", self.server_key),
            Err(_) => {
                self.pending.lock().await.remove(&id);
                bail!("RPC {method} to {} timed out", self.server_key);
            }
        }
    }

    pub fn is_closed(&self) -> bool {
        self.out_tx.is_closed()
    }
}

impl Drop for ServerConnection {
    fn drop(&mut self) {
        for t in &self.tasks {
            t.abort();
        }
    }
}

/// Connects to a remote `loomd` over TLS solely to read its leaf certificate
/// SHA-256 fingerprint (for manual pairing verification).
pub async fn probe_fingerprint(address: &str) -> Result<String> {
    let (cfg, observed) = pinned_client_config(None)?;
    let tcp = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(address))
        .await
        .context("TCP connect timed out")?
        .with_context(|| format!("connect to {address}"))?;
    let connector = TlsConnector::from(cfg);
    let server_name = ServerName::try_from("loom.local".to_string())?;
    let _tls = tokio::time::timeout(CONNECT_TIMEOUT, connector.connect(server_name, tcp))
        .await
        .context("TLS handshake timed out")??;
    let fp = observed
        .lock()
        .expect("observed_fp lock")
        .clone()
        .context("server did not present a TLS certificate")?;
    Ok(fp)
}

/// Redeems a one-time pairing `code` against a remote `loomd` at `address`,
/// pinning `expected_fingerprint`, and returns the [`Welcome`] containing the
/// newly issued bearer `token`.
pub async fn pair_remote(
    address: &str,
    code: &str,
    device_name: &str,
    expected_fingerprint: &str,
) -> Result<Welcome> {
    let mut ws = connect_wss(address, Some(expected_fingerprint.to_string())).await?;
    let req = ControlRequest {
        id: 1,
        method: "pair".into(),
        params: serde_json::to_value(PairParams {
            code: code.to_string(),
            device_name: device_name.to_string(),
        })?,
    };
    ws.send(Message::text(serde_json::to_string(&req)?)).await?;
    while let Some(msg) = tokio::time::timeout(RPC_TIMEOUT, ws.next())
        .await
        .context("pair timed out")?
    {
        let raw = match msg? {
            Message::Text(t) => t.to_string(),
            Message::Close(_) => bail!("server closed connection during pair"),
            _ => continue,
        };
        let resp: ControlResponse = serde_json::from_str(&raw)?;
        if resp.ok {
            let val = resp.result.unwrap_or(Value::Null);
            let welcome: Welcome = serde_json::from_value(val)?;
            let _ = ws.close(None).await;
            return Ok(welcome);
        } else {
            bail!("{}", resp.error.unwrap_or_else(|| "pair failed".into()));
        }
    }
    bail!("server closed connection before replying to pair")
}

async fn connect_wss(
    address: &str,
    expected_fp: Option<String>,
) -> Result<tokio_tungstenite::WebSocketStream<tokio_rustls::client::TlsStream<TcpStream>>> {
    let (cfg, _) = pinned_client_config(expected_fp)?;
    let tcp = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(address))
        .await
        .context("TCP connect timed out")?
        .with_context(|| format!("connect to {address}"))?;
    let connector = TlsConnector::from(cfg);
    let server_name = ServerName::try_from("loom.local".to_string())?;
    let tls = tokio::time::timeout(CONNECT_TIMEOUT, connector.connect(server_name, tcp))
        .await
        .context("TLS handshake timed out")??;
    let url = format!("wss://{address}/");
    let (ws, _) = tokio::time::timeout(CONNECT_TIMEOUT, tokio_tungstenite::client_async(url, tls))
        .await
        .context("WebSocket handshake timed out")??;
    Ok(ws)
}

fn spawn_unix_io(
    server_key: String,
    stream: UnixStream,
    mut out_rx: mpsc::Receiver<String>,
    pending: PendingMap,
    events_tx: broadcast::Sender<ServerEvent>,
) -> Vec<JoinHandle<()>> {
    let (read_half, mut write_half) = stream.into_split();
    let writer = tokio::spawn(async move {
        while let Some(mut msg) = out_rx.recv().await {
            msg.push('\n');
            if write_half.write_all(msg.as_bytes()).await.is_err() {
                break;
            }
            if write_half.flush().await.is_err() {
                break;
            }
        }
    });
    let reader = tokio::spawn(async move {
        let mut reader = BufReader::new(read_half);
        let mut line = String::new();
        let reason = loop {
            line.clear();
            match reader.read_line(&mut line).await {
                Ok(0) => break "connection closed".to_string(),
                Ok(_) => {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() {
                        dispatch_incoming(&server_key, trimmed, &pending, &events_tx).await;
                    }
                }
                Err(e) => break format!("{e:#}"),
            }
        };
        fail_pending(&pending, &reason).await;
        let _ = events_tx.send(ServerEvent::Disconnected { server_key, reason });
    });
    vec![writer, reader]
}

fn spawn_wss_io(
    server_key: String,
    ws: tokio_tungstenite::WebSocketStream<tokio_rustls::client::TlsStream<TcpStream>>,
    mut out_rx: mpsc::Receiver<String>,
    pending: PendingMap,
    events_tx: broadcast::Sender<ServerEvent>,
) -> Vec<JoinHandle<()>> {
    let (mut sink, mut stream) = ws.split();
    let writer = tokio::spawn(async move {
        while let Some(msg) = out_rx.recv().await {
            if sink.send(Message::text(msg)).await.is_err() {
                break;
            }
        }
        let _ = sink.close().await;
    });
    let reader = tokio::spawn(async move {
        let reason = loop {
            match stream.next().await {
                Some(Ok(Message::Text(t))) => {
                    dispatch_incoming(&server_key, t.as_str(), &pending, &events_tx).await;
                }
                Some(Ok(Message::Close(_))) | None => break "connection closed".to_string(),
                Some(Ok(_)) => continue,
                Some(Err(e)) => break format!("{e:#}"),
            }
        };
        fail_pending(&pending, &reason).await;
        let _ = events_tx.send(ServerEvent::Disconnected { server_key, reason });
    });
    vec![writer, reader]
}

async fn fail_pending(pending: &PendingMap, reason: &str) {
    let mut map = pending.lock().await;
    for (_, tx) in map.drain() {
        let _ = tx.send(Err(anyhow::anyhow!("{reason}")));
    }
}

async fn dispatch_incoming(
    server_key: &str,
    raw: &str,
    pending: &PendingMap,
    events_tx: &broadcast::Sender<ServerEvent>,
) {
    let Ok(val) = serde_json::from_str::<Value>(raw) else {
        tracing::debug!("ignoring malformed JSON from {server_key}");
        return;
    };
    if let Some(event_name) = val.get("event").and_then(Value::as_str) {
        let data = val.get("data").cloned().unwrap_or(Value::Null);
        let parsed = match event_name {
            EVENT_SESSION_UPDATED => serde_json::from_value::<SessionEvent>(data)
                .ok()
                .map(|event| ServerEvent::SessionUpdated {
                    server_key: server_key.to_string(),
                    event,
                }),
            EVENT_QUESTION_CREATED => serde_json::from_value::<QuestionEvent>(data)
                .ok()
                .map(|event| ServerEvent::QuestionCreated {
                    server_key: server_key.to_string(),
                    event,
                }),
            EVENT_STATE_CHANGED => Some(ServerEvent::StateChanged {
                server_key: server_key.to_string(),
            }),
            EVENT_TERMINAL_STREAM_INIT => serde_json::from_value::<TerminalStreamInit>(data)
                .ok()
                .map(|init| ServerEvent::TerminalStreamInit {
                    server_key: server_key.to_string(),
                    init,
                }),
            EVENT_TERMINAL_BYTES => serde_json::from_value::<TerminalBytes>(data)
                .ok()
                .map(|chunk| ServerEvent::TerminalBytes {
                    server_key: server_key.to_string(),
                    chunk,
                }),
            EVENT_TERMINAL_CLOSED => serde_json::from_value::<TerminalClosed>(data)
                .ok()
                .map(|closed| ServerEvent::TerminalClosed {
                    server_key: server_key.to_string(),
                    session_id: closed.session_id,
                }),
            _ => None,
        };
        if let Some(ev) = parsed {
            let _ = events_tx.send(ev);
        }
        return;
    }

    if let Ok(resp) = serde_json::from_value::<ControlResponse>(val)
        && let Some(tx) = pending.lock().await.remove(&resp.id)
    {
        let res = if resp.ok {
            Ok(resp.result.unwrap_or(Value::Null))
        } else {
            Err(anyhow::anyhow!(
                "{}",
                resp.error.unwrap_or_else(|| "request failed".into())
            ))
        };
        let _ = tx.send(res);
    }
}

fn placeholder_info() -> ServerInfo {
    ServerInfo {
        server_id: String::new(),
        name: String::new(),
        hostname: String::new(),
        loom_version: String::new(),
        protocol: PROTOCOL_VERSION,
        rex_available: false,
    }
}
