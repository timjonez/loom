//! Local Unix-domain-socket control server for session orchestration.
//!
//! Exposes a newline-delimited JSON RPC interface over `$LOOM_CONTROL_SOCK`
//! (defaulting to `$XDG_RUNTIME_DIR/loom/control.sock`) backed directly by
//! [`SqliteStore`] and [`SessionManager`].

use crate::manager::SessionManager;
use crate::notify::NotifyTarget;
use anyhow::{Context, Result, bail};
use base64::Engine as _;
use chrono::Utc;
use loom_core::control::{
    ControlRequest, ControlResponse, DirListParams, FileUploadParams, ProfileCreateParams,
    ProfileDeleteParams, ProfileUpdateParams, QuestionAnswerParams, QuestionAskParams,
    QuestionAskResult, QuestionIdParams, QuestionListParams, ServerInfo, SessionCreateParams,
    SessionIdParams, SessionInputParams, SessionLaunchParams, SessionListParams, SessionReadParams,
    SessionReadResult, SessionRestoreParams, SessionSendParams, SessionUpdateParams, SessionView,
    SessionWaitEntry, SessionWaitParams, SessionWaitResult, WorkstreamArchiveParams,
    WorkstreamArchiveResult, WorkstreamCreateParams, WorkstreamDetail, WorkstreamGetParams,
    WorkstreamLinkParams, WorkstreamListParams, WorkstreamTicketParams, WorkstreamUnlinkParams,
    WorkstreamUpdateParams, WorkstreamView, WorktreeInspectItem, WhoamiParams, WhoamiResult,
    default_wait_statuses,
};
use loom_core::dirs::list_dirs;
use loom_core::history::list_history;
use loom_core::hosts::local_host;
use loom_core::models::{
    DEFAULT_PROFILE_ID, Host, Profile, Question, QuestionOption, QuestionStatus, Session,
    SessionStatus, Workstream, WorkstreamLink, WorkstreamStatus,
};
use loom_core::worktree::{create_session_worktree, inspect_session_worktree, remove_session_worktree};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;
use tokio::time::Instant;

const UNIX_OUTBOX: usize = 512;
static NEXT_UNIX_CONN_ID: AtomicU64 = AtomicU64::new(1 << 62);

const DEFAULT_READ_LINES: usize = 100;
const MAX_READ_LINES: usize = 5000;

/// Guard for a running [`ControlServer`]. Dropping it stops accepting new
/// connections, clears the socket path on [`SessionManager`], and removes the
/// socket file.
pub struct ControlServerHandle {
    path: PathBuf,
    manager: Arc<SessionManager>,
    task: JoinHandle<()>,
}

impl ControlServerHandle {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for ControlServerHandle {
    fn drop(&mut self) {
        self.task.abort();
        if self.manager.control_socket().as_deref() == Some(self.path.as_path()) {
            self.manager.set_control_socket(None);
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Methods served outside `loom-harness`, such as `remote.*` from the
/// desktop app. Returns `None` for methods it doesn't handle.
#[async_trait::async_trait]
pub trait ControlExtension: Send + Sync {
    async fn call(&self, method: &str, params: Value) -> Option<Result<Value>>;
}

/// The control methods, independent of the transport they arrive on: the
/// local Unix socket, or Loom Remote Control's network gateway.
#[derive(Clone)]
pub struct ControlApi {
    path: PathBuf,
    manager: Arc<SessionManager>,
    on_change: Arc<dyn Fn() + Send + Sync>,
    changes: broadcast::Sender<()>,
    extension: Arc<RwLock<Option<Arc<dyn ControlExtension>>>>,
}

impl ControlApi {
    /// `path` is the control socket reported by `whoami`.
    pub fn new(
        path: PathBuf,
        manager: Arc<SessionManager>,
        on_change: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let (changes, _) = broadcast::channel(64);
        Self {
            path,
            manager,
            on_change,
            changes,
            extension: Arc::new(RwLock::new(None)),
        }
    }

    pub fn manager(&self) -> &Arc<SessionManager> {
        &self.manager
    }

    /// Tells the desktop app and local event subscribers that something changed.
    pub fn notify_change(&self) {
        let _ = self.changes.send(());
        (self.on_change)();
    }

    /// Subscribes to `state.changed` notifications triggered by control mutations.
    pub fn subscribe_changes(&self) -> broadcast::Receiver<()> {
        self.changes.subscribe()
    }

    pub fn session_view(&self, s: &Session) -> SessionView {
        session_view(self, s)
    }

    pub fn workstream_view(&self, w: &Workstream) -> Result<WorkstreamView> {
        workstream_view(self, w)
    }

    pub fn set_extension(&self, ext: Option<Arc<dyn ControlExtension>>) {
        *self.extension.write().expect("extension lock") = ext;
    }

    /// Runs one control method.
    pub async fn call(&self, method: &str, params: Value) -> Result<Value> {
        let ext = self.extension.read().expect("extension lock").clone();
        if let Some(ext) = ext
            && let Some(res) = ext.call(method, params.clone()).await
        {
            return res;
        }
        dispatch(self, method, params).await
    }
}

/// Starts the Loom control server on `path` inside the current Tokio runtime.
pub fn start_control_server(
    path: PathBuf,
    manager: Arc<SessionManager>,
    on_change: Arc<dyn Fn() + Send + Sync>,
) -> Result<ControlServerHandle> {
    serve_control_socket(ControlApi::new(path, manager, on_change))
}

/// Serves `api` on its control socket path inside the current Tokio runtime.
pub fn serve_control_socket(api: ControlApi) -> Result<ControlServerHandle> {
    let path = api.path.clone();
    let manager = api.manager.clone();
    prepare_socket_path(&path)?;
    let listener =
        UnixListener::bind(&path).with_context(|| format!("bind control socket {}", path.display()))?;
    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    manager.set_control_socket(Some(path.clone()));

    let state = api;
    let task = tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((stream, _addr)) => {
                    let st = state.clone();
                    tokio::spawn(async move {
                        if let Err(e) = handle_connection(stream, st).await {
                            tracing::debug!("control client closed: {e:#}");
                        }
                    });
                }
                Err(e) => {
                    tracing::warn!("control socket accept error: {e:#}");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        }
    });

    Ok(ControlServerHandle {
        path,
        manager,
        task,
    })
}

fn prepare_socket_path(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("create control socket dir {}", parent.display()))?;
        let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
    }
    if path.exists() {
        if std::os::unix::net::UnixStream::connect(path).is_ok() {
            bail!(
                "another Loom control server is already listening on {}",
                path.display()
            );
        }
        std::fs::remove_file(path)
            .with_context(|| format!("remove stale socket {}", path.display()))?;
    }
    Ok(())
}

struct UnixConnState {
    id: u64,
    events_task: Option<JoinHandle<()>>,
    streams: HashMap<String, JoinHandle<()>>,
    sized: HashSet<String>,
}

