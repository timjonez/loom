use crate::command::{ShellSpec, local_shell, shell_spec_with};
use crate::notify::{Notifier, NotifyKind, NotifyTarget};
use crate::osc::{Osc7501Event, Osc7501StreamParser, osc7501_query_response};
use crate::program::{ProgramState, is_shell};
use crate::questions::QuestionBroker;
use crate::rex::{self, RexEvent, RexTarget, link::LinkError};
use anyhow::{Context, Result, bail};
use chrono::Utc;
use loom_core::agent::{AgentSession, probe_agent_session};
use loom_core::models::{
    Host, HostKind, Question, QuestionAnswer, QuestionStatus, Session, SessionStatus,
};
use loom_core::store::SqliteStore;
use loom_term::{
    BackendCommand, PtyChild, PtyCommand, RepaintCallback, TermFeeder, TermIo, TerminalBackend,
    noop_repaint, spawn_pty,
};
use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, mpsc};

/// Erases the screen, scrollback and modes before a repaint.
const FULL_RESET: &[u8] = b"\x1bc";

/// Delays before each automatic reconnect attempt when a live Rex connection
/// drops (e.g. after an SSH tunnel failure or wake from sleep).
const RECONNECT_DELAYS: &[Duration] = &[
    Duration::ZERO,
    Duration::from_secs(2),
    Duration::from_secs(5),
];

/// Least time between two background agent-session probes of one terminal.
const AGENT_PROBE_MIN_INTERVAL: Duration = Duration::from_secs(2);
/// How long stopping a session waits to record its agent session first.
const AGENT_PROBE_STOP_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone)]
pub enum HarnessEvent {
    /// A new terminal started. `at_prompt` when it runs a plain shell rather
    /// than a command, so nothing is working yet.
    Launched { at_prompt: bool },
    StatusChanged(SessionStatus),
    /// The terminal's foreground is its shell again: whatever ran has ended.
    AtPrompt,
    RexAssigned(RexTarget),
    /// The terminal process exited.
    Exited(i32),
    /// The connection to a running session was lost, or the session was
    /// already gone when Loom tried to reattach.
    Detached(String),
    LaunchFailed(String),
}

struct RexLink {
    sock: Mutex<PathBuf>,
    target: RexTarget,
}

/// Maximum scrollback history lines serialized into an initial VT stream
/// snapshot (`terminal.stream.init`).
pub const STREAM_SCROLLBACK_LINES: usize = 1000;

/// A live chunk of raw PTY/Rex output (or an in-band resize) broadcast to
/// remote/desktop terminal stream subscribers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalStreamChunk {
    /// Monotonic sequence number for this terminal's output stream.
    pub seq: u64,
    /// When true, subscribers should reset their local terminal emulator before
    /// feeding `bytes` (e.g. after a Rex full-screen repaint).
    pub reset: bool,
    /// When present, the terminal was resized to `(cols, rows)` at this point
    /// in the stream, before `bytes` were produced.
    pub resize: Option<(u16, u16)>,
    pub bytes: Vec<u8>,
}

/// Authoritative VT snapshot returned atomically when subscribing to a
/// terminal's raw byte stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalStreamSnapshot {
    pub cols: usize,
    pub rows: usize,
    pub remote_sized: bool,
    /// Sequence number corresponding to the end of `replay`.
    pub seq: u64,
    /// Always false for VT snapshots; kept for protocol compatibility.
    pub truncated: bool,
    pub replay: Vec<u8>,
}

struct OutputStream {
    seq: u64,
    tx: broadcast::Sender<TerminalStreamChunk>,
}

impl OutputStream {
    fn new() -> Self {
        let (tx, _) = broadcast::channel(512);
        Self { seq: 0, tx }
    }

    fn broadcast_output(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        self.seq += 1;
        let _ = self.tx.send(TerminalStreamChunk {
            seq: self.seq,
            reset: false,
            resize: None,
            bytes: bytes.to_vec(),
        });
    }

    fn broadcast_reset(&mut self, resize: Option<(u16, u16)>, bytes: &[u8]) {
        self.seq += 1;
        let _ = self.tx.send(TerminalStreamChunk {
            seq: self.seq,
            reset: true,
            resize,
            bytes: bytes.to_vec(),
        });
    }

    fn broadcast_resize(&mut self, cols: u16, rows: u16) {
        if cols == 0 || rows == 0 {
            return;
        }
        self.seq += 1;
        let _ = self.tx.send(TerminalStreamChunk {
            seq: self.seq,
            reset: false,
            resize: Some((cols, rows)),
            bytes: Vec::new(),
        });
    }
}

/// A session's terminal: the emulator Loom draws, and what feeds it.
pub struct LiveTerminal {
    pub backend: Mutex<TerminalBackend>,
    attached: AtomicBool,
    /// Set by `stop` / `end_previous_run` before killing the terminal so late
    /// asynchronous exit/detach callbacks from the killed run do not clobber
    /// the session's `Finished` (or newly launched) status.
    stopped: AtomicBool,
    rex: Option<RexLink>,
    pty: Mutex<Option<PtyChild>>,
    program: Mutex<ProgramState>,
    /// A coding agent has reported itself (OSC 7501 `app`) in this terminal.
    agent_seen: AtomicBool,
    agent_probe_in_flight: AtomicBool,
    agent_probe_last: Mutex<Option<Instant>>,
    stream: Mutex<OutputStream>,
}

impl LiveTerminal {
    /// Whether output is still streaming in.
    pub fn is_attached(&self) -> bool {
        self.attached.load(Ordering::Relaxed)
    }

    /// Whether the session runs in Rex and survives Loom closing.
    pub fn is_persistent(&self) -> bool {
        self.rex.is_some()
    }

    /// The name of what the terminal is running (`opencode`, `cargo`, `zsh`),
    /// without arguments, when known.
    pub fn program(&self) -> Option<String> {
        self.program.lock().expect("program lock").label()
    }

    /// Atomically captures a clean VT snapshot of the terminal's current
    /// emulator state and returns a live receiver starting at `seq + 1`.
    ///
    /// Lock ordering: always `stream` -> `backend` -> `term`.
    pub fn subscribe_stream(
        &self,
    ) -> (TerminalStreamSnapshot, broadcast::Receiver<TerminalStreamChunk>) {
        let stream = self.stream.lock().expect("stream lock");
        let rx = stream.tx.subscribe();
        let seq = stream.seq;
        let backend = self.backend.lock().expect("terminal backend");
        let (cols, rows) = backend.dimensions();
        let remote_sized = backend.has_size_override();
        let replay = backend.vt_snapshot(STREAM_SCROLLBACK_LINES);
        (
            TerminalStreamSnapshot {
                cols,
                rows,
                remote_sized,
                seq,
                truncated: false,
                replay,
            },
            rx,
        )
    }

    fn feed_output(&self, feeder: &mut TermFeeder, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let mut stream = self.stream.lock().expect("stream lock");
        feeder.feed(bytes);
        stream.broadcast_output(bytes);
    }

    fn feed_reset(&self, feeder: &mut TermFeeder, size: Option<(u16, u16)>, bytes: &[u8]) {
        let mut stream = self.stream.lock().expect("stream lock");
        if let Some((cols, rows)) = size {
            feeder.resize(cols, rows);
        }
        feeder.feed(FULL_RESET);
        feeder.feed(bytes);
        stream.broadcast_reset(size, bytes);
    }

    /// Applies `f` to the program state; true when the label changed.
    fn update_program(&self, f: impl FnOnce(&mut ProgramState)) -> bool {
        let mut state = self.program.lock().expect("program lock");
        let before = state.label();
        f(&mut state);
        state.label() != before
    }

    fn kill_pty(&self) {
        self.stopped.store(true, Ordering::Release);
        if let Some(child) = self.pty.lock().expect("pty slot").as_ref() {
            child.kill();
        }
    }
}

struct EventBus {
    store: SqliteStore,
    on_repaint: RepaintCallback,
    live: Arc<Mutex<HashMap<String, Arc<LiveTerminal>>>>,
    control_sock: Mutex<Option<PathBuf>>,
    event_tx: mpsc::UnboundedSender<(String, HarnessEvent)>,
    broadcast_tx: broadcast::Sender<(String, HarnessEvent)>,
    notifier: Notifier,
    questions: Arc<QuestionBroker>,
}

impl EventBus {
    fn request_repaint(&self) {
        (self.on_repaint)();
    }

    fn control_socket(&self) -> Option<PathBuf> {
        self.control_sock.lock().expect("control_sock lock").clone()
    }

