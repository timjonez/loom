use crate::command::{ShellSpec, local_shell, shell_line, shell_spec_with};
use crate::notify::{Notifier, NotifyKind, NotifyTarget};
use crate::osc::{Osc7501Event, Osc7501StreamParser, osc7501_query_response};
use crate::program::ProgramState;
use crate::questions::QuestionBroker;
use crate::rex::{self, RexEvent, RexTarget, link::LinkError};
use crate::ssh_control::SshControlForwards;
use anyhow::{Context, Result, bail};
use chrono::Utc;
use loom_core::agent::{AgentSession, probe_agent_session};
use loom_core::hosts::{ssh_master_opts, ssh_target};
use loom_core::models::{
    Host, HostKind, Question, QuestionAnswer, QuestionStatus, Session, SessionStatus,
};
use loom_core::store::SqliteStore;
use loom_term::{BackendCommand, PtyChild, PtyCommand, TermFeeder, TermIo, TerminalBackend, spawn_pty};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, mpsc};

/// Erases the screen, scrollback and modes before a repaint.
const FULL_RESET: &[u8] = b"\x1bc";

/// Least time between two background agent-session probes of one terminal.
const AGENT_PROBE_MIN_INTERVAL: Duration = Duration::from_secs(2);
/// How long stopping a session waits to record its agent session first.
const AGENT_PROBE_STOP_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone)]
pub enum HarnessEvent {
    /// A new terminal started.
    Launched,
    StatusChanged(SessionStatus),
    RexAssigned(RexTarget),
    /// The terminal process exited.
    Exited(i32),
    /// The connection to a running session was lost, or the session was
    /// already gone when Loom tried to reattach.
    Detached(String),
    LaunchFailed(String),
}

struct RexLink {
    sock: PathBuf,
    target: RexTarget,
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
    ctx: egui::Context,
    live: Arc<Mutex<HashMap<String, Arc<LiveTerminal>>>>,
    event_tx: mpsc::UnboundedSender<(String, HarnessEvent)>,
    broadcast_tx: broadcast::Sender<(String, HarnessEvent)>,
    notifier: Notifier,
    questions: Arc<QuestionBroker>,
}