impl UnixConnState {
    fn new() -> Self {
        Self {
            id: NEXT_UNIX_CONN_ID.fetch_add(1, Ordering::Relaxed),
            events_task: None,
            streams: HashMap::new(),
            sized: HashSet::new(),
        }
    }

    fn close(&mut self, state: &ControlApi) {
        if let Some(t) = self.events_task.take() {
            t.abort();
        }
        for (_, t) in self.streams.drain() {
            t.abort();
        }
        for sid in std::mem::take(&mut self.sized) {
            state.manager.release_remote_size(&sid, self.id);
        }
    }
}

fn json_line<T: serde::Serialize>(val: &T) -> String {
    let mut s = serde_json::to_string(val).unwrap_or_else(|_| "{}".into());
    s.push('\n');
    s
}

fn event_line(name: &str, data: Value) -> String {
    json_line(&json!({"event": name, "data": data}))
}

async fn handle_connection(stream: UnixStream, state: ControlApi) -> Result<()> {
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);
    let (out_tx, mut out_rx) = mpsc::channel::<String>(UNIX_OUTBOX);

    let writer = tokio::spawn(async move {
        while let Some(msg) = out_rx.recv().await {
            if write_half.write_all(msg.as_bytes()).await.is_err() {
                break;
            }
            if write_half.flush().await.is_err() {
                break;
            }
        }
    });

    let mut conn = UnixConnState::new();
    let mut line = String::new();
    let res: Result<()> = loop {
        line.clear();
        let n = match reader.read_line(&mut line).await {
            Ok(n) => n,
            Err(e) => break Err(e.into()),
        };
        if n == 0 {
            break Ok(());
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req = match serde_json::from_str::<ControlRequest>(trimmed) {
            Ok(r) => r,
            Err(e) => {
                let _ = out_tx
                    .send(json_line(&ControlResponse::err(
                        0,
                        format!("invalid request JSON: {e}"),
                    )))
                    .await;
                continue;
            }
        };
        match req.method.as_str() {
            "events.subscribe" => {
                if conn.events_task.is_none() {
                    conn.events_task = Some(tokio::spawn(forward_unix_events(
                        state.clone(),
                        out_tx.clone(),
                    )));
                }
                let _ = out_tx
                    .send(json_line(&ControlResponse::ok(
                        req.id,
                        json!({"subscribed": true}),
                    )))
                    .await;
            }
            "terminal.stream.subscribe" => {
                let sid_res = req
                    .params
                    .get("session_id")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .context("missing session_id")
                    .and_then(|sid| {
                        if state.manager.terminal(&sid).is_none() {
                            bail!("session {sid} has no live terminal");
                        }
                        Ok(sid)
                    });
                match sid_res {
                    Ok(sid) => {
                        if let Some(old) = conn.streams.remove(&sid) {
                            old.abort();
                        }
                        let _ = out_tx
                            .send(json_line(&ControlResponse::ok(
                                req.id,
                                json!({"subscribed": true}),
                            )))
                            .await;
                        let task = tokio::spawn(stream_unix_terminal_bytes(
                            state.clone(),
                            sid.clone(),
                            out_tx.clone(),
                        ));
                        conn.streams.insert(sid, task);
                    }
                    Err(e) => {
                        let _ = out_tx
                            .send(json_line(&ControlResponse::err(req.id, format!("{e:#}"))))
                            .await;
                    }
                }
            }
            "terminal.stream.unsubscribe" => {
                let res = req
                    .params
                    .get("session_id")
                    .and_then(Value::as_str)
                    .context("missing session_id")
                    .map(|sid| {
                        if let Some(t) = conn.streams.remove(sid) {
                            t.abort();
                        }
                        if conn.sized.remove(sid) {
                            state.manager.release_remote_size(sid, conn.id);
                        }
                        json!({"unsubscribed": true})
                    });
                let resp = match res {
                    Ok(v) => ControlResponse::ok(req.id, v),
                    Err(e) => ControlResponse::err(req.id, format!("{e:#}")),
                };
                let _ = out_tx.send(json_line(&resp)).await;
            }
            "terminal.resize" => {
                let res = (|| -> Result<Value> {
                    let sid = req
                        .params
                        .get("session_id")
                        .and_then(Value::as_str)
                        .context("missing session_id")?
                        .to_string();
                    let cols = req
                        .params
                        .get("cols")
                        .and_then(Value::as_u64)
                        .context("missing cols")?
                        .clamp(20, 500) as u16;
                    let rows = req
                        .params
                        .get("rows")
                        .and_then(Value::as_u64)
                        .context("missing rows")?
                        .clamp(5, 300) as u16;
                    state.manager.set_remote_size(&sid, conn.id, cols, rows)?;
                    conn.sized.insert(sid);
                    Ok(json!({"cols": cols, "rows": rows}))
                })();
                let resp = match res {
                    Ok(v) => ControlResponse::ok(req.id, v),
                    Err(e) => ControlResponse::err(req.id, format!("{e:#}")),
                };
                let _ = out_tx.send(json_line(&resp)).await;
            }
            "terminal.release" => {
                let res = req
                    .params
                    .get("session_id")
                    .and_then(Value::as_str)
                    .context("missing session_id")
                    .map(|sid| {
                        if conn.sized.remove(sid) {
                            state.manager.release_remote_size(sid, conn.id);
                        }
                        json!({"released": true})
                    });
                let resp = match res {
                    Ok(v) => ControlResponse::ok(req.id, v),
                    Err(e) => ControlResponse::err(req.id, format!("{e:#}")),
                };
                let _ = out_tx.send(json_line(&resp)).await;
            }
            _ => {
                let st = state.clone();
                let out_tx = out_tx.clone();
                tokio::spawn(async move {
                    let resp = match st.call(&req.method, req.params).await {
                        Ok(val) => ControlResponse::ok(req.id, val),
                        Err(e) => ControlResponse::err(req.id, format!("{e:#}")),
                    };
                    let _ = out_tx.send(json_line(&resp)).await;
                });
            }
        }
    };

    conn.close(&state);
    drop(out_tx);
    let _ = tokio::time::timeout(Duration::from_secs(2), writer).await;
    res
}