    async fn resolve_session_control_sock(&self, host: &Host) -> Option<PathBuf> {
        match host.kind {
            HostKind::Local => self.control_socket(),
            HostKind::Ssh => None,
        }
    }

    async fn rebuild_rex_link(
        &self,
        host: &Host,
        failed_gen: Option<u64>,
    ) -> Result<PathBuf, LinkError> {
        rex::link::rebuild_server_socket(host, failed_gen).await
    }

    /// Runs a Rex operation against `host`, rebuilding the SSH tunnel and
    /// socket forward once if connecting or executing the operation fails.
    async fn run_rex_with_recovery<T, F, Fut>(
        &self,
        host: &Host,
        op: F,
    ) -> Result<(PathBuf, T), LinkError>
    where
        F: Fn(PathBuf) -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        let generation = rex::link::current_generation(host);
        run_with_recovery_using(
            || rex::link::server_socket(host),
            || self.rebuild_rex_link(host, Some(generation)),
            op,
            &host.name,
        )
        .await
    }
    /// Records which agent session runs in `sid`'s terminal. Keeps the last
    /// known one when no agent is running (it exited, or hasn't started).
    fn capture_agent(&self, sid: &str, host: &Host) {
        match probe_agent_session(host, sid) {
            Ok(probe) => {
                if let Some(binding) = probe.binding_update()
                    && let Err(e) = self.store.set_session_agent(sid, binding.as_ref())
                {
                    tracing::warn!("record agent session for {sid}: {e:#}");
                }
            }
            Err(e) => tracing::debug!("probe agent session for {sid}: {e:#}"),
        }
    }

    /// Runs [`Self::capture_agent`] off-thread when a coding agent reports
    /// in, at most one probe at a time and not more often than
    /// [`AGENT_PROBE_MIN_INTERVAL`].
    fn request_agent_capture(self: &Arc<Self>, sid: &str, host: &Host, live: &Arc<LiveTerminal>) {
        if live.stopped.load(Ordering::Acquire) {
            return;
        }
        {
            let mut last = live.agent_probe_last.lock().expect("probe lock");
            if last.is_some_and(|t| t.elapsed() < AGENT_PROBE_MIN_INTERVAL)
                || live.agent_probe_in_flight.swap(true, Ordering::AcqRel)
            {
                return;
            }
            *last = Some(Instant::now());
        }
        let bus = self.clone();
        let sid = sid.to_string();
        let host = host.clone();
        let live = live.clone();
        std::thread::spawn(move || {
            bus.capture_agent(&sid, &host);
            live.agent_probe_in_flight.store(false, Ordering::Release);
        });
    }

    fn emit(&self, sid: &str, ev: HarnessEvent) {
        self.apply_event(sid, &ev);
        let _ = self.broadcast_tx.send((sid.to_string(), ev.clone()));
        let _ = self.event_tx.send((sid.to_string(), ev));
        self.request_repaint();
    }

    fn apply_event(&self, session_id: &str, event: &HarnessEvent) {
        let now = Utc::now().timestamp();
        let Ok(Some(mut s)) = self.store.get_session(session_id) else {
            return;
        };
        let before = s.status;
        match event {
            HarnessEvent::Launched { at_prompt } => {
                s.status = if *at_prompt {
                    SessionStatus::Idle
                } else {
                    SessionStatus::Working
                };
            }
            HarnessEvent::StatusChanged(status) => {
                // A status reported after exit comes from the last output.
                if before.is_running() {
                    s.status = *status;
                }
            }
            HarnessEvent::AtPrompt => {
                if before.is_running() {
                    s.status = SessionStatus::Idle;
                }
            }
            HarnessEvent::RexAssigned(t) => {
                s.rex_session_id = Some(t.session_id.clone());
                s.rex_block_id = Some(t.block_id.clone());
            }
            HarnessEvent::Exited(code) => {
                s.status = if *code == 0 {
                    SessionStatus::Finished
                } else {
                    SessionStatus::Failed
                };
            }
            HarnessEvent::Detached(_) => {
                let attached = self
                    .live
                    .lock()
                    .expect("live lock")
                    .get(session_id)
                    .is_some_and(|t| t.is_attached());
                if before.is_running() && !attached {
                    s.status = SessionStatus::Finished;
                }
            }
            HarnessEvent::LaunchFailed(_) => s.status = SessionStatus::Failed,
        }
        s.updated_at = now;
        let _ = self.store.upsert_session(&s);
        if matches!(event, HarnessEvent::Launched { .. }) {
            self.notifier.note_launched(session_id);
        }
        if matches!(event, HarnessEvent::Exited(_)) {
            self.questions.expire_for_session(&self.store, session_id);
        }
        if s.status == before {
            return;
        }
        let kind = match event {
            HarnessEvent::StatusChanged(_) => NotifyKind::for_transition(s.status, false),
            HarnessEvent::Exited(_) => NotifyKind::for_transition(s.status, true),
            _ => None,
        };
        if let Some(kind) = kind {
            let workstream = self.store.get_workstream(&s.workstream_id).ok().flatten();
            self.notifier.notify(
                kind,
                NotifyTarget {
                    session_id: &s.id,
                    session_title: &s.title,
                    workstream_title: workstream.as_ref().map_or("", |w| w.title.as_str()),
                    muted: s.muted || workstream.as_ref().is_some_and(|w| w.muted),
                },
            );
        }
    }
}

pub struct SessionManager {
    bus: Arc<EventBus>,
    next_term_id: AtomicU64,
    notification_clicks: Mutex<Option<mpsc::UnboundedReceiver<String>>>,
}

impl SessionManager {
    /// A manager that shows desktop notifications and invokes `on_repaint` /
    /// `on_focus` for a local GUI window.
    pub fn new(
        store: SqliteStore,
        on_repaint: RepaintCallback,
        on_focus: Arc<dyn Fn() + Send + Sync>,
    ) -> (Self, mpsc::UnboundedReceiver<(String, HarnessEvent)>) {
        let (click_tx, click_rx) = mpsc::unbounded_channel();
        let repaint_on_click = on_repaint.clone();
        let focus = Arc::new(move || {
            on_focus();
            repaint_on_click();
        });
        let notifier = Notifier::desktop(focus, click_tx);
        let (mgr, event_rx) = Self::with_notifier(store, on_repaint, notifier);
        *mgr.notification_clicks.lock().expect("clicks lock") = Some(click_rx);
        (mgr, event_rx)
    }

    /// A headless manager with no GUI repaint callback.
    pub fn headless(
        store: SqliteStore,
        notifier: Notifier,
    ) -> (Self, mpsc::UnboundedReceiver<(String, HarnessEvent)>) {
        Self::with_notifier(store, noop_repaint(), notifier)
    }

    pub fn with_notifier(
        store: SqliteStore,
        on_repaint: RepaintCallback,
        notifier: Notifier,
    ) -> (Self, mpsc::UnboundedReceiver<(String, HarnessEvent)>) {
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let (broadcast_tx, _) = broadcast::channel(256);
        let live = Arc::new(Mutex::new(HashMap::new()));
        let bus = Arc::new(EventBus {
            store,
            on_repaint,
            live,
            control_sock: Mutex::new(None),
            event_tx,
            broadcast_tx,
            notifier,
            questions: Arc::new(QuestionBroker::new()),
        });
        (
            Self {
                bus,
                next_term_id: AtomicU64::new(1),
                notification_clicks: Mutex::new(None),
            },
            event_rx,
        )
    }

    pub fn store(&self) -> &SqliteStore {
        &self.bus.store
    }

    pub fn notifier(&self) -> &Notifier {
        &self.bus.notifier
    }

    pub fn questions(&self) -> &Arc<QuestionBroker> {
        &self.bus.questions
    }