impl EventBus {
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
        self.ctx.request_repaint();
    }

    fn apply_event(&self, session_id: &str, event: &HarnessEvent) {
        let now = Utc::now().timestamp();
        let Ok(Some(mut s)) = self.store.get_session(session_id) else {
            return;
        };
        let before = s.status;
        match event {
            HarnessEvent::Launched => s.status = SessionStatus::Working,
            HarnessEvent::StatusChanged(status) => {
                // A status reported after exit comes from the last output.
                if before.is_running() {
                    s.status = *status;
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
        if matches!(event, HarnessEvent::Launched) {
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
    control_sock: Mutex<Option<PathBuf>>,
    ssh_forwards: SshControlForwards,
    next_term_id: AtomicU64,
    notification_clicks: Mutex<Option<mpsc::UnboundedReceiver<String>>>,
}

impl SessionManager {
    /// A manager that shows desktop notifications.
    pub fn new(
        store: SqliteStore,
        ctx: egui::Context,
    ) -> (Self, mpsc::UnboundedReceiver<(String, HarnessEvent)>) {
        let (click_tx, click_rx) = mpsc::unbounded_channel();
        let notifier = Notifier::desktop(ctx.clone(), click_tx);
        let (mgr, event_rx) = Self::with_notifier(store, ctx, notifier);
        *mgr.notification_clicks.lock().expect("clicks lock") = Some(click_rx);
        (mgr, event_rx)
    }

    pub fn with_notifier(
        store: SqliteStore,
        ctx: egui::Context,
        notifier: Notifier,
    ) -> (Self, mpsc::UnboundedReceiver<(String, HarnessEvent)>) {
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let (broadcast_tx, _) = broadcast::channel(256);
        let live = Arc::new(Mutex::new(HashMap::new()));
        let bus = Arc::new(EventBus {
            store,
            ctx,
            live,
            event_tx,
            broadcast_tx,
            notifier,
            questions: Arc::new(QuestionBroker::new()),
        });
        (
            Self {
                bus,
                control_sock: Mutex::new(None),
                ssh_forwards: SshControlForwards::new(),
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
        self.bus.ctx.request_repaint();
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
        self.bus.ctx.request_repaint();
        Ok(q)
    }

    async fn resolve_session_control_sock(&self, host: &Host) -> Option<PathBuf> {
        let local_sock = self.control_socket()?;
        match host.kind {
            HostKind::Local => Some(local_sock),
            HostKind::Ssh => match self.ssh_forwards.ensure(host, &local_sock).await {
                Ok(remote) => Some(remote),
                Err(e) => {
                    tracing::warn!(
                        "couldn't forward Loom control socket to {}: {e:#}",
                        host.name
                    );
                    None
                }
            },
        }
    }

    /// Session ids of clicked notifications. Only the first call gets them.
    pub fn take_notification_clicks(&self) -> Option<mpsc::UnboundedReceiver<String>> {
        self.notification_clicks.lock().expect("clicks lock").take()
    }

    pub fn set_control_socket(&self, path: Option<PathBuf>) {
        *self.control_sock.lock().expect("control_sock lock") = path;
    }

    pub fn control_socket(&self) -> Option<PathBuf> {
        self.control_sock.lock().expect("control_sock lock").clone()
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

    /// Resizes a live session's terminal for a remote viewer, holding that
    /// size until [`Self::release_remote_size`] or someone types in Loom's own
    /// view of it.
    pub fn set_remote_size(&self, session_id: &str, owner: u64, cols: u16, rows: u16) -> Result<()> {
        let Some(live) = self.terminal(session_id) else {
            bail!("session {session_id} has no live terminal");
        };
        live.backend
            .lock()
            .expect("terminal backend")
            .set_size_override(owner, cols, rows);
        self.bus.ctx.request_repaint();
        Ok(())
    }

    /// Gives `owner`'s hold on a session's terminal size back to Loom.
    pub fn release_remote_size(&self, session_id: &str, owner: u64) {
        if let Some(live) = self.terminal(session_id)
            && live
                .backend
                .lock()
                .expect("terminal backend")
                .release_size_override(owner)
        {
            self.bus.ctx.request_repaint();
        }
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

        match rex::link::server_socket(host).await {
            Ok(sock) => {
                let target = rex::create_session(&sock, &format!("loom {}", session.title), &spec, (120, 40))
                    .await
                    .context("create Rex session")?;
                self.emit(&sid, HarnessEvent::RexAssigned(target.clone()));
                self.emit(&sid, HarnessEvent::Launched);
                self.attach_rex(&sid, host, sock, target).await
            }
            Err(LinkError::NotInstalled) => {
                tracing::info!("rex isn't installed on {}; the session won't survive Loom closing", host.name);
                self.emit(&sid, HarnessEvent::Launched);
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
        if let Some(rex_sid) = &session.rex_session_id
            && let Ok(sock) = rex::link::server_socket(host).await
            && let Err(e) = rex::destroy_session(&sock, rex_sid).await
        {
            tracing::warn!("couldn't end previous Rex session {rex_sid}: {e:#}");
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
            let sock = rex::link::server_socket(host).await?;
            if !rex::session_exists(&sock, rex_sid).await? {
                return Ok(false);
            }
            if host.kind == HostKind::Ssh {
                let _ = self.resolve_session_control_sock(host).await;
            }
            self.attach_rex(&sid, host, sock, target).await?;
            Ok::<_, anyhow::Error>(true)
        }
        .await;
        match result {
            Ok(true) => {}
            Ok(false) => self.emit(&sid, HarnessEvent::Detached("the Rex session has ended".into())),
            Err(e) => self.emit(&sid, HarnessEvent::Detached(format!("couldn't reattach: {e:#}"))),
        }
    }

    async fn attach_rex(&self, sid: &str, host: &Host, sock: PathBuf, target: RexTarget) -> Result<()> {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let attachment = rex::attach(sock.clone(), target.clone(), tx).await?;
        let (live, mut feeder) = self.new_terminal(attachment.io, false, Some(RexLink { sock, target }));
        self.bus
            .live
            .lock()
            .expect("live lock")
            .insert(sid.to_string(), live.clone());

        let bus = self.bus.clone();
        let sid = sid.to_string();
        let host = host.clone();
        tokio::spawn(async move {
            while let Some(ev) = rx.recv().await {
                let out = match ev {
                    RexEvent::Repaint { content, size } => {
                        if let Some((cols, rows)) = size {
                            feeder.resize(cols, rows);
                        }
                        feeder.feed(FULL_RESET);
                        feeder.feed(content.as_bytes());
                        continue;
                    }
                    RexEvent::Output(bytes) => {
                        feeder.feed(&bytes);
                        continue;
                    }
                    RexEvent::App(app) => {
                        let reported = app.is_some();
                        if live.update_program(|p| p.app = app) {
                            bus.ctx.request_repaint();
                        }
                        if reported {
                            live.agent_seen.store(true, Ordering::Release);
                            bus.request_agent_capture(&sid, &host, &live);
                        }
                        continue;
                    }
                    RexEvent::Foreground(name) => {
                        if live.update_program(|p| p.foreground = name) {
                            bus.ctx.request_repaint();
                        }
                        continue;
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
                        break;
                    }
                };
                bus.emit(&sid, out);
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
                let target = ssh_target(host).context("missing ssh target")?;
                let mut args = vec!["-t".to_string()];
                args.extend(ssh_master_opts());
                args.extend([target, shell_line(spec)]);
                PtyCommand {
                    program: "ssh".into(),
                    args,
                    cwd: None,
                    env: Vec::new(),
                }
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
                            bus.ctx.request_repaint();
                        }
                        if reported {
                            osc_live.agent_seen.store(true, Ordering::Release);
                            bus.request_agent_capture(&out_sid, &osc_host, &osc_live);
                        }
                    }
                    Osc7501Event::PromptStart => {
                        if osc_live.update_program(|p| p.app = None) {
                            bus.ctx.request_repaint();
                        }
                    }
                    Osc7501Event::Query { bell_terminated } => {
                        osc_io.write(osc7501_query_response(bell_terminated).to_vec());
                    }
                }
            }
            feeder.feed(bytes);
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
        let (backend, feeder) = TerminalBackend::new(id, self.bus.ctx.clone(), io, answer_queries);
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
                if let Err(e) = rex::destroy_session(&link.sock, &link.target.session_id).await {
                    tracing::warn!("stop {}: {e:#}", session.id);
                }
            }
            None => {
                if let Some(rex_sid) = &session.rex_session_id
                    && let Ok(sock) = rex::link::server_socket(host).await
                {
                    let _ = rex::destroy_session(&sock, rex_sid).await;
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
        let (mgr, rx) = SessionManager::with_notifier(store, egui::Context::default(), notifier);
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

        ev(HarnessEvent::Launched);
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

        ev(HarnessEvent::Launched);
        ev(HarnessEvent::Exited(1));
        assert_eq!(kinds(&sent).last(), Some(&NotifyKind::Failed));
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

        mgr.apply_event("s", &HarnessEvent::Launched);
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

        mgr.apply_event("s", &HarnessEvent::Launched);
        mgr.apply_event("s", &HarnessEvent::Detached("gone".into()));
        assert_eq!(status(), SessionStatus::Finished, "a lost run without a terminal ends");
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
        mgr.emit(&sess.id, HarnessEvent::Launched);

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
        mgr.emit(&sess.id, HarnessEvent::Launched);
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
            mgr.emit(sid, HarnessEvent::Launched);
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
}