async fn forward_unix_events(state: ControlApi, out_tx: mpsc::Sender<String>) {
    let mut harness = state.manager.subscribe_events();
    let mut changes = state.subscribe_changes();
    let mut last_status: HashMap<String, SessionStatus> = state
        .manager
        .store()
        .list_sessions(None)
        .unwrap_or_default()
        .into_iter()
        .map(|s| (s.id, s.status))
        .collect();
    loop {
        let msg = tokio::select! {
            r = harness.recv() => match r {
                Ok((sid, _)) => {
                    let Ok(Some(s)) = state.manager.store().get_session(&sid) else {
                        continue;
                    };
                    let ws = state.manager.store().get_workstream(&s.workstream_id).ok().flatten();
                    let prev = last_status.insert(s.id.clone(), s.status);
                    event_line(
                        "session.updated",
                        json!({
                            "session": state.session_view(&s),
                            "previous_status": prev,
                            "workstream_title": ws.as_ref().map(|w| w.title.as_str()).unwrap_or(""),
                            "workstream_muted": ws.is_some_and(|w| w.muted),
                        }),
                    )
                }
                Err(RecvError::Lagged(_)) => event_line("state.changed", json!({})),
                Err(RecvError::Closed) => return,
            },
            r = changes.recv() => match r {
                Ok(()) | Err(RecvError::Lagged(_)) => event_line("state.changed", json!({})),
                Err(RecvError::Closed) => return,
            },
        };
        if out_tx.send(msg).await.is_err() {
            return;
        }
    }
}

async fn stream_unix_terminal_bytes(
    state: ControlApi,
    sid: String,
    out_tx: mpsc::Sender<String>,
) {
    let Some(live) = state.manager.terminal(&sid) else {
        let _ = out_tx
            .send(event_line("terminal.closed", json!({"session_id": sid})))
            .await;
        return;
    };
    let make_init = |live: &Arc<crate::manager::LiveTerminal>,
                     snap: &crate::manager::TerminalStreamSnapshot| {
        let screen = live.backend.lock().expect("terminal backend").screen_snapshot();
        event_line(
            "terminal.stream.init",
            json!({
                "session_id": sid,
                "cols": screen.cols,
                "rows": screen.rows,
                "remote_sized": screen.remote_sized,
                "seq": snap.seq,
                "truncated": snap.truncated,
                "data_b64": base64::engine::general_purpose::STANDARD.encode(&snap.replay),
            }),
        )
    };

    let (snap, mut rx) = live.subscribe_stream();
    if out_tx.send(make_init(&live, &snap)).await.is_err() {
        return;
    }

    let mut alive_check = tokio::time::interval(Duration::from_millis(250));
    alive_check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            chunk = rx.recv() => match chunk {
                Ok(c) => {
                    let msg = event_line(
                        "terminal.bytes",
                        json!({
                            "session_id": sid,
                            "seq": c.seq,
                            "reset": c.reset,
                            "data_b64": base64::engine::general_purpose::STANDARD.encode(&c.bytes),
                        }),
                    );
                    if out_tx.send(msg).await.is_err() {
                        return;
                    }
                }
                Err(RecvError::Lagged(_)) => {
                    let (resync, new_rx) = live.subscribe_stream();
                    rx = new_rx;
                    if out_tx.send(make_init(&live, &resync)).await.is_err() {
                        return;
                    }
                }
                Err(RecvError::Closed) => {
                    let _ = out_tx
                        .send(event_line("terminal.closed", json!({"session_id": sid})))
                        .await;
                    return;
                }
            },
            _ = alive_check.tick() => {
                if state.manager.terminal(&sid).is_none() || !live.is_attached() {
                    let _ = out_tx
                        .send(event_line("terminal.closed", json!({"session_id": sid})))
                        .await;
                    return;
                }
            }
        }
    }
}

fn parse_params<T: DeserializeOwned>(params: Value) -> Result<T> {
    let val = if params.is_null() {
        Value::Object(Default::default())
    } else {
        params
    };
    serde_json::from_value(val).context("invalid method params")
}