    /// Submits a user answer to a pending question, persists it to SQLite, and
    /// wakes any blocking `question.ask` RPC waiter.
    pub fn answer_question(
        &self,
        question_id: &str,
        selected_ids: Vec<String>,
        custom_text: Option<String>,
    ) -> Result<Question> {
        let Some(mut q) = self.bus.store.get_question(question_id)? else {
            bail!("question not found: {question_id}");
        };
        if q.status != QuestionStatus::Pending {
            bail!(
                "question {question_id} is already {}",
                q.status.as_str()
            );
        }

        let mut resolved_ids = Vec::new();
        let mut resolved_labels = Vec::new();
        for raw in selected_ids {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let matched = q
                .options
                .iter()
                .find(|o| o.id == trimmed || o.label.eq_ignore_ascii_case(trimmed));
            let Some(opt) = matched else {
                bail!("unknown option '{trimmed}' for question {question_id}");
            };
            if !resolved_ids.contains(&opt.id) {
                resolved_ids.push(opt.id.clone());
                resolved_labels.push(opt.label.clone());
            }
        }
        if !q.multi_select && resolved_ids.len() > 1 {
            bail!("question {question_id} only allows selecting one option");
        }

        let custom = custom_text
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if custom.is_some() && !q.allow_custom {
            bail!("question {question_id} does not allow custom answers");
        }
        if resolved_ids.is_empty() && custom.is_none() {
            bail!("an answer must select at least one option or provide custom text");
        }

        let answer = QuestionAnswer {
            selected_ids: resolved_ids,
            selected_labels: resolved_labels,
            custom_text: custom,
        };
        let now = Utc::now().timestamp();
        if !self.bus.store.resolve_question(
            &q.id,
            QuestionStatus::Answered,
            Some(&answer),
            now,
        )? {
            bail!("question {question_id} was already resolved");
        }
        q.status = QuestionStatus::Answered;
        q.answer = Some(answer);
        q.answered_at = Some(now);
        self.bus.questions.notify(&q);
        self.bus.request_repaint();
        Ok(q)
    }

    /// Dismisses a pending question without an answer and wakes any waiter.
    pub fn dismiss_question(&self, question_id: &str) -> Result<Question> {
        let Some(mut q) = self.bus.store.get_question(question_id)? else {
            bail!("question not found: {question_id}");
        };
        if q.status != QuestionStatus::Pending {
            bail!(
                "question {question_id} is already {}",
                q.status.as_str()
            );
        }
        let now = Utc::now().timestamp();
        if !self
            .bus
            .store
            .resolve_question(&q.id, QuestionStatus::Dismissed, None, now)?
        {
            bail!("question {question_id} was already resolved");
        }
        q.status = QuestionStatus::Dismissed;
        q.answered_at = Some(now);
        self.bus.questions.notify(&q);
        self.bus.request_repaint();
        Ok(q)
    }

    async fn resolve_session_control_sock(&self, host: &Host) -> Option<PathBuf> {
        self.bus.resolve_session_control_sock(host).await
    }

    /// Session ids of clicked notifications. Only the first call gets them.
    pub fn take_notification_clicks(&self) -> Option<mpsc::UnboundedReceiver<String>> {
        self.notification_clicks.lock().expect("clicks lock").take()
    }

    pub fn set_control_socket(&self, path: Option<PathBuf>) {
        *self.bus.control_sock.lock().expect("control_sock lock") = path;
    }

