use crate::auth::{FailureLimiter, Pairing, hash_token, new_token};
use crate::protocol::{
    EVENT_QUESTION_CREATED, EVENT_SESSION_UPDATED, EVENT_STATE_CHANGED, EVENT_TERMINAL_BYTES,
    EVENT_TERMINAL_CLOSED, EVENT_TERMINAL_FRAME, EVENT_TERMINAL_STREAM_INIT, EventMessage,
    HelloParams, MAX_SCROLLBACK_LIMIT, PROTOCOL_VERSION, PairParams, QuestionEvent, RESIZE_COLS,
    RESIZE_ROWS, ResizeParams, ScrollParams, ScrollbackParams, SessionEvent, TerminalBytes,
    TerminalClosed, TerminalParams, TerminalStreamInit, Welcome, diff_frame,
};
use base64::Engine as _;
use crate::tls::TlsIdentity;
use anyhow::{Context, Result, bail};
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use loom_core::control::{ControlRequest, ControlResponse};
use loom_core::models::{QuestionStatus, RemoteDevice, SessionStatus};
use loom_core::store::SqliteStore;
use loom_harness::control::ControlApi;
use loom_term::snapshot::ScreenSnapshot;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{Notify, broadcast, mpsc};
use tokio::task::JoinHandle;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::server::TlsStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const AUTH_TIMEOUT: Duration = Duration::from_secs(15);
const FRAME_INTERVAL: Duration = Duration::from_millis(80);
const POLL_INTERVAL: Duration = Duration::from_secs(1);
const PING_INTERVAL: Duration = Duration::from_secs(20);
const MAX_MESSAGE: usize = 1 << 20;
const OUTBOX: usize = 512;
const MAX_DEVICE_NAME: usize = 60;

type Ws = WebSocketStream<TlsStream<TcpStream>>;
type WsSink = SplitSink<Ws, Message>;
type WsStream = SplitStream<Ws>;

/// A phone connected right now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionInfo {
    pub device_id: String,
    pub device_name: String,
    pub ip: String,
    pub connected_at: i64,
}

#[derive(Debug, Clone)]
enum Broadcast {
    Changed,
    Question(Box<QuestionEvent>),
}

struct Conn {
    info: ConnectionInfo,
    close: Arc<Notify>,
}

struct Shared {
    api: ControlApi,
    pairing: Arc<Pairing>,
    limiter: FailureLimiter,
    conns: Mutex<HashMap<u64, Conn>>,
    next_conn: AtomicU64,
    server_name: String,
    changes: broadcast::Sender<Broadcast>,
    on_connections_changed: Arc<dyn Fn() + Send + Sync>,
}

impl Shared {
    fn store(&self) -> &SqliteStore {
        self.api.manager().store()
    }
}

/// The running Remote Control gateway. Dropping it closes every connection.
pub struct RemoteServer {
    shared: Arc<Shared>,
    addr: SocketAddr,
    tasks: Vec<JoinHandle<()>>,
}