async fn dispatch(state: &ControlApi, method: &str, params: Value) -> Result<Value> {
    match method {
        "ping" => Ok(json!({"ok": true})),
        "server.info" => {
            let res = handle_server_info(state)?;
            Ok(serde_json::to_value(res)?)
        }
        "whoami" => {
            let p: WhoamiParams = parse_params(params)?;
            let res = handle_whoami(state, p)?;
            Ok(serde_json::to_value(res)?)
        }
        "host.list" => {
            let hosts = state.manager.store().list_hosts()?;
            Ok(serde_json::to_value(hosts)?)
        }
        "profile.list" => {
            let profiles = state.manager.store().list_profiles()?;
            Ok(serde_json::to_value(profiles)?)
        }
        "profile.create" => {
            let p: ProfileCreateParams = parse_params(params)?;
            let res = handle_profile_create(state, p)?;
            Ok(serde_json::to_value(res)?)
        }
        "profile.update" => {
            let p: ProfileUpdateParams = parse_params(params)?;
            let res = handle_profile_update(state, p)?;
            Ok(serde_json::to_value(res)?)
        }
        "profile.delete" => {
            let p: ProfileDeleteParams = parse_params(params)?;
            handle_profile_delete(state, p)?;
            Ok(json!({"deleted": true}))
        }
        "workstream.list" => {
            let p: WorkstreamListParams = parse_params(params)?;
            let res = handle_workstream_list(state, p)?;
            Ok(serde_json::to_value(res)?)
        }
        "workstream.get" => {
            let p: WorkstreamGetParams = parse_params(params)?;
            let res = handle_workstream_get(state, p)?;
            Ok(serde_json::to_value(res)?)
        }
        "workstream.create" => {
            let p: WorkstreamCreateParams = parse_params(params)?;
            let res = handle_workstream_create(state, p)?;
            Ok(serde_json::to_value(res)?)
        }
        "workstream.update" => {
            let p: WorkstreamUpdateParams = parse_params(params)?;
            let res = handle_workstream_update(state, p)?;
            Ok(serde_json::to_value(res)?)
        }
        "workstream.set_ticket" => {
            let p: WorkstreamTicketParams = parse_params(params)?;
            let res = handle_workstream_set_ticket(state, p)?;
            Ok(serde_json::to_value(res)?)
        }
        "workstream.archive" => {
            let p: WorkstreamArchiveParams = parse_params(params)?;
            let res = handle_workstream_archive(state, p).await?;
            Ok(serde_json::to_value(res)?)
        }
        "workstream.inspect_archive" => {
            let p: WorkstreamGetParams = parse_params(params)?;
            let res = handle_workstream_inspect_archive(state, p).await?;
            Ok(serde_json::to_value(res)?)
        }
        "workstream.links" => {
            let links = state.manager.store().list_workstream_links()?;
            Ok(serde_json::to_value(links)?)
        }
        "workstream.unarchive" => {
            let p: WorkstreamGetParams = parse_params(params)?;
            let res = handle_workstream_unarchive(state, p)?;
            Ok(serde_json::to_value(res)?)
        }
        "workstream.delete" => {
            let p: WorkstreamGetParams = parse_params(params)?;
            handle_workstream_delete(state, p).await
        }
        "workstream.link" => {
            let p: WorkstreamLinkParams = parse_params(params)?;
            handle_workstream_link(state, p)
        }
        "workstream.unlink" => {
            let p: WorkstreamUnlinkParams = parse_params(params)?;
            handle_workstream_unlink(state, p)
        }
        "session.list" => {
            let p: SessionListParams = parse_params(params)?;
            let res = handle_session_list(state, p)?;
            Ok(serde_json::to_value(res)?)
        }
        "session.get" => {
            let p: SessionIdParams = parse_params(params)?;
            let sess = require_session(state, &p.session_id)?;
            Ok(serde_json::to_value(session_view(state, &sess))?)
        }
        "session.create" => {
            let p: SessionCreateParams = parse_params(params)?;
            let res = handle_session_create(state, p).await?;
            Ok(serde_json::to_value(res)?)
        }
        "session.update" => {
            let p: SessionUpdateParams = parse_params(params)?;
            let res = handle_session_update(state, p)?;
            Ok(serde_json::to_value(res)?)
        }
        "session.launch" => {
            let p: SessionLaunchParams = parse_params(params)?;
            let res = handle_session_launch(state, p).await?;
            Ok(serde_json::to_value(res)?)
        }
        "session.stop" => {
            let p: SessionIdParams = parse_params(params)?;
            let res = handle_session_stop(state, p).await?;
            Ok(serde_json::to_value(res)?)
        }
        "session.delete" => {
            let p: SessionIdParams = parse_params(params)?;
            let res = handle_session_delete(state, p).await?;
            Ok(res)
        }
        "session.archive" => {
            let p: SessionIdParams = parse_params(params)?;
            let res = handle_session_archive(state, p).await?;
            Ok(serde_json::to_value(res)?)
        }
        "session.restore" => {
            let p: SessionRestoreParams = parse_params(params)?;
            let res = handle_session_restore(state, p).await?;
            Ok(serde_json::to_value(res)?)
        }
        "dir.list" => {
            let p: DirListParams = parse_params(params)?;
            let res = tokio::task::spawn_blocking(move || list_dirs(&local_host(), &p.path))
                .await
                .context("dir.list task failed")??;
            Ok(serde_json::to_value(res)?)
        }
        "file.upload" => {
            let p: FileUploadParams = parse_params(params)?;
            let res = tokio::task::spawn_blocking(move || {
                crate::upload::store_chunk(&std::env::temp_dir(), &p)
            })
            .await
            .context("file.upload task failed")??;
            Ok(serde_json::to_value(res)?)
        }
        "history.list" => {
            let res = tokio::task::spawn_blocking(move || list_history(&local_host()))
                .await
                .context("history.list task failed")??;
            Ok(serde_json::to_value(res)?)
        }
        "ticket.list" => {
            let tickets = state.manager.store().list_tickets()?;
            Ok(serde_json::to_value(tickets)?)
        }
        "session.read" => {
            let p: SessionReadParams = parse_params(params)?;
            let res = handle_session_read(state, p)?;
            Ok(serde_json::to_value(res)?)
        }
        "session.send" => {
            let p: SessionSendParams = parse_params(params)?;
            let res = handle_session_send(state, p)?;
            Ok(res)
        }
        "session.input" => {
            let p: SessionInputParams = parse_params(params)?;
            require_session(state, &p.session_id)?;
            let len = p.data.len();
            state.manager.write_input(&p.session_id, p.data.into_bytes())?;
            Ok(json!({"sent": true, "bytes": len}))
        }
        "session.screen" => {
            let p: SessionIdParams = parse_params(params)?;
            let sess = require_session(state, &p.session_id)?;
            let Some(snap) = state.manager.screen_snapshot(&sess.id) else {
                bail!("session {} has no live terminal", sess.id);
            };
            Ok(serde_json::to_value(snap)?)
        }
        "session.wait" => {
            let p: SessionWaitParams = parse_params(params)?;
            let res = handle_session_wait(state, p).await?;
            Ok(serde_json::to_value(res)?)
        }
        "question.ask" => {
            let p: QuestionAskParams = parse_params(params)?;
            let res = handle_question_ask(state, p).await?;
            Ok(serde_json::to_value(res)?)
        }
        "question.list" => {
            let p: QuestionListParams = parse_params(params)?;
            let res = handle_question_list(state, p)?;
            Ok(serde_json::to_value(res)?)
        }
        "question.get" => {
            let p: QuestionIdParams = parse_params(params)?;
            let Some(q) = state.manager.store().get_question(&p.question_id)? else {
                bail!("question not found: {}", p.question_id);
            };
            Ok(serde_json::to_value(q)?)
        }
        "question.answer" => {
            let p: QuestionAnswerParams = parse_params(params)?;
            let q = state
                .manager
                .answer_question(&p.question_id, p.selected_ids, p.custom_text)?;
            (state.on_change)();
            Ok(serde_json::to_value(q)?)
        }
        "question.dismiss" => {
            let p: QuestionIdParams = parse_params(params)?;
            let q = state.manager.dismiss_question(&p.question_id)?;
            (state.on_change)();
            Ok(serde_json::to_value(q)?)
        }
        other => bail!("unknown method: {other}"),
    }
}

fn session_view(state: &ControlApi, s: &Session) -> SessionView {
    let live = state.manager.terminal(&s.id);
    SessionView {
        id: s.id.clone(),
        workstream_id: s.workstream_id.clone(),
        host_id: s.host_id.clone(),
        title: s.title.clone(),
        status: s.status,
        cwd: s.cwd.clone(),
        worktree_path: s.worktree_path.clone(),
        attached: live.as_ref().is_some_and(|t| t.is_attached()),
        persistent: live.as_ref().is_some_and(|t| t.is_persistent()),
        muted: s.muted,
        program: live.as_ref().and_then(|t| t.program()),
        archived_at: s.archived_at,
        created_at: s.created_at,
        updated_at: s.updated_at,
    }
}

fn local_hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "localhost".into())
}

fn handle_server_info(state: &ControlApi) -> Result<ServerInfo> {
    let store = state.manager.store();
    let server_id = store.server_id()?;
    let hostname = local_hostname();
    let rex_available = store
        .list_hosts()?
        .into_iter()
        .find(|h| h.id == "local")
        .map(|h| h.rex_enabled)
        .unwrap_or(false);
    Ok(ServerInfo {
        server_id,
        name: hostname.clone(),
        hostname,
        loom_version: env!("CARGO_PKG_VERSION").to_string(),
        protocol: 2,
        rex_available,
    })
}

fn workstream_view(state: &ControlApi, u: &Workstream) -> Result<WorkstreamView> {
    let count = state.manager.store().list_sessions(Some(&u.id))?.len();
    Ok(WorkstreamView {
        id: u.id.clone(),
        title: u.title.clone(),
        ticket_id: u.ticket_id.clone(),
        default_host_id: u.default_host_id.clone(),
        default_cwd: u.default_cwd.clone(),
        status: u.status,
        muted: u.muted,
        details: u.details.clone(),
        profile_id: u.profile_id.clone(),
        session_count: count,
        created_at: u.created_at,
        updated_at: u.updated_at,
    })
}