    pub fn control_socket(&self) -> Option<PathBuf> {
        self.bus.control_socket()
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<(String, HarnessEvent)> {
        self.bus.broadcast_tx.subscribe()
    }

    pub fn terminal(&self, session_id: &str) -> Option<Arc<LiveTerminal>> {
        self.bus.live.lock().expect("live lock").get(session_id).cloned()
    }

    /// Writes bytes directly to a live session's terminal input.
    pub fn write_input(&self, session_id: &str, data: Vec<u8>) -> Result<()> {
        let Some(live) = self.terminal(session_id) else {
            bail!("session {session_id} has no live terminal");
        };
        if !live.is_attached() {
            bail!("session {session_id} terminal is not attached");
        }
        live.backend
            .lock()
            .expect("terminal backend")
            .process_command(BackendCommand::Write(data));
        Ok(())
    }

    /// Reads up to `max_lines` of screen and scrollback from a live session.
    pub fn read_tail(&self, session_id: &str, max_lines: usize) -> Option<String> {
        let live = self.terminal(session_id)?;
        Some(
            live.backend
                .lock()
                .expect("terminal backend")
                .text_tail(max_lines),
        )
    }

    /// The visible screen of a live session, as styled text.
    pub fn screen_snapshot(&self, session_id: &str) -> Option<loom_term::snapshot::ScreenSnapshot> {
        let live = self.terminal(session_id)?;
        let backend = live.backend.lock().expect("terminal backend");
        Some(backend.screen_snapshot())
    }

    /// A slice of scrollback history above the visible screen of a live session.
    pub fn scrollback_snapshot(
        &self,
        session_id: &str,
        offset: usize,
        limit: usize,
    ) -> Option<loom_term::snapshot::ScrollbackSlice> {
        let live = self.terminal(session_id)?;
        let backend = live.backend.lock().expect("terminal backend");
        Some(backend.scrollback_snapshot(offset, limit))
    }

    /// Forwards a remote scroll gesture (positive = up, negative = down) to a
    /// live session's terminal when the running program handles scroll events.
    pub fn remote_scroll(&self, session_id: &str, lines: i32) -> Result<()> {
        let Some(live) = self.terminal(session_id) else {
            bail!("session {session_id} has no live terminal");
        };
        live.backend.lock().expect("terminal backend").remote_scroll(lines);
        Ok(())
    }

    /// Resizes a live session's terminal for a remote viewer, holding that
    /// size until [`Self::release_remote_size`] or someone types in Loom's own
    /// view of it.
    pub fn set_remote_size(&self, session_id: &str, owner: u64, cols: u16, rows: u16) -> Result<()> {
        let Some(live) = self.terminal(session_id) else {
            bail!("session {session_id} has no live terminal");
        };
        let mut stream = live.stream.lock().expect("stream lock");
        {
            let mut backend = live.backend.lock().expect("terminal backend");
            backend.set_size_override(owner, cols, rows);
        }
        stream.broadcast_resize(cols, rows);
        drop(stream);
        self.bus.request_repaint();
        Ok(())
    }

    /// Gives `owner`'s hold on a session's terminal size back to Loom.
    pub fn release_remote_size(&self, session_id: &str, owner: u64) {
        if let Some(live) = self.terminal(session_id) {
            let mut stream = live.stream.lock().expect("stream lock");
            let restored = {
                let mut backend = live.backend.lock().expect("terminal backend");
                if backend.release_size_override(owner) {
                    Some(backend.dimensions())
                } else {
                    None
                }
            };
            if let Some((cols, rows)) = restored {
                stream.broadcast_resize(cols as u16, rows as u16);
                drop(stream);
                self.bus.request_repaint();
            }
        }
    }

    /// Takes a session's terminal size back from any remote viewer.
    pub fn reclaim_remote_size(&self, session_id: &str) -> bool {
        if let Some(live) = self.terminal(session_id) {
            let mut stream = live.stream.lock().expect("stream lock");
            let restored = {
                let mut backend = live.backend.lock().expect("terminal backend");
                if backend.reclaim_size() {
                    Some(backend.dimensions())
                } else {
                    None
                }
            };
            if let Some((cols, rows)) = restored {
                stream.broadcast_resize(cols as u16, rows as u16);
                drop(stream);
                self.bus.request_repaint();
                return true;
            }
        }
        false
    }

    fn emit(&self, sid: &str, ev: HarnessEvent) {
        self.bus.emit(sid, ev);
    }

    /// Starts a shell terminal for the session. Any previous run is ended first.
    pub async fn launch(&self, session: &Session, host: &Host) {
        let _ = self.launch_with_command(session, host, Vec::new()).await;
    }

    /// Starts a terminal for the session, optionally running `argv` instead of
    /// the user's default login shell. Any previous run is ended first.
    pub async fn launch_with_command(
        &self,
        session: &Session,
        host: &Host,
        argv: Vec<String>,
    ) -> Result<()> {
        let sid = session.id.clone();
        if let Some(agent) = AgentSession::from_argv(&argv)
            && let Err(e) = self.bus.store.set_session_agent(&sid, Some(&agent))
        {
            tracing::warn!("record agent session for {sid}: {e:#}");
        }
        if let Err(e) = self.try_launch(session, host, argv).await {
            self.emit(&sid, HarnessEvent::LaunchFailed(format!("{e:#}")));
            return Err(e);
        }
        Ok(())
    }

    async fn try_launch(&self, session: &Session, host: &Host, argv: Vec<String>) -> Result<()> {
        let sid = session.id.clone();
        self.end_previous_run(session, host).await;

        let control_sock = self.resolve_session_control_sock(host).await;
        let spec = shell_spec_with(session, argv, control_sock.as_deref());
        let label = format!("loom {}", session.title);
        let launched = HarnessEvent::Launched {
            at_prompt: spec.argv.is_empty(),
        };

        let created = self
            .bus
            .run_rex_with_recovery(host, |sock| {
                let label = label.clone();
                let spec = spec.clone();
                async move {
                    rex::create_session(&sock, &label, &spec, (120, 40))
                        .await
                        .context("create Rex session")
                }
            })
            .await;

        match created {
            Ok((sock, target)) => {
                self.emit(&sid, HarnessEvent::RexAssigned(target.clone()));
                self.emit(&sid, launched);
                self.attach_rex_with_recovery(&sid, host, sock, target).await
            }
            Err(LinkError::NotInstalled) => {
                tracing::info!("rex isn't installed on {}; the session won't survive Loom closing", host.name);
                self.emit(&sid, launched);
                self.start_pty(&sid, host, &spec)
            }
            Err(LinkError::Other(e)) => Err(e.context(format!("reach Rex on {}", host.name))),
        }
    }

    async fn end_previous_run(&self, session: &Session, host: &Host) {
        let old = self.bus.live.lock().expect("live lock").remove(&session.id);
        if let Some(t) = &old {
            t.kill_pty();
        }
        if let Some(rex_sid) = &session.rex_session_id {
            let rex_sid = rex_sid.clone();
            if let Err(e) = self
                .bus
                .run_rex_with_recovery(host, |sock| {
                    let rex_sid = rex_sid.clone();
                    async move { rex::destroy_session(&sock, &rex_sid).await }
                })
                .await
                && !matches!(e, LinkError::NotInstalled)
            {
                tracing::warn!("couldn't end previous Rex session {rex_sid}: {e:#}");
            }
        }
    }

    /// Reconnects to a session still running in Rex, such as after Loom
    /// restarts. Marks it detached if it's gone.
    pub async fn reattach(&self, session: &Session, host: &Host) {
        let sid = session.id.clone();
        let (Some(rex_sid), Some(bid)) = (&session.rex_session_id, &session.rex_block_id) else {
            self.emit(&sid, HarnessEvent::Detached("the session ended when Loom closed".into()));
            return;
        };
        let target = RexTarget {
            session_id: rex_sid.clone(),
            block_id: bid.clone(),
        };
        let result = async {
            let rex_sid = rex_sid.clone();
            let (sock, exists) = self
                .bus
                .run_rex_with_recovery(host, |sock| {
                    let rex_sid = rex_sid.clone();
                    async move { rex::session_exists(&sock, &rex_sid).await }
                })
                .await?;
            if !exists {
                return Ok(false);
            }
            self.attach_rex_with_recovery(&sid, host, sock, target).await?;
            Ok::<_, anyhow::Error>(true)
        }
        .await;
        match result {
            Ok(true) => {}
            Ok(false) => self.emit(&sid, HarnessEvent::Detached("the Rex session has ended".into())),
            Err(e) => self.emit(&sid, HarnessEvent::Detached(format!("couldn't reattach: {e:#}"))),
        }
    }

    async fn attach_rex_with_recovery(
        &self,
        sid: &str,
        host: &Host,
        sock: PathBuf,
        target: RexTarget,
    ) -> Result<()> {
        let generation = rex::link::current_generation(host);
        match self.attach_rex(sid, host, sock, target.clone()).await {
            Ok(()) => Ok(()),
            Err(first_err) => {
                tracing::warn!(
                    "attaching to Rex session {sid} on {} failed ({first_err:#}); rebuilding tunnel and retrying",
                    host.name
                );
                let new_sock = self.bus.rebuild_rex_link(host, Some(generation)).await?;
                self.attach_rex(sid, host, new_sock, target).await
            }
        }
    }

    async fn attach_rex(&self, sid: &str, host: &Host, sock: PathBuf, target: RexTarget) -> Result<()> {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let attachment = rex::attach(sock.clone(), target.clone(), tx).await?;
        let swap_io = Arc::new(SwapIo::new(attachment.io));
        let (live, mut feeder) = self.new_terminal(
            swap_io.clone(),
            false,
            Some(RexLink {
                sock: Mutex::new(sock),
                target: target.clone(),
            }),
        );
        self.bus
            .live
            .lock()
            .expect("live lock")
            .insert(sid.to_string(), live.clone());

        let bus = self.bus.clone();
        let sid = sid.to_string();
        let host = host.clone();
        let mut sock_gen = rex::link::current_generation(&host);
        tokio::spawn(async move {
            'events: loop {
                while let Some(ev) = rx.recv().await {
                    let out = match ev {
                        RexEvent::Repaint { content, size } => {
                            live.feed_reset(&mut feeder, size, content.as_bytes());
                            continue;
                        }
                        RexEvent::Output(bytes) => {
                            live.feed_output(&mut feeder, &bytes);
                            continue;
                        }
                        RexEvent::App(app) => {
                            let reported = app.is_some();
                            if live.update_program(|p| p.app = app) {
                                bus.request_repaint();
                            }
                            if reported {
                                live.agent_seen.store(true, Ordering::Release);
                                bus.request_agent_capture(&sid, &host, &live);
                            }
                            continue;
                        }
                        RexEvent::Foreground(name) => {
                            let at_prompt = name.as_deref().is_some_and(is_shell);
                            if live.update_program(|p| p.foreground = name) {
                                bus.request_repaint();
                            }
                            if !at_prompt || live.stopped.load(Ordering::Acquire) {
                                continue;
                            }
                            HarnessEvent::AtPrompt
                        }
                        RexEvent::Status(s) => {
                            if live.stopped.load(Ordering::Acquire) {
                                continue;
                            }
                            if s == SessionStatus::Idle && live.agent_seen.load(Ordering::Acquire) {
                                bus.request_agent_capture(&sid, &host, &live);
                            }
                            HarnessEvent::StatusChanged(s)
                        }
                        RexEvent::Exited(code) => {
                            if live.stopped.load(Ordering::Acquire) {
                                continue;
                            }
                            HarnessEvent::Exited(code)
                        }
                        RexEvent::Closed(reason) => {
                            live.attached.store(false, Ordering::Relaxed);
                            if !live.stopped.load(Ordering::Acquire) {
                                bus.emit(&sid, HarnessEvent::Detached(reason));
                            }
                            break 'events;
                        }
                        RexEvent::Disconnected(reason) => {
                            if live.stopped.load(Ordering::Acquire) {
                                break 'events;
                            }
                            tracing::warn!(
                                "Rex connection for session {sid} on {} dropped ({reason}); rebuilding tunnel and reattaching",
                                host.name
                            );
                            let mut reconnected = None;
                            let mut session_ended = false;
                            for delay in RECONNECT_DELAYS {
                                if !delay.is_zero() {
                                    tokio::time::sleep(*delay).await;
                                }
                                if live.stopped.load(Ordering::Acquire) {
                                    break 'events;
                                }
                                let new_sock = match bus.rebuild_rex_link(&host, Some(sock_gen)).await {
                                    Ok(s) => s,
                                    Err(LinkError::NotInstalled) => break,
                                    Err(LinkError::Other(e)) => {
                                        tracing::warn!(
                                            "rebuild Rex link for {sid} on {} failed: {e:#}",
                                            host.name
                                        );
                                        continue;
                                    }
                                };
                                sock_gen = rex::link::current_generation(&host);
                                match rex::session_exists(&new_sock, &target.session_id).await {
                                    Ok(false) => {
                                        session_ended = true;
                                        break;
                                    }
                                    Err(e) => {
                                        tracing::warn!(
                                            "check Rex session {sid} on {} after rebuild failed: {e:#}",
                                            host.name
                                        );
                                        continue;
                                    }
                                    Ok(true) => {}
                                }
                                let (new_tx, new_rx) = mpsc::unbounded_channel();
                                match rex::attach(new_sock.clone(), target.clone(), new_tx).await {
                                    Ok(new_att) => {
                                        reconnected = Some((new_sock, new_att, new_rx));
                                        break;
                                    }
                                    Err(e) => {
                                        tracing::warn!(
                                            "reattach Rex session {sid} on {} failed: {e:#}",
                                            host.name
                                        );
                                    }
                                }
                            }
                            if let Some((new_sock, new_att, new_rx)) = reconnected {
                                swap_io.replace(new_att.io);
                                if let Some(link) = &live.rex {
                                    *link.sock.lock().expect("rex sock") = new_sock;
                                }
                                rx = new_rx;
                                tracing::info!(
                                    "recovered Rex connection for session {sid} on {}",
                                    host.name
                                );
                                continue 'events;
                            }
                            live.attached.store(false, Ordering::Relaxed);
                            if !live.stopped.load(Ordering::Acquire) {
                                let detach_reason = if session_ended {
                                    "the Rex session has ended".into()
                                } else {
                                    reason
                                };
                                bus.emit(&sid, HarnessEvent::Detached(detach_reason));
                            }
                            break 'events;
                        }
                    };
                    bus.emit(&sid, out);
                }
                break;
            }
        });
        Ok(())
    }