impl RemoteServer {
    /// Listens on `bind` in `runtime`. `on_connections_changed` runs when a
    /// phone connects or disconnects.
    pub fn start(
        runtime: &tokio::runtime::Handle,
        api: ControlApi,
        bind: SocketAddr,
        identity: &TlsIdentity,
        pairing: Arc<Pairing>,
        server_name: String,
        on_connections_changed: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self> {
        let std_listener = std::net::TcpListener::bind(bind)
            .with_context(|| format!("listen on {bind}"))?;
        std_listener.set_nonblocking(true)?;
        let addr = std_listener.local_addr()?;
        let _guard = runtime.enter();
        let listener = TcpListener::from_std(std_listener)?;
        let acceptor = TlsAcceptor::from(identity.server_config()?);
        let (changes, _) = broadcast::channel(64);
        let shared = Arc::new(Shared {
            api,
            pairing,
            limiter: FailureLimiter::new(),
            conns: Mutex::new(HashMap::new()),
            next_conn: AtomicU64::new(1),
            server_name,
            changes,
            on_connections_changed,
        });
        let accept = runtime.spawn(accept_loop(shared.clone(), listener, acceptor));
        let poll = runtime.spawn(poll_changes(shared.clone()));
        Ok(Self {
            shared,
            addr,
            tasks: vec![accept, poll],
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn connections(&self) -> Vec<ConnectionInfo> {
        let mut list: Vec<ConnectionInfo> = self
            .shared
            .conns
            .lock()
            .expect("conns lock")
            .values()
            .map(|c| c.info.clone())
            .collect();
        list.sort_by_key(|a| a.connected_at);
        list
    }

    /// Closes every connection from `device_id`.
    pub fn disconnect_device(&self, device_id: &str) {
        for c in self.shared.conns.lock().expect("conns lock").values() {
            if c.info.device_id == device_id {
                c.close.notify_one();
            }
        }
    }
}

impl Drop for RemoteServer {
    fn drop(&mut self) {
        for t in &self.tasks {
            t.abort();
        }
        for c in self.shared.conns.lock().expect("conns lock").values() {
            c.close.notify_one();
        }
    }
}

async fn accept_loop(shared: Arc<Shared>, listener: TcpListener, acceptor: TlsAcceptor) {
    loop {
        let (tcp, peer) = match listener.accept().await {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!("remote accept error: {e:#}");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        if shared.limiter.is_blocked(peer.ip()) {
            tracing::warn!("remote: refusing {peer} after repeated failed sign-ins");
            continue;
        }
        let shared = shared.clone();
        let acceptor = acceptor.clone();
        tokio::spawn(async move {
            if let Err(e) = handle_connection(shared, acceptor, tcp, peer).await {
                tracing::debug!("remote connection from {peer} ended: {e:#}");
            }
        });
    }
}

fn text<T: Serialize>(value: &T) -> Message {
    Message::text(serde_json::to_string(value).unwrap_or_else(|_| "{}".into()))
}

fn event<T: Serialize>(name: &str, data: T) -> Message {
    text(&EventMessage { event: name.to_string(), data })
}

async fn handle_connection(
    shared: Arc<Shared>,
    acceptor: TlsAcceptor,
    tcp: TcpStream,
    peer: SocketAddr,
) -> Result<()> {
    let tls = tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(tcp))
        .await
        .context("TLS handshake timed out")??;
    let cfg = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE));
    let ws = tokio::time::timeout(
        HANDSHAKE_TIMEOUT,
        tokio_tungstenite::accept_async_with_config(tls, Some(cfg)),
    )
    .await
    .context("WebSocket handshake timed out")??;
    let (mut sink, mut stream) = ws.split();

    let device = match tokio::time::timeout(
        AUTH_TIMEOUT,
        authenticate(&shared, &mut sink, &mut stream, peer.ip()),
    )
    .await
    {
        Ok(Ok(Some(device))) => device,
        Ok(Err(e)) => {
            let _ = sink.close().await;
            return Err(e);
        }
        _ => {
            let _ = sink.close().await;
            return Ok(());
        }
    };
    tracing::info!("remote: {} connected from {peer}", device.name);

    let conn_id = shared.next_conn.fetch_add(1, Ordering::Relaxed);
    let close = Arc::new(Notify::new());
    shared.conns.lock().expect("conns lock").insert(
        conn_id,
        Conn {
            info: ConnectionInfo {
                device_id: device.id.clone(),
                device_name: device.name.clone(),
                ip: peer.ip().to_string(),
                connected_at: chrono::Utc::now().timestamp(),
            },
            close: close.clone(),
        },
    );
    (shared.on_connections_changed)();

    let res = serve(&shared, conn_id, sink, stream, close).await;

    shared.conns.lock().expect("conns lock").remove(&conn_id);
    (shared.on_connections_changed)();
    tracing::info!("remote: {} disconnected", device.name);
    res
}

/// Reads requests until the phone signs in with `hello` or pairs with `pair`.
async fn authenticate(
    shared: &Shared,
    sink: &mut WsSink,
    stream: &mut WsStream,
    ip: IpAddr,
) -> Result<Option<RemoteDevice>> {
    while let Some(msg) = stream.next().await {
        let raw = match msg? {
            Message::Text(t) => t.to_string(),
            Message::Close(_) => return Ok(None),
            _ => continue,
        };
        let req: ControlRequest = match serde_json::from_str(&raw) {
            Ok(r) => r,
            Err(e) => {
                sink.send(text(&ControlResponse::err(0, format!("invalid request JSON: {e}"))))
                    .await?;
                return Ok(None);
            }
        };
        let (resp, device) = match req.method.as_str() {
            "hello" => sign_in(shared, req.id, req.params, ip),
            "pair" => pair(shared, req.id, req.params, ip),
            "ping" => {
                sink.send(text(&ControlResponse::ok(req.id, json!({"ok": true})))).await?;
                continue;
            }
            _ => (
                ControlResponse::err(req.id, "sign in with `hello` or `pair` first"),
                None,
            ),
        };
        sink.send(text(&resp)).await?;
        return Ok(device);
    }
    Ok(None)
}

fn welcome(shared: &Shared, device_id: &str, requested_protocol: u32, token: Option<String>) -> Welcome {
    let protocol = if requested_protocol == 0 {
        PROTOCOL_VERSION
    } else {
        requested_protocol.min(PROTOCOL_VERSION)
    };
    Welcome {
        protocol,
        device_id: device_id.to_string(),
        server_id: shared.store().server_id().ok(),
        server_name: shared.server_name.clone(),
        loom_version: env!("CARGO_PKG_VERSION").to_string(),
        token,
    }
}

fn sign_in(
    shared: &Shared,
    id: u64,
    params: Value,
    ip: IpAddr,
) -> (ControlResponse, Option<RemoteDevice>) {
    let Ok(p) = serde_json::from_value::<HelloParams>(params) else {
        return (ControlResponse::err(id, "invalid hello params"), None);
    };
    match shared.store().remote_device_by_token_hash(&hash_token(&p.token)) {
        Ok(Some(device)) => {
            let now = chrono::Utc::now().timestamp();
            let _ = shared.store().touch_remote_device(&device.id, Some(&ip.to_string()), now);
            let w = welcome(shared, &device.id, p.protocol, None);
            (ControlResponse::ok(id, serde_json::to_value(w).unwrap_or_default()), Some(device))
        }
        Ok(None) => {
            shared.limiter.record(ip);
            (
                ControlResponse::err(id, "unknown device; it may have been removed in Loom. Pair again."),
                None,
            )
        }
        Err(e) => (ControlResponse::err(id, format!("{e:#}")), None),
    }
}

fn pair(
    shared: &Shared,
    id: u64,
    params: Value,
    ip: IpAddr,
) -> (ControlResponse, Option<RemoteDevice>) {
    let Ok(p) = serde_json::from_value::<PairParams>(params) else {
        return (ControlResponse::err(id, "invalid pair params"), None);
    };
    if !shared.pairing.redeem(&p.code) {
        shared.limiter.record(ip);
        return (
            ControlResponse::err(id, "that pairing code is wrong or has expired"),
            None,
        );
    }
    let token = new_token();
    let now = chrono::Utc::now().timestamp();
    let name: String = p.device_name.trim().chars().take(MAX_DEVICE_NAME).collect();
    let device = RemoteDevice {
        id: format!("d-{}", uuid::Uuid::new_v4()),
        name: if name.is_empty() { "Phone".into() } else { name },
        token_hash: hash_token(&token),
        last_seen_at: Some(now),
        last_ip: Some(ip.to_string()),
        created_at: now,
        updated_at: now,
    };
    if let Err(e) = shared.store().insert_remote_device(&device) {
        return (ControlResponse::err(id, format!("{e:#}")), None);
    }
    tracing::info!("remote: paired {} ({})", device.name, device.id);
    shared.api.notify_change();
    let w = welcome(shared, &device.id, PROTOCOL_VERSION, Some(token));
    (ControlResponse::ok(id, serde_json::to_value(w).unwrap_or_default()), Some(device))
}

/// Serves a signed-in connection until it closes or is told to.
async fn serve(
    shared: &Arc<Shared>,
    conn_id: u64,
    mut sink: WsSink,
    mut stream: WsStream,
    close: Arc<Notify>,
) -> Result<()> {
    let (out_tx, mut out_rx) = mpsc::channel::<Message>(OUTBOX);

    let writer = tokio::spawn(async move {
        let mut ping = tokio::time::interval(PING_INTERVAL);
        ping.tick().await;
        loop {
            let msg = tokio::select! {
                m = out_rx.recv() => match m {
                    Some(m) => m,
                    None => break,
                },
                _ = ping.tick() => Message::Ping(Vec::new().into()),
            };
            if sink.send(msg).await.is_err() {
                break;
            }
        }
        let _ = sink.close().await;
    });
    let events = tokio::spawn(forward_events(shared.clone(), out_tx.clone()));
    let mut conn = ConnState::new(conn_id);

    let res = loop {
        let msg = tokio::select! {
            _ = close.notified() => break Ok(()),
            m = stream.next() => m,
        };
        let raw = match msg {
            Some(Ok(Message::Text(t))) => t.to_string(),
            Some(Ok(Message::Close(_))) | None => break Ok(()),
            Some(Ok(_)) => continue,
            Some(Err(e)) => break Err(e.into()),
        };
        handle_request(shared, &raw, &out_tx, &mut conn).await;
    };

    conn.close(shared);
    events.abort();
    drop(out_tx);
    let _ = tokio::time::timeout(Duration::from_secs(2), writer).await;
    res
}

/// What one signed-in connection holds: its terminal streams, and the
/// sessions whose terminal size it set.
struct ConnState {
    id: u64,
    terminals: HashMap<String, JoinHandle<()>>,
    sized: HashSet<String>,
}

impl ConnState {
    fn new(id: u64) -> Self {
        Self {
            id,
            terminals: HashMap::new(),
            sized: HashSet::new(),
        }
    }

    fn release(&mut self, shared: &Shared, sid: &str) {
        if self.sized.remove(sid) {
            shared.api.manager().release_remote_size(sid, self.id);
        }
    }

    /// Stops every stream and gives every size back to the desktop.
    fn close(&mut self, shared: &Shared) {
        for (_, t) in self.terminals.drain() {
            t.abort();
        }
        for sid in std::mem::take(&mut self.sized) {
            shared.api.manager().release_remote_size(&sid, self.id);
        }
    }
}

async fn handle_request(shared: &Arc<Shared>, raw: &str, out_tx: &mpsc::Sender<Message>, conn: &mut ConnState) {
    let req: ControlRequest = match serde_json::from_str(raw) {
        Ok(r) => r,
        Err(e) => {
            let _ = out_tx
                .send(text(&ControlResponse::err(0, format!("invalid request JSON: {e}"))))
                .await;
            return;
        }
    };
    let reply = |res: Result<Value>| match res {
        Ok(v) => text(&ControlResponse::ok(req.id, v)),
        Err(e) => text(&ControlResponse::err(req.id, format!("{e:#}"))),
    };
    match req.method.as_str() {
        "terminal.subscribe" => {
            let res = (|| -> Result<String> {
                let p: TerminalParams = serde_json::from_value(req.params.clone())
                    .context("invalid method params")?;
                if shared.api.manager().screen_snapshot(&p.session_id).is_none() {
                    bail!("session {} has no live terminal", p.session_id);
                }
                Ok(p.session_id)
            })();
            match res {
                Ok(sid) => {
                    if let Some(old) = conn.terminals.remove(&sid) {
                        old.abort();
                    }
                    let _ = out_tx.send(reply(Ok(json!({"subscribed": true})))).await;
                    let task = tokio::spawn(stream_terminal(shared.clone(), sid.clone(), out_tx.clone()));
                    conn.terminals.insert(sid, task);
                }
                Err(e) => {
                    let _ = out_tx.send(reply(Err(e))).await;
                }
            }
        }
        "terminal.unsubscribe" => {
            let res = serde_json::from_value::<TerminalParams>(req.params.clone())
                .context("invalid method params")
                .map(|p| {
                    if let Some(t) = conn.terminals.remove(&p.session_id) {
                        t.abort();
                    }
                    conn.release(shared, &p.session_id);
                    json!({"unsubscribed": true})
                });
            let _ = out_tx.send(reply(res)).await;
        }
        "terminal.stream.subscribe" => {
            let res = (|| -> Result<String> {
                let p: TerminalParams = serde_json::from_value(req.params.clone())
                    .context("invalid method params")?;
                if shared.api.manager().terminal(&p.session_id).is_none() {
                    bail!("session {} has no live terminal", p.session_id);
                }
                Ok(p.session_id)
            })();
            match res {
                Ok(sid) => {
                    if let Some(old) = conn.terminals.remove(&sid) {
                        old.abort();
                    }
                    let _ = out_tx.send(reply(Ok(json!({"subscribed": true})))).await;
                    let task = tokio::spawn(stream_terminal_bytes(
                        shared.clone(),
                        sid.clone(),
                        out_tx.clone(),
                    ));
                    conn.terminals.insert(sid, task);
                }
                Err(e) => {
                    let _ = out_tx.send(reply(Err(e))).await;
                }
            }
        }
        "terminal.stream.unsubscribe" => {
            let res = serde_json::from_value::<TerminalParams>(req.params.clone())
                .context("invalid method params")
                .map(|p| {
                    if let Some(t) = conn.terminals.remove(&p.session_id) {
                        t.abort();
                    }
                    conn.release(shared, &p.session_id);
                    json!({"unsubscribed": true})
                });
            let _ = out_tx.send(reply(res)).await;
        }
        "terminal.resize" => {
            let res = serde_json::from_value::<ResizeParams>(req.params.clone())
                .context("invalid method params")
                .and_then(|p| {
                    let cols = p.cols.clamp(*RESIZE_COLS.start(), *RESIZE_COLS.end());
                    let rows = p.rows.clamp(*RESIZE_ROWS.start(), *RESIZE_ROWS.end());
                    shared.api.manager().set_remote_size(&p.session_id, conn.id, cols, rows)?;
                    conn.sized.insert(p.session_id);
                    Ok(json!({"cols": cols, "rows": rows}))
                });
            let _ = out_tx.send(reply(res)).await;
        }
        "terminal.release" => {
            let res = serde_json::from_value::<TerminalParams>(req.params.clone())
                .context("invalid method params")
                .map(|p| {
                    conn.release(shared, &p.session_id);
                    json!({"released": true})
                });
            let _ = out_tx.send(reply(res)).await;
        }
        "terminal.scrollback" => {
            let res = serde_json::from_value::<ScrollbackParams>(req.params.clone())
                .context("invalid method params")
                .and_then(|p| {
                    let limit = p.limit.clamp(1, MAX_SCROLLBACK_LIMIT);
                    let Some(slice) =
                        shared.api.manager().scrollback_snapshot(&p.session_id, p.offset, limit)
                    else {
                        bail!("session {} has no live terminal", p.session_id);
                    };
                    serde_json::to_value(slice).context("serialize scrollback")
                });
            let _ = out_tx.send(reply(res)).await;
        }
        "terminal.scroll" => {
            let res = serde_json::from_value::<ScrollParams>(req.params.clone())
                .context("invalid method params")
                .and_then(|p| {
                    shared.api.manager().remote_scroll(&p.session_id, p.lines)?;
                    Ok(json!({"scrolled": true}))
                });
            let _ = out_tx.send(reply(res)).await;
        }
        m if !remote_allowed(m) => {
            let _ = out_tx
                .send(reply(Err(anyhow::anyhow!("{m} isn't available over Remote Control"))))
                .await;
        }
        _ => {
            let api = shared.api.clone();
            let out_tx = out_tx.clone();
            tokio::spawn(async move {
                let resp = match api.call(&req.method, req.params).await {
                    Ok(v) => ControlResponse::ok(req.id, v),
                    Err(e) => ControlResponse::err(req.id, format!("{e:#}")),
                };
                let _ = out_tx.send(text(&resp)).await;
            });
        }
    }
}

/// Methods a phone may not call: managing Remote Control itself, and asking
/// questions, which only agents inside sessions do.
pub fn remote_allowed(method: &str) -> bool {
    !(method.starts_with("remote.") || method == "question.ask" || method == "hello" || method == "pair")
}

async fn stream_terminal(shared: Arc<Shared>, sid: String, out_tx: mpsc::Sender<Message>) {
    let mut prev: Option<ScreenSnapshot> = None;
    let mut tick = tokio::time::interval(FRAME_INTERVAL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tick.tick().await;
        let Some(snap) = shared.api.manager().screen_snapshot(&sid) else {
            let _ = out_tx
                .send(event(EVENT_TERMINAL_CLOSED, TerminalClosed { session_id: sid.clone() }))
                .await;
            return;
        };
        if let Some(frame) = diff_frame(&sid, prev.as_ref(), &snap)
            && out_tx.send(event(EVENT_TERMINAL_FRAME, frame)).await.is_err()
        {
            return;
        }
        prev = Some(snap);
    }
}

async fn stream_terminal_bytes(shared: Arc<Shared>, sid: String, out_tx: mpsc::Sender<Message>) {
    let Some(live) = shared.api.manager().terminal(&sid) else {
        let _ = out_tx
            .send(event(EVENT_TERMINAL_CLOSED, TerminalClosed { session_id: sid }))
            .await;
        return;
    };
    let send_init = |live: &Arc<loom_harness::manager::LiveTerminal>,
                     snap: &loom_harness::manager::TerminalStreamSnapshot| {
        let screen = live.backend.lock().expect("terminal backend").screen_snapshot();
        event(
            EVENT_TERMINAL_STREAM_INIT,
            TerminalStreamInit {
                session_id: sid.clone(),
                cols: screen.cols,
                rows: screen.rows,
                remote_sized: screen.remote_sized,
                seq: snap.seq,
                truncated: snap.truncated,
                data_b64: base64::engine::general_purpose::STANDARD.encode(&snap.replay),
            },
        )
    };

    let (snap, mut rx) = live.subscribe_stream();
    if out_tx.send(send_init(&live, &snap)).await.is_err() {
        return;
    }

    let mut alive_check = tokio::time::interval(Duration::from_millis(250));
    alive_check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            chunk = rx.recv() => match chunk {
                Ok(c) => {
                    let msg = event(
                        EVENT_TERMINAL_BYTES,
                        TerminalBytes {
                            session_id: sid.clone(),
                            seq: c.seq,
                            reset: c.reset,
                            data_b64: base64::engine::general_purpose::STANDARD.encode(&c.bytes),
                        },
                    );
                    if out_tx.send(msg).await.is_err() {
                        return;
                    }
                }
                Err(RecvError::Lagged(_)) => {
                    let (resync, new_rx) = live.subscribe_stream();
                    rx = new_rx;
                    if out_tx.send(send_init(&live, &resync)).await.is_err() {
                        return;
                    }
                }
                Err(RecvError::Closed) => {
                    let _ = out_tx
                        .send(event(EVENT_TERMINAL_CLOSED, TerminalClosed { session_id: sid }))
                        .await;
                    return;
                }
            },
            _ = alive_check.tick() => {
                if shared.api.manager().terminal(&sid).is_none() || !live.is_attached() {
                    let _ = out_tx
                        .send(event(EVENT_TERMINAL_CLOSED, TerminalClosed { session_id: sid }))
                        .await;
                    return;
                }
            }
        }
    }
}