fn require_workstream(state: &ControlApi, workstream_id: &str) -> Result<Workstream> {
    state
        .manager
        .store()
        .get_workstream(workstream_id)?
        .with_context(|| format!("workstream not found: {workstream_id}"))
}

fn require_session(state: &ControlApi, session_id: &str) -> Result<Session> {
    state
        .manager
        .store()
        .get_session(session_id)?
        .with_context(|| format!("session not found: {session_id}"))
}

fn resolve_host(state: &ControlApi, host_id: &str) -> Result<Host> {
    let hosts = state.manager.store().list_hosts()?;
    hosts
        .into_iter()
        .find(|h| h.id == host_id)
        .or_else(|| (host_id == "local").then(local_host))
        .with_context(|| format!("host not found: {host_id}"))
}

fn handle_whoami(state: &ControlApi, p: WhoamiParams) -> Result<WhoamiResult> {
    let (session, workstream) = match p.session_id.as_deref().filter(|s| !s.is_empty()) {
        Some(sid) => {
            if let Some(s) = state.manager.store().get_session(sid)? {
                let u = state
                    .manager
                    .store()
                    .get_workstream(&s.workstream_id)?
                    .map(|u| workstream_view(state, &u))
                    .transpose()?;
                (Some(session_view(state, &s)), u)
            } else {
                (None, None)
            }
        }
        None => (None, None),
    };
    Ok(WhoamiResult {
        socket: state.path.to_string_lossy().into_owned(),
        session,
        workstream,
    })
}

fn resolve_profile_id(state: &ControlApi, id_or_name: &str) -> Result<String> {
    let wanted = id_or_name.trim();
    let profiles = state.manager.store().list_profiles()?;
    profiles
        .into_iter()
        .find(|p| p.id == wanted || p.name.eq_ignore_ascii_case(wanted))
        .map(|p| p.id)
        .with_context(|| format!("profile not found: {wanted}"))
}

fn handle_profile_create(state: &ControlApi, p: ProfileCreateParams) -> Result<Profile> {
    let name = p.name.trim().to_string();
    if name.is_empty() {
        bail!("profile name cannot be empty");
    }
    let existing = state.manager.store().list_profiles()?;
    if existing.iter().any(|pr| pr.name.eq_ignore_ascii_case(&name)) {
        bail!("a profile named \"{name}\" already exists");
    }
    let now = Utc::now().timestamp();
    let profile = Profile {
        id: format!("p-{}", uuid::Uuid::new_v4()),
        name,
        created_at: now,
        updated_at: now,
    };
    state.manager.store().upsert_profile(&profile)?;
    state.notify_change();
    Ok(profile)
}

fn handle_profile_update(state: &ControlApi, p: ProfileUpdateParams) -> Result<Profile> {
    let id = resolve_profile_id(state, &p.profile_id)?;
    let name = p.name.trim().to_string();
    if name.is_empty() {
        bail!("profile name cannot be empty");
    }
    let existing = state.manager.store().list_profiles()?;
    if existing
        .iter()
        .any(|pr| pr.id != id && pr.name.eq_ignore_ascii_case(&name))
    {
        bail!("a profile named \"{name}\" already exists");
    }
    let now = Utc::now().timestamp();
    state.manager.store().rename_profile(&id, &name, now)?;
    state.notify_change();
    state
        .manager
        .store()
        .get_profile(&id)?
        .with_context(|| format!("profile not found: {id}"))
}

fn handle_profile_delete(state: &ControlApi, p: ProfileDeleteParams) -> Result<()> {
    let id = resolve_profile_id(state, &p.profile_id)?;
    state.manager.store().delete_profile(&id)?;
    state.notify_change();
    Ok(())
}

fn handle_workstream_list(state: &ControlApi, p: WorkstreamListParams) -> Result<Vec<WorkstreamView>> {
    let filter_profile = p
        .profile_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| resolve_profile_id(state, s))
        .transpose()?;
    let workstreams = state.manager.store().list_workstreams(p.include_archived)?;
    workstreams
        .iter()
        .filter(|u| {
            filter_profile
                .as_deref()
                .is_none_or(|pid| u.profile_id == pid)
        })
        .map(|u| workstream_view(state, u))
        .collect()
}

fn handle_workstream_get(state: &ControlApi, p: WorkstreamGetParams) -> Result<WorkstreamDetail> {
    let u = require_workstream(state, &p.workstream_id)?;
    let sessions = state
        .manager
        .store()
        .list_sessions(Some(&u.id))?
        .iter()
        .map(|s| session_view(state, s))
        .collect();
    Ok(WorkstreamDetail {
        workstream: workstream_view(state, &u)?,
        sessions,
    })
}

fn handle_workstream_create(state: &ControlApi, p: WorkstreamCreateParams) -> Result<WorkstreamView> {
    let title = p.title.trim().to_string();
    if title.is_empty() {
        bail!("workstream title cannot be empty");
    }
    let cwd = p.cwd.trim().to_string();
    if cwd.is_empty() {
        bail!("workstream cwd cannot be empty");
    }
    let host_id = p.host_id.unwrap_or_else(|| "local".into());
    let _host = resolve_host(state, &host_id)?;
    let profile_id = match p.profile_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => resolve_profile_id(state, raw)?,
        None => DEFAULT_PROFILE_ID.to_string(),
    };

    let now = Utc::now().timestamp();
    let workstream = Workstream {
        id: format!("u-{}", uuid::Uuid::new_v4()),
        title,
        ticket_id: None,
        default_host_id: host_id,
        default_cwd: cwd,
        status: WorkstreamStatus::Active,
        muted: false,
        details: p.details.as_deref().map(str::trim).unwrap_or_default().to_string(),
        profile_id,
        created_at: now,
        updated_at: now,
    };
    state.manager.store().upsert_workstream(&workstream)?;
    (state.on_change)();
    workstream_view(state, &workstream)
}

fn handle_workstream_update(state: &ControlApi, p: WorkstreamUpdateParams) -> Result<WorkstreamView> {
    let store = state.manager.store();
    let mut w = require_workstream(state, &p.workstream_id)?;
    if let Some(title) = p.title {
        let title = title.trim();
        if title.is_empty() {
            bail!("workstream title cannot be empty");
        }
        w.title = title.to_string();
    }
    if let Some(host_id) = p.host_id {
        w.default_host_id = resolve_host(state, host_id.trim())?.id;
    }
    if let Some(cwd) = p.cwd {
        let cwd = cwd.trim();
        if cwd.is_empty() {
            bail!("workstream cwd cannot be empty");
        }
        w.default_cwd = cwd.to_string();
    }
    if let Some(details) = p.details {
        w.details = details.trim().to_string();
    }
    if let Some(profile_raw) = p.profile_id {
        w.profile_id = resolve_profile_id(state, &profile_raw)?;
    }
    w.updated_at = Utc::now().timestamp();
    store.upsert_workstream(&w)?;
    if let Some(muted) = p.muted {
        store.set_workstream_muted(&w.id, muted)?;
    }
    (state.on_change)();
    workstream_view(state, &require_workstream(state, &w.id)?)
}