    fn start_pty(&self, sid: &str, host: &Host, spec: &ShellSpec) -> Result<()> {
        let pty_cmd = match host.kind {
            HostKind::Local => {
                let (program, args) = if spec.argv.is_empty() {
                    (local_shell(), Vec::new())
                } else {
                    (spec.argv[0].clone(), spec.argv[1..].to_vec())
                };
                PtyCommand {
                    program,
                    args,
                    cwd: Some(PathBuf::from(&spec.cwd)),
                    env: spec.env.clone(),
                }
            }
            HostKind::Ssh => {
                bail!("SSH hosts are retired; run loomd on the remote machine instead");
            }
        };

        // The terminal is built before the PTY so the reader thread can feed
        // it from the first byte; its input side connects once the PTY exists.
        let (io_tx, io_rx) = std::sync::mpsc::channel::<Arc<dyn TermIo>>();
        let lazy_io: Arc<dyn TermIo> = Arc::new(LazyIo::new(io_rx));
        let (live, mut feeder) = self.new_terminal(lazy_io.clone(), true, None);

        let bus = self.bus.clone();
        let out_sid = sid.to_string();
        let osc_io = lazy_io;
        let osc_live = live.clone();
        let osc_host = host.clone();
        let mut osc = Osc7501StreamParser::default();
        let on_output = move |bytes: &[u8]| {
            // Answer OSC 7501 queries before feeding the emulator so our reply
            // precedes any trailing DA1/DECRQM sentinel reply in the same chunk.
            for ev in osc.feed(bytes) {
                match ev {
                    Osc7501Event::Status(s) => {
                        if !osc_live.stopped.load(Ordering::Acquire) {
                            if s == SessionStatus::Idle && osc_live.agent_seen.load(Ordering::Acquire) {
                                bus.request_agent_capture(&out_sid, &osc_host, &osc_live);
                            }
                            bus.emit(&out_sid, HarnessEvent::StatusChanged(s));
                        }
                    }
                    Osc7501Event::App(app) => {
                        let reported = app.is_some();
                        if osc_live.update_program(|p| p.app = app) {
                            bus.request_repaint();
                        }
                        if reported {
                            osc_live.agent_seen.store(true, Ordering::Release);
                            bus.request_agent_capture(&out_sid, &osc_host, &osc_live);
                        }
                    }
                    Osc7501Event::PromptStart => {
                        if osc_live.update_program(|p| p.app = None) {
                            bus.request_repaint();
                        }
                        if !osc_live.stopped.load(Ordering::Acquire) {
                            bus.emit(&out_sid, HarnessEvent::AtPrompt);
                        }
                    }
                    Osc7501Event::Query { bell_terminated } => {
                        osc_io.write(osc7501_query_response(bell_terminated).to_vec());
                    }
                }
            }
            osc_live.feed_output(&mut feeder, bytes);
        };
        let bus = self.bus.clone();
        let exit_sid = sid.to_string();
        let exit_live = live.clone();
        let on_exit = move |code: i32| {
            exit_live.attached.store(false, Ordering::Relaxed);
            if !exit_live.stopped.load(Ordering::Acquire) {
                bus.emit(&exit_sid, HarnessEvent::Exited(code));
            }
        };

        let (io, child) = spawn_pty(&pty_cmd, on_output, on_exit)?;
        let _ = io_tx.send(io);
        *live.pty.lock().expect("pty slot") = Some(child);
        self.bus
            .live
            .lock()
            .expect("live lock")
            .insert(sid.to_string(), live);
        Ok(())
    }

    fn new_terminal(
        &self,
        io: Arc<dyn TermIo>,
        answer_queries: bool,
        rex: Option<RexLink>,
    ) -> (Arc<LiveTerminal>, TermFeeder) {
        let id = self.next_term_id.fetch_add(1, Ordering::Relaxed);
        let (backend, feeder) =
            TerminalBackend::new(id, self.bus.on_repaint.clone(), io, answer_queries);
        (
            Arc::new(LiveTerminal {
                backend: Mutex::new(backend),
                attached: AtomicBool::new(true),
                stopped: AtomicBool::new(false),
                rex,
                pty: Mutex::new(None),
                program: Mutex::new(ProgramState::default()),
                agent_seen: AtomicBool::new(false),
                agent_probe_in_flight: AtomicBool::new(false),
                agent_probe_last: Mutex::new(None),
                stream: Mutex::new(OutputStream::new()),
            }),
            feeder,
        )
    }

    /// Ends the harness and its Rex session, first recording which agent
    /// session it had open so it can be resumed later.
    pub async fn stop(&self, session: &Session, host: &Host) {
        if let Some(live) = self.terminal(&session.id)
            && live.is_attached()
            && live.agent_seen.load(Ordering::Acquire)
        {
            let bus = self.bus.clone();
            let (sid, host) = (session.id.clone(), host.clone());
            let probe = tokio::task::spawn_blocking(move || bus.capture_agent(&sid, &host));
            if tokio::time::timeout(AGENT_PROBE_STOP_TIMEOUT, probe).await.is_err() {
                tracing::warn!("timed out recording the agent session of {}", session.id);
            }
        }
        self.bus.notifier.note_stopped(&session.id);
        let live = self.bus.live.lock().expect("live lock").remove(&session.id);
        if let Some(l) = &live {
            l.kill_pty();
        }
        match live.as_ref().and_then(|l| l.rex.as_ref()) {
            Some(link) => {
                let sock = link.sock.lock().expect("rex sock").clone();
                let generation = rex::link::current_generation(host);
                if let Err(first_err) = rex::destroy_session(&sock, &link.target.session_id).await {
                    tracing::warn!(
                        "stop {} on {} failed ({first_err:#}); rebuilding tunnel and retrying",
                        session.id,
                        host.name
                    );
                    match self.bus.rebuild_rex_link(host, Some(generation)).await {
                        Ok(new_sock) => {
                            if let Err(e) =
                                rex::destroy_session(&new_sock, &link.target.session_id).await
                            {
                                tracing::warn!("stop {}: {e:#}", session.id);
                            }
                        }
                        Err(e) => tracing::warn!("stop {} rebuild: {e:#}", session.id),
                    }
                }
            }
            None => {
                if let Some(rex_sid) = &session.rex_session_id {
                    let rex_sid = rex_sid.clone();
                    let _ = self
                        .bus
                        .run_rex_with_recovery(host, |sock| {
                            let rex_sid = rex_sid.clone();
                            async move { rex::destroy_session(&sock, &rex_sid).await }
                        })
                        .await;
                }
            }
        }
        self.emit(&session.id, HarnessEvent::Exited(0));
    }

    /// Records an event in the store.
    pub fn apply_event(&self, session_id: &str, event: &HarnessEvent) {
        self.bus.apply_event(session_id, event);
    }
}

/// Runs `op` against a Rex socket obtained from `connect`; if obtaining the
/// socket or running `op` fails (other than [`LinkError::NotInstalled`]),
/// invokes `rebuild` to tear down and recreate the tunnel/forward and retries
/// `op` once.
async fn run_with_recovery_using<T, C, CFut, R, RFut, F, FFut>(
    connect: C,
    rebuild: R,
    op: F,
    host_name: &str,
) -> Result<(PathBuf, T), LinkError>
where
    C: FnOnce() -> CFut,
    CFut: Future<Output = Result<PathBuf, LinkError>>,
    R: FnOnce() -> RFut,
    RFut: Future<Output = Result<PathBuf, LinkError>>,
    F: Fn(PathBuf) -> FFut,
    FFut: Future<Output = Result<T>>,
{
    match connect().await {
        Ok(sock) => match op(sock.clone()).await {
            Ok(val) => Ok((sock, val)),
            Err(first_err) => {
                tracing::warn!(
                    "Rex operation on {host_name} failed ({first_err:#}); rebuilding tunnel and retrying"
                );
                let new_sock = rebuild().await?;
                let val = op(new_sock.clone()).await.map_err(LinkError::Other)?;
                Ok((new_sock, val))
            }
        },
        Err(LinkError::NotInstalled) => Err(LinkError::NotInstalled),
        Err(LinkError::Other(first_err)) => {
            tracing::warn!(
                "reaching Rex on {host_name} failed ({first_err:#}); rebuilding tunnel and retrying"
            );
            let new_sock = rebuild().await?;
            let val = op(new_sock.clone()).await.map_err(LinkError::Other)?;
            Ok((new_sock, val))
        }
    }
}