fn session_event(
    shared: &Shared,
    sid: &str,
    last_status: &mut HashMap<String, SessionStatus>,
) -> Option<SessionEvent> {
    let s = shared.store().get_session(sid).ok()??;
    let workstream = shared.store().get_workstream(&s.workstream_id).ok().flatten();
    let previous_status = last_status.insert(s.id.clone(), s.status);
    Some(SessionEvent {
        session: shared.api.session_view(&s),
        previous_status,
        workstream_title: workstream.as_ref().map(|w| w.title.clone()).unwrap_or_default(),
        workstream_muted: workstream.is_some_and(|w| w.muted),
    })
}

async fn forward_events(shared: Arc<Shared>, out_tx: mpsc::Sender<Message>) {
    let mut harness = shared.api.manager().subscribe_events();
    let mut changes = shared.changes.subscribe();
    let mut last_status: HashMap<String, SessionStatus> = shared
        .store()
        .list_sessions(None)
        .unwrap_or_default()
        .into_iter()
        .map(|s| (s.id, s.status))
        .collect();
    loop {
        let msg = tokio::select! {
            r = harness.recv() => match r {
                Ok((sid, _)) => match session_event(&shared, &sid, &mut last_status) {
                    Some(ev) => event(EVENT_SESSION_UPDATED, ev),
                    None => continue,
                },
                Err(RecvError::Lagged(_)) => event(EVENT_STATE_CHANGED, json!({})),
                Err(RecvError::Closed) => return,
            },
            r = changes.recv() => match r {
                Ok(Broadcast::Changed) | Err(RecvError::Lagged(_)) => event(EVENT_STATE_CHANGED, json!({})),
                Ok(Broadcast::Question(q)) => event(EVENT_QUESTION_CREATED, *q),
                Err(RecvError::Closed) => return,
            },
        };
        if out_tx.send(msg).await.is_err() {
            return;
        }
    }
}