fn handle_workstream_set_ticket(state: &ControlApi, p: WorkstreamTicketParams) -> Result<WorkstreamView> {
    let store = state.manager.store();
    let w = require_workstream(state, &p.workstream_id)?;
    let ticket_id = match p.ticket.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        None => None,
        Some(wanted) => Some(
            store
                .list_tickets()?
                .into_iter()
                .find(|t| t.id == wanted || t.external_key.eq_ignore_ascii_case(wanted))
                .with_context(|| format!("ticket not found: {wanted} (has it synced yet?)"))?
                .id,
        ),
    };
    store.set_workstream_ticket(&w.id, ticket_id.as_deref(), Utc::now().timestamp())?;
    (state.on_change)();
    workstream_view(state, &require_workstream(state, &w.id)?)
}

/// Stops every session in the workstream that is running or has a terminal.
async fn stop_workstream_sessions(state: &ControlApi, sessions: &[Session]) -> Result<()> {
    for s in sessions {
        if s.status.is_running() || state.manager.terminal(&s.id).is_some() {
            let host = resolve_host(state, &s.host_id)?;
            state.manager.stop(s, &host).await;
        }
    }
    Ok(())
}

async fn handle_workstream_archive(
    state: &ControlApi,
    p: WorkstreamArchiveParams,
) -> Result<WorkstreamArchiveResult> {
    let store = state.manager.store();
    let w = require_workstream(state, &p.workstream_id)?;
    let sessions = store.list_sessions(Some(&w.id))?;
    stop_workstream_sessions(state, &sessions).await?;

    let mut removed = Vec::new();
    let mut kept = Vec::new();
    for s in sessions.iter().filter(|s| s.worktree_path.is_some()) {
        let wt = s.worktree_path.clone().unwrap_or_default();
        if p.keep_worktrees {
            kept.push(format!("{wt} (kept on request)"));
            continue;
        }
        let host = resolve_host(state, &s.host_id)?;
        let repo = s.cwd.clone();
        let force = p.force_worktrees;
        // Ok(None): removed. Ok(Some(why)): kept on disk.
        let outcome = tokio::task::spawn_blocking(move || -> Result<Option<String>> {
            let st = inspect_session_worktree(&host, &wt)?;
            if !force && !st.is_safe_to_remove() {
                let what = match (st.dirty, st.unpushed_commits) {
                    (true, 0) => "uncommitted changes".to_string(),
                    (false, n) => format!("{n} unpushed commit(s)"),
                    (true, n) => format!("uncommitted changes and {n} unpushed commit(s)"),
                };
                return Ok(Some(format!("{wt} (has {what})")));
            }
            remove_session_worktree(&host, &repo, &st, force)?;
            Ok(None)
        })
        .await
        .context("worktree task panicked")?;
        let wt = s.worktree_path.clone().unwrap_or_default();
        match outcome {
            Ok(None) => {
                if let Some(mut fresh) = store.get_session(&s.id)? {
                    fresh.worktree_path = None;
                    store.upsert_session(&fresh)?;
                }
                removed.push(wt);
            }
            Ok(Some(why)) => kept.push(why),
            Err(e) => kept.push(format!("{wt} (couldn't remove: {e:#})")),
        }
    }

    store.set_workstream_status(&w.id, WorkstreamStatus::Archived, Utc::now().timestamp())?;
    (state.on_change)();
    Ok(WorkstreamArchiveResult {
        workstream: workstream_view(state, &require_workstream(state, &w.id)?)?,
        removed_worktrees: removed,
        kept_worktrees: kept,
    })
}

async fn handle_workstream_inspect_archive(
    state: &ControlApi,
    p: WorkstreamGetParams,
) -> Result<Vec<WorktreeInspectItem>> {
    let store = state.manager.store();
    let w = require_workstream(state, &p.workstream_id)?;
    let sessions = store.list_sessions(Some(&w.id))?;
    let mut items = Vec::new();
    for s in sessions {
        let Some(wt) = s.worktree_path.clone() else {
            continue;
        };
        let host = resolve_host(state, &s.host_id)?;
        let wt_clone = wt.clone();
        let res = tokio::task::spawn_blocking(move || inspect_session_worktree(&host, &wt_clone))
            .await
            .context("inspect worktree task panicked")?;
        items.push(WorktreeInspectItem {
            session_id: s.id,
            session_title: s.title,
            repo_cwd: s.cwd,
            worktree_path: wt,
            state: res.map_err(|e| format!("{e:#}")),
        });
    }
    Ok(items)
}

/// Stops a session if it's running and hides it from its workstream.
async fn handle_session_archive(state: &ControlApi, p: SessionIdParams) -> Result<SessionView> {
    let s = require_session(state, &p.session_id)?;
    stop_workstream_sessions(state, std::slice::from_ref(&s)).await?;
    state
        .manager
        .store()
        .set_session_archived(&s.id, Some(Utc::now().timestamp()))?;
    (state.on_change)();
    Ok(session_view(state, &require_session(state, &s.id)?))
}

async fn handle_session_restore(state: &ControlApi, p: SessionRestoreParams) -> Result<SessionView> {
    let store = state.manager.store();
    let s = require_session(state, &p.session_id)?;
    store.set_session_archived(&s.id, None)?;
    (state.on_change)();
    if p.launch && !s.status.is_running() && state.manager.terminal(&s.id).is_none() {
        let host = resolve_host(state, &s.host_id)?;
        let argv = s.agent_session.as_ref().map(|a| a.resume_argv()).unwrap_or_default();
        state.manager.launch_with_command(&s, &host, argv).await?;
        (state.on_change)();
    }
    let fresh = require_session(state, &s.id)?;
    Ok(session_view(state, &fresh))
}

fn handle_workstream_unarchive(state: &ControlApi, p: WorkstreamGetParams) -> Result<WorkstreamView> {
    let w = require_workstream(state, &p.workstream_id)?;
    state
        .manager
        .store()
        .set_workstream_status(&w.id, WorkstreamStatus::Active, Utc::now().timestamp())?;
    (state.on_change)();
    workstream_view(state, &require_workstream(state, &w.id)?)
}