/// A [`TermIo`] whose underlying transport can be swapped when a live Rex
/// session reconnects over a rebuilt tunnel.
struct SwapIo {
    io: Mutex<Arc<dyn TermIo>>,
}

impl SwapIo {
    fn new(io: Arc<dyn TermIo>) -> Self {
        Self { io: Mutex::new(io) }
    }

    fn replace(&self, next: Arc<dyn TermIo>) {
        *self.io.lock().expect("swap io") = next;
    }
}

impl TermIo for SwapIo {
    fn write(&self, data: Vec<u8>) {
        let io = self.io.lock().expect("swap io").clone();
        io.write(data);
    }

    fn resize(&self, cols: u16, rows: u16, cell_width: u16, cell_height: u16) {
        let io = self.io.lock().expect("swap io").clone();
        io.resize(cols, rows, cell_width, cell_height);
    }
}

/// A [`TermIo`] whose target arrives after the terminal is built, so the PTY
/// can be spawned with callbacks that already refer to the terminal.
struct LazyIo {
    rx: Mutex<Option<std::sync::mpsc::Receiver<Arc<dyn TermIo>>>>,
    io: Mutex<Option<Arc<dyn TermIo>>>,
}

impl LazyIo {
    fn new(rx: std::sync::mpsc::Receiver<Arc<dyn TermIo>>) -> Self {
        Self {
            rx: Mutex::new(Some(rx)),
            io: Mutex::new(None),
        }
    }

    fn get(&self) -> Option<Arc<dyn TermIo>> {
        let mut io = self.io.lock().expect("lazy io");
        if io.is_none()
            && let Some(rx) = self.rx.lock().expect("lazy rx").take()
        {
            *io = rx.recv().ok();
        }
        io.clone()
    }
}

impl TermIo for LazyIo {
    fn write(&self, data: Vec<u8>) {
        if let Some(io) = self.get() {
            io.write(data);
        }
    }