/// A hash of everything the phone lists, to notice changes made outside the
/// control API (such as in the desktop window).
fn fingerprint(store: &SqliteStore) -> u64 {
    let mut h = DefaultHasher::new();
    for w in store.list_workstreams(true).unwrap_or_default() {
        (&w.id, &w.title, w.status.as_str(), w.muted, w.updated_at, &w.ticket_id).hash(&mut h);
    }
    for s in store.list_sessions(None).unwrap_or_default() {
        (&s.id, &s.title, s.status.as_str(), s.muted, s.updated_at, s.archived_at).hash(&mut h);
    }
    for q in store.list_questions(Some(QuestionStatus::Pending), None).unwrap_or_default() {
        q.id.hash(&mut h);
    }
    h.finish()
}

async fn poll_changes(shared: Arc<Shared>) {
    let mut last_fp: Option<u64> = None;
    let mut seen_pending: Option<HashSet<String>> = None;
    loop {
        tokio::time::sleep(POLL_INTERVAL).await;
        if shared.conns.lock().expect("conns lock").is_empty() {
            last_fp = None;
            seen_pending = None;
            continue;
        }
        let store = shared.store();
        let pending = store
            .list_questions(Some(QuestionStatus::Pending), None)
            .unwrap_or_default();
        if let Some(seen) = &seen_pending {
            for q in pending.iter().filter(|q| !seen.contains(&q.id)) {
                let session_title = store
                    .get_session(&q.session_id)
                    .ok()
                    .flatten()
                    .map(|s| s.title)
                    .unwrap_or_default();
                let workstream_title = store
                    .get_workstream(&q.workstream_id)
                    .ok()
                    .flatten()
                    .map(|w| w.title)
                    .unwrap_or_default();
                let _ = shared.changes.send(Broadcast::Question(Box::new(QuestionEvent {
                    question: q.clone(),
                    session_title,
                    workstream_title,
                })));
            }
        }
        seen_pending = Some(pending.into_iter().map(|q| q.id).collect());

        let fp = fingerprint(store);
        if last_fp.is_some_and(|old| old != fp) {
            let _ = shared.changes.send(Broadcast::Changed);
        }
        last_fp = Some(fp);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_blocks_management_and_agent_only_methods() {
        assert!(remote_allowed("session.send"));
        assert!(remote_allowed("question.answer"));
        assert!(!remote_allowed("remote.pair"));
        assert!(!remote_allowed("question.ask"));
    }
}