async fn handle_workstream_delete(state: &ControlApi, p: WorkstreamGetParams) -> Result<Value> {
    let store = state.manager.store();
    let w = require_workstream(state, &p.workstream_id)?;
    let sessions = store.list_sessions(Some(&w.id))?;
    stop_workstream_sessions(state, &sessions).await?;
    store.delete_workstream(&w.id)?;
    (state.on_change)();
    let left: Vec<String> = sessions.into_iter().filter_map(|s| s.worktree_path).collect();
    Ok(json!({"deleted": true, "workstream_id": w.id, "worktrees_left_on_disk": left}))
}

fn handle_workstream_link(state: &ControlApi, p: WorkstreamLinkParams) -> Result<Value> {
    let from = require_workstream(state, &p.from_workstream_id)?;
    let to = require_workstream(state, &p.to_workstream_id)?;
    state.manager.store().upsert_workstream_link(&WorkstreamLink {
        from_workstream_id: from.id.clone(),
        to_workstream_id: to.id.clone(),
        kind: p.kind,
    })?;
    (state.on_change)();
    Ok(json!({"from_workstream_id": from.id, "to_workstream_id": to.id, "kind": p.kind}))
}

fn handle_workstream_unlink(state: &ControlApi, p: WorkstreamUnlinkParams) -> Result<Value> {
    let store = state.manager.store();
    store.remove_workstream_link(&p.workstream_id, &p.other_workstream_id)?;
    store.remove_workstream_link(&p.other_workstream_id, &p.workstream_id)?;
    (state.on_change)();
    Ok(json!({"unlinked": true}))
}

fn handle_session_update(state: &ControlApi, p: SessionUpdateParams) -> Result<SessionView> {
    let store = state.manager.store();
    let mut s = require_session(state, &p.session_id)?;
    if let Some(title) = p.title {
        let title = title.trim();
        if title.is_empty() {
            bail!("session title cannot be empty");
        }
        s.title = title.to_string();
        s.updated_at = Utc::now().timestamp();
        store.upsert_session(&s)?;
    }
    if let Some(muted) = p.muted {
        store.set_session_muted(&s.id, muted)?;
    }
    (state.on_change)();
    Ok(session_view(state, &require_session(state, &s.id)?))
}

fn handle_session_list(state: &ControlApi, p: SessionListParams) -> Result<Vec<SessionView>> {
    let store = state.manager.store();
    let active_workstreams: Option<HashSet<String>> = if p.workstream_id.is_none() && !p.include_archived {
        Some(
            store
                .list_workstreams(false)?
                .into_iter()
                .map(|u| u.id)
                .collect(),
        )
    } else {
        None
    };

    let sessions = store.list_sessions(p.workstream_id.as_deref())?;
    Ok(sessions
        .into_iter()
        .filter(|s| {
            active_workstreams
                .as_ref()
                .is_none_or(|ids| ids.contains(&s.workstream_id))
        })
        .filter(|s| p.status.is_none_or(|want| s.status == want))
        .map(|s| session_view(state, &s))
        .collect())
}

async fn handle_session_create(state: &ControlApi, p: SessionCreateParams) -> Result<SessionView> {
    let workstream = require_workstream(state, &p.workstream_id)?;
    let host_id = p
        .host_id
        .filter(|h| !h.trim().is_empty())
        .unwrap_or_else(|| workstream.default_host_id.clone());
    let host = resolve_host(state, &host_id)?;
    let cwd = p
        .cwd
        .map(|c| c.trim().to_string())
        .filter(|c| !c.is_empty())
        .unwrap_or_else(|| workstream.default_cwd.clone());
    if cwd.is_empty() {
        bail!("session cwd cannot be empty");
    }

    let existing_count = state.manager.store().list_sessions(Some(&workstream.id))?.len();
    let title = p
        .title
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| format!("Session {}", existing_count + 1));

    let sid = format!("s-{}", uuid::Uuid::new_v4());
    let worktree_path = if p.use_worktree {
        let host_c = host.clone();
        let cwd_c = cwd.clone();
        let workstream_c = workstream.clone();
        let sid_c = sid.clone();
        let wt = tokio::task::spawn_blocking(move || {
            create_session_worktree(&host_c, &cwd_c, &workstream_c, &sid_c)
        })
        .await
        .context("worktree task panicked")??;
        Some(wt.path)
    } else {
        None
    };

    let now = Utc::now().timestamp();
    let sess = Session {
        id: sid.clone(),
        workstream_id: workstream.id.clone(),
        host_id: host.id.clone(),
        title,
        status: SessionStatus::Ready,
        rex_session_id: None,
        rex_block_id: None,
        cwd,
        worktree_path,
        archived_at: None,
        agent_session: None,
        muted: false,
        created_at: now,
        updated_at: now,
    };
    state.manager.store().upsert_session(&sess)?;
    let _ = state.manager.store().upsert_workstream(&Workstream {
        updated_at: now,
        ..workstream
    });

    if p.launch {
        state
            .manager
            .launch_with_command(&sess, &host, p.command)
            .await?;
    }
    (state.on_change)();
    let fresh = require_session(state, &sid)?;
    Ok(session_view(state, &fresh))
}

async fn handle_session_launch(state: &ControlApi, p: SessionLaunchParams) -> Result<SessionView> {
    let sess = require_session(state, &p.session_id)?;
    let host = resolve_host(state, &sess.host_id)?;
    state
        .manager
        .launch_with_command(&sess, &host, p.command)
        .await?;
    (state.on_change)();
    let fresh = require_session(state, &p.session_id)?;
    Ok(session_view(state, &fresh))
}

async fn handle_session_stop(state: &ControlApi, p: SessionIdParams) -> Result<SessionView> {
    let sess = require_session(state, &p.session_id)?;
    let host = resolve_host(state, &sess.host_id)?;
    state.manager.stop(&sess, &host).await;
    (state.on_change)();
    let fresh = require_session(state, &p.session_id)?;
    Ok(session_view(state, &fresh))
}

async fn handle_session_delete(state: &ControlApi, p: SessionIdParams) -> Result<Value> {
    let sess = require_session(state, &p.session_id)?;
    if sess.status.is_running() || state.manager.terminal(&sess.id).is_some() {
        let host = resolve_host(state, &sess.host_id)?;
        state.manager.stop(&sess, &host).await;
    }
    state.manager.store().delete_session(&sess.id)?;
    (state.on_change)();
    Ok(json!({"deleted": true, "session_id": sess.id}))
}

fn handle_session_read(state: &ControlApi, p: SessionReadParams) -> Result<SessionReadResult> {
    let sess = require_session(state, &p.session_id)?;
    let lines = p.lines.unwrap_or(DEFAULT_READ_LINES).clamp(1, MAX_READ_LINES);
    let live = state.manager.terminal(&sess.id);
    let attached = live.as_ref().is_some_and(|t| t.is_attached());
    let text = state.manager.read_tail(&sess.id, lines).unwrap_or_default();
    Ok(SessionReadResult {
        session_id: sess.id,
        status: sess.status,
        attached,
        text,
    })
}

