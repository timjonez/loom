//! The Rex control connection: JSON requests and events over a WebSocket at
//! `/api/control`, subprotocol `rex.control.v1`. Adapted from rexa
//! (<https://github.com/Clete2/rexattach>, MIT).

use super::ws;
use anyhow::{Context, Result, anyhow, bail};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;

pub const API_REVISION: u64 = 31;
const CALL_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Default)]
struct Waiting {
    open: bool,
    calls: HashMap<String, oneshot::Sender<Value>>,
}

pub struct Control {
    out: mpsc::UnboundedSender<Message>,
    pending: Arc<Mutex<Waiting>>,
    next_id: AtomicU64,
}

impl Control {
    /// Connects and completes the hello/welcome handshake. Server events (the
    /// `payload` of each event message) arrive on the returned receiver,
    /// which closes when the connection does.
    pub async fn connect(sock: &Path) -> Result<(Arc<Control>, mpsc::UnboundedReceiver<Value>)> {
        let mut conn = ws::connect(sock, "/api/control", "rex.control.v1").await?;
        let hello = json!({
            "type": "hello",
            "client": {
                "kind": "app",
                "platform": "linux",
                "name": "loom",
                "version": env!("CARGO_PKG_VERSION"),
            },
            "api_revision": API_REVISION,
        });
        conn.send(Message::Text(hello.to_string().into())).await?;
        let deadline = tokio::time::Instant::now() + ws::CONNECT_TIMEOUT;
        loop {
            let msg = tokio::time::timeout_at(deadline, conn.next())
                .await
                .map_err(|_| anyhow!("timed out waiting for Rex server welcome"))?
                .ok_or_else(|| anyhow!("Rex server closed before welcome"))??;
            let Message::Text(text) = msg else { continue };
            let v: Value = serde_json::from_str(&text)?;
            match v["type"].as_str() {
                Some("welcome") => break,
                _ => bail!("Rex server refused the connection: {text}"),
            }
        }

        let (mut sink, mut stream) = conn.split();
        let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Message>();
        let (ev_tx, ev_rx) = mpsc::unbounded_channel::<Value>();
        let pending = Arc::new(Mutex::new(Waiting {
            open: true,
            calls: HashMap::new(),
        }));

        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(60));
            tick.tick().await;
            loop {
                let msg = tokio::select! {
                    m = out_rx.recv() => match m { Some(m) => m, None => break },
                    _ = tick.tick() => Message::Ping(Vec::new().into()),
                };
                if sink.send(msg).await.is_err() {
                    break;
                }
            }
            // A close frame ends the client, so its blocks lose this owner
            // at once; the sessions keep running.
            let _ = sink.close().await;
        });

        let pend = pending.clone();
        tokio::spawn(async move {
            while let Some(Ok(msg)) = stream.next().await {
                let Message::Text(text) = msg else { continue };
                let Ok(v) = serde_json::from_str::<Value>(&text) else {
                    continue;
                };
                if v["type"] == "event" {
                    let _ = ev_tx.send(v["payload"].clone());
                } else if let Some(id) = v["id"].as_str() {
                    let tx = pend.lock().expect("rex pending").calls.remove(id);
                    if let Some(tx) = tx {
                        let _ = tx.send(v);
                    }
                }
            }
            let mut w = pend.lock().expect("rex pending");
            w.open = false;
            w.calls.clear();
        });

        Ok((
            Arc::new(Control {
                out: out_tx,
                pending,
                next_id: AtomicU64::new(1),
            }),
            ev_rx,
        ))
    }

    /// Calls a server method and returns its payload.
    pub async fn call(&self, method: &str, payload: Value) -> Result<Value> {
        let id = format!("loom-{}", self.next_id.fetch_add(1, Ordering::Relaxed));
        let (tx, rx) = oneshot::channel();
        {
            let mut w = self.pending.lock().expect("rex pending");
            if !w.open {
                bail!("{method}: connection to the Rex server is closed");
            }
            w.calls.insert(id.clone(), tx);
        }
        let req = json!({"type": "request", "id": id, "method": method, "payload": payload});
        self.out
            .send(Message::Text(req.to_string().into()))
            .map_err(|_| anyhow!("connection to the Rex server is closed"))?;
        let resp = tokio::time::timeout(CALL_TIMEOUT, rx)
            .await
            .map_err(|_| anyhow!("{method}: the Rex server didn't answer"))?
            .map_err(|_| anyhow!("connection to the Rex server closed during {method}"))?;
        if let Some(err) = resp.get("error").filter(|e| !e.is_null()) {
            let code = err["code"].as_str().unwrap_or("error");
            let message = err["message"].as_str().unwrap_or_default();
            bail!("{method}: {code}: {message}");
        }
        Ok(resp["payload"].clone())
    }

    /// Calls a terminal block's method, such as `write` or `format`.
    pub async fn block_method(
        &self,
        session: &str,
        block: &str,
        method: &str,
        args: Value,
    ) -> Result<Value> {
        self.call(
            "block.method",
            json!({"session_id": session, "block_id": block, "method": method, "args": args}),
        )
        .await
        .with_context(|| format!("terminal {method}"))
    }

    /// Queues a request without waiting for its reply.
    pub fn send_nowait(&self, method: &str, payload: Value) {
        let id = format!("loom-{}", self.next_id.fetch_add(1, Ordering::Relaxed));
        let req = json!({"type": "request", "id": id, "method": method, "payload": payload});
        let _ = self.out.send(Message::Text(req.to_string().into()));
    }
}