    fn resize(&self, cols: u16, rows: u16, cell_width: u16, cell_height: u16) {
        if let Some(io) = self.get() {
            io.resize(cols, rows, cell_width, cell_height);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notify::DesktopNotification;
    use loom_core::hosts::local_host;
    use loom_core::models::{Workstream, WorkstreamStatus};

    type Sent = Arc<Mutex<Vec<DesktopNotification>>>;

    fn recording_manager(
        store: SqliteStore,
    ) -> (SessionManager, mpsc::UnboundedReceiver<(String, HarnessEvent)>, Sent) {
        let sent: Sent = Arc::new(Mutex::new(Vec::new()));
        let sink = sent.clone();
        let notifier = Notifier::new(Box::new(move |n| sink.lock().unwrap().push(n)));
        let (mgr, rx) = SessionManager::headless(store, notifier);
        (mgr, rx, sent)
    }

    fn kinds(sent: &Sent) -> Vec<NotifyKind> {
        sent.lock().unwrap().iter().map(|n| n.kind).collect()
    }

    #[test]
    fn notifies_on_transitions_but_not_when_muted_or_stopped() {
        let store = SqliteStore::open_in_memory().unwrap();
        store.upsert_host(&local_host()).unwrap();
        store
            .upsert_workstream(&Workstream {
                id: "u".into(),
                title: "Fix CI".into(),
                ticket_id: None,
                default_host_id: "local".into(),
                default_cwd: "/tmp".into(),
                status: WorkstreamStatus::Active,
                muted: false,
                details: String::new(),
                profile_id: loom_core::models::DEFAULT_PROFILE_ID.into(),
                created_at: 0,
                updated_at: 0,
            })
            .unwrap();
        store
            .upsert_session(&Session {
                id: "s".into(),
                workstream_id: "u".into(),
                host_id: "local".into(),
                title: "Tests".into(),
                status: SessionStatus::Ready,
                rex_session_id: None,
                rex_block_id: None,
                cwd: "/tmp".into(),
                worktree_path: None,
                archived_at: None,
                agent_session: None,
                muted: false,
                created_at: 0,
                updated_at: 0,
            })
            .unwrap();
        let (mgr, _rx, sent) = recording_manager(store.clone());
        let ev = |e: HarnessEvent| mgr.apply_event("s", &e);

        ev(HarnessEvent::Launched { at_prompt: false });
        ev(HarnessEvent::StatusChanged(SessionStatus::NeedsYou));
        ev(HarnessEvent::StatusChanged(SessionStatus::NeedsYou));
        ev(HarnessEvent::StatusChanged(SessionStatus::Working));
        ev(HarnessEvent::StatusChanged(SessionStatus::Idle));
        assert_eq!(kinds(&sent), vec![NotifyKind::NeedsYou, NotifyKind::Idle], "repeats don't renotify");
        assert_eq!(sent.lock().unwrap()[0].body, "Fix CI");

        store.set_session_muted("s", true).unwrap();
        ev(HarnessEvent::StatusChanged(SessionStatus::NeedsYou));
        store.set_session_muted("s", false).unwrap();
        store.set_workstream_muted("u", true).unwrap();
        ev(HarnessEvent::StatusChanged(SessionStatus::Idle));
        store.set_workstream_muted("u", false).unwrap();
        assert_eq!(kinds(&sent).len(), 2, "muted session or workstream stays quiet");

        mgr.notifier().note_stopped("s");
        ev(HarnessEvent::Exited(0));
        ev(HarnessEvent::Exited(143));
        assert_eq!(kinds(&sent).len(), 2, "a user stop isn't news");

        ev(HarnessEvent::Launched { at_prompt: false });
        ev(HarnessEvent::Exited(1));
        assert_eq!(kinds(&sent).last(), Some(&NotifyKind::Failed));

        let before = kinds(&sent).len();
        ev(HarnessEvent::Launched { at_prompt: true });
        ev(HarnessEvent::StatusChanged(SessionStatus::Working));
        ev(HarnessEvent::AtPrompt);
        assert_eq!(kinds(&sent).len(), before, "a shell reaching its prompt isn't news");
    }

    #[test]
    fn status_follows_runs_and_ignores_reports_after_exit() {
        let store = SqliteStore::open_in_memory().unwrap();
        store.upsert_host(&local_host()).unwrap();
        store
            .upsert_workstream(&Workstream {
                id: "u".into(),
                title: "u".into(),
                ticket_id: None,
                default_host_id: "local".into(),
                default_cwd: "/tmp".into(),
                status: WorkstreamStatus::Active,
                muted: false,
                details: String::new(),
                profile_id: loom_core::models::DEFAULT_PROFILE_ID.into(),
                created_at: 0,
                updated_at: 0,
            })
            .unwrap();
        store
            .upsert_session(&Session {
                id: "s".into(),
                workstream_id: "u".into(),
                host_id: "local".into(),
                title: "s".into(),
                status: SessionStatus::Finished,
                rex_session_id: None,
                rex_block_id: None,
                cwd: "/tmp".into(),
                worktree_path: None,
                archived_at: None,
                agent_session: None,
                muted: false,
                created_at: 0,
                updated_at: 0,
            })
            .unwrap();
        let (mgr, _rx, _sent) = recording_manager(store.clone());
        let status = || store.get_session("s").unwrap().unwrap().status;

        mgr.apply_event("s", &HarnessEvent::StatusChanged(SessionStatus::Working));
        assert_eq!(status(), SessionStatus::Finished, "no run is active");

        mgr.apply_event("s", &HarnessEvent::Launched { at_prompt: false });
        assert_eq!(status(), SessionStatus::Working);
        mgr.apply_event("s", &HarnessEvent::StatusChanged(SessionStatus::Idle));
        assert_eq!(status(), SessionStatus::Idle);
        mgr.apply_event(
            "s",
            &HarnessEvent::RexAssigned(RexTarget {
                session_id: "session:1".into(),
                block_id: "block:1".into(),
            }),
        );
        assert_eq!(
            store.get_session("s").unwrap().unwrap().rex_block_id.as_deref(),
            Some("block:1")
        );

        mgr.apply_event("s", &HarnessEvent::Exited(2));
        assert_eq!(status(), SessionStatus::Failed);
        mgr.apply_event("s", &HarnessEvent::Detached("block closed".into()));
        assert_eq!(status(), SessionStatus::Failed);

        mgr.apply_event("s", &HarnessEvent::Launched { at_prompt: false });
        mgr.apply_event("s", &HarnessEvent::Detached("gone".into()));
        assert_eq!(status(), SessionStatus::Finished, "a lost run without a terminal ends");

        mgr.apply_event("s", &HarnessEvent::AtPrompt);
        assert_eq!(status(), SessionStatus::Finished, "a prompt after exit changes nothing");
        mgr.apply_event("s", &HarnessEvent::Launched { at_prompt: true });
        assert_eq!(status(), SessionStatus::Idle, "a plain shell starts idle");
        mgr.apply_event("s", &HarnessEvent::StatusChanged(SessionStatus::NeedsYou));
        mgr.apply_event("s", &HarnessEvent::AtPrompt);
        assert_eq!(status(), SessionStatus::Idle, "back at the shell, nothing runs");
        mgr.apply_event("s", &HarnessEvent::Launched { at_prompt: false });
        mgr.apply_event("s", &HarnessEvent::AtPrompt);
        assert_eq!(status(), SessionStatus::Idle);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn pty_answers_osc7501_query_before_da1_and_tracks_status() {
        let store = SqliteStore::open_in_memory().unwrap();
        let host = local_host();
        store.upsert_host(&host).unwrap();
        store
            .upsert_workstream(&Workstream {
                id: "u".into(),
                title: "u".into(),
                ticket_id: None,
                default_host_id: "local".into(),
                default_cwd: "/tmp".into(),
                status: WorkstreamStatus::Active,
                muted: false,
                details: String::new(),
                profile_id: loom_core::models::DEFAULT_PROFILE_ID.into(),
                created_at: 0,
                updated_at: 0,
            })
            .unwrap();
        let sess = Session {
            id: "s-osc".into(),
            workstream_id: "u".into(),
            host_id: "local".into(),
            title: "s-osc".into(),
            status: SessionStatus::Ready,
            rex_session_id: None,
            rex_block_id: None,
            cwd: "/tmp".into(),
            worktree_path: None,
            archived_at: None,
            agent_session: None,
            muted: false,
            created_at: 0,
            updated_at: 0,
        };
        store.upsert_session(&sess).unwrap();

        let (mgr, mut rx, _sent) = recording_manager(store.clone());
        mgr.emit(&sess.id, HarnessEvent::Launched { at_prompt: false });

        // Mirrors how harnesses like `agy` probe OSC 7501 support in a PTY:
        // send `OSC 7501;? BEL` plus a trailing `CSI c` (DA1) sentinel in one
        // write, verify the OSC 7501 capability reply arrives before the DA1
        // reply, and only then emit status reports.
        let script = r#"
            stty raw -echo min 0 time 3
            printf '\033]7501;?\007\033[c'
            resp=$(cat | od -An -tx1 | tr -d ' \n')
            # hex for "7501;?:" = 373530313b3f3a, hex for "\x1b[?" = 1b5b3f
            case "$resp" in
                *373530313b3f3a*1b5b3f*)
                    printf '\033]7501;state=blocked:kind=permission:app=antigravity\007'
                    printf '\033]7501;state=idle:app=antigravity\007'
                    exit 0
                    ;;
                *)
                    printf 'unexpected reply hex: %s\n' "$resp" >&2
                    exit 9
                    ;;
            esac
        "#;
        let spec = ShellSpec {
            argv: vec!["sh".into(), "-c".into(), script.into()],
            cwd: "/tmp".into(),
            env: Vec::new(),
        };
        mgr.start_pty(&sess.id, &host, &spec).unwrap();

        let mut statuses = Vec::new();
        let mut exit_code = None;
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        while exit_code.is_none() {
            let (_sid, ev) = tokio::time::timeout_at(deadline, rx.recv())
                .await
                .expect("timed out waiting for PTY exit")
                .expect("event channel closed");
            match ev {
                HarnessEvent::StatusChanged(s) => statuses.push(s),
                HarnessEvent::Exited(code) => exit_code = Some(code),
                _ => {}
            }
        }

        assert_eq!(exit_code, Some(0), "probe script failed; statuses={statuses:?}");
        assert_eq!(statuses, vec![SessionStatus::NeedsYou, SessionStatus::Idle]);
        assert_eq!(
            mgr.terminal(&sess.id).and_then(|t| t.program()).as_deref(),
            Some("agy"),
            "the PTY path tracks the harness's reported app"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn stop_pty_stays_finished_after_child_exit() {
        let store = SqliteStore::open_in_memory().unwrap();
        let host = local_host();
        store.upsert_host(&host).unwrap();
        store
            .upsert_workstream(&Workstream {
                id: "u".into(),
                title: "u".into(),
                ticket_id: None,
                default_host_id: "local".into(),
                default_cwd: "/tmp".into(),
                status: WorkstreamStatus::Active,
                muted: false,
                details: String::new(),
                profile_id: loom_core::models::DEFAULT_PROFILE_ID.into(),
                created_at: 0,
                updated_at: 0,
            })
            .unwrap();
        let sess = Session {
            id: "s-stop".into(),
            workstream_id: "u".into(),
            host_id: "local".into(),
            title: "s-stop".into(),
            status: SessionStatus::Ready,
            rex_session_id: None,
            rex_block_id: None,
            cwd: "/tmp".into(),
            worktree_path: None,
            archived_at: None,
            agent_session: None,
            muted: false,
            created_at: 0,
            updated_at: 0,
        };
        store.upsert_session(&sess).unwrap();

        let (mgr, _rx, _sent) = recording_manager(store.clone());
        let spec = ShellSpec {
            argv: vec!["sh".into(), "-c".into(), "sleep 30".into()],
            cwd: "/tmp".into(),
            env: Vec::new(),
        };
        mgr.emit(&sess.id, HarnessEvent::Launched { at_prompt: false });
        mgr.start_pty(&sess.id, &host, &spec).unwrap();

        mgr.stop(&sess, &host).await;
        // Give the PTY waiter thread time to reap the killed child.
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        assert_eq!(
            store.get_session(&sess.id).unwrap().unwrap().status,
            SessionStatus::Finished
        );
    }

    /// A fake agent (a symlink to `sh` named like the harness) reports itself
    /// over OSC 7501; the manager probes its process and records, or clears,
    /// the session's agent binding.
    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread")]
    async fn records_agent_session_when_an_agent_reports_in() {
        use loom_core::history::HistoryAgent;

        let store = SqliteStore::open_in_memory().unwrap();
        let host = local_host();
        store.upsert_host(&host).unwrap();
        store
            .upsert_workstream(&Workstream {
                id: "u".into(),
                title: "u".into(),
                ticket_id: None,
                default_host_id: "local".into(),
                default_cwd: "/tmp".into(),
                status: WorkstreamStatus::Active,
                muted: false,
                details: String::new(),
                profile_id: loom_core::models::DEFAULT_PROFILE_ID.into(),
                created_at: 0,
                updated_at: 0,
            })
            .unwrap();
        let bin = std::env::temp_dir().join(format!("loom-agent-bind-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&bin);
        std::fs::create_dir_all(&bin).unwrap();
        std::os::unix::fs::symlink("/bin/sh", bin.join("claude")).unwrap();
        std::os::unix::fs::symlink("/bin/sh", bin.join("opencode")).unwrap();

        let (mgr, _rx, _sent) = recording_manager(store.clone());
        let run_agent = async |sid: &str, program: &str, app: &str, extra: &[&str]| {
            let sess = Session {
                id: sid.into(),
                workstream_id: "u".into(),
                host_id: "local".into(),
                title: sid.into(),
                status: SessionStatus::Ready,
                rex_session_id: None,
                rex_block_id: None,
                cwd: "/tmp".into(),
                worktree_path: None,
                archived_at: None,
                agent_session: None,
                muted: false,
                created_at: 0,
                updated_at: 0,
            };
            store.upsert_session(&sess).unwrap();
            let mut argv = vec![
                bin.join(program).to_string_lossy().into_owned(),
                "-c".into(),
                format!(r"printf '\033]7501;state=idle:app={app}\007'; sleep 30; :"),
            ];
            argv.extend(extra.iter().map(|s| s.to_string()));
            let spec = ShellSpec {
                argv,
                cwd: "/tmp".into(),
                env: vec![("LOOM_SESSION_ID".into(), sid.into())],
            };
            mgr.emit(sid, HarnessEvent::Launched { at_prompt: false });
            mgr.start_pty(sid, &host, &spec).unwrap();
            sess
        };
        let binding = |sid: &str| store.get_session(sid).unwrap().unwrap().agent_session;
        let wait_for = async |sid: &str, want: Option<AgentSession>| {
            for _ in 0..50 {
                if binding(sid) == want {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            panic!("{sid}: binding {:?}, wanted {want:?}", binding(sid));
        };

        // `sh -c script --resume <id>` leaves `--resume <id>` in the agent's argv.
        let claude = run_agent("s-claude", "claude", "claude-code", &["--resume", "claude-xyz"]).await;
        let want = AgentSession { agent: HistoryAgent::Claude, id: "claude-xyz".into() };
        wait_for("s-claude", Some(want.clone())).await;
        // Stopping keeps it, so the archived session can be resumed.
        mgr.stop(&claude, &host).await;
        assert_eq!(binding("s-claude"), Some(want));

        // A different agent whose session can't be identified replaces a stale binding.
        store
            .upsert_session(&Session { id: "s-oc".into(), ..claude.clone() })
            .unwrap();
        let stale = AgentSession { agent: HistoryAgent::Claude, id: "old".into() };
        store.set_session_agent("s-oc", Some(&stale)).unwrap();
        // Upserts (like the one run_agent does) leave the binding alone.
        let oc = run_agent("s-oc", "opencode", "opencode", &[]).await;
        wait_for("s-oc", None).await;
        mgr.stop(&oc, &host).await;

        let _ = std::fs::remove_dir_all(&bin);
    }

    #[tokio::test]
    async fn rex_recovery_rebuilds_when_operation_fails_on_stale_socket() {
        let rebuilds = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let rebuilds_c = rebuilds.clone();
        let (sock, val) = run_with_recovery_using(
            || async { Ok(PathBuf::from("/tmp/stale.sock")) },
            || async move {
                rebuilds_c.fetch_add(1, Ordering::AcqRel);
                Ok(PathBuf::from("/tmp/rebuilt.sock"))
            },
            |sock| async move {
                if sock == PathBuf::from("/tmp/stale.sock") {
                    bail!("connection reset");
                }
                Ok("ok")
            },
            "devbox",
        )
        .await
        .expect("should recover on rebuilt socket");

        assert_eq!(sock, PathBuf::from("/tmp/rebuilt.sock"));
        assert_eq!(val, "ok");
        assert_eq!(rebuilds.load(Ordering::Acquire), 1);
    }

    #[tokio::test]
    async fn rex_recovery_rebuilds_when_initial_connect_fails() {
        let rebuilds = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let rebuilds_c = rebuilds.clone();
        let (sock, val) = run_with_recovery_using(
            || async { Err(LinkError::Other(anyhow::anyhow!("stale master"))) },
            || async move {
                rebuilds_c.fetch_add(1, Ordering::AcqRel);
                Ok(PathBuf::from("/tmp/rebuilt.sock"))
            },
            |_sock| async move { Ok(42usize) },
            "devbox",
        )
        .await
        .expect("should recover when initial connect fails");

        assert_eq!(sock, PathBuf::from("/tmp/rebuilt.sock"));
        assert_eq!(val, 42);
        assert_eq!(rebuilds.load(Ordering::Acquire), 1);
    }

    #[tokio::test]
    async fn rex_recovery_does_not_rebuild_when_not_installed() {
        let rebuilds = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let rebuilds_c = rebuilds.clone();
        let err = run_with_recovery_using(
            || async { Err(LinkError::NotInstalled) },
            || async move {
                rebuilds_c.fetch_add(1, Ordering::AcqRel);
                Ok(PathBuf::from("/tmp/rebuilt.sock"))
            },
            |_sock| async move { Ok(()) },
            "devbox",
        )
        .await
        .unwrap_err();

        assert!(matches!(err, LinkError::NotInstalled));
        assert_eq!(rebuilds.load(Ordering::Acquire), 0);
    }

    #[test]
    fn swap_io_routes_writes_and_resizes_to_replaced_transport() {
        #[derive(Default)]
        struct RecordingIo {
            writes: Mutex<Vec<Vec<u8>>>,
            resizes: Mutex<Vec<(u16, u16)>>,
        }
        impl TermIo for RecordingIo {
            fn write(&self, data: Vec<u8>) {
                self.writes.lock().unwrap().push(data);
            }
            fn resize(&self, cols: u16, rows: u16, _cw: u16, _ch: u16) {
                self.resizes.lock().unwrap().push((cols, rows));
            }
        }

        let first = Arc::new(RecordingIo::default());
        let second = Arc::new(RecordingIo::default());
        let swap = SwapIo::new(first.clone());

        swap.write(b"a".to_vec());
        swap.resize(80, 24, 0, 0);
        swap.replace(second.clone());
        swap.write(b"b".to_vec());
        swap.resize(120, 40, 0, 0);

        assert_eq!(*first.writes.lock().unwrap(), vec![b"a".to_vec()]);
        assert_eq!(*first.resizes.lock().unwrap(), vec![(80, 24)]);
        assert_eq!(*second.writes.lock().unwrap(), vec![b"b".to_vec()]);
        assert_eq!(*second.resizes.lock().unwrap(), vec![(120, 40)]);
    }

    #[test]
    fn output_stream_broadcasts_live_chunks_resizes_and_resets() {
        let mut stream = OutputStream::new();
        let mut rx = stream.tx.subscribe();

        stream.broadcast_output(b"hello ");
        stream.broadcast_resize(135, 40);
        stream.broadcast_reset(Some((120, 35)), b"fresh screen");

        assert_eq!(
            rx.try_recv().expect("output chunk"),
            TerminalStreamChunk {
                seq: 1,
                reset: false,
                resize: None,
                bytes: b"hello ".to_vec(),
            }
        );
        assert_eq!(
            rx.try_recv().expect("resize chunk"),
            TerminalStreamChunk {
                seq: 2,
                reset: false,
                resize: Some((135, 40)),
                bytes: Vec::new(),
            }
        );
        assert_eq!(
            rx.try_recv().expect("reset chunk"),
            TerminalStreamChunk {
                seq: 3,
                reset: true,
                resize: Some((120, 35)),
                bytes: b"fresh screen".to_vec(),
            }
        );
    }

    #[test]
    fn live_terminal_subscribe_stream_emits_clean_vt_snapshot_after_resizes() {
        struct NoopIo;
        impl TermIo for NoopIo {
            fn write(&self, _data: Vec<u8>) {}
            fn resize(&self, _cols: u16, _rows: u16, _cw: u16, _ch: u16) {}
        }

        let (backend, mut feeder) =
            TerminalBackend::new(1, loom_term::noop_repaint(), Arc::new(NoopIo), false);
        let live = LiveTerminal {
            backend: Mutex::new(backend),
            attached: AtomicBool::new(true),
            stopped: AtomicBool::new(false),
            rex: None,
            pty: Mutex::new(None),
            program: Mutex::new(ProgramState::default()),
            agent_seen: AtomicBool::new(false),
            agent_probe_in_flight: AtomicBool::new(false),
            agent_probe_last: Mutex::new(None),
            stream: Mutex::new(OutputStream::new()),
        };

        // Feed output at width 50, resize to 100, feed more output.
        feeder.resize(50, 10);
        live.feed_output(&mut feeder, b"narrow line\r\n");
        feeder.resize(100, 20);
        live.feed_output(&mut feeder, b"\x1b[2;10Hwide text");

        let (snap, mut rx) = live.subscribe_stream();
        assert_eq!((snap.cols, snap.rows), (100, 20));
        assert!(!snap.truncated);
        assert_eq!(snap.seq, 2);

        // Replaying the VT snapshot into a fresh terminal at (snap.cols, snap.rows)
        // must match the live terminal's screen identically.
        let (client_backend, mut client_feeder) =
            TerminalBackend::new(2, loom_term::noop_repaint(), Arc::new(NoopIo), false);
        client_feeder.resize(snap.cols as u16, snap.rows as u16);
        client_feeder.feed(FULL_RESET);
        client_feeder.feed(&snap.replay);
        assert_eq!(
            client_backend.screen_snapshot(),
            live.backend.lock().unwrap().screen_snapshot()
        );

        // Subsequent live output arrives right after the snapshot's seq.
        live.feed_output(&mut feeder, b"!");
        let chunk = rx.try_recv().expect("live chunk");
        assert_eq!(chunk.seq, 3);
        assert_eq!(chunk.bytes, b"!");
    }
}