fn handle_session_send(state: &ControlApi, p: SessionSendParams) -> Result<Value> {
    let _sess = require_session(state, &p.session_id)?;
    let mut bytes = p.data.into_bytes();
    if p.enter {
        bytes.push(b'\r');
    }
    let len = bytes.len();
    state.manager.write_input(&p.session_id, bytes)?;
    Ok(json!({"sent": true, "bytes": len}))
}

async fn handle_session_wait(state: &ControlApi, p: SessionWaitParams) -> Result<SessionWaitResult> {
    if p.session_ids.is_empty() {
        bail!("session_ids must not be empty");
    }
    let target_statuses: Vec<SessionStatus> = if p.statuses.is_empty() {
        default_wait_statuses()
    } else {
        p.statuses
    };
    let id_set: HashSet<String> = p.session_ids.iter().cloned().collect();

    // Subscribe BEFORE checking current statuses so we never miss a transition.
    let mut rx = state.manager.subscribe_events();
    let deadline = p
        .timeout_ms
        .map(|ms| Instant::now() + Duration::from_millis(ms));

    loop {
        let mut sessions = Vec::with_capacity(p.session_ids.len());
        for sid in &p.session_ids {
            sessions.push(require_session(state, sid)?);
        }

        let matched: Vec<&Session> = sessions
            .iter()
            .filter(|s| target_statuses.contains(&s.status))
            .collect();
        let done = if p.any {
            !matched.is_empty()
        } else {
            matched.len() == sessions.len()
        };

        if done {
            let entries = if p.any {
                matched
                    .into_iter()
                    .map(|s| wait_entry(state, s, p.include_lines))
                    .collect()
            } else {
                sessions
                    .iter()
                    .map(|s| wait_entry(state, s, p.include_lines))
                    .collect()
            };
            return Ok(SessionWaitResult {
                timed_out: false,
                sessions: entries,
            });
        }

        let recv_fut = async {
            loop {
                match rx.recv().await {
                    Ok((sid, _ev)) if id_set.contains(&sid) => return true,
                    Ok(_) => continue,
                    Err(RecvError::Lagged(_)) => return true,
                    Err(RecvError::Closed) => return false,
                }
            }
        };

        let woke = match deadline {
            Some(dl) => match tokio::time::timeout_at(dl, recv_fut).await {
                Ok(w) => w,
                Err(_) => {
                    let entries = sessions
                        .iter()
                        .map(|s| wait_entry(state, s, p.include_lines))
                        .collect();
                    return Ok(SessionWaitResult {
                        timed_out: true,
                        sessions: entries,
                    });
                }
            },
            None => recv_fut.await,
        };

        if !woke {
            let entries = sessions
                .iter()
                .map(|s| wait_entry(state, s, p.include_lines))
                .collect();
            return Ok(SessionWaitResult {
                timed_out: true,
                sessions: entries,
            });
        }
    }
}

fn wait_entry(state: &ControlApi, s: &Session, include_lines: Option<usize>) -> SessionWaitEntry {
    let text = include_lines.map(|n| {
        let clamped = n.clamp(1, MAX_READ_LINES);
        state.manager.read_tail(&s.id, clamped).unwrap_or_default()
    });
    SessionWaitEntry {
        session: session_view(state, s),
        text,
    }
}

async fn handle_question_ask(state: &ControlApi, p: QuestionAskParams) -> Result<QuestionAskResult> {
    let sid = p
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .context("session_id is required (set $LOOM_SESSION_ID or pass --session)")?;
    let sess = require_session(state, sid)?;

    let prompt = p.prompt.trim().to_string();
    if prompt.is_empty() {
        bail!("question prompt cannot be empty");
    }

    let mut seen_ids = HashSet::new();
    let mut options = Vec::with_capacity(p.options.len());
    for (idx, raw) in p.options.into_iter().enumerate() {
        let label = raw.label.trim().to_string();
        if label.is_empty() {
            bail!("option label cannot be empty");
        }
        let mut id = raw
            .id
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("opt-{}", idx + 1));
        if !seen_ids.insert(id.clone()) {
            id = format!("{id}-{}", idx + 1);
            seen_ids.insert(id.clone());
        }
        options.push(QuestionOption {
            id,
            label,
            description: raw.description.trim().to_string(),
            recommended: raw.recommended,
        });
    }
    if options.is_empty() && !p.allow_custom {
        bail!("question must provide at least one option or set allow_custom = true");
    }

    let now = Utc::now().timestamp();
    let q = Question {
        id: format!("q-{}", uuid::Uuid::new_v4()),
        session_id: sess.id.clone(),
        workstream_id: sess.workstream_id.clone(),
        prompt: prompt.clone(),
        context: p.context.trim().to_string(),
        options,
        multi_select: p.multi_select,
        allow_custom: p.allow_custom,
        status: QuestionStatus::Pending,
        answer: None,
        created_at: now,
        answered_at: None,
    };

    let rx = if p.wait {
        Some(state.manager.questions().register(&q.id))
    } else {
        None
    };

    state.manager.store().insert_question(&q)?;
    (state.on_change)();

    let workstream = state
        .manager
        .store()
        .get_workstream(&sess.workstream_id)
        .ok()
        .flatten();
    state.manager.notifier().notify_question(
        NotifyTarget {
            session_id: &sess.id,
            session_title: &sess.title,
            workstream_title: workstream.as_ref().map_or("", |w| w.title.as_str()),
            muted: sess.muted || workstream.as_ref().is_some_and(|w| w.muted),
        },
        &prompt,
    );

    let Some(rx) = rx else {
        return Ok(QuestionAskResult {
            question: q,
            timed_out: false,
        });
    };

    let resolved = match p.timeout_ms {
        Some(ms) => match tokio::time::timeout(Duration::from_millis(ms), rx).await {
            Ok(Ok(resolved)) => Some(resolved),
            Ok(Err(_)) => state.manager.store().get_question(&q.id)?,
            Err(_) => {
                let expired_at = Utc::now().timestamp();
                let _ = state.manager.store().resolve_question(
                    &q.id,
                    QuestionStatus::Expired,
                    None,
                    expired_at,
                );
                let updated = state
                    .manager
                    .store()
                    .get_question(&q.id)?
                    .unwrap_or(q);
                state.manager.questions().notify(&updated);
                (state.on_change)();
                return Ok(QuestionAskResult {
                    question: updated,
                    timed_out: true,
                });
            }
        },
        None => match rx.await {
            Ok(resolved) => Some(resolved),
            Err(_) => state.manager.store().get_question(&q.id)?,
        },
    };

    Ok(QuestionAskResult {
        question: resolved.unwrap_or(q),
        timed_out: false,
    })
}

fn handle_question_list(state: &ControlApi, p: QuestionListParams) -> Result<Vec<Question>> {
    state
        .manager
        .store()
        .list_questions(p.status, p.session_id.as_deref())
}
